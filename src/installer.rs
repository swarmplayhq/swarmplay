//! Explicit, offline installation. No payload execution, networking, or UI calls.
//! Output paths are chosen here, never by an archive reader. All filesystem traversal goes
//! through pinned directory handles that never follow a link, including source reads and
//! cleanup: on Linux descriptors and O_NOFOLLOW (installer/unix.rs), on Windows handle-relative
//! opens that refuse every reparse point (installer/windows.rs). The rules below are the same on
//! both.

use crate::sys::ffi::OsStrExt;
use tr::tr;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::CString,
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, mpsc::{self, SyncSender}, Arc, Mutex},
    thread::{self, JoinHandle},
};
#[cfg(unix)]
use {crate::sys::libc, std::{ffi::CStr, os::fd::AsRawFd}};

/// The filesystem calls `Dir` and the rest are made of, one file per system.
#[cfg_attr(unix, path = "installer/unix.rs")]
#[cfg_attr(windows, path = "installer/windows.rs")]
mod os;
/// zip, 7z and tar on Windows, where there is no system libarchive.
#[cfg(windows)]
#[path = "installer/walk.rs"]
mod walk;
use os::file_id;

const OWNED: &str = crate::downloads::MARKER;
/// A download folder made before SwarmPlay had a name of its own is marked with this.
const LEGACY_OWNED: &str = crate::downloads::LEGACY_MARKER;
const STAGE_MARKER: &str = ".swarmplay-install-stage";
/// Reserved as well: no archive may bring a marker of the old name either.
const LEGACY_STAGE_MARKER: &str = ".azrak-install-stage";
/// Files in one game. Big PC repacks carry a Wine build and a game of 100k+ files; each entry costs a
/// few hundred bytes while the archive is checked, so a million stays well within memory.
const MAX_ENTRIES: usize = 1_000_000;
const MAX_PATH: usize = 4096;
const MAX_DEPTH: usize = 128;
const MAX_PARAM: u64 = 1024 * 1024;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 1024 * 1024 * 1024 * 1024;
static UNIQUE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum State { Inspecting, Extracting, Validating, Installed, Failed, Cancelled }

impl State {
    pub fn active(self) -> bool { matches!(self, Self::Inspecting | Self::Extracting | Self::Validating) }
    pub fn label(self) -> String {
        match self {
            Self::Inspecting => tr!("Inspecting"), Self::Extracting => tr!("Extracting"),
            Self::Validating => tr!("Validating"), Self::Installed => tr!("Installed"),
            Self::Failed => tr!("Failed"), Self::Cancelled => tr!("Cancelled"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub key: String, pub topic: i64, pub name: String, pub state: State,
    pub done: u64, pub total: u64, pub error: String, pub path: Option<PathBuf>,
    #[serde(default)] pub title_id: String,
    /// The other games of a download that holds several ("Unravel One & Two"): their folders,
    /// installed after the first (`path`) and deleted with it.
    #[serde(default)] pub more: Vec<PathBuf>,
}

impl Record {
    pub fn progress(&self) -> f32 {
        if self.state == State::Installed { 1.0 }
        else if self.total == 0 { 0.0 }
        else { (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32 }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub key: String, pub topic: i64, pub name: String, pub source: PathBuf,
    pub destination: PathBuf, pub expected_ids: Vec<String>,
    /// Files in `source` the player left out of the download (paths inside it): the engine
    /// still makes them, empty or partly written, so they're never installed.
    pub skip: BTreeSet<String>,
    /// PC games install differently: everything is unpacked and the way to start it is found.
    pub platform: crate::platform::Platform,
}

struct Core { jobs: Mutex<Vec<Record>>, store: PathBuf }
struct Worker { tx: SyncSender<Request>, join: JoinHandle<()>, cancel: Arc<AtomicBool> }
pub struct Manager { core: Arc<Core>, worker: Mutex<Option<Worker>>, stopped: AtomicBool }

impl Manager {
    /// Restore records only. Even the worker is created lazily, on explicit start.
    pub fn load() -> Self { Self::at(crate::util::config_dir().join("installs")) }

    fn at(store: PathBuf) -> Self {
        let mut jobs = load_records(&store).unwrap_or_default();
        let mut changed = false;
        for job in &mut jobs {
            // A bundle stopped after a game of it was published: that game is installed.
            if job.state.active() && job.path.is_some() {
                job.state = State::Installed;
                job.done = job.total;
                changed = true;
            } else if job.state.active() {
                job.state = State::Failed;
                job.error = tr!("Interrupted; retry");
                changed = true;
            }
        }
        let core = Arc::new(Core { jobs: Mutex::new(jobs), store });
        if changed { let _ = core.save(&core.jobs.lock().unwrap()); }
        Self { core, worker: Mutex::new(None), stopped: AtomicBool::new(false) }
    }

    pub fn snapshot(&self) -> Vec<Record> { self.core.jobs.lock().unwrap().clone() }

    pub fn start(&self, request: Request) -> Result<()> {
        validate_request(&request)?;
        let mut worker = self.worker.lock().unwrap();
        ensure!(!self.stopped.load(Ordering::Acquire), "Installer has shut down");
        let mut jobs = self.core.jobs.lock().unwrap();
        ensure!(!jobs.iter().any(|j| j.state.active()), tr!("Another installation is active"));
        ensure!(!jobs.iter().any(|j| j.key == request.key && j.state == State::Installed),
            tr!("This download is already installed; existing games are never overwritten"));
        if worker.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Request>(1);
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let core = self.core.clone();
            let join = thread::Builder::new().name("swarmplay-installer".into()).spawn(move || {
                while let Ok(req) = rx.recv() {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        install(&req, &flag, &|state, done, total| {
                            core.update(&req.key, state, done, total);
                        }, &|stage, root, leaf, title| {
                            // Linearize cancellation and publication with cancel()'s job lock.
                            let mut jobs = core.jobs.lock().unwrap();
                            check_cancel(&flag)?;
                            stage.publish(root, leaf)?;
                            let job = jobs.iter_mut().find(|j| j.key == req.key).unwrap();
                            job.state = State::Installed;
                            job.done = job.total;
                            // A bundle's next game: the first stays the record's own.
                            match &job.path {
                                Some(_) => job.more.push(req.destination.join(leaf)),
                                None => { job.path = Some(req.destination.join(leaf)); job.title_id = title.into(); }
                            }
                            if let Err(e) = core.save(&jobs) {
                                jobs.iter_mut().find(|j| j.key == req.key).unwrap().error =
                                    tr!("Installed, but could not persist record: {}", format!("{e:#}"));
                            }
                            Ok(())
                        })
                    }));
                    let error = match result {
                        Ok(Ok(())) => None,
                        Ok(Err(e)) => Some(format!("{e:#}")),
                        Err(_) => Some(tr!("Installer worker panicked; retry")),
                    };
                    if let Some(error) = error {
                        let mut jobs = core.jobs.lock().unwrap();
                        if let Some(job) = jobs.iter_mut().find(|j| j.key == req.key) {
                            // Publication is irreversible; never claim a published game failed
                            // (nor a bundle with a game of it published).
                            if job.state != State::Installed && job.path.is_none() {
                                job.state = if flag.load(Ordering::Acquire) { State::Cancelled } else { State::Failed };
                                job.error = error;
                                job.path = None;
                            } else if job.state.active() {
                                // A bundle's later game failed: the ones published stay installed.
                                job.state = State::Installed;
                                job.done = job.total;
                                job.error = tr!("A game of this download wasn't installed: {}", error);
                            }
                        }
                        let _ = core.save(&jobs);
                    }
                }
            }).context("Create installer worker")?;
            *worker = Some(Worker { tx, join, cancel });
        }
        let old = jobs.clone();
        jobs.retain(|j| j.key != request.key);
        jobs.push(Record { key: request.key.clone(), topic: request.topic, name: request.name.clone(),
            state: State::Inspecting, done: 0, total: 0, error: String::new(), path: None, title_id: String::new(), more: Vec::new() });
        if let Err(e) = self.core.save(&jobs) { *jobs = old; return Err(e); }
        let w = worker.as_ref().unwrap();
        w.cancel.store(false, Ordering::Release);
        if let Err(e) = w.tx.try_send(request) {
            *jobs = old;
            let _ = self.core.save(&jobs);
            bail!(tr!("Installer queue unavailable: {e}", e));
        }
        Ok(())
    }

    /// Delete a game this installer installed: the folder it published (links inside it are
    /// removed, never followed) and its record. A folder that's already gone is just forgotten.
    /// The folder is renamed out of sight at once and deleted in the background: a big game takes
    /// a while, and nothing (the launcher, an install) should wait for it.
    pub fn uninstall(&self, key: &str) -> Result<PathBuf> {
        let mut jobs = self.core.jobs.lock().unwrap();
        let job = jobs.iter().find(|j| j.key == key && j.state == State::Installed).with_context(|| tr!("This game wasn't installed by SwarmPlay"))?;
        let path = job.path.clone().with_context(|| tr!("Its install folder wasn't recorded"))?;
        // The game, and a bundle's other games (`more`), each checked the same way.
        let folders: Vec<PathBuf> = std::iter::once(path.clone()).chain(job.more.iter().cloned()).collect();
        for folder in &folders {
            ensure!(deletable(folder), tr!("Refusing to delete {}", folder.display()));
        }
        let ps4 = job.title_id.starts_with("CUSA") || !job.more.is_empty();
        let hide = |folder: &Path, n: usize| -> Result<()> {
            let parent = Dir::absolute(folder.parent().context("No parent folder")?, false)?;
            let leaf = folder.file_name().context("No folder name")?.as_bytes();
            // Hidden, so the library never lists it while it goes.
            let doomed = crate::util::deleting_name(&format!("{key}-{n}"));
            parent.rename(leaf, &parent, doomed.as_bytes()).map_err(|e| anyhow::anyhow!(tr!("Delete {}: {}", folder.display(), e)))?;
            crate::util::delete_in_background(folder.with_file_name(&doomed), move || {
                remove_contents(&parent.child(doomed.as_bytes(), false)?, 0)?;
                parent.remove(doomed.as_bytes(), true)?;
                Ok(())
            });
            Ok(())
        };
        let mut n = 0;
        for (i, folder) in folders.iter().enumerate() {
            // The game, then its update beside it (`<game>-patch`, see place_update) if it has one.
            // Its DLC stays: shadPS4's add-on folder is shared, and add-ons there are never replaced.
            match fs::symlink_metadata(folder) {
                Ok(meta) => {
                    ensure!(meta.is_dir() && !meta.file_type().is_symlink(), "{} isn't the installed game's folder", folder.display());
                    // The first one's failure stops it all; a bundle's later one is only logged.
                    match hide(folder, n) {
                        Ok(()) => n += 1,
                        Err(e) if i == 0 => return Err(e),
                        Err(e) => crate::log!("{} wasn't deleted: {e:#}", folder.display()),
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) if i == 0 => return Err(e.into()),
                Err(e) => crate::log!("{} wasn't deleted: {e:#}", folder.display()),
            }
            // Only a PS4 game's, and only if it is one (a PS4 update's param.sfo inside).
            let mut patch = folder.file_name().context("No folder name")?.to_os_string();
            patch.push("-patch");
            let patch = folder.with_file_name(patch);
            let update = ps4 && fs::symlink_metadata(patch.join("sce_sys/param.sfo")).is_ok_and(|meta| meta.is_file());
            if update && fs::symlink_metadata(&patch).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink()) {
                match hide(&patch, n) {
                    Ok(()) => n += 1,
                    Err(e) => crate::log!("The update beside {} wasn't deleted: {e:#}", folder.display()),
                }
            }
        }
        jobs.retain(|j| j.key != key);
        // The game is already going: an error now would read as if it weren't.
        if let Err(e) = self.core.save(&jobs) { crate::log!("Deleted {}, but its record couldn't be saved: {e:#}", path.display()); }
        Ok(path)
    }

    /// Forget a failed or cancelled install (its download is gone; one downloaded again
    /// installs afresh).
    pub fn forget(&self, key: &str) -> Result<()> {
        let mut jobs = self.core.jobs.lock().unwrap();
        let before = jobs.len();
        jobs.retain(|j| j.key != key || j.state.active() || j.state == State::Installed);
        if jobs.len() != before { self.core.save(&jobs)?; }
        Ok(())
    }

    pub fn cancel(&self, key: &str) -> Result<()> {
        let worker = self.worker.lock().unwrap();
        let jobs = self.core.jobs.lock().unwrap();
        let job = jobs.iter().find(|j| j.key == key).context("Unknown installation")?;
        ensure!(job.state.active(), tr!("Installation is not active (publication may have completed)"));
        worker.as_ref().context("Installer is not running")?.cancel.store(true, Ordering::Release);
        Ok(())
    }

    pub fn shutdown(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let worker = self.worker.lock().unwrap().take();
        if let Some(Worker { tx, join, cancel }) = worker {
            cancel.store(true, Ordering::Release);
            drop(tx);
            let _ = join.join();
        }
    }
}

impl Manager {
    /// A game it installed went to another drive (src/games.rs): its record follows, so its
    /// Delete deletes it there (uninstall checks the new folder as it did the old).
    pub fn moved(&self, from: &Path, to: &Path) -> Result<()> {
        ensure!(to.is_absolute(), "Not an absolute folder: {}", to.display());
        let mut jobs = self.core.jobs.lock().unwrap();
        let mut changed = false;
        for job in jobs.iter_mut().filter(|j| j.path.as_deref() == Some(from)) { job.path = Some(to.to_path_buf()); changed = true; }
        if changed { self.core.save(&jobs)?; }
        Ok(())
    }
}

impl Manager {
    /// A download installed by something else (a repack's own installer, src/repack_ui.rs): kept
    /// as a record of its own, so Downloads shows it going and done, it's never started twice, and
    /// Delete deletes it. One left going when SwarmPlay closed reads "Interrupted" at the next start.
    pub fn outside_begin(&self, key: &str, topic: i64, name: &str, total: u64) -> Result<()> {
        let mut jobs = self.core.jobs.lock().unwrap();
        ensure!(!jobs.iter().any(|j| j.state.active()), tr!("Another installation is active"));
        jobs.retain(|j| j.key != key);
        jobs.push(Record { key: key.into(), topic, name: name.into(), state: State::Inspecting, done: 0, total,
            error: String::new(), path: None, title_id: String::new(), more: Vec::new() });
        self.core.save(&jobs)
    }

    /// How far it is (`Inspecting` while its files are checked, then `Extracting`).
    pub fn outside_progress(&self, key: &str, state: State, done: u64) {
        let total = self.core.jobs.lock().unwrap().iter().find(|j| j.key == key).map_or(0, |j| j.total);
        self.core.update(key, state, done.min(total), total);
    }

    /// How it ended: installed in `path`, or why not (cancelled: not a failure).
    pub fn outside_end(&self, key: &str, result: std::result::Result<PathBuf, String>, cancelled: bool) -> Result<()> {
        let mut jobs = self.core.jobs.lock().unwrap();
        let job = jobs.iter_mut().find(|j| j.key == key).context("Unknown installation")?;
        match result {
            Ok(path) => { job.state = State::Installed; job.done = job.total; job.path = Some(path); job.error.clear(); }
            Err(_) if cancelled => job.state = State::Cancelled,
            Err(error) => { job.state = State::Failed; job.error = error; }
        }
        self.core.save(&jobs)
    }
}

impl Drop for Manager { fn drop(&mut self) { self.shutdown(); } }

impl Core {
    fn save(&self, jobs: &[Record]) -> Result<()> { save_records(&self.store, jobs) }
    fn update(&self, key: &str, state: State, done: u64, total: u64) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(job) = jobs.iter_mut().find(|j| j.key == key) {
            let changed = job.state != state;
            job.state = state; job.done = done; job.total = total;
            if changed { let _ = self.save(&jobs); }
        }
    }
}

/// A folder Delete may remove: absolute, below a folder of its own (never a drive's top or the
/// home folder itself), and with no `..` or `.` that could make it another.
#[cfg(unix)]
fn deletable(folder: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    folder.is_absolute() && folder.components().count() >= 3 && Some(folder) != home.as_deref()
        && folder.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}
#[cfg(windows)]
fn deletable(folder: &Path) -> bool {
    use std::path::Prefix;
    // Drive letter and names as Windows compares them: `C:\`, `\\?\C:\` and any letter case alike.
    let parts = |path: &Path| -> Option<Vec<String>> {
        path.components().map(|c| match c {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(l) | Prefix::VerbatimDisk(l) => Some((l as char).to_uppercase().to_string()),
                _ => None,
            },
            Component::RootDir => Some(String::new()),
            Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
            _ => None,
        }).collect()
    };
    // As written and as it really is: a short 8.3 name (`C:\Users\NAME~1`) or a junction on the way
    // spells the same folder differently.
    let forms = |path: &Path| -> Option<Vec<Vec<String>>> {
        let written = parts(path)?;
        Some(std::fs::canonicalize(path).ok().and_then(|real| parts(&real)).into_iter().chain([written]).collect())
    };
    let Some(folder) = forms(folder).filter(|f| f.iter().all(|p| p.len() >= 4 && p[1].is_empty())) else { return false };
    // Never the home folder, nor a folder holding it.
    let home = std::env::var_os("USERPROFILE").and_then(|h| forms(Path::new(&h))).unwrap_or_default();
    !home.iter().any(|home| folder.iter().any(|f| home.starts_with(f)))
}

fn validate_request(req: &Request) -> Result<()> {
    ensure!((12..=128).contains(&req.key.len()) && req.key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "Invalid installation key");
    ensure!(req.source.is_absolute() && req.destination.is_absolute(), "Source and explicit destination must be absolute paths");
    ensure!(req.expected_ids.len() <= 100 && req.expected_ids.iter().all(|id| crate::psn::valid_title_id(id)), "Invalid expected title ID");
    ensure!(req.name.len() <= 4096, "Installation name is too long");
    Ok(())
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), tr!("Cancelled; source files retained"));
    Ok(())
}

// Handle-relative filesystem primitives; no link traversal, even in ancestors. Each system's
// calls are in installer/unix.rs and installer/windows.rs.
struct Dir(File);
impl Dir {
    fn parent(&self, path: &str, create: bool) -> Result<(Self, CString)> {
        let mut dir = Self(self.0.try_clone()?);
        let parts: Vec<_> = path.split('/').collect();
        for name in &parts[..parts.len() - 1] { dir = dir.child(name.as_bytes(), create)?; }
        Ok((dir, component(parts.last().unwrap().as_bytes())?))
    }
}

/// Which file a handle or a name is: (device or volume, inode or file id).
type FileId = (u64, u128);

/// What a name in a folder is, its link never followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind { Dir, File, Other }
struct Stat { kind: Kind, links: u64, id: FileId, exec: bool }

/// `path` with the system's own links on the way followed: Fedora Atomic's and Bazzite's
/// `/home -> var/home` (so `$HOME` is `/home/<user>` but nothing under it opens without links),
/// a `/mnt` or `/media` link, and so on. Only a link owned by root, in a folder owned by root
/// that no one else can write to, is followed: no user could have placed or swapped it, so it's
/// as safe as the folder itself. Any other link is left in the path for `Dir` to refuse.
#[cfg(unix)]
fn system_resolved(path: &Path) -> Result<PathBuf> {
    use std::collections::VecDeque;
    use std::os::unix::fs::MetadataExt;
    use std::ffi::OsString;
    enum Step { Name(OsString), Up }
    let steps = |p: &Path| -> Vec<Step> {
        p.components().filter_map(|c| match c {
            Component::Normal(n) => Some(Step::Name(n.to_os_string())),
            Component::ParentDir => Some(Step::Up),
            _ => None,
        }).collect()
    };
    let mut rest: VecDeque<Step> = steps(path).into();
    let mut resolved = PathBuf::from("/");
    let mut links = 0;
    while let Some(step) = rest.pop_front() {
        let name = match step {
            Step::Up => { resolved.pop(); continue; }
            Step::Name(name) => name,
        };
        let next = resolved.join(&name);
        let trusted = match fs::symlink_metadata(&next) {
            Ok(link) if link.file_type().is_symlink() => {
                let folder = fs::symlink_metadata(&resolved)?;
                link.uid() == 0 && folder.uid() == 0 && folder.mode() & 0o022 == 0
            }
            _ => false,
        };
        if !trusted {
            resolved = next;
            continue;
        }
        links += 1;
        ensure!(links <= 40, "Too many links in {}", path.display());
        let target = fs::read_link(&next)?;
        if target.is_absolute() { resolved = PathBuf::from("/"); }
        for step in steps(&target).into_iter().rev() { rest.push_front(step); }
    }
    Ok(resolved)
}

fn component(name: &[u8]) -> Result<CString> {
    // 255 bytes on Linux; NTFS counts 255 UTF-16 units, which non-Latin names reach first in bytes.
    #[cfg(unix)]
    let short = name.len() <= 255;
    #[cfg(windows)]
    let short = std::str::from_utf8(name).is_ok_and(|n| n.encode_utf16().count() <= 255);
    ensure!(!name.is_empty() && short && name != b"." && name != b".." && !name.contains(&b'/'), "Unsafe path component");
    // Windows reads more into a name: a `:` names a stream of the file (or a drive), a device
    // name (CON, NUL, COM1, …) opens the device whatever its extension, a trailing dot or space
    // is dropped (so two names meet), and a backslash separates folders. None is a game's name.
    #[cfg(windows)]
    ensure!(std::str::from_utf8(name).is_ok_and(|n| crate::downloads::windows_name(n) && !n.contains('\\') && !n.chars().any(char::is_control)),
        "Unsafe path component for Windows");
    Ok(CString::new(name)?)
}
fn regular(file: &File) -> Result<()> {
    ensure!(os::single_regular(file)?, tr!("Symlinks, hardlinks and special source files are forbidden"));
    Ok(())
}
fn bounded_read(mut file: File, max: u64) -> Result<Vec<u8>> {
    ensure!(file.metadata()?.len() <= max, tr!("File exceeds size limit ({max} bytes)", max));
    let mut bytes = Vec::new();
    (&mut file).take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "File grew beyond size limit");
    Ok(bytes)
}
/// A symlink at `path` pointing to `target` must stay inside the game: relative, and not climbing
/// above the folder it's installed in.
fn inside_link(path: &str, target: &str) -> Result<()> {
    ensure!(!target.is_empty() && target.len() < MAX_PATH && !target.starts_with('/') && !target.contains('\\'),
        tr!("Symlink {path} points outside the game", path));
    let mut depth = path.matches('/').count() as i64;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => { depth -= 1; ensure!(depth >= 0, tr!("Symlink {path} points outside the game", path)); }
            _ => depth += 1,
        }
    }
    Ok(())
}

fn normal_path(raw: &str) -> Result<String> {
    ensure!(!raw.is_empty() && raw.len() < MAX_PATH && !raw.chars().any(|c| c.is_control()), "Invalid or overlong archive path");
    let raw = raw.replace('\\', "/");
    ensure!(!raw.starts_with('/') && !raw.contains(':'), tr!("Absolute or drive-qualified archive path is forbidden"));
    let mut parts = Vec::new();
    for p in raw.split('/') {
        ensure!(p != "..", tr!("Archive path traversal is forbidden"));
        if p.is_empty() || p == "." { continue; }
        component(p.as_bytes())?;
        ensure!(![OWNED, LEGACY_OWNED, STAGE_MARKER, LEGACY_STAGE_MARKER].contains(&p), "Archive uses a reserved ownership marker");
        parts.push(p);
    }
    ensure!(!parts.is_empty() && parts.len() <= MAX_DEPTH, "Empty or excessively nested archive path");
    Ok(parts.join("/"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    path: String, directory: bool, size: u64,
    /// A symlink's target (PC games only; always relative and inside the game).
    link: Option<String>,
    /// The archive marks it executable.
    exec: bool,
}
impl Entry {
    fn file(path: String, directory: bool, size: u64) -> Self { Self { path, directory, size, link: None, exec: false } }
}
#[derive(Default)]
struct Plan { entries: Vec<Entry>, paths: BTreeMap<String, bool>, explicit: HashSet<String>, total: u64,
    /// A PC archive holds a program (native, Windows or AppImage).
    starts: bool,
    /// Windows' folders don't tell letter case apart: each path in lower case, as first seen.
    #[cfg(windows)] folded: std::collections::HashMap<String, String> }
impl Plan {
    fn add(&mut self, entry: Entry) -> Result<()> {
        ensure!(self.entries.len() < MAX_ENTRIES, "Archive/source exceeds {MAX_ENTRIES} entries");
        ensure!(entry.size <= MAX_FILE, "File exceeds 1 TiB safety limit");
        if entry.path.ends_with("sce_sys/param.json") || entry.path.ends_with("sce_sys/param.sfo") { ensure!(entry.size <= MAX_PARAM, "Game metadata exceeds 1 MiB limit"); }
        ensure!(self.explicit.insert(entry.path.clone()), tr!("Duplicate archive entry: {}", entry.path));
        if let Some(kind) = self.paths.get(&entry.path) {
            ensure!(*kind && entry.directory, "File/directory conflict: {}", entry.path);
        }
        let mut prefix = String::new();
        let parts: Vec<_> = entry.path.split('/').collect();
        for p in &parts[..parts.len() - 1] {
            if !prefix.is_empty() { prefix.push('/'); }
            prefix.push_str(p);
            ensure!(self.paths.get(&prefix) != Some(&false), "File/directory conflict: {prefix}");
            self.paths.insert(prefix.clone(), true);
        }
        self.paths.insert(entry.path.clone(), entry.directory);
        ensure!(self.paths.len() <= MAX_ENTRIES, "Too many implicit directories");
        // `Game/a.bin` and `game/A.bin` would be one file there: the second would land in the
        // first (or fail half way), so an archive with both is refused before anything is written.
        #[cfg(windows)]
        for i in entry.path.match_indices('/').map(|(i, _)| i).chain([entry.path.len()]) {
            let path = &entry.path[..i];
            // `PROGRA~1`: NTFS's short name for another entry, which would open that one instead.
            let leaf = path.rsplit('/').next().unwrap_or(path);
            ensure!(!leaf.as_bytes().windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit()), "Unsafe path component for Windows: {path}");
            // Upper case, one letter for one as NTFS's own table compares names (`ß` stays `ß`).
            let folded: String = path.chars().map(|c| { let mut up = c.to_uppercase(); match (up.next(), up.next()) { (Some(u), None) => u, _ => c } }).collect();
            let seen = self.folded.entry(folded).or_insert_with(|| path.to_string());
            ensure!(seen == path, tr!("{} and {} differ only in letter case, which Windows doesn't tell apart", path, seen));
        }
        self.total = self.total.checked_add(entry.size).context("Output size overflow")?;
        ensure!(self.total <= MAX_TOTAL, "Output exceeds 2 TiB safety limit");
        self.entries.push(entry);
        Ok(())
    }
}

struct Source { dir: Dir, plan: Plan, stamps: BTreeMap<String, Stamp>, skip: BTreeSet<String> }
#[derive(Clone, Debug, PartialEq, Eq)]
/// A source file as it was inspected (`Stamp::of`, in installer/unix.rs and installer/windows.rs).
struct Stamp { dev: u64, ino: u128, len: u64, mtime: i64, ns: i64, ctime: i64, cns: i64 }
impl Source {
    fn inspect(req: &Request, cancel: &AtomicBool) -> Result<Self> {
        let dir = Dir::absolute(&req.source, false).with_context(|| tr!("Open owned torrent folder"))?;
        ensure!(dir.owned()?, tr!("Torrent folder belongs to another user"));
        // The marker of SwarmPlay's own name, else (a folder from before) the old one.
        let owned = if dir.metadata(OWNED).is_err() && dir.metadata(LEGACY_OWNED).is_ok() { LEGACY_OWNED } else { OWNED };
        let marker = bounded_read(dir.read(owned).with_context(|| tr!("Source must be a launcher-owned torrent folder"))?, 128)?;
        ensure!(marker == req.key.as_bytes(), tr!("Torrent ownership marker does not match installation key"));
        let mut source = Self { dir, plan: Plan::default(), stamps: BTreeMap::new(), skip: req.skip.clone() };
        let root = Dir(source.dir.0.try_clone()?);
        source.walk(&root, "", cancel)?;
        Ok(source)
    }
    fn walk(&mut self, dir: &Dir, prefix: &str, cancel: &AtomicBool) -> Result<()> {
        for name in dir.names()? {
            check_cancel(cancel)?;
            if prefix.is_empty() && (name == OWNED || name == LEGACY_OWNED) { continue; }
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let normalized = normal_path(&path)?;
            ensure!(normalized == path, tr!("Ambiguous source filename (backslash separators are archive-only)"));
            let st = dir.metadata(&name)?;
            if st.kind == Kind::Dir {
                let child = dir.child(name.as_bytes(), false)?;
                ensure!(file_id(&child.0)? == st.id, tr!("Source directory changed during inspection"));
                let before = self.plan.entries.len();
                self.walk(&child, &path, cancel)?;
                // A folder the engine made only for files left out isn't the game's.
                let inside = format!("{path}/");
                let left_out = self.plan.entries.len() == before && self.skip.range(inside.clone()..).next().is_some_and(|skipped| skipped.starts_with(&inside));
                if !left_out { self.plan.add(Entry::file(path.clone(), true, 0))?; }
            } else if self.skip.contains(&path) {
                continue;
            } else {
                ensure!(st.kind == Kind::File && st.links == 1, tr!("Symlinks, hardlinks and special source entries are forbidden: {path}", path));
                let file = dir.read(&name)?;
                ensure!(file_id(&file)? == st.id, tr!("Source changed during inspection"));
                let stamp = Stamp::of(&file)?;
                self.plan.add(Entry::file(path.clone(), false, stamp.len))?;
                self.stamps.insert(path, stamp);
            }
        }
        Ok(())
    }
    fn file(&self, path: &str) -> Result<File> {
        let file = self.dir.read(path)?;
        ensure!(self.stamps.get(path) == Some(&Stamp::of(&file)?), tr!("Source changed after inspection: {path}; wait until download is complete", path));
        Ok(file)
    }
}

// Identify exactly one archive family. The ordered paths are passed as pinned fds
// to libarchive's multi-volume reader (also concatenates split .7z.001 streams).
/// Which archive `path` is a volume of, and its volume number: `game.part2.rar` and `game.r00`
/// are volumes 2 of "game"'s RAR set, `game.7z.001` volume 1 of a split 7z. None if not an archive.
fn volume_of(path: &str) -> Result<Option<(String, u32)>> {
    static PART: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(.*)\.part(\d+)\.rar$").unwrap());
    static SPLIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(.*\.7z)\.(\d{3})$").unwrap());
    static OLD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(.*)\.r(\d{2})$").unwrap());
    let lower = path.to_ascii_lowercase();
    Ok(Some(if let Some(c) = PART.captures(path) {
        (format!("part:{}", c[1].to_ascii_lowercase()), c[2].parse::<u32>().with_context(|| tr!("Invalid RAR volume number"))?)
    } else if let Some(c) = SPLIT.captures(path) {
        (format!("split:{}", c[1].to_ascii_lowercase()), c[2].parse::<u32>()?)
    } else if let Some(c) = OLD.captures(path) {
        (format!("rar:{}", c[1].to_ascii_lowercase()), c[2].parse::<u32>()? + 2)
    } else if lower.ends_with(".rar") {
        (format!("rar:{}", lower.trim_end_matches(".rar")), 1)
    } else if [".zip", ".7z", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst", ".tzst"].iter().any(|ext| lower.ends_with(ext)) {
        (format!("single:{lower}"), 1)
    } else { return Ok(None); }))
}

fn volumes(plan: &Plan) -> Result<Option<Vec<String>>> {
    let mut groups: BTreeMap<String, BTreeMap<u32, String>> = BTreeMap::new();
    for entry in plan.entries.iter().filter(|e| !e.directory) {
        let Some((family, n)) = volume_of(&entry.path)? else { continue };
        ensure!(n > 0 && n <= MAX_ENTRIES as u32, "Invalid multipart volume number");
        ensure!(groups.entry(family).or_default().insert(n, entry.path.clone()).is_none(), "Duplicate multipart volume number");
    }
    // PS5 releases may bring a firmware backport beside the game ("Backpork PPSA17221 4.00.rar":
    // a swapped eboot and libraries for a jailbroken console on older firmware). The emulator
    // runs the original game, so that archive is left out when another one is the game.
    if groups.len() > 1 {
        let extra = |family: &str| { let f = family.to_ascii_lowercase(); f.contains("backpork") || f.contains("backport") };
        if groups.keys().any(|f| !extra(f)) { groups.retain(|f, _| !extra(f)); }
    }
    ensure!(groups.len() <= 1, tr!("Multiple independent archives found; choose a single release folder"));
    let Some((_, group)) = groups.into_iter().next() else { return Ok(None); };
    let mut out = Vec::new();
    for (i, (n, path)) in group.into_iter().enumerate() {
        ensure!(n == i as u32 + 1, tr!("Missing multipart volume {}; all volumes must be complete", i + 1));
        out.push(path);
    }
    Ok(Some(out))
}

#[cfg(unix)]
type Handle = *mut libc::c_void;
#[cfg(unix)]
type Unary = unsafe extern "C" fn(Handle) -> libc::c_int;
#[cfg(unix)]
type Text = unsafe extern "C" fn(Handle) -> *const libc::c_char;
#[cfg(unix)]
struct Api {
    _lib: libloading::Library,
    new: unsafe extern "C" fn() -> Handle, formats: Unary, filters: Unary,
    open: unsafe extern "C" fn(Handle, *const *const libc::c_char, usize) -> libc::c_int,
    open_fd: unsafe extern "C" fn(Handle, libc::c_int, usize) -> libc::c_int,
    next: unsafe extern "C" fn(Handle, *mut Handle) -> libc::c_int,
    data: unsafe extern "C" fn(Handle, *mut libc::c_void, usize) -> isize,
    skip: Unary, free: Unary, error: Text, pathname: Text, hardlink: Text, symlink: Text,
    size: unsafe extern "C" fn(Handle) -> i64, size_set: Unary,
    kind: unsafe extern "C" fn(Handle) -> libc::mode_t, encrypted: Unary,
    perm: unsafe extern "C" fn(Handle) -> libc::mode_t,
    version: unsafe extern "C" fn() -> *const libc::c_char,
}
#[cfg(unix)]
impl Api {
    fn load() -> Result<Self> {
        let lib = unsafe { libloading::Library::new("libarchive.so.13") }
            .or_else(|_| unsafe { libloading::Library::new("libarchive.so") })
            .with_context(|| tr!("System libarchive missing; install your distribution's libarchive runtime (libarchive13 on Debian/Ubuntu). No external extraction fallback is used"))?;
        // Each signature follows libarchive's public C API. Library stays alive
        // longer than every function pointer and archive handle using it.
        unsafe {
            macro_rules! sym { ($name:literal) => { *lib.get(concat!($name, "\0").as_bytes()).context(concat!("Missing libarchive symbol ", $name))? }; }
            Ok(Self { new: sym!("archive_read_new"), formats: sym!("archive_read_support_format_all"),
                filters: sym!("archive_read_support_filter_all"), open: sym!("archive_read_open_filenames"),
                open_fd: sym!("archive_read_open_fd"),
                next: sym!("archive_read_next_header"), data: sym!("archive_read_data"),
                skip: sym!("archive_read_data_skip"), free: sym!("archive_read_free"),
                error: sym!("archive_error_string"), pathname: sym!("archive_entry_pathname"),
                hardlink: sym!("archive_entry_hardlink"), symlink: sym!("archive_entry_symlink"),
                size: sym!("archive_entry_size"), size_set: sym!("archive_entry_size_is_set"),
                kind: sym!("archive_entry_filetype"), encrypted: sym!("archive_entry_is_encrypted"),
                perm: sym!("archive_entry_perm"),
                version: sym!("archive_version_string"), _lib: lib })
        }
    }
    /// Loaded once, for the first archive libarchive reads.
    fn get() -> Result<&'static Self> {
        static API: std::sync::OnceLock<Api> = std::sync::OnceLock::new();
        if let Some(api) = API.get() { return Ok(api); }
        let api = Self::load()?;
        Ok(API.get_or_init(|| api))
    }
    fn version(&self) -> String { unsafe { CStr::from_ptr((self.version)()).to_string_lossy().into_owned() } }
}

/// How an archive is read: a RAR (and the one inside a YAD Simple Installer) by RARLAB's own
/// decoder, which reads every RAR; everything else by libarchive (Linux) or by installer/walk.rs
/// (Windows, which has no libarchive: zip, 7z and tar).
enum Reader {
    #[cfg(unix)]
    Libarchive { api: &'static Api, handle: Handle, buf: Vec<u8>, _names: Vec<CString>, _payload: Option<File> },
    #[cfg(windows)]
    Walk(walk::Walk),
    Rar(crate::rar::Archive),
}
#[cfg(unix)]
impl Drop for Reader {
    fn drop(&mut self) { if let Reader::Libarchive { api, handle, .. } = self { unsafe { (api.free)(*handle); } } }
}

/// An archive entry as its decoder reports it, before it's checked.
struct Raw { path: String, kind: RawKind, size: Option<u64>, exec: bool }
enum RawKind { File, Directory, Symlink(Option<String>), Refused(String) }

#[cfg(unix)]
fn libarchive_status(api: &Api, handle: Handle, code: i32, action: &str) -> Result<()> {
    if code != 0 {
        let p = unsafe { (api.error)(handle) };
        let error = if p.is_null() { tr!("unsupported format or missing volume") } else { unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() } };
        bail!(tr!("{action}: {error} [{version}]; verify all volumes, format support and that the archive is not password-protected", action, error, version = api.version()));
    }
    Ok(())
}

struct Archive { reader: Reader, files: Vec<File>, links: bool }
impl Archive {
    fn open(source: &Source, volumes: &[String]) -> Result<Self> {
        let files: Vec<File> = volumes.iter().map(|p| source.file(p)).collect::<Result<_>>()?;
        let installer = ysi_payload(&files[0])?;
        if crate::rar::starts_at(&files[0], installer.map_or(0, |(start, _)| start))? {
            let start = installer.map_or(0, |(start, _)| start);
            ensure!(start <= crate::rar::MAX_SFX, tr!("The archive inside {} starts {} KiB in; only the first {} KiB can be searched",
                volumes[0], start / 1024, crate::rar::MAX_SFX / 1024));
            // Named through the pinned torrent folder: unrar finds each next volume beside the first.
            let paths: Vec<String> = volumes.iter().map(|v| source.dir.path_of(v)).collect::<Result<_>>()?;
            return Ok(Self { reader: Reader::Rar(crate::rar::Archive::open(&paths)?), files, links: false });
        }
        // Read from the same pinned handles, as libarchive reads them on Linux.
        #[cfg(windows)]
        {
            ensure!(installer.is_none(), tr!("This archive format can't be installed on Windows"));
            let reader = Reader::Walk(walk::Walk::open(&files)?);
            Ok(Self { reader, files, links: false })
        }
        #[cfg(unix)]
        Self::libarchive(files, installer)
    }
    /// Everything but RAR on Linux: libarchive, given the pinned descriptors by their own paths.
    #[cfg(unix)]
    fn libarchive(files: Vec<File>, installer: Option<(u64, Payload)>) -> Result<Self> {
        let api = Api::get()?;
        let names: Vec<CString> = files.iter().map(|f| CString::new(format!("/proc/self/fd/{}", f.as_raw_fd())).unwrap()).collect();
        let mut pointers: Vec<_> = names.iter().map(|n| n.as_ptr()).collect();
        pointers.push(std::ptr::null());
        // A compressed tar inside an installer is read from where it starts, through a
        // descriptor of its own placed there: libarchive finds a compressed stream only at the
        // start. A zip or 7z it finds behind the script by itself.
        let payload = match installer {
            Some((start, Payload::Stream)) => {
                use std::io::{Seek, SeekFrom};
                let mut file = File::open(&*names[0].to_string_lossy())?;
                ensure!(Stamp::of(&file)? == Stamp::of(&files[0])?, "Installer changed while opening it");
                file.seek(SeekFrom::Start(start))?;
                Some(file)
            }
            _ => None,
        };
        let handle = unsafe { (api.new)() };
        ensure!(!handle.is_null(), "libarchive allocation failed");
        let fd = payload.as_ref().map(|f| f.as_raw_fd());
        let archive = Self { reader: Reader::Libarchive { api, handle, buf: vec![0u8; 256 * 1024], _names: names, _payload: payload }, files, links: false };
        libarchive_status(api, handle, unsafe { (api.formats)(handle) }, "Enable archive formats")?;
        libarchive_status(api, handle, unsafe { (api.filters)(handle) }, "Enable archive filters")?;
        let opened = match fd {
            Some(fd) => unsafe { (api.open_fd)(handle, fd, 64 * 1024) },
            None => unsafe { (api.open)(handle, pointers.as_ptr(), 64 * 1024) },
        };
        libarchive_status(api, handle, opened, &tr!("Open archive (unsupported format, missing volume, or password protection)"))?;
        Ok(archive)
    }
    fn header(&mut self) -> Result<Option<Entry>> {
        loop {
            let Some(raw) = self.raw()? else { return Ok(None) };
            // The archive's own root ("./" in tarballs made with `tar -C dir .`) isn't an entry.
            if matches!(raw.kind, RawKind::Directory) && raw.path.split(['/', '\\']).all(|p| p.is_empty() || p == ".") {
                self.skip()?;
                continue;
            }
            return self.entry(raw).map(Some);
        }
    }
    fn raw(&mut self) -> Result<Option<Raw>> {
        let raw = match &mut self.reader {
            Reader::Rar(rar) => {
                let Some(h) = rar.next()? else { return Ok(None) };
                ensure!(!h.encrypted, tr!("Password-protected archives are unsupported"));
                use crate::rar::Kind;
                let kind = match h.kind {
                    Kind::File => RawKind::File,
                    Kind::Directory => RawKind::Directory,
                    Kind::Symlink(target) => RawKind::Symlink(Some(target)),
                    Kind::Unsupported(what) => bail!(tr!("Archive entry {} is a {what}, which is unsupported", h.path, what)),
                };
                Raw { path: h.path, kind, size: Some(h.size), exec: h.exec }
            }
            #[cfg(unix)]
            Reader::Libarchive { api, handle, .. } => unsafe {
                let mut entry = std::ptr::null_mut();
                let code = (api.next)(*handle, &mut entry);
                if code == 1 { return Ok(None); } // ARCHIVE_EOF
                libarchive_status(api, *handle, code, &tr!("Read archive header"))?;
                ensure!(!entry.is_null(), "Missing archive header");
                ensure!((api.encrypted)(entry) <= 0, tr!("Password-protected archives are unsupported"));
                ensure!((api.hardlink)(entry).is_null(), tr!("Archive hardlinks are unsupported"));
                let kind = (api.kind)(entry);
                let p = (api.pathname)(entry);
                ensure!(!p.is_null(), "Missing archive pathname");
                let path = CStr::from_ptr(p).to_str().context("Non-UTF-8 archive path is unsupported")?.to_string();
                let target = (api.symlink)(entry);
                let kind = if !target.is_null() || kind == libc::S_IFLNK {
                    let target = if target.is_null() { None } else { Some(CStr::from_ptr(target).to_str().context("Non-UTF-8 symlink target")?.to_string()) };
                    RawKind::Symlink(target)
                } else if kind == libc::S_IFREG { RawKind::File }
                else if kind == libc::S_IFDIR { RawKind::Directory }
                else { RawKind::Refused("Archive special files are forbidden".into()) };
                let size = ((api.size_set)(entry) != 0).then(|| (api.size)(entry));
                ensure!(size.is_none_or(|s| s >= 0), "Invalid declared archive size");
                Raw { path, kind, size: size.map(|s| s as u64), exec: (api.perm)(entry) & 0o111 != 0 }
            },
            #[cfg(windows)]
            Reader::Walk(walk) => match walk.next()? { Some(raw) => raw, None => return Ok(None) },
        };
        Ok(Some(raw))
    }
    fn entry(&self, raw: Raw) -> Result<Entry> {
        let path = normal_path(&raw.path)?;
        // PC games ship library symlinks (libfoo.so -> libfoo.so.1); only ones that stay inside
        // the game are kept. Console games have none.
        let directory = match raw.kind {
            RawKind::Symlink(target) => {
                // Windows makes links only for administrators: a game's would never be made.
                ensure!(self.links && cfg!(unix), tr!("Archive symlinks are forbidden"));
                let target = target.with_context(|| tr!("Symlink without a target: {path}", path))?;
                inside_link(&path, &target)?;
                return Ok(Entry { path, directory: false, size: 0, link: Some(target), exec: false });
            }
            RawKind::Refused(why) => bail!("{why}"),
            RawKind::File => false,
            RawKind::Directory => true,
        };
        ensure!(directory || raw.size.is_some(), tr!("Archive has unknown uncompressed size; cannot safely install"));
        let size = raw.size.unwrap_or(0);
        ensure!(!directory || size == 0, "Invalid declared archive size");
        Ok(Entry { path, directory, size, link: None, exec: !directory && raw.exec })
    }
    /// Pass the current entry's bytes to `sink`, in order.
    fn read(&mut self, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        match &mut self.reader {
            Reader::Rar(rar) => rar.read(sink),
            #[cfg(windows)]
            Reader::Walk(walk) => walk.read(sink),
            #[cfg(unix)]
            Reader::Libarchive { api, handle, buf, .. } => loop {
                let n = unsafe { (api.data)(*handle, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 { libarchive_status(api, *handle, n as i32, &tr!("Extract archive data (corruption, password, or missing volume)"))?; }
                if n == 0 { return Ok(()); }
                ensure!(n as usize <= buf.len(), "Invalid libarchive read length");
                sink(&buf[..n as usize])?;
            },
        }
    }
    fn skip(&mut self) -> Result<()> {
        match &mut self.reader {
            Reader::Rar(rar) => rar.skip(),
            #[cfg(windows)]
            Reader::Walk(walk) => walk.skip(),
            #[cfg(unix)]
            Reader::Libarchive { api, handle, .. } => libarchive_status(api, *handle, unsafe { (api.skip)(*handle) }, &tr!("Inspect archive data (missing volume or corrupt archive)")),
        }
    }
    /// The first `max` bytes of the current entry, which is then done with.
    fn head(&mut self, max: usize) -> Result<Vec<u8>> {
        match &mut self.reader {
            Reader::Rar(rar) => rar.head(max),
            #[cfg(windows)]
            Reader::Walk(walk) => walk.head(max),
            #[cfg(unix)]
            Reader::Libarchive { api, handle, .. } => {
                let mut head = vec![0u8; max];
                let mut got = 0;
                while got < head.len() {
                    let n = unsafe { (api.data)(*handle, head[got..].as_mut_ptr().cast(), head.len() - got) };
                    if n < 0 { libarchive_status(api, *handle, n as i32, &tr!("Inspect archive data (corruption, password, or missing volume)"))?; }
                    if n <= 0 { break; }
                    got += (n as usize).min(head.len() - got);
                }
                head.truncate(got);
                self.skip()?;
                Ok(head)
            }
        }
    }
    fn verify_sources(&self, source: &Source, volumes: &[String]) -> Result<()> {
        for (file, path) in self.files.iter().zip(volumes) {
            ensure!(source.stamps.get(path) == Some(&Stamp::of(file)?), "Archive source changed while reading: {path}");
            let _ = source.file(path)?;
        }
        Ok(())
    }
}

fn inspect_archive(source: &Source, paths: &[String], cancel: &AtomicBool) -> Result<Plan> {
    inspect_archive_with(source, paths, false, cancel)
}

fn inspect_archive_with(source: &Source, paths: &[String], links: bool, cancel: &AtomicBool) -> Result<Plan> {
    let mut archive = Archive::open(source, paths)?;
    archive.links = links;
    let mut plan = Plan::default();
    loop {
        check_cancel(cancel)?;
        let Some(entry) = archive.header()? else { break; };
        // PC archives: is there a program in it? Read by its first bytes, as pcgame does once
        // it's installed (torrents and tar files often drop the executable flag).
        if links && !plan.starts && !entry.directory && entry.link.is_none() && entry.size > 0 {
            let head = archive.head(entry.size.min(4096) as usize)?;
            use crate::pcgame::Probe;
            plan.starts = matches!(crate::pcgame::probe(&head), Probe::Elf { .. } | Probe::Exe | Probe::AppImage);
        } else {
            archive.skip()?;
        }
        plan.add(entry)?;
    }
    archive.verify_sources(source, paths)?;
    ensure!(!plan.entries.is_empty(), tr!("Archive is empty"));
    Ok(plan)
}

struct Stage { destination: Dir, dir: Dir, name: String, token: String }
impl Stage {
    fn new(destination: Dir, key: &str) -> Result<Self> {
        let n = UNIQUE.fetch_add(1, Ordering::Relaxed);
        let name = format!(".swarmplay-install-{}-{}-{n}", &key[..12], std::process::id());
        destination.make_dir(name.as_bytes()).context("Create exclusive staging directory")?;
        let dir = destination.child(name.as_bytes(), false)?;
        let token = format!("{key}:{}:{n}", std::process::id());
        let stage = Self { destination, dir, name, token };
        stage.dir.new_file(STAGE_MARKER)?.write_all(stage.token.as_bytes())?;
        stage.dir.child(b"payload", true)?;
        Ok(stage)
    }
    fn payload(&self) -> Result<Dir> { self.dir.child(b"payload", false) }
    fn publish(&self, root: &str, leaf: &str) -> Result<()> {
        let payload = self.payload()?;
        let (parent, name) = if root.is_empty() {
            (Dir(self.dir.0.try_clone()?), component(b"payload")?)
        } else { payload.parent(root, false)? };
        parent.rename(name.as_bytes(), &self.destination, leaf.as_bytes())
            .map_err(|e| anyhow::anyhow!(tr!("Atomic publication refused (existing destination is never overwritten): {}", e)))?;
        // rename already committed; failure to sync must not mark it unpublished.
        let _ = self.destination.0.sync_all();
        Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        // Never delete an arbitrary path: verify descriptor identity and our marker.
        let cleanup = || -> Result<()> {
            let st = self.destination.metadata(&self.name)?;
            ensure!(st.id == file_id(&self.dir.0)? && st.kind == Kind::Dir, "Stage replaced; refusing cleanup");
            ensure!(bounded_read(self.dir.read(STAGE_MARKER)?, 512)? == self.token.as_bytes(), "Stage ownership mismatch");
            remove_contents(&self.dir, 0)?;
            self.destination.remove(self.name.as_bytes(), true).context("Remove stage")?;
            Ok(())
        };
        if let Err(e) = cleanup() { eprintln!("Installer staging cleanup refused/failed: {e:#}"); }
    }
}
fn remove_contents(dir: &Dir, depth: usize) -> Result<()> {
    ensure!(depth <= MAX_DEPTH + 2, "Cleanup depth limit");
    for name in dir.names()? {
        let st = dir.metadata(&name)?;
        let is_dir = st.kind == Kind::Dir;
        if is_dir {
            let child = dir.child(name.as_bytes(), false)?;
            remove_contents(&child, depth + 1)?;
        } // links are removed, never followed
        dir.remove(name.as_bytes(), is_dir).context("Cleanup failed")?;
    }
    Ok(())
}

fn disk_check(destination: &Dir, plan: &Plan) -> Result<()> {
    let (free, block) = destination.free().map_err(|e| anyhow::anyhow!(tr!("Cannot check destination free space: {}", e)))?;
    let overhead = (plan.paths.len() as u64).checked_mul(block.max(4096)).context("Disk overhead overflow")?;
    let required = plan.total.checked_add(overhead).and_then(|n| n.checked_add(16 * 1024 * 1024)).context("Required disk space overflow")?;
    ensure!(free >= required, tr!("Not enough destination disk space: need {required} bytes including staging overhead; available {free}", required, free));
    Ok(())
}

type Progress<'a> = &'a dyn Fn(State, u64, u64);
fn copy_folder(source: &Source, output: &Dir, cancel: &AtomicBool, progress: Progress<'_>) -> Result<()> {
    copy_entries(source, source.plan.entries.iter(), output, 0, source.plan.total, cancel, progress)
}

/// Copy these source entries into `output`; `done` bytes of `all` are already installed.
fn copy_entries<'e>(source: &Source, entries: impl Iterator<Item = &'e Entry>, output: &Dir, mut done: u64, all: u64, cancel: &AtomicBool, progress: Progress<'_>) -> Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    for entry in entries {
        check_cancel(cancel)?;
        if entry.directory { output.parent(&format!("{}/_", entry.path), true)?; continue; }
        let mut input = source.file(&entry.path)?;
        let mut target = output.new_file(&entry.path)?;
        let mut count = 0u64;
        loop {
            check_cancel(cancel)?;
            let n = input.read(&mut buf)?;
            if n == 0 { break; }
            count = count.checked_add(n as u64).context("Copy size overflow")?;
            ensure!(count <= entry.size, "Source grew beyond inspected size");
            target.write_all(&buf[..n])?;
            done += n as u64;
            progress(State::Extracting, done, all);
        }
        ensure!(count == entry.size && source.stamps.get(&entry.path) == Some(&Stamp::of(&input)?), tr!("Source changed during copy"));
        let _ = source.file(&entry.path)?;
        target.sync_all()?;
    }
    Ok(())
}
fn extract(source: &Source, paths: &[String], plan: &Plan, output: &Dir, cancel: &AtomicBool, progress: Progress<'_>) -> Result<()> {
    extract_with(source, paths, plan, output, 0, plan.total, cancel, progress)
}

/// Extract one archive into `output`; `before` bytes of a larger install are already done.
#[allow(clippy::too_many_arguments)]
fn extract_with(source: &Source, paths: &[String], plan: &Plan, output: &Dir, before: u64, all: u64, cancel: &AtomicBool, progress: Progress<'_>) -> Result<()> {
    let mut archive = Archive::open(source, paths)?;
    archive.links = plan.entries.iter().any(|e| e.link.is_some());
    let mut done = 0u64;
    for expected in &plan.entries {
        check_cancel(cancel)?;
        let entry = archive.header()?.with_context(|| tr!("Archive truncated since inspection"))?;
        ensure!(&entry == expected, tr!("Archive headers changed since inspection"));
        if entry.directory {
            output.parent(&format!("{}/_", entry.path), true)?;
            archive.skip()?;
        } else if let Some(link) = &entry.link {
            output.symlink(&entry.path, link)?;
            archive.skip()?;
        } else {
            let mut target = output.new_file(&entry.path)?;
            if entry.exec { os::make_executable(&target)?; }
            let mut count = 0u64;
            archive.read(&mut |chunk| {
                check_cancel(cancel)?;
                let n = chunk.len() as u64;
                count = count.checked_add(n).context("Output size overflow")?;
                done = done.checked_add(n).context("Total output overflow")?;
                ensure!(count <= entry.size && done <= plan.total, "Archive output exceeds inspected header size");
                target.write_all(chunk)?;
                progress(State::Extracting, before + done, all);
                Ok(())
            })?;
            ensure!(count == entry.size, tr!("Archive entry truncated: {}", entry.path));
            target.sync_all()?;
        }
    }
    check_cancel(cancel)?;
    ensure!(archive.header()?.is_none(), tr!("Archive added entries after inspection"));
    archive.verify_sources(source, paths)?;
    ensure!(done == plan.total, "Archive total differs from inspected size");
    Ok(())
}

/// Disk images a release can ship as: exFAT, or a PFS image holding one (`pfs.rs`).
const IMAGES: [&str; 3] = [".exfat", ".ffpfsc", ".ffpfs"];

/// A release shipped as a single disk image (`.exfat`, or `.ffpfsc`/`.ffpfs` holding an exFAT
/// image), which libarchive can't read.
fn exfat_image(source: &Source) -> Result<Option<String>> {
    let images: Vec<&Entry> = source.plan.entries.iter()
        .filter(|e| !e.directory && IMAGES.iter().any(|ext| e.path.to_ascii_lowercase().ends_with(ext))).collect();
    ensure!(images.len() <= 1, tr!("This download has {} disk images; install supports one game image at a time", images.len()));
    let Some(image) = images.first() else { return Ok(None) };
    let file = source.file(&image.path)?;
    ensure!(crate::exfat::is_image(&file) || crate::pfs::is_image(&file), "{} is not an exFAT or PFS disk image", image.path);
    Ok(Some(image.path.clone()))
}

/// The exFAT volume in a disk image: the file itself, or the image inside a PFS image.
fn open_volume(file: File) -> Result<crate::exfat::Volume> {
    if crate::pfs::is_image(&file) {
        return crate::exfat::Volume::open_image(crate::pfs::exfat_inside(file)?).with_context(|| tr!("Open the exFAT image inside the PFS image"));
    }
    crate::exfat::Volume::open(file).with_context(|| tr!("Open exFAT disk image"))
}

fn inspect_image(volume: &crate::exfat::Volume, cancel: &AtomicBool) -> Result<(Vec<crate::exfat::Node>, Plan)> {
    let nodes = volume.list(&|| check_cancel(cancel))?;
    let mut plan = Plan::default();
    for node in &nodes {
        ensure!(normal_path(&node.path)? == node.path, tr!("Unsafe path in disk image: {}", node.path));
        plan.add(Entry::file(node.path.clone(), node.directory, node.size))?;
    }
    ensure!(!plan.entries.is_empty(), tr!("Disk image is empty"));
    Ok((nodes, plan))
}

fn extract_image(volume: &crate::exfat::Volume, nodes: &[crate::exfat::Node], plan: &Plan, output: &Dir, cancel: &AtomicBool, progress: Progress<'_>) -> Result<()> {
    let mut done = 0u64;
    for node in nodes {
        check_cancel(cancel)?;
        if node.directory { output.parent(&format!("{}/_", node.path), true)?; continue; }
        let mut target = output.new_file(&node.path)?;
        let mut count = 0u64;
        volume.copy(node, &mut |chunk| {
            check_cancel(cancel)?;
            count += chunk.len() as u64;
            done += chunk.len() as u64;
            ensure!(count <= node.size && done <= plan.total, "Disk image output exceeds inspected size");
            target.write_all(chunk)?;
            progress(State::Extracting, done, plan.total);
            Ok(())
        })?;
        ensure!(count == node.size, tr!("Disk image file truncated: {}", node.path));
        target.sync_all()?;
    }
    ensure!(done == plan.total, "Disk image total differs from inspected size");
    Ok(())
}

/// Whether a PS4 param.sfo describes a full game ("gd"), not an update or add-on.
fn ps4_is_game(output: &Dir, path: &str) -> bool {
    output.read(path).ok().and_then(|f| bounded_read(f, MAX_PARAM).ok())
        .and_then(|b| crate::sfo::parse(&b))
        .is_some_and(|p| p.get("CATEGORY").is_some_and(|c| c.text().starts_with("gd")))
}

fn game_root(output: &Dir, plan: &Plan, expected_ids: &[String], cancel: &AtomicBool) -> Result<(String, String)> {
    let mut games = Vec::new();
    let mut failures = Vec::new();
    for entry in &plan.entries {
        check_cancel(cancel)?;
        if entry.directory { continue; }
        // PS5 games describe themselves in param.json, PS4 games in param.sfo.
        let (root, ps4) = if entry.path == "sce_sys/param.json" { ("", false) }
            else if let Some(p) = entry.path.strip_suffix("/sce_sys/param.json") { (p, false) }
            else if entry.path == "sce_sys/param.sfo" { ("", true) }
            else if let Some(p) = entry.path.strip_suffix("/sce_sys/param.sfo") { (p, true) }
            else { continue; };
        if ps4 && !ps4_is_game(output, &entry.path) {
            continue; // an update or add-on next to the game, not a second game
        }
        let validate = || -> Result<String> {
            let bytes = bounded_read(output.read(&entry.path)?, MAX_PARAM)?;
            let tid = if ps4 {
                let sfo = crate::sfo::parse(&bytes).with_context(|| tr!("Invalid sce_sys/param.sfo"))?;
                sfo.get("TITLE_ID").map(|v| v.text().to_string()).with_context(|| tr!("param.sfo is missing TITLE_ID"))?
            } else {
                let value: serde_json::Value = serde_json::from_slice(&bytes).with_context(|| tr!("Invalid sce_sys/param.json JSON"))?;
                value["titleId"].as_str().with_context(|| tr!("param.json is missing titleId"))?.to_string()
            };
            let tid = tid.as_str();
            ensure!(crate::psn::valid_title_id(tid), tr!("Invalid title ID in the game's metadata"));
            let executable = if root.is_empty() { "eboot.bin".into() } else { format!("{root}/eboot.bin") };
            let file = output.read(&executable).with_context(|| tr!("Missing eboot.bin; an update/PKG is not a complete extracted game"))?;
            ensure!(file.metadata()?.len() > 0, tr!("eboot.bin is empty"));
            Ok(tid.into())
        };
        match validate() {
            Ok(tid) => games.push((root.to_string(), tid)),
            Err(e) => failures.push(format!("{root}: {e:#}")),
        }
    }
    ensure!(games.len() <= 1, tr!("Multiple valid game roots found; install one complete game at a time"));
    let Some((root, tid)) = games.pop() else {
        if plan.entries.iter().any(|e| e.path.to_ascii_lowercase().ends_with(".pkg")) {
            bail!(tr!("Unsupported PKG package; provide an already extracted game with sce_sys/param.json and eboot.bin"));
        }
        bail!(tr!("No valid extracted game found; require bounded sce_sys/param.json (PS5) or param.sfo (PS4) with a title ID and nonempty eboot.bin. {}", failures.join("; ")));
    };
    ensure!(expected_ids.is_empty() || expected_ids.contains(&tid), tr!("Title ID mismatch: extracted {tid}, expected {}", expected_ids.join(", "), tid));
    Ok((root, tid))
}

fn install(req: &Request, cancel: &AtomicBool, progress: Progress<'_>, commit: &dyn Fn(&Stage, &str, &str, &str) -> Result<()>) -> Result<()> {
    validate_request(req)?;
    check_cancel(cancel)?;
    if req.platform == crate::platform::Platform::Pc {
        return install_pc(req, cancel, progress, commit);
    }
    progress(State::Inspecting, 0, 0);
    let source = Source::inspect(req, cancel)?;
    let paths = volumes(&source.plan)?;
    let archive_plan = if let Some(paths) = &paths { Some(inspect_archive(&source, paths, cancel)?) } else { None };
    let image = exfat_image(&source)?;
    ensure!(image.is_none() || paths.is_none(), tr!("This download has both an archive and a disk image; choose a single release folder"));
    let volume = match &image { Some(path) => Some(open_volume(source.file(path)?)?), None => None };
    let image_plan = match &volume { Some(v) => Some(inspect_image(v, cancel)?), None => None };
    let plan = archive_plan.as_ref().or(image_plan.as_ref().map(|(_, plan)| plan)).unwrap_or(&source.plan);
    let pkgs: Vec<String> = plan.entries.iter().filter(|e| !e.directory && e.path.to_ascii_lowercase().ends_with(".pkg")).map(|e| e.path.clone()).collect();
    if paths.is_none() && image.is_none() && !pkgs.is_empty() {
        return install_pkgs(req, &source, &pkgs, cancel, progress, commit);
    }
    check_cancel(cancel)?;
    let destination = Dir::absolute(&req.destination, true).with_context(|| tr!("Open explicit installation destination"))?;
    // Prevent installing into the torrent tree or a parent of it; preserve originals.
    let actual_dest = destination.real_path()?;
    let actual_source = source.dir.real_path()?;
    ensure!(!actual_dest.starts_with(&actual_source) && !actual_source.starts_with(&actual_dest), tr!("Source and destination trees must be separate"));
    disk_check(&destination, plan)?;
    let stage = Stage::new(destination, &req.key)?;
    let output = stage.payload()?;
    progress(State::Extracting, 0, plan.total);
    if let Some(paths) = &paths { extract(&source, paths, plan, &output, cancel, progress)?; }
    else if let (Some(v), Some((nodes, _)), Some(path)) = (&volume, &image_plan, &image) {
        extract_image(v, nodes, plan, &output, cancel, progress)?;
        let _ = source.file(path).with_context(|| tr!("Disk image changed while installing"))?;
    }
    else { copy_folder(&source, &output, cancel, progress)?; }
    check_cancel(cancel)?;
    progress(State::Validating, plan.total, plan.total);
    let (root, tid) = game_root(&output, plan, &req.expected_ids, cancel)?;
    let update = update_root(&output, plan, &tid);
    let leaf = format!("{tid}-{}", &req.key[..12]);
    check_cancel(cancel)?;
    commit(&stage, &root, &leaf, &tid)?;
    if let Some(update) = update { place_update(&stage, &req.destination, &root, &update, &leaf); }
    Ok(())
}

/// An archive at the top of a PC release.
struct PcArchive {
    volumes: Vec<String>,
    /// An installer read as the archive inside it: GOG's Linux `.sh` (a zip appended) or a YAD
    /// Simple Installer `.run` (a RAR appended). Its script never runs.
    installer: bool,
    /// What sits beside it that could start the game.
    beside: Beside,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Beside { Nothing, Script, Program }

/// The archives at the top of a PC release (or in a folder at its top): a game's own data
/// archives deeper inside stay as they are. Each volume set (game.rar, game.r00, …) is one.
fn pc_archives(source: &Source, plan: &Plan) -> Result<Vec<PcArchive>> {
    let top: Vec<&Entry> = plan.entries.iter().filter(|e| !e.directory && e.path.matches('/').count() <= 1).collect();
    let folder = |path: &str| path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string();
    let mut installers = HashSet::new();
    for e in &top {
        // A YAD Simple Installer may have any name (`.run`, `.sh`, `hades_v1.38177_wine_repack`).
        let file = source.file(&e.path)?;
        let mut magic = [0u8; 2];
        if crate::sys::fs::FileExt::read_exact_at(&file, &mut magic, 0).is_err() || &magic != b"#!" { continue; }
        if (e.path.to_ascii_lowercase().ends_with(".sh") && gog_installer(source, &e.path)?) || ysi_payload(&file)?.is_some() {
            installers.insert(e.path.clone());
        }
    }
    let mut starters: std::collections::HashMap<String, Beside> = std::collections::HashMap::new();
    for e in &top {
        if installers.contains(&e.path) || volume_of(&e.path)?.is_some() { continue; }
        let mut head = Vec::with_capacity(4096);
        source.file(&e.path)?.take(4096).read_to_end(&mut head)?;
        use crate::pcgame::Probe;
        let kind = match crate::pcgame::probe(&head) {
            Probe::Elf { .. } | Probe::Exe | Probe::AppImage => Beside::Program,
            Probe::Script => Beside::Script,
            Probe::Other => continue,
        };
        let best = starters.entry(folder(&e.path)).or_insert(kind);
        *best = (*best).max(kind);
    }
    let mut archives = Vec::new();
    let mut families: Vec<(String, Plan)> = Vec::new();
    for e in &top {
        if installers.contains(&e.path) {
            archives.push(PcArchive { volumes: vec![e.path.clone()], installer: true, beside: Beside::Nothing });
            continue;
        }
        let Some((family, _)) = volume_of(&e.path)? else { continue };
        let i = match families.iter().position(|(f, _)| *f == family) {
            Some(i) => i,
            None => { families.push((family, Plan::default())); families.len() - 1 }
        };
        families[i].1.add(Entry::file(e.path.clone(), false, e.size))?;
    }
    for (_, one) in &families {
        if let Some(volumes) = volumes(one)? {
            let beside = starters.get(&folder(&volumes[0])).copied().unwrap_or(Beside::Nothing);
            archives.push(PcArchive { volumes, installer: false, beside });
        }
    }
    Ok(archives)
}

/// What a YAD Simple Installer carries: a RAR, a zip or 7z (libarchive finds those behind the
/// script), or a compressed tar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Payload { Rar, Seekable, Stream }

/// A YAD Simple Installer (a `.run` or `.sh`: a shell script, its helper programs and picture,
/// then the game's archive as its last `arcsz` bytes, compressed however its maker chose): where
/// that archive starts and what it is. None for anything else.
fn ysi_payload(file: &File) -> Result<Option<(u64, Payload)>> {
    use crate::sys::fs::FileExt;
    let len = file.metadata()?.len();
    let mut head = vec![0u8; len.min(64 * 1024) as usize];
    file.read_exact_at(&mut head, 0)?;
    if !head.starts_with(b"#!") || !head.windows(20).any(|w| w == b"YAD Simple Installer") { return Ok(None); }
    static ARCSZ: std::sync::LazyLock<regex::bytes::Regex> = std::sync::LazyLock::new(|| regex::bytes::Regex::new(r"(?m)^arcsz=(\d{1,15})$").unwrap());
    let Some(size) = ARCSZ.captures(&head).and_then(|c| std::str::from_utf8(&c[1]).ok()?.parse::<u64>().ok()) else { return Ok(None) };
    let Some(start) = len.checked_sub(size).filter(|_| size >= 8) else { return Ok(None) };
    let mut magic = [0u8; 262];
    file.read_exact_at(&mut magic[..size.min(262) as usize], start)?;
    let kind = if magic.starts_with(b"Rar!\x1a\x07") { Payload::Rar }
        else if magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"7z\xbc\xaf\x27\x1c") { Payload::Seekable }
        else if [&b"\x1f\x8b"[..], b"\xfd7zXZ\x00", b"\x28\xb5\x2f\xfd", b"BZh", b"\x04\x22\x4d\x18"].iter().any(|m| magic.starts_with(m))
            || &magic[257..262] == b"ustar" { Payload::Stream }
        else { return Ok(None) };
    Ok(Some((start, kind)))
}

/// A GOG Linux installer: a shell script followed by a zip (its end-of-directory record is in the
/// last 64 KiB).
fn gog_installer(source: &Source, path: &str) -> Result<bool> {
    use std::io::{Seek, SeekFrom};
    let mut file = source.file(path)?;
    let len = file.metadata()?.len();
    if len < 1024 { return Ok(false); }
    let mut head = [0u8; 2];
    file.read_exact(&mut head)?;
    if &head != b"#!" { return Ok(false); }
    let tail = len.min(64 * 1024);
    file.seek(SeekFrom::Start(len - tail))?;
    let mut buf = Vec::with_capacity(tail as usize);
    file.take(tail).read_to_end(&mut buf)?;
    Ok(buf.windows(4).any(|w| w == b"PK\x05\x06"))
}

/// Install a PC game: unpack its archives (or copy the folder), make its programs executable
/// (torrents drop the flag), find how it starts, and leave a manifest for the Library. Nothing in
/// it runs.
fn install_pc(req: &Request, cancel: &AtomicBool, progress: Progress<'_>, commit: &dyn Fn(&Stage, &str, &str, &str) -> Result<()>) -> Result<()> {
    progress(State::Inspecting, 0, 0);
    let source = Source::inspect(req, cancel)?;
    let archives = pc_archives(&source, &source.plan)?;
    // Which archives are the release's packaging, to unpack: an installer; one with nothing
    // beside it that could start the game; one beside only a start script that holds a program
    // (the script starts it). The rest are the game's data, copied: `data.tar` beside
    // `game.x86_64` (helper scripts in it or not), or beside the `start.sh` that reads it.
    let mut groups = Vec::new();
    let mut plans = Vec::new();
    for archive in archives {
        let plan = inspect_archive_with(&source, &archive.volumes, true, cancel)?;
        let packaging = match archive.beside { Beside::Nothing => true, Beside::Script => plan.starts, Beside::Program => false };
        if archive.installer || packaging {
            groups.push(archive.volumes);
            plans.push(plan);
        }
    }
    // Everything that isn't one of those archives is copied as it is.
    let unpacked: HashSet<&String> = groups.iter().flatten().collect();
    let loose = |e: &&Entry| !unpacked.contains(&e.path);
    let mut total = Plan::default();
    for plan in &plans {
        for e in &plan.entries { total.total = total.total.checked_add(e.size).context("Output size overflow")?; }
        total.paths.extend(plan.paths.clone());
    }
    for e in source.plan.entries.iter().filter(loose) {
        total.total = total.total.checked_add(e.size).context("Output size overflow")?;
        total.paths.insert(e.path.clone(), e.directory);
    }
    check_cancel(cancel)?;
    let destination = Dir::absolute(&req.destination, true).with_context(|| tr!("Open explicit installation destination"))?;
    let actual_dest = destination.real_path()?;
    let actual_source = source.dir.real_path()?;
    ensure!(!actual_dest.starts_with(&actual_source) && !actual_source.starts_with(&actual_dest), tr!("Source and destination trees must be separate"));
    disk_check(&destination, &total)?;
    let stage = Stage::new(destination, &req.key)?;
    let output = stage.payload()?;
    progress(State::Extracting, 0, total.total);
    let mut before = 0;
    for (group, plan) in groups.iter().zip(&plans) {
        extract_with(&source, group, plan, &output, before, total.total, cancel, progress)?;
        before += plan.total;
    }
    copy_entries(&source, source.plan.entries.iter().filter(loose), &output, before, total.total, cancel, progress)?;
    check_cancel(cancel)?;
    progress(State::Validating, total.total, total.total);
    // The game's folder: the payload, or the single folder in it (a release wrapped in a
    // folder, or GOG's data/noarch).
    let mut root = String::new();
    loop {
        let dir = if root.is_empty() { stage.payload()? } else { output.parent(&format!("{root}/_"), false)?.0 };
        let names: Vec<String> = dir.names()?.into_iter().filter(|n| !n.starts_with('.')).collect();
        let only_dir = names.len() == 1 && dir.metadata(&names[0])?.kind == Kind::Dir;
        // GOG's installer zip: the game is data/noarch (next to installer files).
        let gog = names.iter().any(|n| n == "data") && dir.child(b"data", false).and_then(|d| d.child(b"noarch", false)).is_ok();
        if only_dir {
            root = if root.is_empty() { names[0].clone() } else { format!("{root}/{}", names[0]) };
        } else if gog {
            root = if root.is_empty() { "data/noarch".into() } else { format!("{root}/data/noarch") };
        } else { break; }
    }
    let game = if root.is_empty() { stage.payload()? } else { output.parent(&format!("{root}/_"), false)?.0 };
    let mut files = Vec::new();
    pc_files(&game, "", &mut files, 0, cancel)?;
    let name = crate::pcgame::clean_name(&req.name);
    let (launch, kind, alternatives) = crate::pcgame::choose(&files, &name).context(
        tr!("Nothing in this release can start the game: no start script, Linux program, AppImage or Windows .exe was found"))?;
    let manifest = crate::pcgame::Manifest { version: 1, name: name.clone(), topic: req.topic, launch, kind, alternatives };
    let mut file = game.new_file(crate::pcgame::MANIFEST)?;
    file.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    file.sync_all()?;
    let leaf = format!("{}-{}", crate::pcgame::folder_name(&name), &req.key[..12]);
    check_cancel(cancel)?;
    commit(&stage, &root, &leaf, "")
}

/// Every regular file of an installed PC game with what it is; programs and scripts become
/// executable on the way.
fn pc_files(dir: &Dir, prefix: &str, out: &mut Vec<(String, crate::pcgame::Probe)>, depth: usize, cancel: &AtomicBool) -> Result<()> {
    ensure!(depth <= MAX_DEPTH, tr!("Game folder is nested too deeply"));
    for name in dir.names()? {
        check_cancel(cancel)?;
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        let st = dir.metadata(&name)?;
        match st.kind {
            Kind::Dir => pc_files(&dir.child(name.as_bytes(), false)?, &path, out, depth + 1, cancel)?,
            Kind::File => {
                let file = dir.read(&name)?;
                // Enough for any file's signature and a program's headers.
                let mut head = Vec::with_capacity(4096);
                (&file).take(4096).read_to_end(&mut head)?;
                let probe = crate::pcgame::probe(&head);
                if probe.runnable() || st.exec {
                    os::make_executable(&file)?;
                }
                ensure!(out.len() < MAX_ENTRIES, tr!("Too many files"));
                out.push((path, probe));
            }
            Kind::Other => {} // symlinks: checked when unpacked; never followed here
        }
    }
    Ok(())
}

/// The PS4 update (param.sfo category `gp`) for `tid` shipped with a game, if there is exactly one.
fn update_root(output: &Dir, plan: &Plan, tid: &str) -> Option<String> {
    let roots: Vec<String> = plan.entries.iter().filter(|e| !e.directory).filter_map(|e| {
        let root = e.path.strip_suffix("/sce_sys/param.sfo")?;
        let sfo = output.read(&e.path).ok().and_then(|f| bounded_read(f, MAX_PARAM).ok()).and_then(|b| crate::sfo::parse(&b))?;
        let is_update = sfo.get("CATEGORY").is_some_and(|c| c.text().starts_with("gp"));
        let same_game = sfo.get("TITLE_ID").is_some_and(|t| t.text() == tid);
        (is_update && same_game).then(|| root.to_string())
    }).collect();
    if roots.len() > 1 { crate::log!("{} updates for {tid} in one release; none installed", roots.len()); }
    (roots.len() == 1).then(|| roots[0].clone())
}

/// Put a game's update next to it as `<leaf>-patch`, where shadPS4 looks for updates. Runs after
/// the game is published: a failure leaves the game playable without its update.
fn place_update(stage: &Stage, destination: &Path, game_root: &str, update: &str, leaf: &str) {
    let patch = format!("{leaf}-patch");
    let inside = if game_root.is_empty() { Some(update) } else { update.strip_prefix(&format!("{game_root}/")) };
    let result = match inside {
        // Shipped inside the game's folder, so it moved with it: move it out beside the game,
        // through the folders' own handles, never over something there.
        Some(rel) => (|| -> Result<()> {
            let dest = Dir::absolute(destination, false)?;
            let (parent, name) = dest.parent(&format!("{leaf}/{rel}"), false)?;
            parent.rename(name.as_bytes(), &dest, patch.as_bytes())
        })(),
        None => stage.publish(update, &patch),
    };
    match result {
        Ok(()) => crate::log!("Installed the update as {patch}"),
        Err(e) => crate::log!("Installed {leaf}, but its update could not be placed: {e:#}"),
    }
}

/// A PS4 release shipped as PKG packages: the game, its updates and DLC. The game and its
/// update are extracted into the stage and validated like any folder release; the update is
/// published next to the game as `<game>-patch`, where shadPS4 finds it. DLC goes to shadPS4's
/// add-on folder.
fn install_pkgs(req: &Request, source: &Source, pkgs: &[String], cancel: &AtomicBool, progress: Progress<'_>, commit: &dyn Fn(&Stage, &str, &str, &str) -> Result<()>) -> Result<()> {
    use crate::pkgx::{self, Kind};
    // The extractor is a Linux program, kept to the folders it writes by Linux's own sandbox.
    if cfg!(windows) { bail!(tr!("PKG packages can't be installed on Windows yet")); }
    let tool = pkgx::ensure().map_err(|e| anyhow::anyhow!(tr!("Could not get the PKG extractor: {e}", e)))?;
    let size = |path: &String| source.plan.entries.iter().find(|e| &e.path == path).map_or(0, |e| e.size);
    let (mut games, mut updates, mut dlc) = (Vec::new(), Vec::new(), Vec::new());
    for path in pkgs {
        check_cancel(cancel)?;
        source.file(path)?; // complete and unchanged since inspection
        match pkgx::kind(&tool, &req.source.join(path)).map_err(|e| anyhow::anyhow!("{path}: {e}"))? {
            Kind::Game => games.push(path.clone()),
            Kind::Update => updates.push(path.clone()),
            Kind::Dlc => dlc.push(path.clone()),
        }
    }
    ensure!(!games.is_empty(), if updates.is_empty() {
        tr!("This download has no game PKG, only add-ons; install the game itself first")
    } else {
        tr!("This download has no game PKG, only an update; install the game itself first")
    });
    check_cancel(cancel)?;
    // Several games in one download ("Unravel One & Two"): each installs on its own, with the
    // updates and add-ons of its title ID, one after the other.
    if games.len() > 1 {
        let tid = |path: &String| -> Result<String> { pkg_title_id(source.file(path)?).with_context(|| tr!("{path}: no title ID in its PKG header", path)) };
        let all: u64 = games.iter().chain(&updates).chain(&dlc).map(size).sum();
        let mut before = 0u64;
        let mut ids = Vec::new();
        for game in &games {
            let id = tid(game)?;
            ensure!(!ids.contains(&id), tr!("This download has two game PKGs of {id}; install one at a time", id));
            ids.push(id);
        }
        let mine = |list: &[String], id: &str| -> Result<Vec<String>> {
            let mut out = Vec::new();
            for p in list { if tid(p)? == id { out.push(p.clone()); } }
            Ok(out)
        };
        for (game, id) in games.iter().zip(&ids) {
            let (u, d) = (mine(&updates, id)?, mine(&dlc, id)?);
            let part: u64 = std::iter::once(game).chain(&u).chain(&d).map(size).sum();
            let expected: Vec<String> = if req.expected_ids.is_empty() { Vec::new() } else { vec![id.clone()] };
            ensure!(req.expected_ids.is_empty() || req.expected_ids.contains(id), tr!("Title ID mismatch: extracted {tid}, expected {}", req.expected_ids.join(", "), tid = id));
            let one = Request { expected_ids: expected, ..req.clone() };
            install_pkg_set(&one, source, &tool, std::slice::from_ref(game), &u, &d, cancel,
                &|state, done, _| progress(state, before + done, all), commit)?;
            before += part;
        }
        return Ok(());
    }
    install_pkg_set(req, source, &tool, &games, &updates, &dlc, cancel, progress, commit)
}

/// A PS4 PKG's title ID, from its header: the content ID ("EP0006-CUSA02532_00-…") at 0x40.
fn pkg_title_id(mut file: File) -> Option<String> {
    let mut head = [0u8; 0x64];
    file.read_exact(&mut head).ok()?;
    if &head[..4] != b"\x7fCNT" { return None; }
    let id = std::str::from_utf8(&head[0x47..0x50]).ok()?;
    crate::psn::valid_title_id(id).then(|| id.to_string())
}

/// Install one game's PKGs (its updates and add-ons with it).
#[allow(clippy::too_many_arguments)]
fn install_pkg_set(req: &Request, source: &Source, tool: &Path, games: &[String], updates: &[String], dlc: &[String], cancel: &AtomicBool, progress: Progress<'_>, commit: &dyn Fn(&Stage, &str, &str, &str) -> Result<()>) -> Result<()> {
    use crate::pkgx;
    let size = |path: &String| source.plan.entries.iter().find(|e| &e.path == path).map_or(0, |e| e.size);
    let (games, updates, dlc) = (games.to_vec(), updates.to_vec(), dlc.to_vec());
    let tool = tool.to_path_buf();
    let destination = Dir::absolute(&req.destination, true).with_context(|| tr!("Open explicit installation destination"))?;
    let actual_dest = destination.real_path()?;
    let actual_source = source.dir.real_path()?;
    ensure!(!actual_dest.starts_with(&actual_source) && !actual_source.starts_with(&actual_dest), tr!("Source and destination trees must be separate"));
    let staged: Vec<&String> = games.iter().chain(&updates).collect();
    let game_bytes: u64 = staged.iter().map(|p| size(p)).sum();
    let dlc_bytes: u64 = dlc.iter().map(size).sum();
    let total = game_bytes + dlc_bytes;
    disk_check(&destination, &Plan { total: game_bytes, ..Plan::default() })?;
    let stage = Stage::new(destination, &req.key)?;
    let output = stage.payload()?;
    // DLC is staged inside shadPS4's add-on folder (same disk) and only moved into place once the
    // game is installed; the stage, and anything left in it, is removed on any failure.
    let dlc_stage = if dlc.is_empty() { None } else {
        let addons = pkgx::addons_dir();
        fs::create_dir_all(&addons).with_context(|| tr!("Create shadPS4 add-on folder"))?;
        let dir = Dir::absolute(&addons, false).with_context(|| tr!("Open shadPS4 add-on folder"))?;
        disk_check(&dir, &Plan { total: dlc_bytes, ..Plan::default() })?;
        Some(Stage::new(dir, &req.key)?)
    };
    let fd_path = |dir: &Dir| dir.fd_path().context("Locate staging folder");
    let output_path = fd_path(&output)?;
    let dlc_path = match &dlc_stage { Some(s) => Some(fd_path(&s.payload()?)?), None => None };
    progress(State::Extracting, 0, total);
    let mut done = 0u64;
    for path in staged.iter().copied().chain(&dlc) {
        check_cancel(cancel)?;
        let bytes = size(path);
        let into = if dlc.contains(path) { dlc_path.as_ref().unwrap() } else { &output_path };
        pkgx::extract(&tool, &req.source.join(path), into, cancel, &|file, files| {
            progress(State::Extracting, done + bytes * file / files.max(1), total);
        }).map_err(|e| if e == "Cancelled" { anyhow::anyhow!(tr!("Cancelled")) } else { anyhow::anyhow!("{path}: {e}") })?;
        source.file(path).with_context(|| tr!("PKG changed while installing"))?;
        done += bytes;
    }
    check_cancel(cancel)?;
    progress(State::Validating, total, total);
    // Validate exactly what the extractor wrote (no links or special files), then find the game.
    let walk = |dir: &Dir| -> Result<Plan> {
        let mut tree = Source { dir: Dir(dir.0.try_clone()?), plan: Plan::default(), stamps: BTreeMap::new(), skip: BTreeSet::new() };
        tree.walk(&Dir(dir.0.try_clone()?), "", cancel)?;
        Ok(tree.plan)
    };
    let plan = walk(&output)?;
    let (root, tid) = game_root(&output, &plan, &req.expected_ids, cancel)?;
    let update = update_root(&output, &plan, &tid);
    if !updates.is_empty() && update.is_none() { crate::log!("The update PKG isn't for {tid}: not installed"); }
    let dlc_items: Vec<String> = match &dlc_stage {
        Some(s) => {
            let payload = s.payload()?;
            walk(&payload)?;
            match payload.child(tid.as_bytes(), false) {
                Ok(dir) => dir.names()?,
                Err(_) => { crate::log!("The DLC PKGs aren't for {tid}: not installed"); Vec::new() }
            }
        }
        None => Vec::new(),
    };
    let leaf = format!("{tid}-{}", &req.key[..12]);
    check_cancel(cancel)?;
    commit(&stage, &root, &leaf, &tid)?;
    if let Some(update) = update { place_update(&stage, &req.destination, &root, &update, &leaf); }
    if let Some(s) = &dlc_stage { place_dlc(s, &tid, &dlc_items); }
    Ok(())
}

/// Move staged DLC (`<stage>/payload/<tid>/<label>`) to `<add-on folder>/<tid>/<label>`. Add-ons
/// already there are never replaced.
fn place_dlc(stage: &Stage, tid: &str, items: &[String]) {
    let result = (|| -> Result<()> {
        let from = stage.payload()?.child(tid.as_bytes(), false)?;
        let to = stage.destination.child(tid.as_bytes(), true)?;
        for item in items {
            match from.rename(item.as_bytes(), &to, item.as_bytes()) {
                Ok(()) => crate::log!("Installed DLC {tid}/{item}"),
                Err(e) => crate::log!("DLC {tid}/{item} not installed (an add-on with that name is kept): {e:#}"),
            }
        }
        Ok(())
    })();
    if let Err(e) = result { crate::log!("DLC for {tid} could not be placed: {e:#}"); }
}
#[derive(Serialize, Deserialize)]
struct Saved { version: u32, jobs: Vec<Record> }
fn load_records(store: &Path) -> Result<Vec<Record>> {
    let dir = Dir::absolute(store, false)?;
    let saved: Saved = serde_json::from_slice(&bounded_read(dir.read("jobs.json")?, 16 * 1024 * 1024)?)?;
    ensure!(saved.version == 1 && saved.jobs.len() <= 10_000, "Unsupported or oversized installer manifest");
    Ok(saved.jobs)
}
fn save_records(store: &Path, jobs: &[Record]) -> Result<()> {
    ensure!(jobs.len() <= 10_000, "Too many persistent installation records");
    let dir = Dir::absolute(store, true)?;
    ensure!(dir.owned()?, "Installation record directory has another owner");
    dir.make_private()?;
    let bytes = serde_json::to_vec(&Saved { version: 1, jobs: jobs.to_vec() })?;
    ensure!(bytes.len() as u64 <= 16 * 1024 * 1024, "Installation manifest exceeds 16 MiB");
    let name = format!(".jobs-{}-{}.tmp", std::process::id(), UNIQUE.fetch_add(1, Ordering::Relaxed));
    let result = || -> Result<()> {
        let mut file = dir.new_file(&name)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        dir.replace(name.as_bytes(), b"jobs.json").context("Persist installation records")?;
        dir.sync()?;
        Ok(())
    };
    let result = result();
    if result.is_err() { let _ = dir.remove(name.as_bytes(), false); }
    result
}

/// A link to a folder, which deleting or installing must never follow: a symbolic link on Linux, a
/// junction on Windows (which any user may make).
#[cfg(test)]
pub(crate) fn folder_link(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target)
            .stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success(), "mklink /J {}", link.display());
    }
}

#[cfg(test)]
mod uninstall_tests {
    use super::*;

    #[test]
    fn uninstall_deletes_the_game_folder_but_never_follows_links_out_of_it() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("library").join("CUSA00001");
        fs::create_dir_all(game.join("sce_sys")).unwrap();
        fs::write(game.join("eboot.bin"), b"not a program").unwrap();
        let outside = temp.path().join("precious.txt");
        fs::write(&outside, b"keep me").unwrap();
        #[cfg(unix)]
        crate::sys::fs::symlink(&outside, game.join("sce_sys").join("link")).unwrap();
        folder_link(temp.path(), &game.join("dir-link"));
        // Its update beside it goes too; a folder that only looks like one stays.
        let patch = temp.path().join("library").join("CUSA00001-patch");
        fs::create_dir_all(patch.join("sce_sys")).unwrap();
        fs::write(patch.join("sce_sys/param.sfo"), b"update").unwrap();
        fs::create_dir_all(temp.path().join("library").join("Other-patch")).unwrap();
        let store = temp.path().join("installs");
        save_records(&store, &[Record { key: "k".repeat(40), topic: 1, name: "Game".into(), state: State::Installed, done: 1, total: 1,
            error: String::new(), path: Some(game.clone()), title_id: "CUSA00001".into(), more: Vec::new() }]).unwrap();
        let manager = Manager::at(store.clone());
        assert!(manager.uninstall("other").is_err());
        assert_eq!(manager.uninstall(&"k".repeat(40)).unwrap(), game);
        assert!(!game.exists() && !patch.exists(), "the game and its update");
        // Deleted in the background: wait for the library folder to hold only what isn't the game's.
        let library = temp.path().join("library");
        let start = std::time::Instant::now();
        while fs::read_dir(&library).unwrap().count() > 1 {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "the game folder is deleted");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(fs::read(&outside).unwrap(), b"keep me");
        assert!(library.join("Other-patch").is_dir(), "not this game's");
        assert!(Manager::at(store).snapshot().is_empty(), "the record is gone");
    }

    #[test]
    fn a_repack_installed_from_a_download_is_recorded_and_never_started_twice() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installs");
        let key = "r".repeat(40);
        let m = Manager::at(store.clone());
        m.outside_begin(&key, 7, "The Last of Us: Part I", 100).unwrap();
        assert!(m.outside_begin(&"s".repeat(40), 8, "Other", 1).is_err(), "one install at a time");
        m.outside_progress(&key, State::Extracting, 40);
        assert_eq!(m.snapshot()[0].progress(), 0.4);
        // Closed while going: an interrupted install at the next start, never one still going.
        assert_eq!(Manager::at(store.clone()).snapshot()[0].state, State::Failed);
        let game = temp.path().join("The-Last-of-Us-Part-I");
        m.outside_end(&key, Ok(game.clone()), false).unwrap();
        let record = Manager::at(store).snapshot().remove(0);
        assert_eq!((record.state, record.path), (State::Installed, Some(game)));
    }

    #[test]
    fn a_bundle_uninstalls_every_game_and_update_it_installed() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("library");
        let (one, two) = (library.join("CUSA02532-k"), library.join("CUSA10416-k"));
        for g in [&one, &two] { fs::create_dir_all(g.join("sce_sys")).unwrap(); fs::write(g.join("eboot.bin"), b"x").unwrap(); }
        let patch = library.join("CUSA10416-k-patch");
        fs::create_dir_all(patch.join("sce_sys")).unwrap();
        fs::write(patch.join("sce_sys/param.sfo"), b"update").unwrap();
        let store = temp.path().join("installs");
        save_records(&store, &[Record { key: "k".repeat(40), topic: 1, name: "Unravel One & Two".into(), state: State::Installed, done: 1, total: 1,
            error: String::new(), path: Some(one.clone()), title_id: "CUSA02532".into(), more: vec![two.clone()] }]).unwrap();
        Manager::at(store.clone()).uninstall(&"k".repeat(40)).unwrap();
        assert!(!one.exists() && !two.exists() && !patch.exists(), "both games and the second's update");
        let start = std::time::Instant::now();
        while fs::read_dir(&library).unwrap().count() > 0 {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "deleted in the background");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn a_bundle_stopped_after_a_game_keeps_that_game_installed() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installs");
        let game = temp.path().join("CUSA02532-k");
        save_records(&store, &[Record { key: "k".repeat(40), topic: 1, name: "Bundle".into(), state: State::Extracting, done: 5, total: 10,
            error: String::new(), path: Some(game.clone()), title_id: "CUSA02532".into(), more: Vec::new() }]).unwrap();
        let job = Manager::at(store).snapshot().pop().unwrap();
        assert_eq!((job.state, job.path), (State::Installed, Some(game)));
    }

    #[test]
    fn a_pkg_says_its_title_id_in_its_header() {
        let temp = tempfile::tempdir().unwrap();
        let mut head = vec![0u8; 0x100];
        head[..4].copy_from_slice(b"\x7fCNT");
        head[0x40..0x64].copy_from_slice(b"EP0006-CUSA02532_00-UNRAVELUNRAVEL09");
        let path = temp.path().join("game.pkg");
        fs::write(&path, &head).unwrap();
        assert_eq!(pkg_title_id(File::open(&path).unwrap()).as_deref(), Some("CUSA02532"));
        head[0] = b'X';
        fs::write(&path, &head).unwrap();
        assert_eq!(pkg_title_id(File::open(&path).unwrap()), None, "not a PKG");
    }

    #[test]
    fn uninstall_refuses_a_record_that_points_somewhere_it_shouldnt() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installs");
        for path in [PathBuf::from("/"), PathBuf::from("/home"), temp.path().join("a/../b")] {
            save_records(&store, &[Record { key: "k".repeat(40), topic: 1, name: "Game".into(), state: State::Installed, done: 1, total: 1,
                error: String::new(), path: Some(path.clone()), title_id: String::new(), more: Vec::new() }]).unwrap();
            assert!(Manager::at(store.clone()).uninstall(&"k".repeat(40)).is_err(), "{}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};
    use super::*;
    use sha2::{Digest, Sha256};
    #[cfg(unix)]
    use crate::sys::fs::symlink;
    use crate::sys::fs::PermissionsExt;
    #[cfg(unix)]
    use crate::sys::fs::MetadataExt;
    const KEY: &str = "0123456789abcdef0123456789abcdef01234567";
    const PARAM: &[u8] = br#"{"titleId":"PPSA12345","localizedParameters":{"en-US":{"titleName":"Generated fixture"}}}"#;

    fn fixture() -> (tempfile::TempDir, Request) {
        let t = tempfile::tempdir().unwrap();
        let source = t.path().join("torrent");
        fs::create_dir(&source).unwrap();
        fs::write(source.join(OWNED), KEY).unwrap();
        let req = Request { key: KEY.into(), topic: 1, name: "Generated fixture".into(), source,
            destination: t.path().join("games"), expected_ids: vec!["PPSA12345".into()], platform: Default::default(), skip: Default::default() };
        (t, req)
    }
    fn game(path: &Path) {
        fs::create_dir_all(path.join("sce_sys")).unwrap();
        fs::write(path.join("sce_sys/param.json"), PARAM).unwrap();
        fs::write(path.join("eboot.bin"), b"not an executable; generated bytes\0\xff").unwrap();
        fs::write(path.join("data"), b"fixture contents").unwrap();
    }
    fn run(req: &Request, cancel: &AtomicBool, progress: Progress<'_>) -> Result<PathBuf> {
        let result = Mutex::new(None);
        install(req, cancel, progress, &|s, root, leaf, _| {
            check_cancel(cancel)?;
            s.publish(root, leaf)?;
            *result.lock().unwrap() = Some(req.destination.join(leaf));
            Ok(())
        })?;
        Ok(result.into_inner().unwrap().unwrap())
    }
    fn clean(req: &Request) {
        if req.destination.exists() {
            assert!(!fs::read_dir(&req.destination).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".swarmplay-install")));
        }
        assert_eq!(fs::read(req.source.join(OWNED)).unwrap(), KEY.as_bytes());
    }
    // Handcrafted ustar permits adversarial paths/links/duplicate records without
    // asking a shell extractor to materialize anything on disk.
    fn tar(entries: &[(&str, &[u8], u8, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (path, data, kind, link) in entries {
            let mut h = [0u8; 512];
            h[..path.len()].copy_from_slice(path.as_bytes());
            h[100..108].copy_from_slice(b"0000644\0");
            h[108..116].copy_from_slice(b"0000000\0"); h[116..124].copy_from_slice(b"0000000\0");
            h[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
            h[136..148].copy_from_slice(b"00000000000\0");
            h[148..156].fill(b' '); h[156] = *kind;
            h[157..157 + link.len()].copy_from_slice(link.as_bytes());
            h[257..263].copy_from_slice(b"ustar\0"); h[263..265].copy_from_slice(b"00");
            let sum: u32 = h.iter().map(|b| *b as u32).sum();
            h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            out.extend(h); out.extend_from_slice(data);
            out.resize(out.len().div_ceil(512) * 512, 0);
        }
        out.resize(out.len() + 1024, 0); out
    }
    fn valid_tar() -> Vec<u8> { tar(&[("wrapper/game/sce_sys/param.json", PARAM, b'0', ""), ("wrapper/game/eboot.bin", b"fixture binary bytes", b'0', ""), ("wrapper/game/data", b"data", b'0', "")]) }

    // Small, generated RAR4 stored records: no archiver, downloaded fixture or
    // dependency is needed. CRC-32/IEEE is bounded and checked against a known
    // vector below; RAR headers store its low 16 bits, file data the full CRC.
    fn rar_crc32(bytes: &[u8]) -> u32 {
        assert!(bytes.len() <= 1024 * 1024, "Generated CRC input is oversized");
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }
    fn rar_header(out: &mut Vec<u8>, mut header: Vec<u8>) {
        assert!((7..=u16::MAX as usize).contains(&header.len()));
        assert_eq!(usize::from(u16::from_le_bytes([header[5], header[6]])), header.len());
        let crc = (rar_crc32(&header[2..]) as u16).to_le_bytes();
        header[..2].copy_from_slice(&crc);
        out.extend(header);
    }
    fn rar4(entries: &[(&str, &[u8])], file_flags: u16) -> Vec<u8> {
        assert!(entries.len() <= 16);
        let mut out = b"Rar!\x1a\x07\0".to_vec();
        rar_header(&mut out, vec![0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
        for &(name, data) in entries {
            assert!(!name.is_empty() && name.len() <= 255 && data.len() <= 64 * 1024);
            let mut h = vec![0, 0, 0x74];
            h.extend_from_slice(&(0x8000 | file_flags).to_le_bytes()); // LONG_BLOCK
            h.extend_from_slice(&((32 + name.len()) as u16).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes()); // packed size
            h.extend_from_slice(&(data.len() as u32).to_le_bytes()); // unpacked size
            h.push(3); // Unix host OS
            h.extend_from_slice(&rar_crc32(data).to_le_bytes());
            h.extend_from_slice(&0x00210000u32.to_le_bytes()); // DOS 1980-01-01
            h.extend_from_slice(&[20, 0x30]); // unpack version 2.0, stored method
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0o100644u32.to_le_bytes());
            h.extend_from_slice(name.as_bytes());
            rar_header(&mut out, h);
            out.extend_from_slice(data);
        }
        rar_header(&mut out, vec![0, 0, 0x7b, 0, 0, 7, 0]);
        assert!(out.len() <= 1024 * 1024);
        out
    }
    fn rar_binary() -> Vec<u8> {
        (0..8192).map(|i| (i as u8).wrapping_mul(73).wrapping_add(19)).collect()
    }
    fn valid_rar4(binary: &[u8], file_flags: u16) -> Vec<u8> {
        rar4(&[("game/sce_sys/param.json", PARAM), ("game/eboot.bin", binary)], file_flags)
    }
    fn unpublished(req: &Request) {
        clean(req);
        assert!(crate::library::scan(&[req.destination.clone()]).is_empty());
        if req.destination.exists() { assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 0); }
    }

    #[test]
    fn rar4_stored_install_preserves_digest_exact_binary_and_no_overwrite() {
        assert_eq!(rar_crc32(b""), 0);
        assert_eq!(rar_crc32(b"123456789"), 0xcbf43926);
        let (_t, mut req) = fixture();
        // Membership in all expected IDs, not just the first catalog alias.
        req.expected_ids = vec!["PPSA99999".into(), "PPSA12345".into()];
        let binary = rar_binary(); let bytes = valid_rar4(&binary, 0);
        let archive = req.source.join("fixture.rar");
        fs::write(&archive, &bytes).unwrap(); let digest = Sha256::digest(&bytes);
        #[cfg(unix)]
        eprintln!("Generated stored RAR4 installer runtime: {}", Api::load().unwrap().version());
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {
            assert!(crate::library::scan(&[req.destination.clone()]).is_empty());
        }).unwrap();
        assert_eq!(p, req.destination.join(format!("PPSA12345-{}", &KEY[..12])));
        assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
        assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), binary);
        #[cfg(unix)] // Windows has no mode: the folder's permissions are inherited
        assert_eq!(fs::metadata(p.join("eboot.bin")).unwrap().mode() & 0o7777, 0o600);
        assert_eq!(fs::read_dir(&p).unwrap().count(), 2); // wrapper is stripped
        assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest);
        assert_eq!(crate::library::scan(&[req.destination.clone()]).len(), 1);
        let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
        assert!(error.to_string().contains("never overwritten"), "{error:#}");
        assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), binary);
        assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
        assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest);
        assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 1); clean(&req);
    }

    #[test]
    fn rar4_corrupt_header_crc_and_truncated_headers_or_data_never_publish() {
        let binary = rar_binary(); let valid = valid_rar4(&binary, 0);
        let mut header_crc = valid.clone(); header_crc[7] ^= 1;
        // This runtime rejects header CRC errors, but does not enforce stored
        // RAR4 payload CRCs. Do not imply data-integrity coverage from this test.
        let cases = [
            ("header CRC", header_crc),
            ("short file header", valid[..25].to_vec()),
            ("short file data", valid[..valid.len() - 7 - 13].to_vec()),
        ];
        for (case, bytes) in cases {
            let (_t, req) = fixture(); let archive = req.source.join("bad.rar");
            fs::write(&archive, &bytes).unwrap(); let digest = Sha256::digest(&bytes);
            let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
            eprintln!("Generated RAR4 {case} rejected: {error:#}");
            assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest);
            unpublished(&req);
        }
    }

    #[test]
    fn rar4_unsafe_paths_and_duplicate_headers_never_extract() {
        let cases = [
            rar4(&[("../outside", b"x")], 0),
            rar4(&[("/absolute", b"x")], 0),
            rar4(&[("C:\\outside", b"x")], 0),
            rar4(&[("game/eboot.bin", b"a"), ("game/eboot.bin", b"b")], 0),
        ];
        for (case, bytes) in cases.iter().enumerate() {
            let (t, req) = fixture(); let archive = req.source.join("unsafe.rar");
            fs::write(&archive, bytes).unwrap(); let digest = Sha256::digest(bytes);
            let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
            // Windows' unrar rewrites `C:\outside` into a plain name before the installer sees it, so
            // that install fails later, past opening the destination: still nothing outside, nothing published.
            if !(cfg!(windows) && case == 2) { assert!(!req.destination.exists(), "case {case}: {error:#}"); }
            assert!(!t.path().join("outside").exists());
            assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest); unpublished(&req);
        }
    }

    #[test]
    fn rar4_password_flag_is_rejected_before_extraction() {
        let (_t, req) = fixture(); let binary = rar_binary();
        // Structurally valid, CRC-correct headers declare LHD_PASSWORD. Payload
        // is deliberately not ciphertext: this proves fail-closed flag handling,
        // not decryption of a real password-protected/headers-encrypted archive.
        let bytes = valid_rar4(&binary, 0x0004); let archive = req.source.join("encrypted.rar");
        fs::write(&archive, &bytes).unwrap(); let digest = Sha256::digest(&bytes);
        let extracted = AtomicBool::new(false);
        let error = run(&req, &AtomicBool::new(false), &|state,_,_| {
            if state == State::Extracting { extracted.store(true, Ordering::Relaxed); }
        }).unwrap_err();
        assert!(format!("{error:#}").to_ascii_lowercase().contains("password"), "{error:#}");
        assert!(!extracted.load(Ordering::Relaxed));
        assert!(!req.destination.exists());
        assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest); unpublished(&req);
    }

    #[test]
    fn rar4_cancel_during_extraction_or_validation_retains_source() {
        for at in [State::Extracting, State::Validating] {
            let (_t, req) = fixture(); let binary = rar_binary(); let bytes = valid_rar4(&binary, 0);
            let archive = req.source.join("fixture.rar");
            fs::write(&archive, &bytes).unwrap(); let digest = Sha256::digest(&bytes);
            let cancel = AtomicBool::new(false);
            let error = run(&req, &cancel, &|state,done,_| {
                assert!(crate::library::scan(&[req.destination.clone()]).is_empty());
                if state == at && done > 0 { cancel.store(true, Ordering::Release); }
            }).unwrap_err();
            assert!(cancel.load(Ordering::Acquire));
            assert!(error.to_string().contains("Cancelled"), "{error:#}");
            assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest); unpublished(&req);
        }
    }

    #[test]
    fn rar4_expected_id_mismatch_never_publishes() {
        let (_t, mut req) = fixture(); req.expected_ids = vec!["PPSA99999".into()];
        let binary = rar_binary(); let bytes = valid_rar4(&binary, 0);
        let archive = req.source.join("fixture.rar");
        fs::write(&archive, &bytes).unwrap(); let digest = Sha256::digest(&bytes);
        let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
        assert!(error.to_string().contains("Title ID mismatch"), "{error:#}");
        assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest); unpublished(&req);
    }

    /// One volume of a generated RAR4 set (new numbering: x.part1.rar, x.part2.rar). Each file is
    /// (name, its bytes in this volume, whole size, CRC, split flags); a part's CRC covers its own
    /// bytes, the last part's the whole file.
    fn rar4_volume(first: bool, last: bool, files: &[(&str, &[u8], u32, u32, u16)]) -> Vec<u8> {
        let mut out = b"Rar!\x1a\x07\0".to_vec();
        let flags: u16 = 0x0001 | 0x0010 | if first { 0x0100 } else { 0 }; // volume, new numbering, first
        let [lo, hi] = flags.to_le_bytes();
        rar_header(&mut out, vec![0, 0, 0x73, lo, hi, 13, 0, 0, 0, 0, 0, 0, 0]);
        for &(name, data, size, crc, split) in files {
            let mut h = vec![0, 0, 0x74];
            h.extend_from_slice(&(0x8000 | split).to_le_bytes());
            h.extend_from_slice(&((32 + name.len()) as u16).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&size.to_le_bytes());
            h.push(3);
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&0x00210000u32.to_le_bytes());
            h.extend_from_slice(&[20, 0x30]);
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0o100644u32.to_le_bytes());
            h.extend_from_slice(name.as_bytes());
            rar_header(&mut out, h);
            out.extend_from_slice(data);
        }
        let [lo, hi] = (if last { 0u16 } else { 0x0001 }).to_le_bytes(); // more volumes follow
        rar_header(&mut out, vec![0, 0, 0x7b, lo, hi, 7, 0]);
        out
    }
    fn rar4_set(binary: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (a, b) = binary.split_at(binary.len() / 2);
        let size = binary.len() as u32;
        (rar4_volume(true, false, &[("game/sce_sys/param.json", PARAM, PARAM.len() as u32, rar_crc32(PARAM), 0),
            ("game/eboot.bin", a, size, rar_crc32(a), 0x0002)]),
         rar4_volume(false, true, &[("game/eboot.bin", b, size, rar_crc32(binary), 0x0001)]))
    }

    #[test]
    fn rar_volumes_install_as_one_and_a_missing_volume_never_publishes() {
        eprintln!("RAR decoder: {}", crate::rar::Archive::version());
        let binary = rar_binary(); let (one, two) = rar4_set(&binary);
        let (_t, req) = fixture();
        fs::write(req.source.join("x.part1.rar"), &one).unwrap();
        fs::write(req.source.join("x.part2.rar"), &two).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), binary);
        assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
        clean(&req);

        let (_t, req) = fixture();
        fs::write(req.source.join("x.part1.rar"), &one).unwrap();
        let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
        assert!(format!("{error:#}").contains("Missing RAR volume x.part2.rar"), "{error:#}");
        unpublished(&req);
    }

    #[test]
    fn files_left_out_of_the_download_are_never_installed() {
        let (_t, mut req) = fixture(); game(&req.source.join("game"));
        // What the engine leaves for files the player unticked: empty, or partly written.
        fs::write(req.source.join("update.pkg"), b"").unwrap();
        fs::write(req.source.join("game/extra.bin"), b"half").unwrap();
        req.skip = ["update.pkg".to_string(), "game/extra.bin".to_string()].into();
        fs::create_dir_all(req.source.join("Extras")).unwrap();
        fs::write(req.source.join("Extras/artbook.bin"), b"").unwrap();
        req.skip.insert("Extras/artbook.bin".into());
        let p = run(&req, &AtomicBool::new(false), &|_, _, _| {}).unwrap();
        assert_eq!(fs::read(p.join("data")).unwrap(), b"fixture contents", "the game is still found alone");
        assert!(!p.join("extra.bin").exists() && !p.join("update.pkg").exists());
    }

    #[test]
    fn folder_copy_progress_hidden_stage_atomic_and_no_overwrite() {
        let (_t, req) = fixture(); game(&req.source.join("wrapper/game"));
        fs::set_permissions(req.source.join("wrapper/game/eboot.bin"), fs::Permissions::from_mode(0o4755)).unwrap();
        let updates = Mutex::new(Vec::new());
        let p = run(&req, &AtomicBool::new(false), &|s, d, t| {
            updates.lock().unwrap().push((s, d, t));
            assert!(crate::library::scan(&[req.destination.clone()]).is_empty());
        }).unwrap();
        assert_eq!(fs::read(p.join("data")).unwrap(), b"fixture contents");
        assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), fs::read(req.source.join("wrapper/game/eboot.bin")).unwrap());
        #[cfg(unix)] // Windows has no mode: the folder's permissions are inherited
        assert_eq!(fs::metadata(p.join("eboot.bin")).unwrap().mode() & 0o7777, 0o600);
        assert_eq!(crate::library::scan(&[req.destination.clone()]).len(), 1);
        assert!(updates.lock().unwrap().iter().any(|(s,d,t)| *s == State::Extracting && *d > 0 && *t >= *d));
        assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string().contains("never overwritten"));
        assert_eq!(fs::read(p.join("data")).unwrap(), b"fixture contents"); clean(&req);
    }

    #[test]
    fn tar_extraction_preserves_archive_digest_and_identical_bytes() {
        let (_t, req) = fixture(); let bytes = valid_tar(); let archive = req.source.join("fixture.tar");
        fs::write(&archive, &bytes).unwrap(); let digest = Sha256::digest(&bytes);
        #[cfg(unix)]
        eprintln!("Installer runtime: {}", Api::load().unwrap().version());
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
        assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), b"fixture binary bytes");
        assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), digest);
        assert_eq!(crate::library::scan(&[req.destination.clone()]).len(), 1); clean(&req);
    }

    // ---------------------------------------------------------------- PC games

    #[cfg(unix)]
    /// A 64-bit Linux program header (PIE, with an interpreter): what a game's binary starts with.
    fn elf_program() -> Vec<u8> {
        let mut h = vec![0u8; 0x200];
        h[..4].copy_from_slice(b"\x7fELF"); h[4] = 2; h[5] = 1;
        h[16..18].copy_from_slice(&3u16.to_le_bytes()); h[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
        h[0x20..0x28].copy_from_slice(&0x40u64.to_le_bytes());
        h[0x36..0x38].copy_from_slice(&56u16.to_le_bytes()); h[0x38..0x3a].copy_from_slice(&1u16.to_le_bytes());
        h[0x40..0x44].copy_from_slice(&3u32.to_le_bytes()); // PT_INTERP
        h
    }
    /// A stored (uncompressed) zip with Unix modes, like the zip inside a GOG installer.
    fn zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (path, data, mode) in entries {
            let crc = rar_crc32(data);
            let offset = out.len() as u32;
            let mut local = vec![];
            local.extend(0x04034b50u32.to_le_bytes()); local.extend(20u16.to_le_bytes()); local.extend(0u16.to_le_bytes());
            local.extend(0u16.to_le_bytes()); local.extend(0u32.to_le_bytes()); local.extend(crc.to_le_bytes());
            local.extend((data.len() as u32).to_le_bytes()); local.extend((data.len() as u32).to_le_bytes());
            local.extend((path.len() as u16).to_le_bytes()); local.extend(0u16.to_le_bytes()); local.extend(path.as_bytes());
            out.extend(&local); out.extend_from_slice(data);
            central.extend(0x02014b50u32.to_le_bytes()); central.extend((3u16 << 8 | 20).to_le_bytes()); central.extend(20u16.to_le_bytes());
            central.extend(0u16.to_le_bytes()); central.extend(0u16.to_le_bytes()); central.extend(0u32.to_le_bytes());
            central.extend(crc.to_le_bytes()); central.extend((data.len() as u32).to_le_bytes()); central.extend((data.len() as u32).to_le_bytes());
            central.extend((path.len() as u16).to_le_bytes()); central.extend([0u8; 8]);
            central.extend(((0o100000 | mode) << 16).to_le_bytes()); central.extend(offset.to_le_bytes()); central.extend(path.as_bytes());
        }
        let start = out.len() as u32;
        out.extend(&central);
        out.extend(0x06054b50u32.to_le_bytes()); out.extend([0u8; 4]);
        out.extend((entries.len() as u16).to_le_bytes()); out.extend((entries.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes()); out.extend(start.to_le_bytes()); out.extend(0u16.to_le_bytes());
        out
    }
    #[cfg(unix)]
    fn pc(req: &mut Request, name: &str) { req.platform = crate::platform::Platform::Pc; req.name = name.into(); req.expected_ids.clear(); }
    #[cfg(unix)]
    fn manifest(dir: &Path) -> crate::pcgame::Manifest {
        serde_json::from_slice(&fs::read(dir.join(crate::pcgame::MANIFEST)).unwrap()).unwrap()
    }
    #[cfg(unix)]
    fn executable(path: &Path) -> bool { fs::metadata(path).unwrap().permissions().mode() & 0o100 != 0 }

    #[cfg(unix)]
    #[test]
    fn pc_gog_installer_is_unpacked_without_running_it() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Celeste");
        let data = zip(&[("data/noarch/start.sh", b"#!/bin/bash\ncd game && ./Celeste\n", 0o755),
            ("data/noarch/game/Celeste", &elf_program(), 0o755), ("data/noarch/gameinfo", b"Celeste\n1.4\n", 0o644),
            ("data/noarch/support/postinst.sh", b"#!/bin/sh\n", 0o755)]);
        // A script that would leave a trace if it ever ran.
        let mut installer = b"#!/bin/sh\ntouch /tmp/swarmplay-gog-script-ran\nexit 0\n".to_vec();
        installer.resize(4096, b'#'); installer.extend(&data);
        fs::write(req.source.join("gog_celeste_1.4.sh"), &installer).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert!(p.file_name().unwrap().to_str().unwrap().starts_with("Celeste-"), "{}", p.display());
        let m = manifest(&p);
        assert_eq!((m.launch.as_str(), m.kind, m.topic), ("start.sh", crate::pcgame::Kind::Script, 1));
        assert!(executable(&p.join("start.sh")) && executable(&p.join("game/Celeste")));
        assert!(!Path::new("/tmp/swarmplay-gog-script-ran").exists());
        assert_eq!(fs::read(req.source.join("gog_celeste_1.4.sh")).unwrap(), installer, "the download is kept as it was");
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_folder_release_gets_its_executable_flags_back() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Munin");
        fs::create_dir_all(req.source.join("Munin/Munin_Data")).unwrap();
        fs::write(req.source.join("Munin/Munin.x86_64"), elf_program()).unwrap();
        fs::write(req.source.join("Munin/UnityCrashHandler64"), elf_program()).unwrap();
        fs::write(req.source.join("Munin/Munin_Data/level0"), b"level").unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        let m = manifest(&p);
        assert_eq!((m.launch.as_str(), m.kind), ("Munin.x86_64", crate::pcgame::Kind::Native), "the wrapping folder is the game's folder");
        assert!(executable(&p.join("Munin.x86_64")) && !executable(&p.join("Munin_Data/level0")));
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_archive_keeps_symlinks_inside_the_game_and_refuses_others() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        let good = tar(&[("Game/start.sh", b"#!/bin/sh\n./bin/game\n", b'0', ""), ("Game/bin/game", &elf_program(), b'0', ""),
            ("Game/lib/libfoo.so.1", b"library", b'0', ""), ("Game/lib/libfoo.so", b"", b'2', "libfoo.so.1")]);
        fs::write(req.source.join("Game.tar"), &good).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read_link(p.join("lib/libfoo.so")).unwrap(), Path::new("libfoo.so.1"));
        assert_eq!(manifest(&p).launch, "start.sh");
        assert!(executable(&p.join("start.sh")) && executable(&p.join("bin/game")), "torrent and tar modes are 0644: restored");
        clean(&req);
        for bad in ["../../../etc", "/etc/passwd", "a/../../.."] {
            let (_t, mut req) = fixture();
            pc(&mut req, "Some Game");
            fs::write(req.source.join("Game.tar"), tar(&[("Game/start.sh", b"#!/bin/sh\n", b'0', ""), ("Game/evil", b"", b'2', bad)])).unwrap();
            let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
            assert!(format!("{error:#}").contains("outside the game"), "{bad}: {error:#}");
            assert!(!req.destination.exists() || fs::read_dir(&req.destination).unwrap().count() == 0, "nothing published");
        }
    }

    #[cfg(unix)]
    #[test]
    fn pc_release_unpacks_its_own_archives_and_copies_the_rest() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        fs::create_dir_all(req.source.join("Game/data")).unwrap();
        fs::write(req.source.join("Game/game.x86_64"), elf_program()).unwrap();
        // The game's own data archive: copied, never unpacked.
        let data = zip(&[("level.dat", b"level", 0o644)]);
        fs::write(req.source.join("Game/data/levels.zip"), &data).unwrap();
        // A patch shipped next to the game: unpacked into it.
        fs::write(req.source.join("Patch.zip"), zip(&[("Game/patch.txt", b"patched", 0o644)])).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("patch.txt")).unwrap(), b"patched");
        assert_eq!(fs::read(p.join("data/levels.zip")).unwrap(), data);
        assert!(!p.join("data/level.dat").exists() && !p.join("Patch.zip").exists());
        assert_eq!(manifest(&p).launch, "game.x86_64");
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_data_archive_beside_the_game_is_copied_not_unpacked() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        fs::create_dir_all(req.source.join("Game")).unwrap();
        fs::write(req.source.join("Game/game.x86_64"), elf_program()).unwrap();
        fs::write(req.source.join("Game/readme.txt"), b"read me").unwrap();
        // Read by the game at run time: it must arrive as it is.
        let data = tar(&[("level.dat", b"level", b'0', "")]);
        fs::write(req.source.join("Game/data.tar"), &data).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("data.tar")).unwrap(), data);
        assert!(!p.join("level.dat").exists());
        assert_eq!(manifest(&p).launch, "game.x86_64");
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_archive_beside_its_start_script_is_unpacked() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        // The script starts what's in the archive: the archive is the release's packaging.
        fs::write(req.source.join("start.sh"), b"#!/bin/sh\ncd Game && ./game\n").unwrap();
        fs::write(req.source.join("Game.tar"), tar(&[("Game/game", &elf_program(), b'0', "")])).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert!(executable(&p.join("Game/game")), "the game was unpacked");
        assert!(!p.join("Game.tar").exists());
        assert_eq!(manifest(&p).launch, "start.sh");
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_data_archive_beside_a_start_script_is_copied() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        // A script-run game (Python, LÖVE…) that reads data.tar as it is.
        fs::write(req.source.join("start.sh"), b"#!/bin/sh\npython3 game.py data.tar\n").unwrap();
        fs::write(req.source.join("game.py"), b"print('game')\n").unwrap();
        let data = tar(&[("level.dat", b"level", b'0', "")]);
        fs::write(req.source.join("data.tar"), &data).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("data.tar")).unwrap(), data);
        assert!(!p.join("level.dat").exists());
        assert_eq!(manifest(&p).launch, "start.sh");
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_data_archive_with_helper_scripts_beside_the_game_is_copied() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        fs::write(req.source.join("game.x86_64"), elf_program()).unwrap();
        // The game's data, with a helper script among it: still the game's data.
        let data = tar(&[("tools/convert.sh", b"#!/bin/sh\n", b'0', ""), ("level.dat", b"level", b'0', "")]);
        fs::write(req.source.join("data.tar"), &data).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("data.tar")).unwrap(), data);
        assert!(!p.join("level.dat").exists());
        assert_eq!(manifest(&p).launch, "game.x86_64");
        clean(&req);
    }

    #[cfg(unix)]
    /// A YAD Simple Installer: its script (one that would leave a trace if it ever ran), helper
    /// programs, then `rar` as the last `arcsz` bytes.
    fn ysi(rar: &[u8]) -> Vec<u8> {
        let mut out = format!("#!/usr/bin/env sh\n# YAD Simple Installer script, version 040726r\napp=\"Some Game\"\narcsz={}\nexport arcsz\n\
            touch /tmp/swarmplay-ysi-script-ran\nexit 0\n", rar.len()).into_bytes();
        out.resize(300 * 1024, 0x7f); // yad, pv and unrar for two processors, and a picture
        out.extend_from_slice(rar);
        out
    }

    #[cfg(unix)]
    #[test]
    fn pc_ysi_installer_is_unpacked_without_running_it() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        let program = elf_program();
        let installer = ysi(&rar4(&[("Some Game/run.sh", b"#!/bin/sh\ncd \"$(dirname \"$0\")\" && ./game.x86_64\n"),
            ("Some Game/game.x86_64", &program), ("Some Game/uninstall.sh", b"#!/bin/sh\n")], 0));
        fs::write(req.source.join("some_game_v1.0.run"), &installer).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert!(p.file_name().unwrap().to_str().unwrap().starts_with("Some-Game-"), "{}", p.display());
        assert_eq!(fs::read(p.join("game.x86_64")).unwrap(), program);
        assert!(executable(&p.join("game.x86_64")) && executable(&p.join("run.sh")));
        assert!(!Path::new("/tmp/swarmplay-ysi-script-ran").exists());
        assert_eq!(fs::read(req.source.join("some_game_v1.0.run")).unwrap(), installer, "the download is kept as it was");
        clean(&req);

        // A script that only looks like one (its archive size doesn't lead to a RAR) is a file.
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        let mut fake = ysi(b"not a rar archive");
        let n = fake.len(); fake[n - 3] = b'!';
        fs::write(req.source.join("some_game_v1.0.run"), &fake).unwrap();
        let source = Source::inspect(&req, &AtomicBool::new(false)).unwrap();
        assert!(pc_archives(&source, &source.plan).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn pc_ysi_installer_with_a_compressed_tar_is_unpacked() {
        // LinuxRulez's releases: an older YAD Simple Installer `.sh` carrying a tar.xz (here gzip).
        let (_t, mut req) = fixture();
        pc(&mut req, "Caesar");
        let script = b"#!/bin/bash\ncd \"$(dirname \"$0\")/game\" && ./dosbox\n";
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        // Its own root first, as `tar -C dir .` writes it (hitman249's Wine packs do).
        gz.write_all(&tar(&[("./", b"", b'5', ""), ("Caesar/start", script, b'0', ""), ("Caesar/game/dosbox", &elf_program(), b'0', ""),
            ("Caesar/game/support/libSDL.so.1", b"", b'2', "libSDL.so.1.2")])).unwrap();
        let installer = ysi(&gz.finish().unwrap());
        // Named like the Wine repacks that carry one: no `.sh` to go by.
        fs::write(req.source.join("caesar_v1.0_wine_repack"), &installer).unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        let m = manifest(&p);
        assert_eq!((m.launch.as_str(), m.kind), ("start", crate::pcgame::Kind::Script));
        assert_eq!(fs::read(p.join("start")).unwrap(), script);
        assert!(executable(&p.join("game/dosbox")));
        assert!(!Path::new("/tmp/swarmplay-ysi-script-ran").exists());
        clean(&req);
    }

    /// A real release: RELEASE=/path/to/file-or-folder [RELEASE_NAME=Balatro] cargo test -- --ignored
    /// real_release (a PC game; RELEASE_TITLE_ID=PPSA02929 for a PS5 or PS4 one).
    #[cfg(unix)]
    #[test]
    #[ignore]
    fn real_release_installs() {
        let Ok(release) = std::env::var("RELEASE") else { return };
        let (_t, mut req) = fixture();
        match std::env::var("RELEASE_TITLE_ID") {
            Ok(tid) => {
                req.platform = if tid.starts_with("CUSA") { crate::platform::Platform::Ps4 } else { crate::platform::Platform::Ps5 };
                req.expected_ids = vec![tid];
            }
            Err(_) => pc(&mut req, &std::env::var("RELEASE_NAME").unwrap_or_else(|_| "Game".into())),
        }
        let release = Path::new(&release);
        let copy = |from: &Path, to: &Path| { fs::copy(from, to).unwrap(); };
        if release.is_dir() {
            for e in fs::read_dir(release).unwrap() {
                let e = e.unwrap();
                if e.file_name() != OWNED && e.file_type().unwrap().is_file() { copy(&e.path(), &req.source.join(e.file_name())); }
            }
        } else { copy(release, &req.source.join(release.file_name().unwrap())); }
        let started = Instant::now();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        if req.platform == crate::platform::Platform::Pc {
            let m = manifest(&p);
            eprintln!("Installed in {:?}: {} launches {} ({:?}), alternatives {:?}", started.elapsed(), p.display(), m.launch, m.kind, m.alternatives);
        } else {
            eprintln!("Installed in {:?}: {} ({} files at the top)", started.elapsed(), p.display(), fs::read_dir(&p).unwrap().count());
        }
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pc_classic_multipart_rar_is_one_archive() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Some Game");
        for name in ["game.rar", "game.r00", "game.r01", "readme.txt", "other.zip"] {
            fs::write(req.source.join(name), b"x").unwrap();
        }
        let source = Source::inspect(&req, &AtomicBool::new(false)).unwrap();
        let mut groups: Vec<Vec<String>> = pc_archives(&source, &source.plan).unwrap().into_iter().map(|a| a.volumes).collect();
        groups.sort();
        assert_eq!(groups, vec![vec!["game.rar".to_string(), "game.r00".into(), "game.r01".into()], vec!["other.zip".to_string()]]);
    }

    #[cfg(unix)]
    #[test]
    fn pc_release_without_anything_to_start_is_refused() {
        let (_t, mut req) = fixture();
        pc(&mut req, "Soundtrack");
        fs::write(req.source.join("track01.flac"), b"audio").unwrap();
        let error = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
        assert!(format!("{error:#}").contains("Nothing in this release can start the game"), "{error:#}");
    }

    #[test]
    fn ps4_folder_release_installs_game_and_skips_its_update() {
        use crate::sfo::{build, Value};
        let (_t, mut req) = fixture();
        req.expected_ids = vec!["CUSA04118".into()];
        let sfo = |cat: &str| build(&[("CATEGORY", Value::Text(cat.into())), ("TITLE_ID", Value::Text("CUSA04118".into())), ("TITLE", Value::Text("Firewatch".into()))]);
        for (dir, cat) in [("CUSA04118", "gd"), ("CUSA04118-patch", "gp")] {
            let d = req.source.join(dir);
            fs::create_dir_all(d.join("sce_sys")).unwrap();
            fs::write(d.join("sce_sys/param.sfo"), sfo(cat)).unwrap();
            fs::write(d.join("eboot.bin"), b"generated bytes").unwrap();
        }
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert!(p.file_name().unwrap().to_string_lossy().starts_with("CUSA04118-"));
        let patch = PathBuf::from(format!("{}-patch", p.display()));
        assert!(patch.join("sce_sys/param.sfo").is_file(), "the update is kept beside the game, where shadPS4 looks");
        let found = crate::library::scan(&[req.destination.clone()]);
        assert_eq!(found.len(), 1, "the update is not listed as a second game");
        assert_eq!(found[0].platform, crate::platform::Platform::Ps4);
        clean(&req);
    }

    #[test]
    fn ps4_update_inside_the_game_folder_moves_beside_it() {
        use crate::sfo::{build, Value};
        let (_t, mut req) = fixture();
        req.expected_ids = vec!["CUSA04118".into()];
        let sfo = |cat: &str| build(&[("CATEGORY", Value::Text(cat.into())), ("TITLE_ID", Value::Text("CUSA04118".into()))]);
        for (dir, cat) in [("", "gd"), ("Update", "gp")] {
            let d = req.source.join(dir);
            fs::create_dir_all(d.join("sce_sys")).unwrap();
            fs::write(d.join("sce_sys/param.sfo"), sfo(cat)).unwrap();
            fs::write(d.join("eboot.bin"), b"generated bytes").unwrap();
        }
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert!(!p.join("Update").exists());
        assert!(PathBuf::from(format!("{}-patch", p.display())).join("sce_sys/param.sfo").is_file());
        clean(&req);
    }

    #[cfg(unix)]
    /// A stand-in for the PKG extractor, run in the same sandbox: each fixture `.pkg` is a shell
    /// snippet setting KIND (101 game, 102 update, 103 DLC) and an `extract DEST` function. A shell
    /// script can't load the write guard (that's tested in pkgx), so it prints the guard's line.
    fn fake_pkgs(t: &Path) -> PathBuf {
        use crate::sfo::{build, Value};
        for cat in ["gd", "gp", "ac"] {
            fs::write(t.join(format!("{cat}.sfo")), build(&[("CATEGORY", Value::Text(cat.into())), ("TITLE_ID", Value::Text("CUSA12345".into()))])).unwrap();
        }
        let tool = t.join("fake-extractor");
        fs::write(&tool, "#!/bin/sh\nset -e\nKIND=0\n. \"$1\"\n[ \"$2\" = --check-type ] && exit $KIND\necho 'PKG write guard active'\nextract \"$2\"\nprintf 'Extracting file 1 of 1\\nTHE END %s\\n' \"$1\"\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        crate::pkgx::TEST_TOOL.with(|c| *c.borrow_mut() = Some(tool.clone()));
        crate::pkgx::TEST_ADDONS.with(|c| *c.borrow_mut() = Some(t.join("addcont")));
        tool
    }
    #[cfg(unix)]
    fn pkg(req: &Request, t: &Path, name: &str, kind: u32, body: &str) {
        let s = t.display();
        let body = body.replace("$SFO", &s.to_string());
        fs::write(req.source.join(name), format!("KIND={kind}\nextract() {{ {body}; }}\n")).unwrap();
    }
    #[cfg(unix)]
    const GAME: &str = "mkdir -p \"$1/CUSA12345/sce_sys\"; cp $SFO/gd.sfo \"$1/CUSA12345/sce_sys/param.sfo\"; echo game > \"$1/CUSA12345/eboot.bin\"";
    #[cfg(unix)]
    const UPDATE: &str = "mkdir -p \"$1/CUSA12345-patch/sce_sys\"; cp $SFO/gp.sfo \"$1/CUSA12345-patch/sce_sys/param.sfo\"; echo patch > \"$1/CUSA12345-patch/eboot.bin\"";
    #[cfg(unix)]
    const DLC: &str = "mkdir -p \"$1/CUSA12345/SEASONPASS/sce_sys\"; cp $SFO/ac.sfo \"$1/CUSA12345/SEASONPASS/sce_sys/param.sfo\"; echo new > \"$1/CUSA12345/SEASONPASS/data\"";

    #[cfg(unix)]
    #[test]
    fn pkg_game_update_and_dlc_install_without_replacing_existing_addons() {
        if !crate::sandbox::available() { return; }
        let (t, mut req) = fixture();
        req.expected_ids = vec!["CUSA12345".into()];
        fake_pkgs(t.path());
        pkg(&req, t.path(), "game.pkg", 101, GAME);
        pkg(&req, t.path(), "update.pkg", 102, UPDATE);
        pkg(&req, t.path(), "dlc.pkg", 103, &format!("{DLC}; mkdir -p \"$1/CUSA12345/EXTRA\"; echo extra > \"$1/CUSA12345/EXTRA/data\""));
        let addons = t.path().join("addcont/CUSA12345");
        fs::create_dir_all(addons.join("SEASONPASS")).unwrap();
        fs::write(addons.join("SEASONPASS/data"), b"mine").unwrap();
        let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
        assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), b"game\n");
        assert_eq!(fs::read(format!("{}-patch/eboot.bin", p.display())).unwrap(), b"patch\n");
        assert_eq!(fs::read(addons.join("SEASONPASS/data")).unwrap(), b"mine", "an existing add-on is never replaced");
        assert_eq!(fs::read(addons.join("EXTRA/data")).unwrap(), b"extra\n", "a new add-on is installed");
        let leftovers: Vec<_> = fs::read_dir(t.path().join("addcont")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(leftovers, vec![std::ffi::OsString::from("CUSA12345")], "no staging folder is left behind");
        assert!(req.source.join("game.pkg").is_file());
        clean(&req);
    }

    #[cfg(unix)]
    #[test]
    fn pkg_with_a_short_write_is_never_installed() {
        if !crate::sandbox::available() { return; }
        let (t, mut req) = fixture();
        req.expected_ids = vec!["CUSA12345".into()];
        let tool = crate::pkgx::tests::careless_extractor(t.path());
        crate::pkgx::TEST_TOOL.with(|c| *c.borrow_mut() = Some(tool));
        fs::copy(crate::pkgx::tests::careless_pkg(t.path(), "short.pkg", "short"), req.source.join("game.pkg")).unwrap();
        let err = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string();
        assert!(err.contains("Cannot write the extracted files"), "{err}");
        assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 0, "nothing published, stage removed");
        // The same short write with a guard that didn't load (as from a noexec mount).
        crate::pkgx::TEST_BROKEN_GUARD.with(|b| *b.borrow_mut() = true);
        let err = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string();
        crate::pkgx::TEST_BROKEN_GUARD.with(|b| *b.borrow_mut() = false);
        assert!(err.contains("without its write guard"), "{err}");
        assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 0, "nothing published, stage removed");
    }

    #[cfg(unix)]
    #[test]
    fn pkg_failure_or_crash_leaves_game_folder_and_addons_untouched() {
        if !crate::sandbox::available() { return; }
        for case in ["dlc crash", "game crash", "escape"] {
            let (t, mut req) = fixture();
            req.expected_ids = vec!["CUSA12345".into()];
            fake_pkgs(t.path());
            let addons = t.path().join("addcont/CUSA12345");
            fs::create_dir_all(addons.join("SEASONPASS")).unwrap();
            fs::write(addons.join("SEASONPASS/data"), b"mine").unwrap();
            match case {
                "dlc crash" => {
                    pkg(&req, t.path(), "game.pkg", 101, GAME);
                    pkg(&req, t.path(), "dlc.pkg", 103, &format!("{}; exit 42", DLC.replace("SEASONPASS", "OTHER")));
                }
                // Metadata and a nonempty eboot are written, then the extractor dies.
                "game crash" => pkg(&req, t.path(), "game.pkg", 101, &format!("{GAME}; exit 42")),
                _ => pkg(&req, t.path(), "game.pkg", 101, &format!("{GAME}; echo pwned > \"$1/../../../escaped\"")),
            }
            let err = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string();
            assert!(err.contains("stopped before finishing"), "{case}: {err}");
            assert!(!t.path().join("escaped").exists() && !t.path().join("games/escaped").exists(), "{case}: nothing written outside");
            assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 0, "{case}: nothing published, stage removed");
            assert_eq!(fs::read(addons.join("SEASONPASS/data")).unwrap(), b"mine", "{case}");
            assert_eq!(fs::read_dir(t.path().join("addcont")).map(|d| d.count()).unwrap_or(1), 1, "{case}: add-on folder unchanged");
            assert_eq!(fs::read_dir(&addons).unwrap().count(), 1, "{case}");
        }
    }

    /// End to end with a real PS4 PKG and the extractor (not in the repo):
    /// SWARMPLAY_PKG_EXTRACTOR=…/AppRun PKG_FIXTURE=…/game.pkg PKG_TITLE_ID=CUSA… cargo test -- --ignored pkg_release
    /// A real download holding several PS4 games, installed in place (`BUNDLE` the download's
    /// folder, `BUNDLE_DEST` an empty folder on a drive with room, `BUNDLE_IDS` its title IDs).
    #[cfg(unix)]
    #[test]
    #[ignore]
    fn real_bundle_installs_every_game() {
        let (Ok(src), Ok(dest), Ok(ids)) = (std::env::var("BUNDLE"), std::env::var("BUNDLE_DEST"), std::env::var("BUNDLE_IDS")) else { return };
        let ids: Vec<String> = ids.split(',').map(str::to_string).collect();
        // The download's own key (its folder is "torrent-<key>", its ownership marker says it).
        let key = Path::new(&src).file_name().unwrap().to_string_lossy().trim_start_matches("torrent-").to_string();
        let req = Request { key, topic: 1, name: "Bundle".into(), source: src.into(), destination: dest.clone().into(),
            expected_ids: ids.clone(), skip: Default::default(), platform: crate::platform::Platform::Ps4 };
        let published = Mutex::new(Vec::new());
        let started = Instant::now();
        install(&req, &AtomicBool::new(false), &|state, done, total| {
            static LAST: AtomicU64 = AtomicU64::new(0);
            let pct = done * 100 / total.max(1);
            if LAST.swap(pct, Ordering::Relaxed) != pct && pct % 10 == 0 { eprintln!("{state:?} {pct}%"); }
        }, &|stage, root, leaf, title| {
            stage.publish(root, leaf)?;
            published.lock().unwrap().push((leaf.to_string(), title.to_string()));
            Ok(())
        }).unwrap();
        let published = published.into_inner().unwrap();
        eprintln!("Installed in {:?}: {published:?}", started.elapsed());
        assert_eq!(published.len(), ids.len());
        for (leaf, tid) in &published {
            assert!(ids.contains(tid));
            let game = Path::new(&dest).join(leaf);
            assert!(game.join("eboot.bin").is_file() && game.join("sce_sys/param.sfo").is_file(), "{}", game.display());
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore]
    fn pkg_release_installs_extracted_game() {
        let (Ok(pkg), Ok(tid)) = (std::env::var("PKG_FIXTURE"), std::env::var("PKG_TITLE_ID")) else { return };
        let (t, mut req) = fixture();
        req.expected_ids = if crate::psn::valid_title_id(&tid) { vec![tid.clone()] } else { vec![] };
        fs::copy(&pkg, req.source.join("game.pkg")).unwrap();
        let result = install(&req, &AtomicBool::new(false), &|_, _, _| {}, &|stage, root, leaf, title| {
            assert_eq!(title, tid);
            stage.publish(root, leaf)
        });
        if !crate::psn::valid_title_id(&tid) {
            // Homebrew (e.g. APOL00004): extracted and inspected, then refused as not a game.
            let err = result.unwrap_err().to_string();
            assert!(err.contains("Invalid title ID in the game's metadata"), "{err}");
            assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 0, "nothing published, stage cleaned");
            return;
        }
        result.unwrap();
        let game = req.destination.join(format!("{tid}-{}", &KEY[..12]));
        assert!(game.join("eboot.bin").is_file() && game.join("sce_sys/param.sfo").is_file());
        assert!(req.source.join("game.pkg").is_file(), "the download is kept for seeding");
        drop(t);
    }

    #[test]
    fn exfat_image_release_installs_game_and_keeps_image() {
        for scatter in [false, true] {
            let (_t, req) = fixture();
            let image = crate::exfat::build::image(&[("PPSA12345-app0/sce_sys/param.json", PARAM), ("PPSA12345-app0/eboot.bin", b"fixture binary bytes"), ("PPSA12345-app0/data", b"data")], scatter);
            let path = req.source.join("PPSA12345.exfat");
            fs::write(&path, &image).unwrap();
            let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
            assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
            assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), b"fixture binary bytes");
            assert_eq!(fs::read(&path).unwrap(), image, "the downloaded image is kept unchanged");
            assert_eq!(crate::library::scan(&[req.destination.clone()]).len(), 1); clean(&req);
        }
        // A .exfat file that isn't an image, and two images, are refused before anything is written.
        let (_t, req) = fixture();
        fs::write(req.source.join("game.exfat"), b"not a disk image").unwrap();
        assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string().contains("not an exFAT"));
        let image = crate::exfat::build::image(&[("eboot.bin", b"x")], false);
        fs::write(req.source.join("game.exfat"), &image).unwrap();
        fs::write(req.source.join("update.exfat"), &image).unwrap();
        assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string().contains("2 disk images"));
        unpublished(&req);
    }

    #[test]
    fn pfs_image_release_installs_the_exfat_game_inside_and_keeps_it() {
        let exfat = crate::exfat::build::image(&[("PPSA12345-app0/sce_sys/param.json", PARAM), ("PPSA12345-app0/eboot.bin", b"fixture binary bytes"), ("PPSA12345-app0/data", b"data")], true);
        for (name, compressed) in [("PPSA12345_v1.0.ffpfsc", true), ("PPSA12345.ffpfs", false)] {
            let (_t, req) = fixture();
            let pfs = crate::pfs::build::image("PPSA12345.exfat", &exfat, compressed);
            let path = req.source.join(name);
            fs::write(&path, &pfs).unwrap();
            let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
            assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
            assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), b"fixture binary bytes");
            assert_eq!(fs::read(&path).unwrap(), pfs, "the downloaded image is kept unchanged");
            clean(&req);
        }
        // An encrypted PFS image is refused before anything is written.
        let (_t, req) = fixture();
        let mut encrypted = crate::pfs::build::image("PPSA12345.exfat", &exfat, true);
        encrypted[0x1C] |= 0x4;
        fs::write(req.source.join("PPSA12345.ffpfsc"), &encrypted).unwrap();
        assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err().to_string().contains("encrypted"));
        unpublished(&req);
    }

    #[cfg(unix)]
    #[test]
    fn zip_and_7z_generated_fixtures_and_split_7z() {
        for format in ["zip", "7z", "split"] {
            let (t, req) = fixture(); let input = t.path().join("generated"); game(&input);
            let archive = req.source.join(if format == "zip" { "fixture.zip" } else { "fixture.7z" });
            let mut command = std::process::Command::new("/usr/bin/7z");
            command.current_dir(&input).args(["a", "-bd", "-y"]);
            command.arg(if format == "zip" { "-tzip" } else { "-t7z" });
            if format == "split" { command.arg("-v128b"); }
            let result = command.arg(&archive).args(["sce_sys", "eboot.bin", "data"]).output().unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            let before: Vec<_> = fs::read_dir(&req.source).unwrap().map(|e| { let p=e.unwrap().path(); let d=Sha256::digest(fs::read(&p).unwrap()); (p,d) }).collect();
            let p = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
            assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
            assert_eq!(fs::read(p.join("data")).unwrap(), b"fixture contents");
            for (p,d) in before { assert_eq!(Sha256::digest(fs::read(p).unwrap()), d); } clean(&req);
        }
    }

    #[test]
    fn malicious_archive_headers_rejected_before_extraction() {
        let bad = vec![
            tar(&[("../outside", b"x", b'0', "")]), tar(&[("/absolute", b"x", b'0', "")]),
            tar(&[("C:\\outside", b"x", b'0', "")]), tar(&[("a\\..\\outside", b"x", b'0', "")]),
            tar(&[("link", b"", b'2', "outside")]), tar(&[("hard", b"", b'1', "outside")]),
            tar(&[("fifo", b"", b'6', "")]), tar(&[("duplicate", b"a", b'0', ""), ("duplicate", b"b", b'0', "")]),
            tar(&[("a", b"a", b'0', ""), ("a/b", b"b", b'0', "")]),
            tar(&[("a/b", b"b", b'0', ""), ("a", b"a", b'0', "")]),
            tar(&[("same\\path", b"a", b'0', ""), ("same/path", b"b", b'0', "")]),
        ];
        for bytes in bad {
            let (_t, req) = fixture(); fs::write(req.source.join("bad.tar"), bytes).unwrap();
            assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).is_err());
            assert!(!req.destination.exists()); clean(&req);
        }
    }

    #[test]
    fn metadata_missing_eboot_expected_id_multiple_games_and_pkg() {
        for case in ["json", "title", "missing", "empty", "mismatch", "multiple", "pkg"] {
            let (_t, mut req) = fixture(); game(&req.source.join("game"));
            match case {
                "json" => fs::write(req.source.join("game/sce_sys/param.json"), b"not json").unwrap(),
                "title" => fs::write(req.source.join("game/sce_sys/param.json"), br#"{"titleId":"BOGUS"}"#).unwrap(),
                "missing" => fs::remove_file(req.source.join("game/eboot.bin")).unwrap(),
                "empty" => fs::write(req.source.join("game/eboot.bin"), b"").unwrap(),
                "mismatch" => req.expected_ids = vec!["PPSA99999".into()],
                "multiple" => game(&req.source.join("second")),
                "pkg" => { fs::remove_dir_all(req.source.join("game")).unwrap(); fs::write(req.source.join("fixture.pkg"), b"fixture").unwrap(); },
                _ => unreachable!(),
            }
            let err = run(&req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
            if case == "pkg" { assert!(err.to_string().contains("PKG"), "{err:#}"); }
            clean(&req); assert!(crate::library::scan(&[req.destination]).is_empty());
        }
    }

    #[test]
    fn cancel_retains_source_and_only_cleans_owned_stage() {
        let (_t, req) = fixture(); game(&req.source);
        fs::create_dir_all(req.destination.join(".ps5-install-unowned")).unwrap();
        fs::write(req.destination.join(".ps5-install-unowned/keep"), b"keep").unwrap();
        let cancel = AtomicBool::new(false);
        let result = run(&req, &cancel, &|s,d,_| { if s == State::Extracting && d > 0 { cancel.store(true, Ordering::Release); } });
        assert!(result.is_err()); assert_eq!(fs::read(req.destination.join(".ps5-install-unowned/keep")).unwrap(), b"keep");
        assert_eq!(fs::read(req.source.join("sce_sys/param.json")).unwrap(), PARAM);
        assert_eq!(fs::read_dir(&req.destination).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn source_links_markers_and_destination_symlink_rejected() {
        for case in ["symlink", "hardlink", "marker", "destination"] {
            let (t, req) = fixture(); game(&req.source);
            match case {
                "symlink" => symlink(req.source.join("data"), req.source.join("link")).unwrap(),
                "hardlink" => fs::hard_link(req.source.join("data"), req.source.join("link")).unwrap(),
                "marker" => fs::write(req.source.join(OWNED), b"wrong key").unwrap(),
                "destination" => { let outside=t.path().join("outside"); fs::create_dir(&outside).unwrap(); symlink(&outside, &req.destination).unwrap(); },
                _ => unreachable!(),
            }
            assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).is_err());
        }
    }

    #[test]
    fn multipart_gap_duplicate_and_multiple_archive_detection() {
        let plan = |names: &[&str]| {
            let mut p = Plan::default();
            for n in names { p.add(Entry::file((*n).into(), false, 1)).unwrap(); } p
        };
        for names in [vec!["x.part02.rar"], vec!["x.part1.rar", "x.part3.rar"], vec!["x.7z.001", "x.7z.003"], vec!["x.r00"], vec!["x.rar", "y.zip"], vec!["x.part1.rar", "x.part01.rar"]] {
            assert!(volumes(&plan(&names)).is_err(), "{names:?}");
        }
        assert_eq!(volumes(&plan(&["x.part02.rar", "x.part01.rar"])).unwrap().unwrap(), ["x.part01.rar", "x.part02.rar"]);
        assert_eq!(volumes(&plan(&["x.r01", "x.rar", "x.r00"])).unwrap().unwrap(), ["x.rar", "x.r00", "x.r01"]);
        assert_eq!(volumes(&plan(&["PPSA17221-app.rar", "Backpork PPSA17221 4.00.rar", "ps5-backpork.elf"])).unwrap().unwrap(), ["PPSA17221-app.rar"],
            "a PS5 firmware backport beside the game is left out");
        assert_eq!(volumes(&plan(&["Backpork 4.00.rar"])).unwrap().unwrap(), ["Backpork 4.00.rar"], "alone, it's what there is");
    }

    #[test]
    fn interrupted_restore_no_worker_no_extraction_and_independent_records() {
        let (t, req) = fixture(); game(&req.source);
        let store=t.path().join("records");
        let job=Record { key: KEY.into(), topic: 1, name: "fixture".into(), state: State::Extracting, done: 1, total: 10, error: String::new(), path: None, title_id: String::new(), more: Vec::new() };
        save_records(&store, &[job]).unwrap();
        let manager=Manager::at(store.clone());
        assert_eq!(manager.snapshot()[0].state, State::Failed);
        assert_eq!(manager.snapshot()[0].error, "Interrupted; retry");
        assert!(manager.worker.lock().unwrap().is_none()); assert!(!req.destination.exists());
        assert_eq!(load_records(&store).unwrap()[0].state, State::Failed);
        #[cfg(unix)]
        assert_eq!(fs::metadata(store.join("jobs.json")).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn manager_explicit_start_worker_shutdown_and_installed_persistence() {
        let (t, req) = fixture(); game(&req.source);
        let store=t.path().join("records"); let mut manager=Manager::at(store.clone());
        manager.start(req.clone()).unwrap();
        let deadline=Instant::now()+Duration::from_secs(10);
        while manager.snapshot()[0].state.active() {
            assert!(Instant::now()<deadline); thread::yield_now();
        }
        let snapshot=manager.snapshot(); assert_eq!(snapshot[0].state, State::Installed, "{:?}", snapshot[0]);
        assert_eq!(snapshot[0].progress(), 1.0); assert!(manager.start(req.clone()).is_err());
        manager.shutdown();
        let restored=Manager::at(store); assert_eq!(restored.snapshot()[0].state, State::Installed);
        assert!(restored.worker.lock().unwrap().is_none()); clean(&req);
    }

    #[test]
    fn safety_bounds_and_path_normalization() {
        assert_eq!(normal_path("a\\b/./c/").unwrap(), "a/b/c");
        for p in ["", "/a", "\\a", "C:/a", "a/../b", "a\\..\\b", "a\0b", OWNED] { assert!(normal_path(p).is_err(), "{p}"); }
        let mut plan=Plan::default();
        assert!(plan.add(Entry::file("sce_sys/param.json".into(), false, MAX_PARAM+1)).is_err());
        assert!(Plan::default().add(Entry::file("large".into(), false, MAX_FILE+1)).is_err());
        assert!(normal_path(&"a/".repeat(MAX_DEPTH+1)).is_err());
    }

    /// Windows' own: links there are junctions (any user may make one), names mean more, and the
    /// archives are read by installer/walk.rs instead of libarchive.
    #[cfg(windows)]
    mod windows {
        use super::*;

        fn installs(req: &Request) -> PathBuf {
            let p = run(req, &AtomicBool::new(false), &|_,_,_| {}).unwrap();
            assert_eq!(fs::read(p.join("sce_sys/param.json")).unwrap(), PARAM);
            p
        }
        fn refused(req: &Request) -> anyhow::Error {
            let error = run(req, &AtomicBool::new(false), &|_,_,_| {}).unwrap_err();
            clean(req);
            error
        }

        #[test]
        fn a_junction_as_the_destination_or_on_the_way_to_it_is_never_followed() {
            for mid_path in [false, true] {
                let (t, mut req) = fixture(); game(&req.source.join("game"));
                let outside = t.path().join("outside");
                fs::create_dir(&outside).unwrap();
                if mid_path {
                    folder_link(&outside, &t.path().join("library"));
                    req.destination = t.path().join("library").join("games");
                } else {
                    folder_link(&outside, &req.destination);
                }
                let error = refused(&req);
                assert!(format!("{error:#}").contains("without following links"), "{error:#}");
                assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing written through the junction");
            }
        }

        #[test]
        fn a_junction_or_hard_link_in_the_download_is_refused() {
            for case in ["junction", "hardlink"] {
                let (t, req) = fixture(); game(&req.source.join("game"));
                let outside = t.path().join("outside");
                fs::create_dir(&outside).unwrap();
                fs::write(outside.join("secret"), b"not the game's").unwrap();
                match case {
                    "junction" => folder_link(&outside, &req.source.join("game").join("more")),
                    _ => fs::hard_link(outside.join("secret"), req.source.join("game").join("copy")).unwrap(),
                }
                let error = refused(&req);
                assert!(format!("{error:#}").contains("forbidden"), "{case}: {error:#}");
                assert!(!req.destination.exists() || fs::read_dir(&req.destination).unwrap().count() == 0);
            }
        }

        #[test]
        fn names_windows_reads_differently_are_refused_before_anything_is_written() {
            let bad = ["game/CON", "game/nul.txt", "game/com1.bin", "game/data:stream", "game/trailing.", "game/space ",
                "AUX/eboot.bin", "game/a<b", "game/what?", "game/a|b", "game/PROGRA~1/x"];
            for name in bad {
                let (_t, req) = fixture();
                let entries = [("game/sce_sys/param.json", PARAM, b'0', ""), ("game/eboot.bin", b"x".as_slice(), b'0', ""), (name, b"x".as_slice(), b'0', "")];
                fs::write(req.source.join("bad.tar"), tar(&entries)).unwrap();
                let error = refused(&req);
                // A colon reads as a drive to the path check, before the name check sees it.
                let error = format!("{error:#}");
                assert!(error.contains("Unsafe path component") || error.contains("drive-qualified"), "{name}: {error}");
                assert!(!req.destination.exists(), "{name}");
            }
        }

        #[test]
        fn names_that_differ_only_in_case_are_one_file_on_windows_and_refused() {
            for (a, b) in [("game/Data", "game/data"), ("Game/x", "game/y")] {
                let (_t, req) = fixture();
                let entries = [("game/sce_sys/param.json", PARAM, b'0', ""), ("game/eboot.bin", b"x".as_slice(), b'0', ""), (a, b"a".as_slice(), b'0', ""), (b, b"b".as_slice(), b'0', "")];
                fs::write(req.source.join("case.tar"), tar(&entries)).unwrap();
                let error = refused(&req);
                assert!(format!("{error:#}").contains("letter case"), "{a} {b}: {error:#}");
                assert!(!req.destination.exists());
            }
        }

        /// A folder any signed-in user may change, as `D:\` is: Authenticated Users, Modify,
        /// inherited by what is made in it (the SID, so whatever the system's language).
        fn open_to_everyone(path: &Path) {
            fs::create_dir_all(path).unwrap();
            let status = std::process::Command::new("icacls").arg(path).args(["/grant", "*S-1-5-11:(OI)(CI)M"])
                .stdout(std::process::Stdio::null()).status().unwrap();
            assert!(status.success());
            assert!(super::super::os::dacl_sddl(path).contains(";AU)"));
        }
        fn private(path: &Path) {
            let sddl = super::super::os::dacl_sddl(path);
            assert!(sddl.starts_with("D:P") && !sddl.contains(";AU)") && !sddl.contains(";BU)") && !sddl.contains(";WD)"), "{}: {sddl}", path.display());
        }

        #[test]
        fn what_the_installer_makes_only_this_user_may_open_whatever_the_folder_above_allows() {
            let (t, mut req) = fixture();
            let open = t.path().join("open");
            open_to_everyone(&open);
            req.destination = open.join("games");
            let entries = [("game/sce_sys/param.json", PARAM, b'0', ""), ("game/eboot.bin", b"x".as_slice(), b'0', "")];
            fs::write(req.source.join("game.tar"), tar(&entries)).unwrap();
            let p = installs(&req);
            private(&req.destination);
            // Inside, what the installer made inherits only the private entries.
            for path in [p.clone(), p.join("eboot.bin"), p.join("sce_sys/param.json")] {
                let sddl = super::super::os::dacl_sddl(&path);
                assert!(!sddl.contains(";AU)") && !sddl.contains(";BU)") && !sddl.contains(";WD)"), "{}: {sddl}", path.display());
            }
            // The records' folder, even one made by someone else's rules first, ends up private.
            let store = open.join("installs");
            fs::create_dir(&store).unwrap();
            save_records(&store, &[]).unwrap();
            private(&store);
            clean(&req);
        }

        #[test]
        fn a_share_a_device_or_a_drive_relative_destination_is_refused() {
            for destination in [r"\\server\share\games", r"\\.\PhysicalDrive0\games", r"\\?\GLOBALROOT\Device\games", r"C:games"] {
                let (_t, mut req) = fixture(); game(&req.source.join("game"));
                req.destination = PathBuf::from(destination);
                assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).is_err(), "{destination}");
            }
        }

        #[test]
        fn zip_tar_gz_7z_and_split_7z_install_from_the_pinned_handles() {
            for format in ["zip", "tar.gz", "7z", "split"] {
                let (t, req) = fixture();
                let binary = rar_binary();
                match format {
                    "zip" => fs::write(req.source.join("game.zip"), zip(&[("game/sce_sys/param.json", PARAM, 0o644), ("game/eboot.bin", &binary, 0o644)])).unwrap(),
                    "tar.gz" => {
                        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                        gz.write_all(&tar(&[("game/sce_sys/param.json", PARAM, b'0', ""), ("game/eboot.bin", &binary, b'0', "")])).unwrap();
                        fs::write(req.source.join("game.tar.gz"), gz.finish().unwrap()).unwrap();
                    }
                    _ => {
                        let input = t.path().join("input");
                        fs::create_dir_all(input.join("game/sce_sys")).unwrap();
                        fs::write(input.join("game/sce_sys/param.json"), PARAM).unwrap();
                        fs::write(input.join("game/eboot.bin"), &binary).unwrap();
                        let made = t.path().join("made.7z");
                        sevenz_rust2::compress_to_path(&input, &made).unwrap();
                        let bytes = fs::read(&made).unwrap();
                        if format == "7z" {
                            fs::write(req.source.join("game.7z"), &bytes).unwrap();
                        } else {
                            for (i, part) in bytes.chunks(bytes.len().div_ceil(3)).enumerate() {
                                fs::write(req.source.join(format!("game.7z.{:03}", i + 1)), part).unwrap();
                            }
                        }
                    }
                }
                let before: Vec<_> = fs::read_dir(&req.source).unwrap().map(|e| { let p = e.unwrap().path(); let d = Sha256::digest(fs::read(&p).unwrap()); (p, d) }).collect();
                let p = installs(&req);
                assert_eq!(fs::read(p.join("eboot.bin")).unwrap(), binary, "{format}");
                for (p, d) in before { assert_eq!(Sha256::digest(fs::read(p).unwrap()), d, "the download is kept unchanged"); }
                clean(&req);
            }
        }

        #[test]
        fn a_corrupt_or_truncated_zip_or_7z_never_publishes() {
            for format in ["zip", "7z"] {
                let (t, req) = fixture();
                let binary = rar_binary();
                let mut bytes = if format == "zip" {
                    zip(&[("game/sce_sys/param.json", PARAM, 0o644), ("game/eboot.bin", &binary, 0o644)])
                } else {
                    let input = t.path().join("input");
                    fs::create_dir_all(input.join("game/sce_sys")).unwrap();
                    fs::write(input.join("game/sce_sys/param.json"), PARAM).unwrap();
                    fs::write(input.join("game/eboot.bin"), &binary).unwrap();
                    let made = t.path().join("made.7z");
                    sevenz_rust2::compress_to_path(&input, &made).unwrap();
                    fs::read(&made).unwrap()
                };
                // A stored zip's file data, or the 7z's packed stream, changed: its checksum fails.
                let at = if format == "zip" { bytes.windows(binary.len().min(64)).position(|w| w == &binary[..64]).unwrap() + 100 } else { 64 };
                bytes[at] ^= 0xff;
                fs::write(req.source.join(format!("game.{format}")), &bytes).unwrap();
                assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).is_err(), "{format}");
                unpublished(&req);
                fs::write(req.source.join(format!("game.{format}")), &bytes[..bytes.len() / 2]).unwrap();
                assert!(run(&req, &AtomicBool::new(false), &|_,_,_| {}).is_err(), "{format} truncated");
                unpublished(&req);
            }
        }

        #[test]
        fn a_symlink_in_an_archive_is_refused_on_windows_even_for_a_pc_game() {
            let (_t, mut req) = fixture();
            req.platform = crate::platform::Platform::Pc; req.expected_ids.clear();
            fs::write(req.source.join("game.tar"), tar(&[("game/Game.exe", b"MZ", b'0', ""), ("game/lib", b"", b'2', "Game.exe")])).unwrap();
            let error = refused(&req);
            assert!(format!("{error:#}").contains("symlinks are forbidden"), "{error:#}");
        }

        #[test]
        fn uninstall_removes_a_junction_inside_the_game_never_what_it_points_to() {
            let temp = tempfile::tempdir().unwrap();
            let game = temp.path().join("library").join("PPSA12345-k");
            fs::create_dir_all(game.join("sce_sys")).unwrap();
            let outside = temp.path().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("precious"), b"keep me").unwrap();
            folder_link(&outside, &game.join("sce_sys").join("saves"));
            let store = temp.path().join("installs");
            save_records(&store, &[Record { key: "k".repeat(40), topic: 1, name: "Game".into(), state: State::Installed, done: 1, total: 1,
                error: String::new(), path: Some(game.clone()), title_id: "PPSA12345".into(), more: Vec::new() }]).unwrap();
            Manager::at(store).uninstall(&"k".repeat(40)).unwrap();
            let library = temp.path().join("library");
            let start = Instant::now();
            while fs::read_dir(&library).unwrap().count() > 0 {
                assert!(start.elapsed() < Duration::from_secs(10), "deleted in the background");
                thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(fs::read(outside.join("precious")).unwrap(), b"keep me");
        }

        #[test]
        fn uninstall_refuses_a_drive_or_the_home_folder() {
            let temp = tempfile::tempdir().unwrap();
            let store = temp.path().join("installs");
            let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
            // The home folder however spelled, and the folder holding it.
            let shouty = PathBuf::from(format!(r"\\?\{}", home.display().to_string().to_uppercase()));
            for path in [PathBuf::from(r"C:\"), PathBuf::from(r"C:\Games"), home.parent().unwrap().to_path_buf(), shouty, home, PathBuf::from(r"\\server\share\game\x"), temp.path().join(r"a\..\b")] {
                save_records(&store, &[Record { key: "k".repeat(40), topic: 1, name: "Game".into(), state: State::Installed, done: 1, total: 1,
                    error: String::new(), path: Some(path.clone()), title_id: String::new(), more: Vec::new() }]).unwrap();
                assert!(Manager::at(store.clone()).uninstall(&"k".repeat(40)).is_err(), "{}", path.display());
            }
        }

        #[test]
        fn long_paths_beyond_260_characters_install() {
            let (_t, req) = fixture();
            let deep = (0..12).map(|i| format!("folder-with-a-long-name-{i:02}")).collect::<Vec<_>>().join("/");
            let entries = [(format!("{deep}/sce_sys/param.json"), PARAM), (format!("{deep}/eboot.bin"), b"x".as_slice())];
            // A zip: its names have no length limit, ustar's stop at 100 bytes.
            let entries: Vec<(&str, &[u8], u32)> = entries.iter().map(|(p, d)| (p.as_str(), *d, 0o644)).collect();
            fs::write(req.source.join("deep.zip"), zip(&entries)).unwrap();
            let p = installs(&req);
            assert!(p.join("eboot.bin").as_os_str().len() > 0);
            clean(&req);
        }
    }
}
#[cfg(all(test, unix))]
mod link_tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn system_links_on_the_way_are_followed() {
        // /proc/self is root's link in root's /proc, like Bazzite's /home -> var/home.
        // In a container's user namespace (distrobox, toolbox) /proc shows as nobody's, not
        // root's, so there it rightly stays unresolved.
        let pid = std::process::id().to_string();
        let resolved = system_resolved(Path::new("/proc/self/fd")).unwrap();
        if fs::symlink_metadata("/proc/self").unwrap().uid() == 0 && fs::metadata("/proc").unwrap().uid() == 0 {
            assert_eq!(resolved, Path::new("/proc").join(&pid).join("fd"));
            assert!(Dir::absolute(Path::new("/proc/self"), false).is_ok());
        } else {
            assert_eq!(resolved, Path::new("/proc/self/fd"));
        }
        // And a path without links is left as it is.
        let tmp = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(system_resolved(&real.join("game")).unwrap(), real.join("game"));
    }

    #[test]
    fn links_a_user_could_place_are_still_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir(real.join("elsewhere")).unwrap();
        crate::sys::fs::symlink(real.join("elsewhere"), real.join("link")).unwrap();
        assert_eq!(system_resolved(&real.join("link/game")).unwrap(), real.join("link/game"));
        assert!(Dir::absolute(&real.join("link"), false).is_err());
        assert!(Dir::absolute(&real.join("link/game"), true).is_err());
        assert!(!real.join("elsewhere/game").exists());
    }
}

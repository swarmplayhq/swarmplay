//! Repacks waiting to be installed: a folder with an Inno Setup installer and the `.bin` archives it
//! unpacks (FitGirl's, DODI's and the like), as downloaded. Home shows each one as a console shows
//! a disc put in; Install copies it like one: the files are checked against the repack's own MD5
//! list, then its installer runs silently under Proton/Wine, in the prefix the game will play in,
//! and the game joins the Library.
//!
//! What it takes to run these installers unattended on Wine:
//! - `/VERYSILENT /SUPPRESSMSGBOXES /NOCANCEL /NORESTART /SP- /DIR=…`: no wizard; every component the
//!   download holds is installed (FitGirl's "selective" languages are the ones downloaded).
//! - The unpacker starts helpers (`rzw`, `rz`, `mpz`…) by name alone. Windows finds them in the
//!   installer's temporary folder (the current one); Wine doesn't look there, the unpacking fails
//!   and the repack reports "archive data corrupted". They're copied into the prefix's `C:\windows`
//!   as soon as they're unpacked, with the libraries they load beside them (`mpz` needs
//!   `MpzSlimmer.dll` for a repack's MP3s), and taken out again after.
//! - It opens its maker's site at the end: Wine's browser is switched off for it.
//! - Once installed, FitGirl's checks every installed file again with QuickSFV, in a window of
//!   its own, for minutes: the archives were checked before (`verify`), so it's ended. Then it
//!   starts Microsoft's DirectX and Visual C++ setups with no options, wizards waiting for clicks:
//!   Wine is told not to start them (`NOT_STARTED`), others are ended at once (Proton brings
//!   DirectX), and the Visual C++ runtimes are installed after, quietly (`/q`, which every year's takes). And its Wine session can outlive it: once the installer itself is gone, it's done.
//! - FitGirl's newer ones end by running `host.cmd` ("Applying redirection rules for fake FitGirl
//!   sites", the prefix's hosts file) in a console window: emptied before it runs, and ended if seen.
//! - It plays music while it works (FitGirl's has a soundtrack, silent mode or not): its sound is
//!   muted as soon as it starts playing.
//! - It reports success even when unpacking failed (it deletes what it wrote): the result is checked
//!   by its size, and progress is how far its processes have read into the `.bin` files.
//! - Its installer says it went well even when a file of the game came out wrong (FIFA 16's sound,
//!   whose converter stopped half way: a black screen later). So the game is checked against the
//!   list the repack leaves in it (`damaged`), what QuickSFV would have done, on every core.
//! - A full drive fails it near the end, after the longest wait ("Unable to write data to disk"):
//!   the room is checked before it starts (`room_needed`), and a drive filling up ends it at once.

#[cfg(unix)]
use crate::sys::libc;
#[cfg(unix)]
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tr::tr;

/// A repack folder, ready to install.
#[derive(Clone, Debug, PartialEq)]
pub struct Repack {
    pub dir: PathBuf,
    pub setup: PathBuf,
    /// The game's name, from the folder's ("God of War [FitGirl Repack]" → "God of War").
    pub name: String,
    /// Who made it, when the folder says ("FitGirl", "DODI"), else "".
    pub maker: String,
    /// The archives, in name order, with their sizes.
    pub bins: Vec<(PathBuf, u64)>,
    /// The repack's MD5 list, when it has one.
    pub md5: Option<PathBuf>,
    /// Languages of FitGirl's "selective" files downloaded ("brazilian", "english"…).
    pub languages: Vec<String>,
}

impl Repack {
    /// The archives' size: what's read while installing.
    pub fn size(&self) -> u64 {
        self.bins.iter().map(|(_, s)| s).sum()
    }

    /// Brazilian Portuguese voices or text are in it.
    pub fn brazilian(&self) -> bool {
        self.languages.iter().any(|l| l == "brazilian")
    }
}

/// A repack's file a download leaves out unless asked: another language's (FitGirl's
/// `fg-selective-<language>.bin`; English and the interface's language stay) and the optional extras
/// (`fg-optional-*`: soundtracks, bonus videos).
pub fn left_out_by_default(path: &str, brazilian: bool) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if name.starts_with("fg-optional-") { return true; }
    let Some(language) = name.strip_prefix("fg-selective-").and_then(|n| n.strip_suffix(".bin")) else { return false };
    !(language == "english" || (brazilian && language == "brazilian"))
}

/// The folder's repack, if it is one: a `setup.exe` made with Inno Setup and `.bin` files beside it.
pub fn find(dir: &Path) -> Option<Repack> {
    let mut setup = None;
    let mut bins = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() { continue; }
        if name == "setup.exe" {
            setup = Some(entry.path());
        } else if name.ends_with(".bin") && meta.len() > 0 {
            bins.push((entry.path(), meta.len()));
        }
    }
    let setup = setup?;
    // Archives worth installing (not a stray 1 KB file), and an installer that is Inno Setup.
    if bins.iter().map(|(_, s)| s).sum::<u64>() < 16 << 20 || !is_inno(&setup) {
        return None;
    }
    bins.sort();
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let (name, maker) = repack_name(&folder);
    let languages = bins.iter().filter_map(|(p, _)| {
        let stem = p.file_stem()?.to_string_lossy().to_ascii_lowercase();
        stem.strip_prefix("fg-selective-").map(str::to_string)
    }).collect();
    Some(Repack { dir: dir.to_path_buf(), setup, name, maker, bins, md5: md5_file(dir), languages })
}

/// Repacks in these folders and the folders inside them (a drive's top, the downloads folder).
pub fn scan(roots: &[PathBuf]) -> Vec<Repack> {
    let mut found: Vec<Repack> = Vec::new();
    let mut look = |dir: &Path| {
        if found.iter().any(|r| r.dir == dir) { return; }
        if let Some(r) = find(dir) { found.push(r); }
    };
    for root in roots {
        look(root);
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        children.sort();
        for c in children.iter().filter(|c| !c.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))) {
            look(c);
        }
    }
    found.sort_by_key(|r| r.name.to_lowercase());
    found
}

/// The key of the download whose own `torrent-<key>` folder is this repack's folder or the one holding it.
fn download_key(dir: &Path) -> Option<&str> {
    fn key(p: &Path) -> Option<&str> { p.file_name()?.to_str()?.strip_prefix("torrent-").filter(|k| !k.is_empty()) }
    key(dir).or_else(|| key(dir.parent()?))
}

/// A repack in a download's `torrent-<key>` folder is named by that download's release title
/// (`title_of(key)`), not by the folder: that name is the torrent's key. No record: the folder's.
pub fn name_from_download(r: &mut Repack, title_of: impl Fn(&str) -> Option<String>) {
    let Some(title) = download_key(&r.dir).and_then(title_of).filter(|t| !t.trim().is_empty()) else { return };
    let (name, maker) = repack_name(&title);
    r.name = name;
    if !maker.is_empty() { r.maker = maker; }
}

/// Inno Setup keeps its setup data after this mark (in the first tens of MB of the program).
fn is_inno(setup: &Path) -> bool {
    const MARK: &[u8] = b"Inno Setup Setup Data (";
    let Ok(file) = std::fs::File::open(setup) else { return false };
    let mut bytes = Vec::new();
    if file.take(64 << 20).read_to_end(&mut bytes).is_err() { return false; }
    bytes.windows(MARK.len()).any(|w| w == MARK)
}

/// "God of War [FitGirl Repack]" → ("God of War", "FitGirl"); "Elden.Ring-DODI" → ("Elden Ring", "DODI").
pub fn repack_name(folder: &str) -> (String, String) {
    let lower = folder.to_ascii_lowercase();
    let maker = if lower.contains("fitgirl") { "FitGirl" } else if lower.contains("dodi") { "DODI" }
        else if lower.contains("elamigos") { "ElAmigos" } else if lower.contains("kaos") { "KaOs" } else { "" };
    // Dots and underscores for spaces ("Elden.Ring-DODI"), the maker's tag dropped.
    let spaced = if folder.contains(' ') { folder.to_string() } else { folder.replace(['.', '_'], " ") };
    let tagless = regex::Regex::new(r"(?i)[\s\-–]*\(?\[?\s*(fitgirl|dodi|elamigos|kaos)(\s+repacks?)?\s*\]?\)?").unwrap()
        .replace_all(&spaced, "").into_owned();
    let tagless = regex::Regex::new(r"(?i)[\s\-]*\brepack\b").unwrap().replace_all(&tagless, "").into_owned();
    let name = crate::pcgame::clean_name(tagless.trim());
    let name = if name.trim().is_empty() { folder.to_string() } else { name.trim().to_string() };
    (name, maker.to_string())
}

/// The repack's MD5 list: an `MD5` folder's `.md5` file, or one beside the archives.
fn md5_file(dir: &Path) -> Option<PathBuf> {
    let in_dir = |d: &Path| std::fs::read_dir(d).ok()?.flatten().map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md5")));
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
        .find(|p| p.is_dir() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("md5")))
        .and_then(|d| in_dir(&d)).or_else(|| in_dir(dir))
}

/// The list's lines ("d2a7…5 *..\fg-01.bin"), for the files that are there: a selective file left
/// out of the download isn't missing.
pub fn md5_entries(list: &Path, dir: &Path) -> Vec<(PathBuf, String)> {
    md5_lines(list).into_iter().filter_map(|(name, hash)| Some((dir.join(name.rsplit('/').next().filter(|f| !f.is_empty())?), hash)))
        .filter(|(p, _)| p.is_file()).collect()
}

/// A list's names, with `/` between folders, and hashes.
fn md5_lines(list: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read(list) else { return Vec::new() };
    String::from_utf8_lossy(&text).lines().filter_map(|line| {
        let line = line.trim();
        if line.starts_with(';') || line.is_empty() { return None; }
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*').replace('\\', "/");
        (hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty()).then(|| (name, hash.to_ascii_lowercase()))
    }).collect()
}

/// Room an install needs on its drive: the game installed (its page's size, or about twice its
/// archives when that isn't known) and a margin for what the unpacker writes beside it as it works.
pub fn room_needed(archives: u64, installed: Option<u64>) -> u64 {
    let game = installed.unwrap_or(archives.saturating_mul(2)).max(archives);
    game + game / 10 + (2 << 30)
}

/// Below this much free on the game's drive while unpacking, the unpacker can't finish.
const FULL: u64 = 128 << 20;

/// "Not enough space on <drive>" for an install, with what it needs and what's free.
pub fn no_room(dest: &Path, need: u64, free: u64) -> String {
    let drive = crate::storage::drive_name(&crate::storage::mount_point(dest));
    tr!("Not enough space on {}: the installed game needs about {}, and {} is free. Free up space, or install on another drive.",
        drive, crate::storage::size(need), crate::storage::size(free))
}

/// Check the archives against the repack's MD5 list. `progress(done, total)` in bytes. A damaged
/// file is named: getting it again from the torrent mends it.
pub fn verify(r: &Repack, progress: &(dyn Fn(u64, u64) + Sync), cancel: &AtomicBool) -> Result<(), String> {
    let Some(list) = &r.md5 else { return Ok(()) };
    let failed = std::sync::Mutex::new(None::<String>);
    check_all(&md5_entries(list, &r.dir), progress, cancel, &|path, matches| {
        let e = match matches {
            Ok(true) => return true,
            Ok(false) => tr!("{} is damaged: check the download again in your torrent app", path.file_name().unwrap_or_default().to_string_lossy()),
            Err(e) => e,
        };
        failed.lock().unwrap().get_or_insert(e);
        false
    });
    match failed.into_inner().unwrap() { Some(e) => Err(e), None => Ok(()) }
}

/// The installed game's files that aren't what the repack's own list says (FitGirl leaves it in
/// `_Redist`), by their place in it; none when it has no list. One that isn't there isn't counted:
/// a language left out, or a name written in another alphabet.
pub fn damaged(dest: &Path, progress: &(dyn Fn(u64, u64) + Sync), cancel: &AtomicBool) -> Vec<String> {
    let Some((list, entries)) = installed_entries(dest) else { return Vec::new() };
    let start = Instant::now();
    let bad = std::sync::Mutex::new(Vec::new());
    check_all(&entries, progress, cancel, &|path, matches| {
        if cancel.load(Ordering::Relaxed) { return false; }
        if matches != Ok(true) {
            // What the unpacker left beside it (`x.big_`, half done) says where it stopped.
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let beside: Vec<String> = path.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&name))
                .map(|e| format!("{} ({} bytes)", e.file_name().to_string_lossy(), e.metadata().map_or(0, |m| m.len()))).collect();
            crate::log!("repack: {} isn't what its list says{}: {}", path.display(), matches.err().map(|e| format!(" ({e})")).unwrap_or_default(), beside.join(", "));
            bad.lock().unwrap().push(path.strip_prefix(dest).unwrap_or(path).to_string_lossy().into_owned());
        }
        true
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort();
    crate::log!("repack: {} files checked with {} in {} s, {} damaged", entries.len(), list.display(), start.elapsed().as_secs(), bad.len());
    bad
}

/// The list left in an installed game, and the files of it that are there.
fn installed_entries(dest: &Path) -> Option<(PathBuf, Vec<(PathBuf, String)>)> {
    let folder = |name: &str| std::fs::read_dir(dest).ok()?.flatten().map(|e| e.path()).find(|p| p.is_dir() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    [folder("_Redist"), folder("MD5"), Some(dest.to_path_buf())].into_iter().flatten().find_map(|dir| {
        let list = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md5")))?;
        let entries: Vec<_> = md5_lines(&list).into_iter().filter_map(|(name, hash)| Some((inside(dest, &dir, &name)?, hash))).collect();
        (!entries.is_empty()).then_some((list, entries))
    })
}

/// The file `name` ("../data/x.big", as seen from `from`) in `dest`, whatever its letters' case;
/// none when it isn't there, or would be outside.
fn inside(dest: &Path, from: &Path, name: &str) -> Option<PathBuf> {
    let mut parts: Vec<String> = from.strip_prefix(dest).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if name.starts_with('/') { return None; }
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => { parts.pop()?; }
            p if p.contains(':') => return None,
            p => parts.push(p.into()),
        }
    }
    let mut at = dest.to_path_buf();
    for part in &parts {
        let exact = at.join(part);
        at = if exact.symlink_metadata().is_ok() { exact } else {
            std::fs::read_dir(&at).ok()?.flatten().find(|e| e.file_name().to_string_lossy().to_lowercase() == part.to_lowercase())?.path()
        };
        // A link could lead anywhere.
        if at.symlink_metadata().ok()?.file_type().is_symlink() { return None; }
    }
    at.is_file().then_some(at)
}

/// Each file against its MD5, several at once; `each` hears whether it matches, or why it couldn't
/// be read, and says whether to go on.
fn check_all(entries: &[(PathBuf, String)], progress: &(dyn Fn(u64, u64) + Sync), cancel: &AtomicBool, each: &(dyn Fn(&Path, Result<bool, String>) -> bool + Sync)) {
    let total: u64 = entries.iter().filter_map(|(p, _)| p.metadata().ok()).map(|m| m.len()).sum();
    // Several files at once: one core reads ~600 MB/s, an SSD gives a few GB/s.
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8).min(entries.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicU64::new(0);
    let ended = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut buf = vec![0u8; 4 << 20];
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, want)) = entries.get(i) else { return };
                    if ended.load(Ordering::Relaxed) { return; }
                    if !each(path, check_file(path, want, &mut buf, &done, total, progress, cancel)) { return ended.store(true, Ordering::Relaxed); }
                }
            });
        }
    });
}

/// Whether a file matches its MD5; `done` counts what every file read so far.
fn check_file(path: &Path, want: &str, buf: &mut [u8], done: &std::sync::atomic::AtomicU64, total: u64,
    progress: &(dyn Fn(u64, u64) + Sync), cancel: &AtomicBool) -> Result<bool, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut md5 = Md5::new();
    loop {
        if cancel.load(Ordering::Relaxed) { return Err(tr!("Cancelled")); }
        let n = file.read(buf).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        md5.update(&buf[..n]);
        let d = done.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        progress(d, total);
    }
    Ok(md5.hex() == want)
}

/// Programs the installer starts that Wine refuses to run (switched off by name): its maker's site,
/// its after-install check and Microsoft's setups, wizards waiting for clicks. Ones named otherwise
/// are ended as soon as they're seen (`end_wizards`).
#[cfg(unix)]
const NOT_STARTED: &str = "winebrowser.exe=d;quicksfv.exe=d;dxwebsetup.exe=d;dxsetup.exe=d;\
    vcredist_x86.exe=d;vcredist_x64.exe=d;vc_redist.x86.exe=d;vc_redist.x64.exe=d";

/// Install the repack into `dest`, with `prefix` as its Wine prefix (the one the game plays in).
/// `progress(done, total)`: how far the installer has read into the archives. Returns once the
/// game is in `dest`, with its manifest written.
#[cfg(unix)]
pub fn install(r: &Repack, dest: &Path, prefix: &Path, topic: i64, progress: &dyn Fn(u64, u64), cancel: &AtomicBool) -> Result<(), String> {
    let (runner, label) = crate::pcgame::windows_runner()
        .ok_or_else(|| tr!("Install umu-launcher (Proton) or Wine to install Windows games"))?;
    std::fs::create_dir_all(prefix).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dest.parent().unwrap_or(dest)).map_err(|e| e.to_string())?;
    let log = crate::util::cache_dir().join("logs");
    let _ = std::fs::create_dir_all(&log);
    let log = log.join(format!("repack-{}.log", crate::pcgame::folder_name(&r.name)));
    let wine_log = log.with_extension("wine.log");
    let windows = |p: &Path| format!("Z:{}", p.display());
    let mut command = Command::new(&runner);
    command.arg(&r.setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NOCANCEL", "/NORESTART", "/SP-"])
        .arg(format!("/DIR={}", windows(dest))).arg(format!("/LOG={}", windows(&log)))
        .current_dir(&r.dir).env("WINEPREFIX", prefix)
        // Its maker's site, opened at the end, and the windows it opens after installing
        // (QuickSFV, Microsoft's setups: see the module's notes) never start; the runtimes go in after.
        .env("WINEDLLOVERRIDES", NOT_STARTED).env("WINEDEBUG", "-all,err+all")
        .env_remove("MANGOHUD").env_remove("MANGOHUD_CONFIGFILE")
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .process_group(0);
    // What Wine and the unpackers complain of: the only trace of one that stopped half way.
    let _ = std::fs::remove_file(&wine_log);
    let errors = std::fs::OpenOptions::new().create(true).append(true).open(&wine_log).ok();
    if let Some(f) = errors.as_ref().and_then(|f| f.try_clone().ok()) { command.stderr(f); }
    if label == "Proton" {
        command.env("GAMEID", "umu-default").env("PROTONPATH", "GE-Proton");
    }
    use crate::sys::process::CommandExt;
    let mut child = command.spawn().map_err(|e| tr!("Couldn't start the installer: {e}", e))?;
    crate::log!("repack: installing {} into {}", r.name, dest.display());
    let total = r.size();
    let mut read: HashMap<PathBuf, u64> = HashMap::new();
    let mut copied: Vec<PathBuf> = Vec::new();
    let mut last_move = Instant::now();
    let mut last_done = 0u64;
    let mut last_cpu = 0u64;
    let mut ticks = 0u32;
    let mut least = u64::MAX;
    let (mut saw_setup, mut setup_gone) = (false, None::<Instant>);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { break Some(status); }
        if cancel.load(Ordering::Relaxed) {
            stop(&runner, label, prefix, &mut child);
            cleanup(&copied);
            return Err(tr!("Cancelled"));
        }
        copied.extend(place_helpers(prefix));
        let (open, pids) = reading(prefix, r);
        if ticks % 4 == 0 { mute(&pids); }
        end_wizards(&pids);
        // The installer gone but its Wine session still up (a helper it left behind): done.
        if pids.iter().any(|p| matches!(comm(*p).as_str(), "setup.tmp" | "setup.exe")) { saw_setup = true; setup_gone = None; }
        else if saw_setup && setup_gone.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) {
            stop(&runner, label, prefix, &mut child);
            break None;
        }
        ticks += 1;
        for (bin, pos) in open {
            let seen = read.entry(bin).or_default();
            *seen = (*seen).max(pos);
        }
        let done = read.values().sum::<u64>().min(total);
        // An unpacker rebuilding a big file (xtool) works for minutes on what it read without
        // reading more: busy, not stuck. A message box waiting for a click uses no CPU.
        let cpu = pids.iter().filter_map(|p| cpu_ticks(*p)).sum::<u64>();
        let busy = cpu >= last_cpu + BUSY_TICKS;
        last_cpu = cpu;
        if done != last_done || busy { last_done = done; last_move = Instant::now(); }
        progress(done, total);
        if ticks % 4 == 0 { least = least.min(crate::downloads::free_space(dest).unwrap_or(u64::MAX)); }
        // Something complaining without end doesn't fill the drive with it.
        if ticks % 40 == 0 { if let Some(f) = errors.as_ref().filter(|f| f.metadata().is_ok_and(|m| m.len() > 64 << 20)) { let _ = f.set_len(0); } }
        // The drive full while still unpacking: the unpacker fails at its next write and deletes
        // everything it wrote (an install that got to the end with little left isn't touched).
        if ticks % 4 == 0 && done < total * 97 / 100 && crate::downloads::free_space(dest).is_some_and(|free| free < FULL) {
            stop(&runner, label, prefix, &mut child);
            cleanup(&copied);
            crate::log!("repack: {} stopped, its drive is full", r.name);
            return Err(no_room(dest, room_needed(total, None), crate::downloads::free_space(dest).unwrap_or(0)));
        }
        // Reading stopped partway and nothing working for minutes: the unpacker failed and its
        // message box waits.
        if done > 0 && done < total * 97 / 100 && last_move.elapsed() > Duration::from_secs(240) {
            stop(&runner, label, prefix, &mut child);
            cleanup(&copied);
            return Err(tr!("The repack's installer stopped while unpacking (see {})", log.display()));
        }
        // Between rounds, the wizards looked for every 100 ms: ended before their window shows.
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(100));
            end_wizards(&prefix_pids(prefix));
        }
    };
    cleanup(&copied);
    crate::log!("repack: installer for {} exited ({}); least room on the drive meanwhile: {} MB", r.name,
        status.map(|s| s.to_string()).unwrap_or_else(|| "its session ended".into()), least >> 20);
    // It says it succeeded either way: what's there tells. (Unpacked games are bigger than their
    // compressed archives; a failed unpack leaves a few MB, or nothing.)
    let size = dir_size(dest);
    if size < total / 2 {
        // Out of room while unpacking (it deleted what it wrote, so the drive looks free again):
        // its log says the file couldn't be written.
        let log_text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).to_lowercase()).unwrap_or_default();
        if log_text.contains("unable to write") || log_text.contains("not enough space") || log_text.contains("disk is full") {
            return Err(no_room(dest, room_needed(total, None), crate::downloads::free_space(dest).unwrap_or(0)));
        }
        return Err(tr!("The repack couldn't be unpacked (see {})", log.display()));
    }
    runtimes(&runner, label, prefix, dest);
    write_manifest(r, dest, topic)
}

/// Install the repack into `dest` on Windows, where its installer runs as itself: the same silent
/// options, in a job holding it and everything it starts (Inno's `setup.exe` waits for the
/// `setup.tmp` it unpacks, which may ask Windows for administrator rights). There is no prefix
/// and none of Wine's workarounds; its own after-install steps (DirectX, Visual C++) run as the
/// repack meant them to. Progress is how much has been written into `dest`.
#[cfg(windows)]
pub fn install(r: &Repack, dest: &Path, _prefix: &Path, topic: i64, progress: &dyn Fn(u64, u64), cancel: &AtomicBool) -> Result<(), String> {
    std::fs::create_dir_all(dest.parent().unwrap_or(dest)).map_err(|e| e.to_string())?;
    let log = crate::util::cache_dir().join("logs");
    let _ = std::fs::create_dir_all(&log);
    let log = log.join(format!("repack-{}.log", crate::pcgame::folder_name(&r.name)));
    let plain = crate::winsys::plain;
    let args: Vec<String> = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NOCANCEL", "/NORESTART", "/SP-"].iter().map(|a| a.to_string())
        .chain([format!("/DIR={}", plain(dest).display()), format!("/LOG={}", plain(&log).display())]).collect();
    let mut command = Command::new(&r.setup);
    command.args(&args).current_dir(&r.dir)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // In a job from its first instruction, so what it starts is in it too. Most repacks' setup.exe
    // asks for administrator rights (error 740): started again through Windows' own prompt, which
    // the person answers. That one can't join a job of ours (it's waited on, and can't be ended).
    let (mut run, job) = match crate::winsys::start(&mut command, 0) {
        Ok((child, job)) => (Run::Own(child), job),
        Err(e) if crate::winsys::needs_admin(&e) => {
            crate::log!("repack: {} asks for administrator rights: starting it through Windows' prompt", r.name);
            let started = crate::winsys::start_elevated(&r.setup, &command_line(&args), &r.dir).map_err(|e| start_failure(&e))?;
            (Run::Admin(started), None)
        }
        Err(e) => return Err(start_failure(&e)),
    };
    crate::log!("repack: installing {} into {}", r.name, dest.display());
    let total = r.size();
    // Everything of it ended: its job, and what runs outside it (the part Windows elevated after
    // asking, or all of it when it has no job), found by who started what before anything ends.
    // What can't be ended (elevated, it's out of reach) is said: it would go on writing.
    let stop = |run: &mut Run| -> Result<(), String> {
        let Run::Own(child) = run else {
            crate::log!("repack: its installer runs with administrator rights and can't be ended from here");
            return Err(tr!("The repack's installer is still running with administrator rights and SwarmPlay can't stop it: close it yourself"));
        };
        let all = crate::winsys::processes();
        let mut left = crate::winsys::descendants(child.id(), &all);
        if let Some(job) = &job { left.extend(job.pids()); }
        left.sort_unstable();
        left.dedup();
        if !job.as_ref().is_some_and(|j| j.terminate()) { let _ = child.kill(); }
        let _ = child.wait();
        let stuck: Vec<u32> = left.into_iter().filter(|p| crate::winsys::alive(*p) && !crate::winsys::kill(*p)).collect();
        if stuck.is_empty() { return Ok(()); }
        crate::log!("repack: its installer's processes {stuck:?} couldn't be ended");
        Err(tr!("The repack's installer is still running with administrator rights and SwarmPlay can't stop it: close it yourself"))
    };
    let (mut ticks, mut done, mut setup_gone) = (0u32, 0u64, None::<Instant>);
    loop {
        let setup_running = run.running()?;
        let pids = job.as_ref().map(|j| j.pids()).unwrap_or_default();
        if setup_running { setup_gone = None; }
        // Done when nothing of it runs; or when only what it started after (a setup wizard
        // waiting for clicks, a check of every file) is left, a while after the installer itself.
        if pids.is_empty() && !setup_running { break; }
        if !setup_running && setup_gone.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) { break; }
        if cancel.load(Ordering::Relaxed) {
            stop(&mut run)?;
            return Err(tr!("Cancelled"));
        }
        // Its check of every installed file (QuickSFV), minutes long: the archives were checked
        // before (`verify`).
        if ticks % 2 == 0 && !pids.is_empty() {
            for p in crate::winsys::processes().into_iter().filter(|p| pids.contains(&p.pid) && p.exe.starts_with("quicksfv")) {
                if crate::winsys::kill(p.pid) { crate::log!("repack: ended {}", p.exe); }
            }
        }
        if ticks % 10 == 0 {
            done = dir_size(dest).min(total);
            progress(done, total);
        }
        // The drive full while still unpacking: the unpacker fails at its next write and deletes
        // everything it wrote.
        if ticks % 4 == 0 && done < total * 97 / 100 && crate::downloads::free_space(dest).is_some_and(|free| free < FULL) {
            stop(&mut run)?;
            crate::log!("repack: {} stopped, its drive is full", r.name);
            return Err(no_room(dest, room_needed(total, None), crate::downloads::free_space(dest).unwrap_or(0)));
        }
        ticks += 1;
        std::thread::sleep(Duration::from_millis(500));
    }
    crate::log!("repack: installer for {} exited ({})", r.name, run.exit_note());
    // It says it succeeded either way: what's there tells (as on Linux).
    let size = dir_size(dest);
    if size < total / 2 {
        let log_text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).to_lowercase()).unwrap_or_default();
        if log_text.contains("unable to write") || log_text.contains("not enough space") || log_text.contains("disk is full") {
            return Err(no_room(dest, room_needed(total, None), crate::downloads::free_space(dest).unwrap_or(0)));
        }
        return Err(tr!("The repack couldn't be unpacked (see {})", log.display()));
    }
    progress(total, total);
    write_manifest(r, dest, topic)
}

/// The installer as started: ours (in a job), or Windows' after the person accepted its prompt.
#[cfg(windows)]
enum Run { Own(std::process::Child), Admin(crate::winsys::Elevated) }

#[cfg(windows)]
impl Run {
    fn running(&mut self) -> Result<bool, String> {
        match self { Run::Own(c) => c.try_wait().map(|s| s.is_none()).map_err(|e| e.to_string()), Run::Admin(a) => Ok(a.running()) }
    }
    fn exit_note(&mut self) -> String {
        match self { Run::Own(c) => format!("{:?}", c.try_wait().ok().flatten()), Run::Admin(_) => "with administrator rights".into() }
    }
}

/// Why starting the installer failed, for the person: No to Windows' administrator prompt gets its
/// own words.
#[cfg(windows)]
fn start_failure(e: &std::io::Error) -> String {
    if crate::winsys::declined(e) { tr!("The install needs administrator permission; it was declined") } else { tr!("Couldn't start the installer: {e}", e) }
}

/// The arguments as one command line (what ShellExecute takes): those with spaces in quotes, and
/// `/DIR=…`'s value too, as Inno reads it.
#[cfg(windows)]
fn command_line(args: &[String]) -> String {
    args.iter().map(|a| match a.split_once('=') {
        Some((k, v)) if k.starts_with('/') && v.contains(' ') => format!("{k}=\"{v}\""),
        _ if a.contains(' ') => format!("\"{a}\""),
        _ => a.clone(),
    }).collect::<Vec<_>>().join(" ")
}

/// The Visual C++ runtimes the repack brings (its setup's wizards were ended), installed quietly
/// into the game's prefix.
#[cfg(unix)]
fn runtimes(runner: &Path, label: &str, prefix: &Path, dest: &Path) {
    let mut found = Vec::new();
    let mut look = |dir: &Path| for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if (name.starts_with("vc_redist") || name.starts_with("vcredist")) && name.ends_with(".exe") { found.push(e.path()); }
    };
    look(dest);
    for sub in ["_Redist", "_CommonRedist", "Redist", "_redist"] { look(&dest.join(sub)); }
    found.sort();
    found.dedup();
    for exe in found {
        let mut c = Command::new(runner);
        // `/q`: quiet for every year's (2005's answers 2012's `/install /quiet` with an error box).
        c.arg(&exe).arg("/q").env("WINEPREFIX", prefix).env("WINEDEBUG", "-all")
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if label == "Proton" { c.env("GAMEID", "umu-default").env("PROTONPATH", "GE-Proton"); }
        let Ok(mut child) = c.spawn() else { continue };
        let started = Instant::now();
        while child.try_wait().ok().flatten().is_none() {
            if started.elapsed() > Duration::from_secs(300) { let _ = child.kill(); break; }
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = child.wait();
        crate::log!("repack: {} installed", exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    }
}

/// CPU time (in clock ticks, 100 a second) the installer's processes use in one half-second turn
/// to count as working: a fifth of a core.
#[cfg(unix)]
const BUSY_TICKS: u64 = 10;

/// The CPU time a process has used, in clock ticks (user + system).
#[cfg(unix)]
fn cpu_ticks(pid: u32) -> Option<u64> {
    stat_cpu(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// utime + stime from a /proc/<pid>/stat line. The name in brackets can hold spaces and
/// brackets, so the fields are counted after its last ")".
#[cfg(unix)]
fn stat_cpu(stat: &str) -> Option<u64> {
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace().skip(11);
    Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
}

/// A process's name (as /proc has it, at most 15 characters), lower-case.
#[cfg(unix)]
fn comm(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_ascii_lowercase()
}

/// A process's command line, lower-case (Wine's show the Windows one: `c:\windows\system32\cmd.exe /c …`).
#[cfg(unix)]
fn cmdline(pid: u32) -> String {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    String::from_utf8_lossy(&raw).replace('\0', " ").to_lowercase()
}

/// The game's manifest, so the Library lists it and Play starts the right program.
fn write_manifest(r: &Repack, dest: &Path, topic: i64) -> Result<(), String> {
    let mut files = Vec::new();
    collect_programs(dest, "", 0, &mut files);
    let (launch, kind, alternatives) = crate::pcgame::choose(&files, &r.name)
        .ok_or_else(|| tr!("Installed, but no program to start was found in {}", dest.display()))?;
    let m = crate::pcgame::Manifest { version: 1, name: r.name.clone(), topic, launch, kind, alternatives };
    let json = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
    std::fs::write(dest.join(crate::pcgame::MANIFEST), json).map_err(|e| e.to_string())
}

fn collect_programs(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<(String, crate::pcgame::Probe)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() && depth < 4 {
            collect_programs(&entry.path(), &rel, depth + 1, out);
        } else if kind.is_file() && name.to_ascii_lowercase().ends_with(".exe") {
            out.push((rel, crate::pcgame::probe_file(&entry.path())));
        }
    }
}

/// The unpacker's helpers and their libraries, copied where Wine looks for programs started by
/// name (see the module's notes); nothing already there is replaced. Returns what it put there, to
/// take out after.
#[cfg(unix)]
fn place_helpers(prefix: &Path) -> Vec<PathBuf> {
    let temp = prefix.join("drive_c/users/steamuser/AppData/Local/Temp");
    let temp = if temp.is_dir() { temp } else { prefix.join(format!("drive_c/users/{}/AppData/Local/Temp", whoami())) };
    let windows = prefix.join("drive_c/windows");
    let mut placed = Vec::new();
    let Ok(rd) = std::fs::read_dir(&temp) else { return placed };
    for dir in rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        // Its console window at the end: nothing to run (see the module's notes).
        quiet_host_cmd(&dir);
        // The installer's own folder: it holds the unpacker.
        if !dir.join("unarc.dll").is_file() && !dir.join("ISDone.dll").is_file() { continue; }
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for f in files.flatten().map(|e| e.path()) {
            let Some(name) = f.file_name() else { continue };
            let lower = name.to_string_lossy().to_ascii_lowercase();
            if !lower.ends_with(".exe") && !lower.ends_with(".dll") { continue; }
            let to = windows.join(name);
            if !to.exists() && std::fs::copy(&f, &to).is_ok() {
                placed.push(to);
            }
        }
    }
    placed
}

/// FitGirl's `host.cmd`, emptied: it only edits the prefix's hosts file, in a console window.
#[cfg_attr(windows, allow(dead_code))]
fn quiet_host_cmd(dir: &Path) {
    let Ok(files) = std::fs::read_dir(dir) else { return };
    for f in files.flatten().map(|e| e.path()) {
        let named = f.file_name().is_some_and(|n| n.eq_ignore_ascii_case("host.cmd"));
        if named && std::fs::read(&f).is_ok_and(|b| b != QUIET_CMD) && std::fs::write(&f, QUIET_CMD).is_ok() {
            crate::log!("repack: its host.cmd emptied");
        }
    }
}

const QUIET_CMD: &[u8] = b"@exit /b 0\r\n";

#[cfg(unix)]
fn whoami() -> String {
    std::env::var("USER").unwrap_or_else(|_| "steamuser".into())
}

#[cfg(unix)]
fn cleanup(copied: &[PathBuf]) {
    for f in copied { let _ = std::fs::remove_file(f); }
}

/// How far the installer's processes are into each archive: the read position of every open
/// `.bin` of this repack, in processes running in this prefix (and those processes).
#[cfg(unix)]
fn reading(prefix: &Path, r: &Repack) -> (Vec<(PathBuf, u64)>, Vec<u32>) {
    use crate::sys::fs::MetadataExt;
    let want = std::fs::canonicalize(prefix).unwrap_or_else(|_| prefix.to_path_buf());
    // The archives by their file, not their path: inside umu's container paths can read otherwise.
    let bins: HashMap<(u64, u64), &PathBuf> = r.bins.iter()
        .filter_map(|(b, _)| std::fs::metadata(b).ok().map(|m| ((m.dev(), m.ino()), b))).collect();
    let mut out = Vec::new();
    let mut pids = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return (out, pids) };
    for p in procs.flatten() {
        let Ok(pid) = p.file_name().to_string_lossy().parse::<u32>() else { continue };
        let base = p.path();
        let Ok(env) = std::fs::read(base.join("environ")) else { continue };
        if !env.split(|b| *b == 0).any(|v| v.strip_prefix(b"WINEPREFIX=").is_some_and(|v| same_prefix(v, &want))) { continue; }
        pids.push(pid);
        let Ok(fds) = std::fs::read_dir(base.join("fd")) else { continue };
        for fd in fds.flatten() {
            let Ok(meta) = std::fs::metadata(fd.path()) else { continue };
            let Some(target) = bins.get(&(meta.dev(), meta.ino())).map(|b| (*b).clone()) else { continue };
            let pos = std::fs::read_to_string(base.join("fdinfo").join(fd.file_name())).ok()
                .and_then(|t| t.lines().find_map(|l| l.strip_prefix("pos:").map(|v| v.trim().parse::<u64>().ok())).flatten());
            if let Some(pos) = pos { out.push((target, pos)); }
        }
    }
    (out, pids)
}

/// The processes in this prefix (what `reading` finds, without looking at their files).
#[cfg(unix)]
fn prefix_pids(prefix: &Path) -> Vec<u32> {
    let want = std::fs::canonicalize(prefix).unwrap_or_else(|_| prefix.to_path_buf());
    std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|p| {
        let pid = p.file_name().to_string_lossy().parse::<u32>().ok()?;
        let env = std::fs::read(p.path().join("environ")).ok()?;
        env.split(|b| *b == 0).any(|v| v.strip_prefix(b"WINEPREFIX=").is_some_and(|v| same_prefix(v, &want))).then_some(pid)
    }).collect()
}

/// A process's WINEPREFIX is this prefix: umu hands Wine `<prefix>/pfx/` (a link to the prefix
/// itself), with links in the path resolved (/home → /var/home on Fedora Atomic).
#[cfg(unix)]
fn same_prefix(value: &[u8], want: &Path) -> bool {
    let value = String::from_utf8_lossy(value);
    let value = value.trim_end_matches('/');
    let value = value.strip_suffix("/pfx").unwrap_or(value);
    std::fs::canonicalize(value).is_ok_and(|v| v == want) || Path::new(value) == want
}

/// The windows a repack opens after installing, ended: its after-install check (QuickSFV) and
/// Microsoft's DirectX and Visual C++ setups started without options (see the module's notes).
#[cfg(unix)]
fn end_wizards(pids: &[u32]) {
    for pid in pids {
        let name = comm(*pid);
        // FitGirl's host.cmd's console, if it ran before it was emptied.
        let host_cmd = name == "cmd.exe" && cmdline(*pid).contains("host.cmd");
        if host_cmd || ["quicksfv", "dxwebsetup", "dxsetup", "vc_redist", "vcredist"].iter().any(|w| name.starts_with(w)) {
            unsafe { libc::kill(*pid as i32, libc::SIGTERM); }
            crate::log!("repack: ended {name}");
        }
    }
}

/// Mute what the installer's processes play (PulseAudio or PipeWire, through pactl).
#[cfg(unix)]
fn mute(pids: &[u32]) {
    if pids.is_empty() { return; }
    let Ok(out) = Command::new("pactl").env("LC_ALL", "C.UTF-8").args(["-f", "json", "list", "sink-inputs"]).output() else { return };
    let Ok(streams) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return };
    for s in streams.as_array().into_iter().flatten() {
        let pid = s["properties"]["application.process.id"].as_str().and_then(|p| p.parse::<u32>().ok());
        let (Some(index), Some(pid)) = (s["index"].as_u64(), pid) else { continue };
        if pids.contains(&pid) && s["mute"] != serde_json::Value::Bool(true) {
            let _ = Command::new("pactl").args(["set-sink-input-mute", &index.to_string(), "1"]).status();
            crate::log!("repack: its installer's music muted");
        }
    }
}

/// End the installer and everything it started in its prefix.
#[cfg(unix)]
fn stop(runner: &Path, label: &str, prefix: &Path, child: &mut std::process::Child) {
    unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM); }
    let mut kill = Command::new(runner);
    kill.arg("wineserver").arg("-k").env("WINEPREFIX", prefix)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if label == "Proton" { kill.env("GAMEID", "umu-default").env("PROTONPATH", "GE-Proton"); }
    let _ = kill.status();
    let _ = child.kill();
    let _ = child.wait();
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten().map(|e| match e.file_type() {
        Ok(t) if t.is_dir() => dir_size(&e.path()),
        Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
        _ => 0,
    }).sum()
}

// ------------------------------------------------------------------ MD5 (RFC 1321)

/// floor(|sin(i + 1)| x 2^32), RFC 1321's table (worked out for every block, it read 20-30 MB/s).
const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

struct Md5 { state: [u32; 4], buf: Vec<u8>, len: u64 }

impl Md5 {
    fn new() -> Self { Md5 { state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], buf: Vec::with_capacity(64), len: 0 } }

    fn update(&mut self, mut data: &[u8]) {
        self.len += data.len() as u64;
        if !self.buf.is_empty() {
            let take = (64 - self.buf.len()).min(data.len());
            self.buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buf.len() == 64 { let b = std::mem::take(&mut self.buf); self.block(&b); }
        }
        let mut chunks = data.chunks_exact(64);
        for c in &mut chunks { self.block(c); }
        self.buf.extend_from_slice(chunks.remainder());
    }

    fn hex(mut self) -> String {
        let bits = self.len.wrapping_mul(8);
        let mut tail = std::mem::take(&mut self.buf);
        tail.push(0x80);
        while tail.len() % 64 != 56 { tail.push(0); }
        tail.extend_from_slice(&bits.to_le_bytes());
        for c in tail.chunks(64) { self.block(c); }
        self.state.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
    }

    fn block(&mut self, c: &[u8]) {
        const S: [u32; 64] = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];
        let mut m = [0u32; 16];
        for (w, b) in m.iter_mut().zip(c.chunks_exact(4)) { *w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]); }
        let [mut a, mut b, mut cc, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & cc) | (!b & d), i),
                1 => ((d & b) | (!d & cc), (5 * i + 1) % 16),
                2 => (b ^ cc ^ d, (3 * i + 5) % 16),
                _ => (cc ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(MD5_K[i]).wrapping_add(m[g]);
            a = d; d = cc; cc = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        for (s, v) in self.state.iter_mut().zip([a, b, cc, d]) { *s = s.wrapping_add(v); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md5(data: &[u8]) -> String { let mut m = Md5::new(); m.update(data); m.hex() }

    #[test]
    fn md5_matches_the_standard() {
        assert_eq!(md5(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        let long: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let mut split = Md5::new();
        split.update(&long[..37]); split.update(&long[37..500]); split.update(&long[500..]);
        assert_eq!(split.hex(), md5(&long), "fed in pieces, the same");
        assert_eq!(md5(b"The quick brown fox jumps over the lazy dog"), "9e107d9d372bb6826bd81d3542a419d6");
    }

    #[test]
    fn an_installed_game_is_checked_against_the_list_left_in_it() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("FIFA");
        std::fs::create_dir_all(game.join("_Redist")).unwrap();
        std::fs::create_dir_all(game.join("Data/Win32")).unwrap();
        std::fs::write(game.join("Data/Win32/good.big"), b"good").unwrap();
        std::fs::write(game.join("Data/Win32/audio1.big"), b"half").unwrap();
        std::fs::write(game.join("Data/Win32/audio1.big_"), b"ha").unwrap();
        std::fs::write(t.path().join("secret"), b"x").unwrap();
        let (good, other) = (md5(b"good"), md5(b"whole"));
        std::fs::write(game.join("_Redist/fitgirl.md5"), format!("; QuickSFV\r\n{good} *..\\data\\win32\\Good.big\r\n{other} *..\\Data\\Win32\\audio1.big\r\n\
            {other} *..\\Data\\left out.big\r\n{other} *..\\..\\secret\r\n{other} *C:\\secret\r\n")).unwrap();
        let go = AtomicBool::new(false);
        assert_eq!(installed_entries(&game).unwrap().1.len(), 2, "nothing outside the game, nor what isn't there");
        assert_eq!(damaged(&game, &|_, _| {}, &go), [Path::new("Data").join("Win32").join("audio1.big").to_string_lossy()]);
        std::fs::write(game.join("Data/Win32/audio1.big"), b"whole").unwrap();
        assert!(damaged(&game, &|_, _| {}, &go).is_empty());
        std::fs::remove_dir_all(game.join("_Redist")).unwrap();
        assert!(damaged(&game, &|_, _| {}, &go).is_empty(), "no list, nothing to say");
    }

    #[test]
    #[cfg(unix)]
    fn cpu_time_is_read_past_a_name_with_spaces_and_brackets() {
        let stat = "4242 (xtool (x64) .exe) R 1 4242 4242 0 -1 4194304 900 0 0 0 1234 56 0 0 20 0 9 0 777 1000 50";
        assert_eq!(stat_cpu(stat), Some(1290));
        assert_eq!(stat_cpu("garbage"), None);
        let own = cpu_ticks(std::process::id()).expect("this test's own process");
        let start = Instant::now();
        let mut x = 0u64;
        while start.elapsed() < Duration::from_millis(300) { x = x.wrapping_mul(31).wrapping_add(7); }
        std::hint::black_box(x);
        assert!(cpu_ticks(std::process::id()).unwrap() > own, "working shows as CPU time");
    }

    /// On a repack installing now: `REPACK` its folder, `PREFIX` the prefix SwarmPlay gave it.
    #[test]
    #[ignore]
    #[cfg(unix)]
    fn a_running_install_is_seen() {
        let (Ok(dir), Ok(prefix)) = (std::env::var("REPACK"), std::env::var("PREFIX")) else { return };
        let r = find(Path::new(&dir)).unwrap();
        let (open, pids) = reading(Path::new(&prefix), &r);
        eprintln!("processes {pids:?}, reading {open:?}");
        assert!(!pids.is_empty(), "its processes are found");
    }

    #[test]
    fn the_room_needed_is_the_installed_game_and_a_margin() {
        let gib = 1u64 << 30;
        // Resonance: 28 GB of archives, 64.3 GB installed: about 73 GB, far more than its archives.
        let need = room_needed(28 * gib, Some(64 * gib + 3 * gib / 10));
        assert!(need > 70 * gib && need < 75 * gib, "{need}");
        assert!(room_needed(10 * gib, None) >= 20 * gib, "not known: twice its archives");
        assert!(room_needed(10 * gib, Some(gib)) >= 10 * gib, "never less than its archives");
    }

    #[test]
    fn its_host_cmd_is_emptied() {
        let dir = std::env::temp_dir().join(format!("swarmplay-hostcmd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Host.cmd"), b"@echo Applying redirection rules for fake FitGirl sites...").unwrap();
        quiet_host_cmd(&dir);
        assert_eq!(std::fs::read(dir.join("Host.cmd")).unwrap(), QUIET_CMD);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_languages_and_extras_are_left_out_of_a_download() {
        assert!(!left_out_by_default("God of War [FitGirl Repack]/fg-01.bin", true));
        assert!(!left_out_by_default("x/fg-selective-english.bin", false));
        assert!(!left_out_by_default("x/fg-selective-brazilian.bin", true));
        assert!(left_out_by_default("x/fg-selective-brazilian.bin", false));
        assert!(left_out_by_default("x/fg-selective-russian.bin", true));
        assert!(left_out_by_default("x/fg-optional-bonus-ost.bin", true));
        assert!(!left_out_by_default("x/setup.exe", true));
    }

    #[test]
    fn names_come_from_the_folder() {
        assert_eq!(repack_name("God of War [FitGirl Repack]"), ("God of War".into(), "FitGirl".into()));
        assert_eq!(repack_name("Elden.Ring-DODI").0, "Elden Ring");
        assert_eq!(repack_name("Hades [DODI Repack]"), ("Hades".into(), "DODI".into()));
        assert_eq!(repack_name("Some Game").1, "");
    }

    #[test]
    #[cfg(windows)]
    fn an_installer_that_asks_for_administrator_rights_is_started_through_windows_prompt() {
        let asks = std::io::Error::from_raw_os_error(740);
        assert!(crate::winsys::needs_admin(&asks), "740 is the one that goes on to the runas start");
        assert!(!crate::winsys::declined(&asks));
        for other in [2, 5, 193, 1223] { assert!(!crate::winsys::needs_admin(&std::io::Error::from_raw_os_error(other))); }
        // The same arguments, as one line: Inno reads /DIR="…" with its quotes around the value.
        let args = ["/VERYSILENT".to_string(), r"/DIR=C:\My Games\Hades".into(), r"/LOG=C:\logs\a.log".into()];
        assert_eq!(command_line(&args), r#"/VERYSILENT /DIR="C:\My Games\Hades" /LOG=C:\logs\a.log"#);
    }

    #[test]
    #[cfg(windows)]
    fn saying_no_to_the_administrator_prompt_is_said_plainly() {
        let no = std::io::Error::from_raw_os_error(1223);
        assert!(crate::winsys::declined(&no));
        assert_eq!(start_failure(&no), "The install needs administrator permission; it was declined");
        assert!(start_failure(&std::io::Error::from_raw_os_error(2)).starts_with("Couldn't start the installer"));
    }

    #[test]
    fn a_repack_in_a_download_folder_is_named_by_the_download() {
        let key = "0123456789abcdef0123456789abcdef01234567";
        let repack = |dir: &str| Repack { dir: PathBuf::from(dir), setup: PathBuf::new(), name: repack_name(dir.rsplit('/').next().unwrap()).0,
            maker: String::new(), bins: vec![], md5: None, languages: vec![] };
        let title = |k: &str| (k == key).then(|| "Hades [FitGirl Repack]".to_string());
        let mut own = repack(&format!("/games/torrent-{key}"));
        name_from_download(&mut own, title);
        assert_eq!((own.name.as_str(), own.maker.as_str()), ("Hades", "FitGirl"));
        let mut inside = repack(&format!("/games/torrent-{key}/Some.Folder"));
        name_from_download(&mut inside, title);
        assert_eq!(inside.name, "Hades");
        // No record of the download (deleted) or not a download's folder: the folder's name, as before.
        let mut gone = repack(&format!("/games/torrent-{key}"));
        let before = gone.name.clone();
        name_from_download(&mut gone, |_| None);
        assert_eq!(gone.name, before);
        let mut plain = repack("/games/Celeste [FitGirl Repack]");
        name_from_download(&mut plain, |_| Some("x".into()));
        assert_eq!(plain.name, "Celeste");
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_with_an_inno_installer_and_archives_is_a_repack() {
        let dir = std::env::temp_dir().join(format!("swarmplay-repack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = dir.join("Celeste [FitGirl Repack]");
        std::fs::create_dir_all(r.join("MD5")).unwrap();
        let mut setup = vec![0u8; 4096];
        setup.extend_from_slice(b"Inno Setup Setup Data (5.5.0) (u)");
        std::fs::write(r.join("setup.exe"), &setup).unwrap();
        std::fs::write(r.join("fg-01.bin"), vec![1u8; 17 << 20]).unwrap();
        std::fs::write(r.join("fg-selective-brazilian.bin"), b"pt").unwrap();
        std::fs::write(r.join("MD5/fitgirl-bins.md5"), format!("; comment\r\n{} *..\\fg-selective-brazilian.bin\r\n0123456789abcdef0123456789abcdef *..\\fg-selective-english.bin\r\n", md5(b"pt"))).unwrap();
        std::fs::create_dir_all(dir.join("Not a repack")).unwrap();
        std::fs::write(dir.join("Not a repack/setup.exe"), b"MZ plain").unwrap();
        let found = scan(&[dir.clone()]);
        assert_eq!(found.len(), 1, "{found:?}");
        let rp = &found[0];
        assert_eq!(rp.name, "Celeste");
        assert!(rp.brazilian() && rp.md5.is_some());
        let entries = md5_entries(rp.md5.as_ref().unwrap(), &rp.dir);
        assert_eq!(entries.len(), 1, "a selective file not downloaded isn't missing");
        assert!(verify(rp, &|_, _| {}, &AtomicBool::new(false)).is_ok());
        std::fs::write(r.join("fg-selective-brazilian.bin"), b"PT").unwrap();
        assert!(verify(rp, &|_, _| {}, &AtomicBool::new(false)).unwrap_err().contains("fg-selective-brazilian.bin"));
        // Its installer's processes, as umu runs them: WINEPREFIX=<prefix>/pfx/.
        std::fs::create_dir_all(dir.join("prefix")).unwrap();
        crate::sys::fs::symlink(".", dir.join("prefix/pfx")).unwrap();
        let want = std::fs::canonicalize(dir.join("prefix")).unwrap();
        assert!(same_prefix(format!("{}/pfx/", dir.join("prefix").display()).as_bytes(), &want));
        assert!(same_prefix(dir.join("prefix").to_string_lossy().as_bytes(), &want));
        assert!(!same_prefix(dir.join("other").to_string_lossy().as_bytes(), &want));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

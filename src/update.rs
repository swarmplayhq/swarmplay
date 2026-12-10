//! SwarmPlay self-update from its own GitHub releases.
//!
//! The launcher checks at start and every 6 hours. A newer release is downloaded in the
//! background, verified (SHA-256 from GitHub), test-run, and swapped in place of the running
//! binary (Linux keeps the running program alive until it exits; Windows lets the running one be
//! renamed aside, never replaced, so it moves to `swarmplay.old.exe` and is deleted on the next
//! start). The new version then starts on the next launch, or right away with **Restart now**
//! (never while a game is running).

#[cfg(unix)]
use crate::sys::libc;
use crate::app::*;
use crate::util::{http_json, now_secs};
#[cfg(unix)]
use crate::sys::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// SwarmPlay's repo: its releases (self-update) and its game catalog (the `catalog` branch).
/// `SWARMPLAY_UPDATE_REPO` overrides where updates come from.
pub const REPO: &str = "swarmplayhq/swarmplay";
#[cfg(unix)]
const ASSET: &str = "swarmplay-linux-x86_64.tar.gz";
#[cfg(windows)]
const ASSET: &str = "swarmplay-windows-x86_64.zip";
/// The program's own file name in an install folder.
#[cfg(windows)]
const EXE: &str = "swarmplay.exe";
/// A replaced SwarmPlay.exe, still running while it waits for the restart (Windows doesn't let a
/// running program's file be deleted or overwritten, only renamed): `swarmplay.old*.exe`.
#[cfg(windows)]
const OLD: &str = "swarmplay.old";
/// Windows has no exec: a restart starts the new SwarmPlay first, then this one ends. The new one
/// waits for this process (its id here) to be gone, or it would find this one still answering as
/// the running SwarmPlay and hand itself over to it.
pub const REPLACES_ENV: &str = "SWARMPLAY_REPLACES";
/// How often a running SwarmPlay asks for a new version (GitHub allows 60 asks an hour).
const CHECK_INTERVAL: f64 = 30.0 * 60.0;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Version of the running binary. `SWARMPLAY_PRETEND_VERSION` exists for testing updates.
/// The menu icon install.sh puts in place.
/// The menu icon's name (the same as util::APP_NAME, the data folders').
pub const ICON_NAME: &str = "swarmplay";
#[cfg(unix)]
pub const ICON: &[u8] = include_bytes!("../assets/swarmplay.svg");

/// Put the current menu icon in place of an older one. Automatic updates replace only the
/// binary, so without this an updated launcher keeps the icon of the version first installed.
/// Only an icon that install.sh put in the user's data folder is touched.
#[cfg(unix)]
pub fn refresh_menu_icon() {

    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::util::expand_home("~/.local/share"));
    let hicolor = data.join("icons").join("hicolor");
    let path = hicolor.join("scalable").join("apps").join(format!("{ICON_NAME}.svg"));
    match std::fs::read(&path) {
        Ok(old) if old != ICON => {}
        _ => return,
    }
    if let Err(e) = crate::util::atomic_write(&path, ICON) {
        crate::log!("menu icon update failed: {e}");
        return;
    }
    crate::log!("menu icon updated");
    // Desktops read icons through GTK's cache for that folder; rebuild it so the new one shows.
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-q", "-f", "-t"])
        .arg(&hicolor)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

pub fn current_version() -> String {
    std::env::var("SWARMPLAY_PRETEND_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

fn parse(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse(candidate) > parse(current)
}

pub fn latest_release() -> Result<Release, String> {
    let repo = std::env::var("SWARMPLAY_UPDATE_REPO").unwrap_or_else(|_| REPO.to_string());
    match release_from_api(&repo) {
        // GitHub's API answers 60 asks an hour from one address (a shared network, the emulators'
        // checks and the catalog's count too); its release page isn't limited that way.
        Err(e) if e.starts_with("HTTP 403") || e.starts_with("HTTP 429") => {
            crate::log!("launcher update check: the API said {e}, asking the release page");
            release_from_page(&repo)
        }
        r => r,
    }
}

/// A SHA-256 as hex: what every update is checked against before it's run.
fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What a release without a build for this system says.
fn no_build() -> String {
    #[cfg(unix)]
    return tr::tr!("this release has no Linux build yet");
    #[cfg(windows)]
    return tr::tr!("this release has no Windows build yet");
}

/// The latest release from its page: /releases/latest leads to /releases/tag/<tag>, and the build
/// and its checksum are at fixed addresses under that tag.
fn release_from_page(repo: &str) -> Result<Release, String> {
    let landed = crate::util::http_final_url(&format!("https://github.com/{repo}/releases/latest"))?;
    let tag = tag_of(&landed).ok_or_else(|| tr::tr!("no releases found"))?;
    let url = format!("https://github.com/{repo}/releases/download/{tag}/{ASSET}");
    let sum = crate::util::http_get(&format!("{url}.sha256")).map_err(|_| no_build())?;
    let sha256 = String::from_utf8_lossy(&sum).split_whitespace().next().unwrap_or("").to_string();
    if !is_sha256(&sha256) {
        return Err(no_build());
    }
    // The size comes with the download itself.
    Ok(Release { version: tag.trim_start_matches('v').to_string(), url, size: 0, sha256 })
}

/// "…/releases/tag/v1.35.1" → "v1.35.1".
fn tag_of(url: &str) -> Option<String> {
    let (_, tag) = url.split_once("/releases/tag/")?;
    let tag = tag.split(['?', '#']).next()?;
    (!tag.is_empty() && !tag.contains('/')).then(|| tag.to_string())
}

fn release_from_api(repo: &str) -> Result<Release, String> {
    let v = http_json(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    release_from_json(&v, &crate::util::http_get)
}

/// This system's build in a release as the API describes it (`get` fetches an older release's
/// separate checksum file).
fn release_from_json(v: &serde_json::Value, get: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Release, String> {
    let tag = v["tag_name"].as_str().ok_or_else(|| tr::tr!("no releases found"))?;
    let assets = v["assets"].as_array().cloned().unwrap_or_default();
    let asset = assets.iter().find(|a| a["name"] == ASSET).ok_or_else(no_build)?;
    let mut sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or("").to_string();
    if sha256.is_empty() {
        // Older releases: a separate .sha256 file.
        if let Some(u) = assets.iter().find(|a| a["name"] == format!("{ASSET}.sha256")).and_then(|a| a["browser_download_url"].as_str()) {
            if let Ok(b) = get(u) {
                sha256 = String::from_utf8_lossy(&b).split_whitespace().next().unwrap_or("").to_string();
            }
        }
    }
    // No checksum, no update: the download would go unchecked and then be run.
    if !is_sha256(&sha256) {
        return Err(no_build());
    }
    Ok(Release {
        version: tag.trim_start_matches('v').to_string(),
        url: asset["browser_download_url"].as_str().unwrap_or("").to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256,
    })
}

/// The installed binary, if the launcher may replace it itself.
pub fn replaceable_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Replaced already by an update waiting for a restart: Linux names it "… (deleted)", the
    // path is still where the newer one goes.
    let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)")).canonicalize().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let exe = installed_name(&plain(&exe));
    if exe.components().any(|c| c.as_os_str() == "target") && exe.parent().is_some_and(|p| p.ends_with("release") || p.ends_with("debug")) {
        return Err(tr::tr!("running from a source build (update with git pull + ./install.sh)"));
    }
    let dir = exe.parent().ok_or_else(|| tr::tr!("no install folder"))?;
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
        if unsafe { libc::access(c.as_ptr(), libc::W_OK) } != 0 {
            return Err(tr::tr!("{} is not writable (installed system-wide? re-run the install command with sudo)", dir.display()));
        }
    }
    // Windows' access() only reads a folder's read-only flag, which says nothing about whether this
    // user may write there (Program Files): try it.
    #[cfg(windows)]
    if !writable(dir) {
        return Err(tr::tr!("{} is not writable (move the SwarmPlay folder to one of yours, such as %LOCALAPPDATA%\\Programs\\SwarmPlay)", dir.display()));
    }
    Ok(exe)
}

/// The new binary must run here and report the expected version.
fn check_runs(bin: &Path, version: &str) -> Result<(), String> {
    let out = Command::new(bin).arg("--version").env_remove("SWARMPLAY_PRETEND_VERSION").output();
    let reported = out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !reported.ends_with(version) {
        return Err(tr::tr!("the new version does not run on this system ({})", if reported.is_empty() { tr::tr!("no output") } else { reported }));
    }
    Ok(())
}

/// A path without Windows' `\\?\` prefix (canonicalize adds it) when it's an ordinary drive path:
/// what the user reads, and what a restart starts.
#[cfg(windows)]
fn plain(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') && rest.as_bytes().get(2) == Some(&b'\\') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Where the install's program is: a SwarmPlay replaced by an update runs on as `swarmplay.old*.exe`
/// until it restarts, and the new one is `swarmplay.exe` next to it.
#[cfg(windows)]
fn installed_name(exe: &Path) -> PathBuf {
    let replaced = exe.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(OLD));
    match exe.parent() {
        Some(dir) if replaced => dir.join(EXE),
        _ => exe.to_path_buf(),
    }
}

#[cfg(windows)]
fn writable(dir: &Path) -> bool {
    let probe = dir.join(".swarmplay-write-test");
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => std::fs::remove_file(&probe).is_ok(),
        // Left over from a run that ended mid-check: the folder took it, so it's writable.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => std::fs::remove_file(&probe).is_ok(),
        Err(_) => false,
    }
}

/// Rename without ever replacing what's at `to` (std's rename replaces). A new .exe is often held
/// for a moment by an antivirus scan (Defender opens it as soon as it's written): such a refusal is
/// tried again, for up to about 2 s.
#[cfg(windows)]
fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (f, t) = (wide(from), wide(to));
    let mut tries = 0;
    loop {
        // SAFETY: both are NUL-terminated UTF-16 strings that outlive the call; flags 0 = no replace, same volume.
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(f.as_ptr(), t.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        tries += 1;
        if tries >= 10 || !matches!(e.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION)) {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The first `swarmplay.old*.exe` name free in `dir` (one may still be running from an update
/// installed earlier without a restart in between).
#[cfg(windows)]
fn aside_name(dir: &Path) -> PathBuf {
    (1..).map(|n| dir.join(if n == 1 { format!("{OLD}.exe") } else { format!("{OLD}-{n}.exe") })).find(|p| !p.exists()).unwrap()
}

/// Put `new_bin` in place of the install's `exe`, which may be running: the running one is renamed
/// aside (Windows allows that, not deleting or overwriting it), the new one moved in, and the
/// old one put back if that fails, so the install always has a program. `mv` is the rename (tests
/// make it fail).
#[cfg(windows)]
fn put_in_place(new_bin: &Path, exe: &Path, mv: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), String> {
    let dir = exe.parent().ok_or_else(|| tr::tr!("no install folder"))?;
    // Kept for a manual rollback, as on Linux (swarmplay.previous).
    let _ = std::fs::copy(exe, dir.join("swarmplay.previous.exe"));
    let staged = dir.join(".swarmplay.new.exe");
    let _ = std::fs::remove_file(&staged);
    mv(new_bin, &staged).map_err(|e| e.to_string())?;
    let aside = aside_name(dir);
    if let Err(e) = mv(exe, &aside) {
        let _ = std::fs::remove_file(&staged);
        return Err(e.to_string());
    }
    if let Err(e) = mv(&staged, exe) {
        let _ = std::fs::remove_file(&staged);
        if let Err(back) = mv(&aside, exe) {
            // The install must keep a program: the copy kept for a rollback, then.
            let copied = std::fs::copy(dir.join("swarmplay.previous.exe"), exe);
            crate::log!("update: couldn't move the new version in ({e}) nor the old one back ({back}); copied swarmplay.previous.exe in: {copied:?}");
            return Err(match copied {
                Ok(_) => tr::tr!("{e}; the previous version was put back from swarmplay.previous.exe", e),
                Err(_) => tr::tr!("{e}; SwarmPlay is now {old}: rename it to swarmplay.exe", e, old = aside.display()),
            });
        }
        crate::log!("update: couldn't move the new version in ({e}); the old one is back");
        return Err(e.to_string());
    }
    Ok(())
}

/// Windows: the new swarmplay.exe out of the verified zip, test-run, then in place of this one.
/// Only that one file is taken out, written to a name chosen here: an entry's own path is never
/// used, so nothing in the archive can land anywhere else.
#[cfg(windows)]
fn swap_in(archive: &Path, exe: &Path, work: &Path, version: &str) -> Result<(), String> {
    let new_bin = work.join(EXE);
    crate::shad::unzip_one(archive, &format!("/{EXE}"), &new_bin).map_err(|e| {
        crate::log!("update: {e}");
        tr::tr!("could not unpack the update")
    })?;
    check_runs(&new_bin, version)?;
    put_in_place(&new_bin, exe, &move_no_replace)
}

/// Windows: delete the `swarmplay.old*.exe` an update left running until the restart (one still
/// running can't be deleted; it's tried again next time).
#[cfg(windows)]
pub fn remove_replaced(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with(OLD) && name.ends_with(".exe") && std::fs::remove_file(e.path()).is_ok() {
            crate::log!("removed {name}, left by the last update");
        }
    }
}

/// What a start does in the background once it's up: the menu icon on Linux, the program an
/// update replaced on Windows.
pub fn after_start() {
    #[cfg(unix)]
    refresh_menu_icon();
    #[cfg(windows)]
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        remove_replaced(&dir);
    }
}

/// What a restart passes in REPLACES_ENV: this process's id and when it started (Windows reuses
/// ids, so the id alone could name some other program by the time the new one reads it).
#[cfg(windows)]
fn replaces_value() -> String {
    // SAFETY: the current-process pseudo-handle needs no closing.
    let started = unsafe { started(windows_sys::Win32::System::Threading::GetCurrentProcess()) };
    format!("{}:{started}", std::process::id())
}

/// When the process behind `h` started (100 ns steps since 1601), 0 when Windows won't say.
#[cfg(windows)]
unsafe fn started(h: windows_sys::Win32::Foundation::HANDLE) -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    if windows_sys::Win32::System::Threading::GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) == 0 { return 0; }
    ((start.dwHighDateTime as u64) << 32) | start.dwLowDateTime as u64
}

/// A start that is a restart into a new version (Windows): wait, at most 15 s, for the SwarmPlay
/// that started it to end, so this one doesn't find it still running and hand itself over to it.
/// Only that very process is waited for: the same id and the same start time.
pub fn wait_for_previous() {
    let Ok(value) = std::env::var(REPLACES_ENV) else { return };
    // Not passed on to games and helpers this one starts.
    std::env::remove_var(REPLACES_ENV);
    let Some((pid, when)) = value.split_once(':').and_then(|(p, t)| Some((p.parse::<u32>().ok()?, t.parse::<u64>().ok()?))) else { return };
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
        // SAFETY: a handle opened here, checked, waited on and closed here; a null one (gone
        // already) isn't touched. The start time is read from the same handle that's waited on.
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !h.is_null() {
                if when != 0 && started(h) == when {
                    WaitForSingleObject(h, 15_000);
                }
                CloseHandle(h);
            }
        }
    }
    #[cfg(unix)]
    let _ = (pid, when);
}

/// Download, verify, test and swap in the new binary. Returns the installed version.
pub fn install(rel: &Release, exe: &Path, progress: &dyn Fn(String, f32)) -> Result<(), String> {
    // download_file checks only a checksum it's given: never install what nothing vouches for.
    if !is_sha256(&rel.sha256) {
        return Err(tr::tr!("this update has no checksum to check it with"));
    }
    let dir = exe.parent().ok_or_else(|| tr::tr!("no install folder"))?;
    // Work next to the binary so the final rename stays on one filesystem.
    let work = dir.join(".swarmplay-update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let cleanup = || {
        let _ = std::fs::remove_dir_all(&work);
    };
    let archive = work.join(ASSET);
    let last = std::cell::Cell::new(101u64);
    let res = crate::kyty::download_file(&rel.url, rel.size, &rel.sha256, &archive, &|done, total| {
        let pct = if total > 0 { done * 100 / total } else { 0 };
        if pct != last.get() {
            last.set(pct);
            progress(tr::tr!("Downloading SwarmPlay {} · {}%", rel.version, pct), pct as f32 / 100.0);
        }
    });
    if let Err(e) = res {
        cleanup();
        return Err(e);
    }
    progress(tr::tr!("Installing SwarmPlay {}…", rel.version), 1.0);
    #[cfg(unix)]
    {
        let ok = Command::new("tar").arg("-xzf").arg(&archive).arg("-C").arg(&work).status().is_ok_and(|s| s.success());
        let new_bin = work.join("swarmplay-linux-x86_64").join("swarmplay");
        if !ok || !new_bin.is_file() {
            cleanup();
            return Err(tr::tr!("could not unpack the update"));
        }
        if let Err(e) = check_runs(&new_bin, &rel.version) {
            cleanup();
            return Err(e);
        }
        let _ = std::fs::set_permissions(&new_bin, std::fs::Permissions::from_mode(0o755));
        // Keep the old binary for a manual rollback, then swap atomically.
        let _ = std::fs::copy(exe, dir.join("swarmplay.previous"));
        // The copy updates kept under the old name, before SwarmPlay's own.
        let _ = std::fs::remove_file(dir.join("azrak.previous"));
        let staged = dir.join(".swarmplay.new");
        std::fs::rename(&new_bin, &staged).map_err(|e| e.to_string())?;
        let r = std::fs::rename(&staged, exe).map_err(|e| e.to_string());
        cleanup();
        r?;
    }
    #[cfg(windows)]
    {
        let r = swap_in(&archive, exe, &work, &rel.version);
        cleanup();
        r?;
    }
    crate::log!("SwarmPlay updated to {}", rel.version);
    Ok(())
}

// ---------------------------------------------------------------------------- in the app

/// The downloads going on when SwarmPlay restarted itself, for the new one to go on with.
const RESUME_ENV: &str = "SWARMPLAY_RESUME_DOWNLOADS";

#[derive(Default)]
pub struct AppUpdate {
    pub latest: Option<Release>,
    pub checking: bool,
    pub busy: bool,
    pub progress: String,
    pub error: String,
    /// Installed on disk, waiting for a restart.
    pub installed: Option<String>,
    pub last_check: f64,
    /// The version a notification already told about (once per version).
    pub told: String,
    /// How far the download is (0–1), for the top bar's button.
    pub fraction: f32,
    /// The top bar's button as last opened ("kind version"): it opens again only for news.
    pub shown: String,
    /// Bumped each time it opens: a close timer from an older opening leaves it alone.
    pub open_seq: u64,
}

/// How long the top bar's button stays open to say what's new, as a phone's island does.
pub const ISLAND_OPEN: Duration = Duration::from_millis(4200);

fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

impl App {
    pub fn app_update_start(&mut self) {
        self.app_update_check(false);
        let t = slint::Timer::default();
        t.start(slint::TimerMode::Repeated, Duration::from_secs(5 * 60), || {
            with_app(|app| {
                if now_secs() - app.upd.last_check > CHECK_INTERVAL {
                    app.app_update_check(false);
                }
            })
        });
        std::mem::forget(t);
    }

    /// Updates wants you: an update is ready, or installed and waiting for a restart. Shown as a
    /// dot on the top bar's gear and beside Updates in Settings until it's done.
    pub fn updates_need_you(&self) -> bool {
        self.upd.installed.is_some() || self.app_update_available() || self.kyty_update_available()
    }

    pub fn app_update_available(&self) -> bool {
        self.upd.installed.is_none() && self.upd.latest.as_ref().is_some_and(|r| is_newer(&r.version, &current_version()))
    }

    /// One newer still than the update installed and waiting for a restart: it's got the same
    /// way (the restart then goes straight into it).
    fn newer_than_installed(&self, rel: &Release) -> bool {
        self.upd.installed.as_ref().is_some_and(|v| is_newer(&rel.version, v))
    }

    pub fn app_update_check(&mut self, manual: bool) {
        if self.upd.checking || self.upd.busy {
            return;
        }
        self.upd.checking = true;
        self.upd.error.clear();
        self.kyty_refresh_settings();
        std::thread::spawn(move || {
            let res = latest_release();
            post(move |app| {
                app.upd.checking = false;
                app.upd.last_check = now_secs();
                match res {
                    Ok(rel) => {
                        app.upd.latest = Some(rel.clone());
                        // Said once, wherever you are: a new SwarmPlay is out.
                        if app.app_update_available() && app.upd.told != rel.version {
                            app.upd.told = rel.version.clone();
                            let auto = app.cfg.lock().unwrap().app_auto_update;
                            let sub = if auto { tr::tr!("Downloading it now") } else { tr::tr!("Settings → System to get it") };
                            app.notify(crate::toast::Cat::Updates, crate::toast::INFO, "download", &tr::tr!("SwarmPlay {} is out", rel.version), &sub,
                                crate::toast::Action::Settings("SYSTEM".into()), "app-update", false);
                        }
                        // Otherwise Settings says it: "Update to …" on the row and "1 ready"
                        // beside Updates, or "Up to date".
                        if (app.app_update_available() || app.newer_than_installed(&rel)) && (manual || app.cfg.lock().unwrap().app_auto_update) {
                            app.app_update_install(rel);
                        }
                    }
                    Err(e) => {
                        crate::log!("launcher update check failed: {e}");
                        // A background check that fails (offline) stays in the log; Settings
                        // shows errors only for a check you asked for.
                        if manual {
                            app.upd.error = tr::tr!("Update check failed: {e}", e);
                        }
                    }
                }
                app.kyty_refresh_settings();
            });
        });
    }

    pub fn app_update_install(&mut self, rel: Release) {
        if self.upd.busy {
            return;
        }
        let exe = match replaceable_exe() {
            Ok(p) => p,
            Err(e) => {
                crate::log!("launcher update {} available, not installed: {e}", rel.version);
                self.upd.error = tr::tr!("Can't update automatically: {e}", e);
                self.kyty_refresh_settings();
                return;
            }
        };
        self.upd.busy = true;
        self.upd.error.clear();
        self.kyty_refresh_settings();
        std::thread::spawn(move || {
            let last = std::sync::Mutex::new(String::new());
            let res = install(&rel, &exe, &|p, f| {
                let mut l = last.lock().unwrap();
                if *l != p {
                    *l = p.clone();
                    post(move |app| {
                        app.upd.progress = p.clone();
                        app.upd.fraction = f;
                        if !app.boot.active {
                            app.set_status(&p, true);
                        }
                        app.kyty_refresh_settings();
                    });
                }
            });
            post(move |app| {
                app.upd.busy = false;
                app.upd.fraction = 0.0;
                app.upd.progress.clear();
                app.set_status("", false);
                match res {
                    Ok(()) => {
                        app.upd.installed = Some(rel.version.clone());
                        app.notify(crate::toast::Cat::Updates, crate::toast::DONE, "check", &tr::tr!("SwarmPlay {} is ready", rel.version), &tr::tr!("Restart SwarmPlay to finish"),
                            crate::toast::Action::Restart, "app-update", true);
                        crate::log!("launcher update {} installed", rel.version);
                    }
                    Err(e) => {
                        crate::log!("launcher update failed: {e}");
                        app.upd.error = tr::tr!("Update failed: {e}", e);
                    }
                }
                app.kyty_refresh_settings();
            });
        });
    }

    /// The top bar's update button, left of Search (ui/app.slint's `upd-*`): 0 none, 1 a new
    /// version is out (press: get it), 2 getting it, 3 ready (press: restart into it). When there's
    /// news it opens leftwards to say it, then closes back to its icon. Called every tick.
    pub fn push_update(&mut self) {
        let latest = self.upd.latest.as_ref().map(|r| r.version.clone()).unwrap_or_default();
        let (kind, version) = match &self.upd.installed {
            _ if self.upd.busy => (2, latest),
            Some(v) => (3, v.clone()),
            None if self.app_update_available() => (1, latest),
            None => (0, String::new()),
        };
        let text = match kind {
            1 => tr::tr!("SwarmPlay {} is out", version),
            2 => tr::tr!("Updating to {} · {}%", version, (self.upd.fraction * 100.0).round() as u32),
            3 => tr::tr!("SwarmPlay {} is ready · restart", version),
            _ => String::new(),
        };
        let ui = self.ui();
        ui.st().set_upd_kind(kind);
        ui.st().set_upd_text(text.into());
        ui.st().set_upd_ring(crate::download_ui::ring_path(self.upd.fraction).into());
        // Gone (nothing newer after all) while chosen: Search takes the focus.
        if kind == 0 && self.zone == Z_TOP && self.idx == 7 { self.set_focus(Z_TOP, 5); }
        // News is said where it's seen: not under the start screen or a page over the bar (it
        // waits for them to go).
        let key = format!("{kind} {version}");
        // One island says one thing at a time: the downloads' news first, then this.
        if kind == 0 || key == self.upd.shown || self.boot.active || self.overlay != Overlay::None || ui.st().get_ring_open() { return; }
        self.upd.shown = key;
        self.upd.open_seq += 1;
        let seq = self.upd.open_seq;
        ui.st().set_upd_open(true);
        slint::Timer::single_shot(ISLAND_OPEN, move || with_app(move |app| {
            if app.upd.open_seq == seq { app.ui().st().set_upd_open(false); }
        }));
    }

    /// The top bar's update button pressed: get the new version, or restart into it.
    pub fn update_pressed(&mut self) {
        match (&self.upd.installed, self.upd.latest.clone()) {
            (Some(_), _) if !self.live.is_empty() => {
                self.toast(&tr::tr!("Finish your game first"), &tr::tr!("SwarmPlay restarts into the new version once no game is running"), "alert", crate::toast::FAILED);
            }
            (Some(_), _) => self.power_ask(crate::os::power::Power::App),
            (None, Some(rel)) if !self.upd.busy && self.app_update_available() => {
                crate::audio::play(crate::audio::Sound::Select);
                self.app_update_install(rel);
            }
            // Getting it already: Settings → System shows how it goes.
            _ => {
                self.open_settings();
                if let Some(i) = self.settings_section_of("SYSTEM") {
                    self.set_settings_root(false);
                    self.focus_settings_nav(i);
                }
            }
        }
        self.push_update();
    }

    /// Downloads the previous one was getting when it restarted into this one: on again.
    pub fn resume_after_restart(&self) {
        let Ok(keys) = std::env::var(RESUME_ENV) else { return };
        for key in keys.split(',').filter(|k| !k.is_empty()) {
            match self.downloads.action(key, "resume") {
                Ok(()) => crate::log!("download {key} goes on after the restart"),
                Err(e) => crate::log!("couldn't resume {key} after the restart: {e}"),
            }
        }
    }

    /// Start the new version in place of this one (keeps the same window position/flags).
    pub fn app_restart(&mut self) {
        if !self.live.is_empty() {
            self.note_setting(crate::settings::SId::AppUpdate, &tr::tr!("Finish your game first: the launcher can restart once no game is running"), 2);
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        // current_exe() of a replaced binary reads "…/swarmplay (deleted)": use the path itself.
        let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)"));
        // Windows: this one may be running as swarmplay.old*.exe, renamed aside by the update.
        #[cfg(windows)]
        let exe = installed_name(&exe);
        // Drop --monitor: after a display change the saved setting must win. Drop --background
        // too: a SwarmPlay started with the computer and restarted from its screen comes back on it.
        let mut args: Vec<String> = Vec::new();
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            if a == "--monitor" {
                it.next();
            } else if a == "--background" {
                continue;
            } else {
                args.push(a);
            }
        }
        crate::log!("restarting into the new version");
        // Downloads going on now go on in the new one (a launcher opened anew leaves them paused).
        let going: Vec<String> = self.downloads.snapshot().into_iter().filter(|j| j.state.active()).map(|j| j.key).collect();
        self.installer.shutdown();
        self.downloads.shutdown();
        use crate::sys::process::CommandExt;
        let mut command = Command::new(&exe);
        command.args(&args).env_remove("SWARMPLAY_PRETEND_VERSION").env_remove(RESUME_ENV);
        if !going.is_empty() { command.env(RESUME_ENV, going.join(",")); }
        // Windows starts the new one before this one ends (no exec): it waits for this process.
        #[cfg(windows)]
        command.env(REPLACES_ENV, replaces_value());
        let err = command.exec();
        let (seed, vpn, upload, bases) = { let c = self.cfg.lock().unwrap(); (c.seed_after_download, c.download_vpn(), c.upload_limit_mb, crate::storage::download_bases(&c)) };
        self.downloads = crate::downloads::Manager::load(seed, vpn, upload, &bases);
        self.installer = crate::installer::Manager::load();
        self.push_downloads();
        self.note_setting(crate::settings::SId::AppUpdate, &tr::tr!("Couldn't restart: {err}", err), 2);
        // Moving to another display restarts too: said where that was pressed.
        // (The note's words up to the display's name, in the language they were written in.)
        let moving = tr::tr!("Moving to {label}: the launcher restarts there", label = '\u{1}');
        let moving = moving.split('\u{1}').next().unwrap_or_default().to_string();
        if self.setting_notes.get(&crate::settings::SId::Display).is_some_and(|(note, _, _)| note.starts_with(&moving)) {
            self.note_setting(crate::settings::SId::Display, &tr::tr!("Couldn't restart: {err}", err), 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On the network: `cargo test -- --ignored release_page`.
    #[test]
    #[ignore]
    fn the_release_page_gives_a_whole_release() {
        let r = release_from_page(REPO).unwrap();
        assert!(is_newer(&r.version, "1.0.0") && r.sha256.len() == 64 && r.url.ends_with(ASSET), "{r:?}");
        let latest = latest_release().unwrap();
        assert_eq!(latest.version, r.version);
    }

    #[test]
    fn the_release_page_says_its_tag() {
        assert_eq!(tag_of("https://github.com/swarmplayhq/swarmplay/releases/tag/v1.35.1").as_deref(), Some("v1.35.1"));
        assert_eq!(tag_of("https://github.com/o/r/releases/tag/v2.0.0?x=1").as_deref(), Some("v2.0.0"));
        assert_eq!(tag_of("https://github.com/o/r/releases"), None, "no release yet: the list, not a tag");
    }
    #[test]
    fn versions() {
        assert!(is_newer("1.2.0", "1.1.9"));
        assert!(is_newer("v1.10.0", "1.9.3"));
        assert!(!is_newer("1.2.0", "1.2.0"));
        assert!(!is_newer("1.1.0", "1.2.0"));
    }

    fn release_json(names: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = names.iter().map(|n| serde_json::json!({
            "name": n, "browser_download_url": format!("https://x/{n}"), "size": 7, "digest": format!("sha256:{}", "a".repeat(64)),
        })).collect();
        serde_json::json!({ "tag_name": "v9.9.9", "assets": assets })
    }

    #[test]
    fn a_release_gives_this_systems_build_and_never_the_other_one() {
        let none = |_: &str| -> Result<Vec<u8>, String> { Err("offline".into()) };
        let both = release_from_json(&release_json(&["swarmplay-linux-x86_64.tar.gz", "swarmplay-windows-x86_64.zip"]), &none).unwrap();
        assert_eq!((both.version.as_str(), both.size), ("9.9.9", 7));
        assert!(both.url.ends_with(ASSET), "{}", both.url);
        let other = if cfg!(windows) { "swarmplay-linux-x86_64.tar.gz" } else { "swarmplay-windows-x86_64.zip" };
        assert_eq!(release_from_json(&release_json(&[other]), &none).unwrap_err(), no_build());
    }

    #[test]
    fn an_older_release_reads_its_checksum_file() {
        let mut v = release_json(&[ASSET, &format!("{ASSET}.sha256")]);
        v["assets"][0]["digest"] = serde_json::Value::Null;
        let sum = |_: &str| -> Result<Vec<u8>, String> { Ok(format!("{}  {ASSET}\n", "b".repeat(64)).into_bytes()) };
        assert_eq!(release_from_json(&v, &sum).unwrap().sha256, "b".repeat(64));
    }

    #[test]
    fn a_release_or_update_without_a_checksum_is_never_installed() {
        let mut v = release_json(&[ASSET]);
        v["assets"][0]["digest"] = serde_json::Value::Null;
        let none = |_: &str| -> Result<Vec<u8>, String> { Err("offline".into()) };
        assert_eq!(release_from_json(&v, &none).unwrap_err(), no_build(), "no digest and no .sha256 file");
        let junk = |_: &str| -> Result<Vec<u8>, String> { Ok(b"<html>not found</html>".to_vec()) };
        let mut v = release_json(&[ASSET, &format!("{ASSET}.sha256")]);
        v["assets"][0]["digest"] = serde_json::Value::Null;
        assert_eq!(release_from_json(&v, &junk).unwrap_err(), no_build(), "a checksum file that isn't one");
        let t = tempfile::tempdir().unwrap();
        let rel = Release { version: "9.9.9".into(), url: "https://example.invalid/x".into(), size: 0, sha256: String::new() };
        let err = install(&rel, &t.path().join("swarmplay"), &|_, _| {}).unwrap_err();
        assert_eq!(err, tr::tr!("this update has no checksum to check it with"));
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 0, "nothing downloaded or made");
    }

    /// A zip with each entry stored (no compression), as a release's would be read.
    #[cfg(windows)]
    fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (name, data) in entries {
            let mut crc = flate2::Crc::new();
            crc.update(data);
            let (offset, len) = (out.len() as u32, data.len() as u32);
            let common = |v: &mut Vec<u8>| {
                for x in [20u16, 0, 0, 0, 0] { v.extend(x.to_le_bytes()); }
                for x in [crc.sum(), len, len] { v.extend(x.to_le_bytes()); }
                for x in [name.len() as u16, 0] { v.extend(x.to_le_bytes()); }
            };
            out.extend(0x0403_4b50u32.to_le_bytes());
            common(&mut out);
            out.extend(name.as_bytes());
            out.extend(*data);
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            common(&mut central);
            for x in [0u16, 0, 0] { central.extend(x.to_le_bytes()); }
            central.extend(0u32.to_le_bytes());
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let (at, size) = (out.len() as u32, central.len() as u32);
        out.extend(central);
        out.extend(0x0605_4b50u32.to_le_bytes());
        for x in [0u16, 0, entries.len() as u16, entries.len() as u16] { out.extend(x.to_le_bytes()); }
        for x in [size, at] { out.extend(x.to_le_bytes()); }
        out.extend(0u16.to_le_bytes());
        out
    }

    #[cfg(windows)]
    #[test]
    fn only_the_program_comes_out_of_the_update_and_only_where_it_is_asked_for() {
        let t = tempfile::tempdir().unwrap();
        let zip = t.path().join(ASSET);
        std::fs::write(&zip, stored_zip(&[
            ("swarmplay-windows-x86_64/README.md", b"readme"),
            ("../../evil/swarmplay.exe", b"evil"),
            ("swarmplay-windows-x86_64/swarmplay.exe", b"new"),
        ])).unwrap();
        let dest = t.path().join("work").join(EXE);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        crate::shad::unzip_one(&zip, &format!("/{EXE}"), &dest).unwrap();
        // The first match is taken, written to the name given: an entry's own path is never used.
        assert_eq!(std::fs::read(&dest).unwrap(), b"evil");
        assert!(!t.path().join("evil").exists() && !t.path().parent().unwrap().join("evil").exists());
        assert_eq!(std::fs::read_dir(t.path().join("work")).unwrap().count(), 1);
        let none = t.path().join("none.zip");
        std::fs::write(&none, stored_zip(&[("swarmplay-windows-x86_64/README.md", b"readme")])).unwrap();
        assert!(crate::shad::unzip_one(&none, &format!("/{EXE}"), &dest).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_replaced_swarmplay_knows_the_installs_program_and_paths_read_plainly() {
        assert_eq!(installed_name(Path::new(r"C:\SP\swarmplay.old.exe")), PathBuf::from(r"C:\SP\swarmplay.exe"));
        assert_eq!(installed_name(Path::new(r"C:\SP\SwarmPlay.OLD-3.exe")), PathBuf::from(r"C:\SP\swarmplay.exe"));
        assert_eq!(installed_name(Path::new(r"C:\SP\swarmplay.exe")), PathBuf::from(r"C:\SP\swarmplay.exe"));
        assert_eq!(plain(Path::new(r"\\?\D:\Games\SP\swarmplay.exe")), PathBuf::from(r"D:\Games\SP\swarmplay.exe"));
        assert_eq!(plain(Path::new(r"\\?\UNC\srv\share\swarmplay.exe")), PathBuf::from(r"\\?\UNC\srv\share\swarmplay.exe"));
    }

    /// A copy of a Windows program that keeps running for a while, as the launcher does while it
    /// updates itself (its file can be renamed, not deleted or overwritten).
    #[cfg(windows)]
    fn running_copy(dir: &Path) -> (PathBuf, std::process::Child) {
        let exe = dir.join(EXE);
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        std::fs::copy(system.join("System32").join("PING.EXE"), &exe).unwrap();
        let child = Command::new(&exe).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        (exe, child)
    }

    #[cfg(windows)]
    #[test]
    fn an_update_takes_the_place_of_the_running_program_and_the_old_one_goes_at_the_next_start() {
        let t = tempfile::tempdir().unwrap();
        let (exe, mut child) = running_copy(t.path());
        assert!(std::fs::remove_file(&exe).is_err(), "a running program's file can't be deleted");
        let old = std::fs::read(&exe).unwrap();
        let new_bin = t.path().join("new.exe");
        std::fs::write(&new_bin, b"new").unwrap();
        put_in_place(&new_bin, &exe, &move_no_replace).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(t.path().join("swarmplay.previous.exe")).unwrap(), old);
        let aside = t.path().join("swarmplay.old.exe");
        assert_eq!(std::fs::read(&aside).unwrap(), old);
        assert!(!t.path().join(".swarmplay.new.exe").exists());
        // A second update before a restart: the first old one still runs, the next takes another name.
        std::fs::write(&new_bin, b"newer").unwrap();
        put_in_place(&new_bin, &exe, &move_no_replace).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"newer");
        assert!(t.path().join("swarmplay.old-2.exe").exists());
        remove_replaced(t.path());
        assert!(aside.exists(), "still running: tried again next time");
        assert!(!t.path().join("swarmplay.old-2.exe").exists());
        let _ = child.kill();
        let _ = child.wait();
        remove_replaced(t.path());
        assert!(!aside.exists());
        assert!(exe.exists() && t.path().join("swarmplay.previous.exe").exists(), "only the replaced ones go");
    }

    /// A real release zip over a real, running SwarmPlay: `SWARMPLAY_TEST_ZIP=<zip>
    /// SWARMPLAY_TEST_OLD=<an older swarmplay.exe> SWARMPLAY_TEST_VERSION=<the zip's version>
    /// cargo test -- --ignored a_release_zip`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn a_release_zip_takes_the_place_of_a_running_swarmplay() {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let (zip, old, version) = (PathBuf::from(var("SWARMPLAY_TEST_ZIP")), PathBuf::from(var("SWARMPLAY_TEST_OLD")), var("SWARMPLAY_TEST_VERSION"));
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join(EXE);
        std::fs::copy(&old, &exe).unwrap();
        // Its own profile, so the real one is left alone; --background keeps the window shut.
        let home = t.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut running = Command::new(&exe).arg("--background").env("APPDATA", &home).env("LOCALAPPDATA", &home).env("SWARMPLAY_NO_PAD", "1").spawn().unwrap();
        std::thread::sleep(Duration::from_secs(3));
        assert!(running.try_wait().unwrap().is_none(), "the old one runs");
        let work = t.path().join(".swarmplay-update");
        std::fs::create_dir_all(&work).unwrap();
        swap_in(&zip, &exe, &work, &version).unwrap();
        check_runs(&exe, &version).unwrap();
        assert!(t.path().join("swarmplay.old.exe").exists() && t.path().join("swarmplay.previous.exe").exists());
        let _ = running.kill();
        let _ = running.wait();
        remove_replaced(t.path());
        assert!(!t.path().join("swarmplay.old.exe").exists());
    }

    #[cfg(windows)]
    #[test]
    fn an_update_that_cant_move_in_puts_the_running_program_back() {
        let t = tempfile::tempdir().unwrap();
        let (exe, mut child) = running_copy(t.path());
        let old = std::fs::read(&exe).unwrap();
        let new_bin = t.path().join("new.exe");
        std::fs::write(&new_bin, b"new").unwrap();
        // The third rename (the new one into place) fails; the rest are real.
        let calls = std::cell::Cell::new(0);
        let flaky = |from: &Path, to: &Path| {
            calls.set(calls.get() + 1);
            if calls.get() == 3 { return Err(std::io::Error::other("disk said no")); }
            move_no_replace(from, to)
        };
        assert!(put_in_place(&new_bin, &exe, &flaky).unwrap_err().contains("disk said no"));
        assert_eq!(std::fs::read(&exe).unwrap(), old, "the running one is back in place");
        assert!(!t.path().join("swarmplay.old.exe").exists() && !t.path().join(".swarmplay.new.exe").exists());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(windows)]
    #[test]
    fn when_neither_the_new_nor_the_old_program_moves_in_the_kept_copy_does() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join(EXE);
        std::fs::write(&exe, b"old").unwrap();
        let new_bin = t.path().join("new.exe");
        std::fs::write(&new_bin, b"new").unwrap();
        // The new one into place (3rd) and the old one back (4th) both fail.
        let calls = std::cell::Cell::new(0);
        let flaky = |from: &Path, to: &Path| {
            calls.set(calls.get() + 1);
            if calls.get() >= 3 { return Err(std::io::Error::other("disk said no")); }
            move_no_replace(from, to)
        };
        let err = put_in_place(&new_bin, &exe, &flaky).unwrap_err();
        assert!(err.contains("swarmplay.previous.exe"), "{err}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old", "the install still has its program");
    }

    #[cfg(windows)]
    #[test]
    fn a_rename_waits_out_a_scanner_holding_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("a.exe"), t.path().join("b.exe"));
        std::fs::write(&from, b"x").unwrap();
        // Held with no sharing at all, as a scan can, and let go after 0.6 s.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&from).unwrap();
        let release = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(600)); drop(held); });
        move_no_replace(&from, &to).unwrap();
        release.join().unwrap();
        assert!(to.exists() && !from.exists());
        // Never over something already there, and that isn't retried.
        std::fs::write(&from, b"y").unwrap();
        let start = std::time::Instant::now();
        assert!(move_no_replace(&from, &to).is_err());
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[cfg(windows)]
    #[test]
    fn a_restart_waits_only_for_the_very_swarmplay_that_started_it() {
        let ping = |n: &str| {
            let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
            Command::new(system.join("System32").join("PING.EXE")).args(["-n", n, "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap()
        };
        let start_of = |pid: u32| unsafe {
            use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            let t = started(h);
            windows_sys::Win32::Foundation::CloseHandle(h);
            t
        };
        // Some other program behind the same id (a different start time): no waiting.
        let mut other = ping("30");
        std::env::set_var(REPLACES_ENV, format!("{}:{}", other.id(), start_of(other.id()) + 1));
        let t0 = std::time::Instant::now();
        wait_for_previous();
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
        assert!(std::env::var(REPLACES_ENV).is_err(), "not passed on");
        let _ = other.kill();
        let _ = other.wait();
        // The very one: waited for until it ends (about 2 s).
        let mut previous = ping("3");
        std::env::set_var(REPLACES_ENV, format!("{}:{}", previous.id(), start_of(previous.id())));
        let t0 = std::time::Instant::now();
        wait_for_previous();
        assert!(t0.elapsed() >= Duration::from_millis(1200), "{:?}", t0.elapsed());
        assert!(previous.try_wait().unwrap().is_some(), "it had ended");
        assert!(replaces_value().starts_with(&format!("{}:", std::process::id())));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_this_user_can_write_to_is_told_from_one_they_cant() {
        let t = tempfile::tempdir().unwrap();
        assert!(writable(t.path()));
        assert!(!t.path().join(".swarmplay-write-test").exists());
        assert!(!writable(&t.path().join("missing")));
    }
}

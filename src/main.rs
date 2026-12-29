//! SwarmPlay: a fast, native console-style game launcher for Linux.

// A release build on Windows is a windowed program: no console window opens behind it. Debug
// builds keep theirs, for the log.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod away;
mod background;
mod battery;
mod boot;
mod catalog;
mod intro;
mod compat;
mod platform;
mod sfo;
mod shad;
mod shad_ui;
mod pkgx;
#[cfg_attr(not(unix), path = "stubs/sandbox.rs")]
mod sandbox;
mod search;
mod search_keys;
mod keypad;
mod vpn;
mod remote;
mod remote_ui;
mod remote_wake;
mod tailnet;
mod pc;
mod pc_ui;
mod pcgame;
mod repack;
mod repack_ui;
mod os;
mod exfat;
mod control_center;
mod welcome;
mod theme;
mod toast;
mod tray;
mod sound;
mod storage;
mod flow;
mod folder_pick;
mod edid;
mod framegen;
mod games;
mod about;
mod game_settings;
mod mic_ui;
mod pad_ui;
mod picture;
mod game_library;
mod store;
mod profile_card;
mod profile_page;
mod hub_page;
mod trophies;
mod onboard;
mod avatar;
mod music;
mod profiles;
mod overlay;
mod overlay_host;
mod gamescope;
mod overlay_ui;
mod perf_hud;
mod ipc;
mod wine_pads;
mod pc_pads;
mod pad_kind;
mod pfs;
mod rar;
mod package;
mod results;
mod media;
mod trailer;
mod config;
mod display;
mod frame_stats;
mod download_ui;
mod setup_ui;
mod downloads;
mod gamepad;
mod haptics;
mod i18n;
mod game_groups;
mod images;
mod installer;
mod install_ui;
mod kyty;
mod kyty_ui;
mod update;
mod library;
mod library_layout;
mod present;
mod psn;
mod sessions;
mod settings;
mod sys;
// Windows calls the desktop side shares: wide strings, the registry, commands without a console.
#[cfg(windows)]
mod windesk;
#[cfg(windows)]
mod winsys;
mod util;
mod versions;
mod wishlist;
mod words;

slint::include_modules!();

impl AppWindow {
    /// What the window shows and reports back (ui/state.slint): every screen reads it from there.
    pub fn st(&self) -> AppState<'_> {
        slint::ComponentHandle::global::<AppState>(self)
    }
}

const HELP: &str = "\
SwarmPlay — a console-style game launcher for Linux

USAGE:
    swarmplay [OPTIONS]

OPTIONS:
    --windowed          Open in a normal window instead of fullscreen
    --background        Start without a window: downloads, sharing and controllers go on,
                        and the PS button brings SwarmPlay up (what starting with the
                        computer runs)
    --monitor <NAME>    Display to use (e.g. DP-2); overrides Settings
    --sync              Reload the local RuTracker catalog on start
    --catalog <PATH>    Use an English RuTracker PS5 JSON snapshot
    --overlay           Open the in-game overlay of the SwarmPlay that's running
                        (bind it to a key in your desktop's keyboard settings)
    --home              Bring the running SwarmPlay's Home to the front
    --screenshot        Take a screenshot of the game, as holding Share does
    --record            Start recording the game, or stop
    --remote            Bring the running SwarmPlay to the front, or start it
                        (what remote play's Sunshine runs when a device chooses it)
    --remote-end        Tell the running SwarmPlay the device quit (Sunshine runs it)
    --sounds            Play every system sound and the music in turn, to hear them
    --version           Print the version
    -h, --help          Show this help
";

/// A PC game's torrent has thousands of files, and the download engine keeps every one open while
/// it writes them. Programs started from the desktop get 1024 open files at most, far too few:
/// starting such a download failed with "error opening … in read/write mode". The soft limit goes
/// up to what the system allows (the hard limit, capped), as Steam does; games started from here
/// inherit it, which Wine's esync wants too.
#[cfg(unix)]
fn raise_open_files() -> Option<(u64, u64)> {
    let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) } != 0 { return None; }
    let before = r.rlim_cur as u64;
    let want = (r.rlim_max as u64).min(524_288);
    if before >= want { return Some((before, before)); }
    r.rlim_cur = want as libc::rlim_t;
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &r) } != 0 { return Some((before, before)); }
    Some((before, want))
}

/// Windows has no such limit for files opened through its own calls.
#[cfg(not(unix))]
fn raise_open_files() -> Option<(u64, u64)> { None }

/// Whether this run borrowed the console of the terminal it was started from (see below).
#[cfg(windows)]
static ON_TERMINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A windowed program on Windows has nowhere to print. Started from a terminal, it prints there
/// (`swarmplay --version`, `--help`, `--overlay`); started from Explorer or the Start menu, the log
/// goes to `%LOCALAPPDATA%\swarmplay\swarmplay.log`.
#[cfg(windows)]
fn find_somewhere_to_print() {
    use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE};
    unsafe {
        // A debug build has its own console; a redirect's handles are kept.
        if !GetStdHandle(STD_ERROR_HANDLE).is_null() { return; }
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 { ON_TERMINAL.store(true, std::sync::atomic::Ordering::Relaxed); return; }
    }
    log_to_file();
}

/// The launcher itself starting (not a command to the running one): a terminal it was started
/// from is let go, so a Ctrl+C typed there later doesn't quit it, and the log goes to the file.
#[cfg(windows)]
fn leave_the_terminal() {
    if ON_TERMINAL.swap(false, std::sync::atomic::Ordering::Relaxed) {
        unsafe { windows_sys::Win32::System::Console::FreeConsole(); }
        log_to_file();
    }
}

/// stdout and stderr to `swarmplay.log`. A new run starts it afresh (the last one's kept as
/// `swarmplay.previous.log`); while a SwarmPlay runs (this one only hands it a command, or is
/// about to), it's added to instead, so the running one's log is never moved away under it.
#[cfg(windows)]
fn log_to_file() {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    let Some(dir) = util::data_dir().parent().map(std::path::Path::to_path_buf) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let log = dir.join("swarmplay.log");
    if !ipc::running() { let _ = std::fs::rename(&log, dir.join("swarmplay.previous.log")); }
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&log) else { return };
    let handle = file.into_raw_handle();
    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, handle as _);
        SetStdHandle(STD_OUTPUT_HANDLE, handle as _);
    }
}

fn main() {
    #[cfg(windows)]
    find_somewhere_to_print();
    raise_open_files();
    // No "There is no disk in the drive" boxes from Windows when a folder on an empty card reader
    // or a removed drive is looked at: the call just fails.
    #[cfg(windows)]
    unsafe { windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(0x0001 | 0x8000); }
    // `--supports FEATURE`: exit 0 when this launcher has it, so SwarmPlayOS can tell (older releases
    // reject the option). gamescope: it tags its window, so Gamescope shows it; os-install: the
    // USB stick's install screens (the stick's build checks the launcher it bundles has them).
    // See docs/SWARMPLAYOS.md.
    if std::env::args().nth(1).as_deref() == Some("--supports") {
        let known = ["gamescope", "system-settings", "os-install"];
        std::process::exit(if std::env::args().nth(2).is_some_and(|f| known.contains(&f.as_str())) { 0 } else { 1 });
    }
    // The in-game overlay inside a game's Gamescope (src/overlay_host.rs): started by SwarmPlay on
    // Gamescope's display, it only draws the panel.
    if std::env::args().nth(1).as_deref() == Some("--overlay-host") {
        overlay_host::run();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--probe-gpu") {
        pc::print_gpus();
        return;
    }
    let mut windowed = false;
    let mut monitor: Option<String> = None;
    let mut force_sync = false;
    let mut background = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--windowed" => windowed = true,
            "--background" => background = true,
            "--monitor" => monitor = args.next(),
            "--catalog" => {
                let Some(path) = args.next().filter(|value| !value.starts_with("--")) else {
                    eprintln!("--catalog requires a JSON file path");
                    std::process::exit(2);
                };
                std::env::set_var("SWARMPLAY_CATALOG_PATH", path);
            }
            "--sync" => force_sync = true,
            // From Sunshine, when a device chooses SwarmPlay: the one running comes up (a second
            // window would fight it for the screen), else this one starts.
            // Sunshine gives the device's name; "home" first, which a SwarmPlay from before remote
            // play's notice also answers.
            "--remote" => {
                let device = remote_ui::device_from_env();
                if crate::ipc::send("home") {
                    crate::ipc::send(&format!("{} {device}", crate::ipc::REMOTE_START));
                    return;
                }
                remote_ui::started_for_stream(device);
            }
            // When the device quits SwarmPlay: never starts one.
            "--remote-end" => {
                crate::ipc::send(crate::ipc::REMOTE_END);
                return;
            }
            "--overlay" | "--home" | "--screenshot" | "--record" => {
                if crate::ipc::send(&a[2..]) { return; }
                eprintln!("SwarmPlay isn't running");
                std::process::exit(1);
            }
            "--sounds" => {
                crate::audio::demo();
                return;
            }
            "--version" | "-V" => {
                println!("swarmplay {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                print!("{HELP}");
                return;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }
    // One SwarmPlay at a time: the app grid's icon (or a second `swarmplay`) brings the running
    // one up, even from the background, and this one ends. A second `--background` (the session
    // starting it again) leaves it be. A restart into a new version first waits for the one that
    // started it to end (Windows starts this one before ending that one).
    crate::update::wait_for_previous();
    if background && crate::ipc::running() {
        eprintln!("SwarmPlay is already running");
        return;
    }
    if !background && crate::ipc::send(crate::ipc::SHOW) {
        eprintln!("SwarmPlay is already running: brought it up");
        return;
    }
    // A real start (not `--version`, which an older SwarmPlay runs to check an update while it's
    // still open), before anything reads the settings: the folders still named after Azrak
    // Launcher become SwarmPlay's.
    util::move_legacy_dirs();
    #[cfg(windows)]
    leave_the_terminal();
    // First: a signal that ends the launcher is logged (see app.rs).
    app::watch_exit_signals();
    if force_sync {
        // Keep the last-known-good cache if an external snapshot is invalid.
        if let Err(error) = catalog::sync(&|message| eprintln!("{message}")) {
            eprintln!("Could not reload RuTracker catalog: {error}");
        }
    }

    let cfg = config::Config::load();
    let mons = display::monitors();
    let target = display::pick(&mons, monitor.as_deref().unwrap_or(&cfg.monitor));
    // The UI scales itself to the window (see App::update_scale); keep the toolkit at 1:1 so
    // window sizes are never changed behind our back.
    if std::env::var_os("SLINT_SCALE_FACTOR").is_none() {
        std::env::set_var("SLINT_SCALE_FACTOR", "1");
    }
    // Only the winit backend is compiled in; make sure Slint picks the OpenGL renderer, on Windows
    // too: the processor drawing a full-screen window ran at a handful of frames a second there.
    // (The white window seen early in the port is gone.) SLINT_BACKEND=winit-software still forces
    // the processor, for a machine whose OpenGL driver can't draw it.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        std::env::set_var("SLINT_BACKEND", "winit-femtovg");
    }
    let ui = AppWindow::new().expect("could not create the window (is a graphical session running?)");
    // The window's app id (Wayland) and class (X11): the desktop matches it to swarmplay.desktop
    // for the icon and name in the dock; scripts find the window by it. Without it there is none.
    // After AppWindow::new (the platform exists then) and before the window is shown (it's read
    // when the window is made).
    if let Err(e) = slint::set_xdg_app_id(crate::update::ICON_NAME) {
        eprintln!("could not set the app id: {e}");
    }
    ui.st().set_app_version(env!("CARGO_PKG_VERSION").into());
    ui.st().set_on_windows(cfg!(windows));
    frame_stats::watch(&ui);
    app::run(ui, mons, target, windowed, background);
}

#[cfg(test)]
#[cfg(unix)]
mod open_files_tests {
    #[test]
    fn the_open_files_limit_goes_up_to_what_the_system_allows() {
        let (_, after) = super::raise_open_files().expect("readable limit");
        let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) }, 0);
        assert_eq!(r.rlim_cur as u64, after);
        assert!(after >= (r.rlim_max as u64).min(524_288), "as high as allowed (capped)");
    }
}

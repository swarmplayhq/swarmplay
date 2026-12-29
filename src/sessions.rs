//! Game sessions: launch, detect, stop and switch between games and the launcher (Steam-style).
//! Any kyty_emulator process is detected, including ones started outside the launcher.

#[cfg(unix)]
use crate::sys::libc;
use tr::tr;
use crate::config::Config;
use crate::library::LocalGame;
use crate::util::{atomic_write, cache_dir, config_dir, now_secs};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg_attr(windows, allow(dead_code))]
const EMULATOR_NAMES: [&str; 3] = ["kyty_emulator", "kyty_emulator.exe", "shadps4"];

// ------------------------------------------------------------------ X11 helpers (xdotool)

fn xdotool(args: &[&str]) -> String {
    if std::env::var_os("DISPLAY").is_none() {
        return String::new();
    }
    Command::new("xdotool")
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Visible windows of a session: of its process and of every process in its group (a PC game's
/// start script hands over to the game, often through Wine; games the launcher starts lead their
/// own process group).
#[cfg(unix)]
pub fn windows_of_pid(pid: u32) -> Vec<String> {
    let mut pids = group_members(pid);
    if !pids.contains(&pid) {
        pids.insert(0, pid);
    }
    pids.iter().flat_map(|p| xdotool(&["search", "--onlyvisible", "--pid", &p.to_string()]).split_whitespace().map(String::from).collect::<Vec<_>>()).collect()
}

/// A process's process group.
#[cfg(unix)]
fn pgid_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(2)?.parse().ok()
}

/// What to stop (SIGSTOP) to pause the game of session `pid`: its whole group, except, when it
/// plays in Gamescope, Gamescope and its X server, which draw the overlay over the paused game.
#[cfg(unix)]
pub fn game_processes(pid: u32, in_gamescope: bool) -> Vec<u32> {
    let mut all = group_members(pid);
    if !all.contains(&pid) { all.insert(0, pid); }
    if !in_gamescope { return all; }
    all.into_iter().filter(|p| {
        let comm = std::fs::read_to_string(format!("/proc/{p}/comm")).unwrap_or_default();
        let comm = comm.trim();
        *p != pid && !comm.starts_with("gamescope") && comm != "Xwayland"
    }).collect()
}

/// Running processes whose process group is `pgid` (not zombies).
#[cfg(unix)]
pub fn group_members(pgid: u32) -> Vec<u32> {
    let Ok(rd) = std::fs::read_dir("/proc") else { return vec![] };
    rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter(|pid| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|stat| {
            let rest = stat.rsplit_once(')')?.1.split_whitespace().collect::<Vec<_>>();
            // state, ppid, pgrp
            Some(rest.first() != Some(&"Z") && rest.get(2)?.parse::<u32>().ok()? == pgid)
        }).unwrap_or(false)
    }).collect()
}

#[cfg(unix)]
pub fn activate_pid_window(pid: u32) -> bool {
    if gamescope() {
        return gamescope_show(pid);
    }
    match windows_of_pid(pid).last() {
        Some(w) => {
            xdotool(&["windowactivate", w]);
            true
        }
        None => false,
    }
}

pub fn show_launcher() {
    activate_pid_window(std::process::id());
}

#[cfg(unix)]
fn active_window_pid() -> u32 {
    if gamescope() {
        let focused = xprop(&["-root", "GAMESCOPE_FOCUSED_WINDOW"]);
        let Some(window) = focused.rsplit('=').next().map(str::trim).filter(|w| w.parse::<u64>().is_ok()) else { return 0 };
        return xdotool(&["getwindowpid", window]).parse().unwrap_or(0);
    }
    xdotool(&["getactivewindow", "getwindowpid"]).parse().unwrap_or(0)
}

// ------------------------------------------------------------------ Windows' windows and process trees
//
// The same questions answered by Windows: a game the launcher started is a Job Object (its
// "process group", src/winsys.rs), its windows are the visible top-level ones of the job's
// processes (named by their handle's number), and the window in front is Windows' foreground one.

#[cfg(windows)]
fn with_group(pid: u32) -> Vec<u32> {
    let mut pids = group_members(pid);
    if !pids.contains(&pid) { pids.insert(0, pid); }
    pids
}

#[cfg(windows)]
pub fn windows_of_pid(pid: u32) -> Vec<String> {
    crate::winsys::windows_of(&with_group(pid)).into_iter().map(|w| (w as usize).to_string()).collect()
}

#[cfg(windows)]
fn pgid_of(pid: u32) -> Option<u32> {
    crate::winsys::group_of(pid)
}

/// Windows can't pause another program's processes (the overlay's pause does nothing there):
/// the session's processes, for the same answer as on Linux.
#[cfg(windows)]
pub fn game_processes(pid: u32, _in_gamescope: bool) -> Vec<u32> {
    with_group(pid)
}

#[cfg(windows)]
pub fn group_members(pgid: u32) -> Vec<u32> {
    crate::winsys::group_members(pgid)
}

#[cfg(windows)]
pub fn activate_pid_window(pid: u32) -> bool {
    crate::winsys::windows_of(&with_group(pid)).first().is_some_and(|w| crate::winsys::activate(*w))
}

#[cfg(windows)]
fn active_window_pid() -> u32 {
    crate::winsys::foreground_pid()
}

// ------------------------------------------------------------------ Gamescope (SwarmPlayOS)
//
// Gamescope has no window manager to activate windows. In its Steam mode (`gamescope -e`, as on
// SteamOS) each window carries a STEAM_GAME id, and the root window's
// GAMESCOPECTRL_BASELAYER_APPID lists the ids to show, first match wins. A window without an id
// is never shown, so the launcher tags its own window as soon as it exists (claim_screen).

/// The launcher's own id; games use their process id.
const LAUNCHER_APPID: u32 = 7;

/// Running inside Gamescope (it sets this for the programs it starts).
fn gamescope() -> bool {
    std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some()
}

fn xprop(args: &[&str]) -> String {
    Command::new("xprop").args(args).stderr(Stdio::null()).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn appid(pid: u32) -> u32 {
    if pid == std::process::id() { LAUNCHER_APPID } else { pid }
}

/// Give a process's windows its id. Returns false when it has no window yet.
fn gamescope_tag(pid: u32) -> bool {
    // A game's windows can belong to any process of its group: tag them all with the session's id.
    let windows = if pid == std::process::id() { xdotool(&["search", "--onlyvisible", "--pid", &pid.to_string()]).split_whitespace().map(String::from).collect() } else { windows_of_pid(pid) };
    for w in &windows {
        xprop(&["-id", w, "-f", "STEAM_GAME", "32c", "-set", "STEAM_GAME", &appid(pid).to_string()]);
    }
    !windows.is_empty()
}

/// Show this process's window; the launcher stays behind it as the fallback.
fn gamescope_show(pid: u32) -> bool {
    if !gamescope_tag(pid) {
        return false;
    }
    let order = if appid(pid) == LAUNCHER_APPID { LAUNCHER_APPID.to_string() } else { format!("{},{LAUNCHER_APPID}", appid(pid)) };
    xprop(&["-root", "-f", "GAMESCOPECTRL_BASELAYER_APPID", "32c", "-set", "GAMESCOPECTRL_BASELAYER_APPID", &order]);
    true
}

/// Under Gamescope, make the launcher's window showable (and shown if nothing else is).
/// Call once its window exists; harmless anywhere else.
pub fn claim_screen() {
    if gamescope() && gamescope_tag(std::process::id())
        && !xprop(&["-root", "GAMESCOPECTRL_BASELAYER_APPID"]).contains('=') {
        gamescope_show(std::process::id());
    }
}

// ------------------------------------------------------------------ PC games

/// How a PC game starts, from its manifest: its script, AppImage or program, run in its folder;
/// a Windows game through umu-launcher (Proton) or Wine, in its own prefix.
#[cfg(unix)]
fn pc_command(game: &LocalGame) -> Result<Command, String> {
    use crate::pcgame::Kind;
    let m = game.pc.as_ref().ok_or_else(|| tr!("This game's manifest is missing; install it again"))?;
    let target = game.path.join(&m.launch);
    if !target.is_file() {
        return Err(tr!("{} is missing from the game's folder", m.launch));
    }
    let dir = target.parent().unwrap_or(&game.path).to_path_buf();
    let executable = || {
        use crate::sys::fs::PermissionsExt;
        if target.metadata().is_ok_and(|md| md.permissions().mode() & 0o100 == 0) {
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        }
    };
    let mut command = match m.kind {
        Kind::Script => {
            // A script without "#!" (some repacks' "start") runs with sh.
            if crate::pcgame::probe_file(&target) == crate::pcgame::Probe::Script {
                executable();
                crate::perf_hud::program(&target)
            } else {
                let mut c = crate::perf_hud::program(Path::new("sh"));
                c.arg(&target);
                c
            }
        }
        Kind::AppImage => {
            executable();
            let mut c = crate::perf_hud::program(&target);
            // Without FUSE (common on minimal systems), AppImages can still unpack and run.
            if !Path::new("/dev/fuse").exists() {
                c.env("APPIMAGE_EXTRACT_AND_RUN", "1");
            }
            c
        }
        Kind::Native => {
            executable();
            crate::perf_hud::program(&target)
        }
        Kind::Windows => {
            let (runner, label) = crate::pcgame::windows_runner()
                .ok_or_else(|| tr!("This is a Windows game: install umu-launcher (runs it with Proton) or Wine to play it"))?;
            let prefix = crate::util::data_dir().join("prefixes").join(&game.id);
            let _ = std::fs::create_dir_all(&prefix);
            let mut c = Command::new(runner);
            c.arg(&target).env("WINEPREFIX", &prefix);
            if label == "Proton" {
                // umu downloads and updates Proton (GE-Proton) by itself.
                c.env("GAMEID", "umu-default").env("PROTONPATH", "GE-Proton");
            }
            c
        }
    };
    command.current_dir(dir);
    Ok(command)
}

/// How a PC game starts on Windows: its program, run in its folder. Linux versions (scripts,
/// AppImages, Linux programs) don't run here.
#[cfg(windows)]
fn pc_command(game: &LocalGame) -> Result<Command, String> {
    let m = game.pc.as_ref().ok_or_else(|| tr!("This game's manifest is missing; install it again"))?;
    let target = m.launch.split('/').fold(game.path.clone(), |path, part| path.join(part));
    if !target.is_file() {
        return Err(tr!("{} is missing from the game's folder", m.launch));
    }
    if m.kind != crate::pcgame::Kind::Windows {
        return Err(tr!("This version of the game is made for Linux: download its Windows version to play it here"));
    }
    let mut command = Command::new(&target);
    command.current_dir(target.parent().unwrap_or(&game.path));
    Ok(command)
}

// ------------------------------------------------------------------ /proc helpers

#[cfg(unix)]
fn boot_time() -> f64 {
    std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("btime")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0.0)
}

#[cfg(unix)]
fn proc_start(pid: u32) -> f64 {
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(19)?.parse::<f64>().ok()))
        .map(|t| boot_time() + t / ticks)
        .unwrap_or_else(now_secs)
}

#[cfg(unix)]
fn is_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').map(|(_, r)| r.trim_start().chars().next() != Some('Z')))
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_alive(pid: u32) -> bool {
    crate::winsys::alive(pid)
}

/// Windows doesn't let one program read another's command line (short of reading its memory), so
/// an emulator started outside the launcher isn't known by its game: only games the launcher
/// starts are sessions there.
#[cfg(windows)]
fn scan_emulators(_extra_name: &str) -> HashMap<u32, (String, f64)> {
    HashMap::new()
}

/// pid -> (game path, start time) for every running emulator.
#[cfg(unix)]
fn scan_emulators(extra_name: &str) -> HashMap<u32, (String, f64)> {
    let mut found = HashMap::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return found };
    for e in rd.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
        let args: Vec<String> = raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        let Some(argv0) = args.first() else { continue };
        let base = Path::new(argv0).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !(EMULATOR_NAMES.contains(&base.as_str()) || (!extra_name.is_empty() && base == extra_name)) {
            continue;
        }
        // Only an emulator that is running a game counts (not e.g. `kyty_emulator --help`).
        // KytyPS5 takes `--game <dir>`, shadPS4 `-g <dir>`.
        let Some(mut game) = args.iter().position(|a| a == "--game" || a == "-g").and_then(|i| args.get(i + 1)).cloned() else { continue };
        if !game.is_empty() && !game.starts_with('/') {
            if let Ok(cwd) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                game = cwd.join(&game).to_string_lossy().into_owned();
            }
        }
        let gp = Path::new(&game);
        if gp.is_file() && !game.ends_with(".zar") {
            game = gp.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or(game);
        }
        found.insert(pid, (game, proc_start(pid)));
    }
    found
}

// ------------------------------------------------------------------ playtime

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug)]
#[serde(default)]
pub struct PlayStats {
    pub total: f64,
    pub count: u64,
    pub last: f64,
}

/// Everyone's play time, each profile's under its id (config::Profile).
type AllPlaytime = HashMap<String, HashMap<String, PlayStats>>;

/// Before profiles had their own (1.40 and older) everything was in playtime.json, left as it was
/// (an older SwarmPlay still reads it): that history is the first profile's.
fn legacy_playtime_path() -> PathBuf {
    config_dir().join("playtime.json")
}

fn playtime_path() -> PathBuf {
    config_dir().join("playtime-profiles.json")
}

fn load_playtime(first_profile: &str) -> AllPlaytime {
    if let Some(all) = std::fs::read(playtime_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        return all;
    }
    let old: HashMap<String, PlayStats> = std::fs::read(legacy_playtime_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if old.is_empty() { AllPlaytime::new() } else { AllPlaytime::from([(first_profile.to_string(), old)]) }
}

fn save_playtime(all: &AllPlaytime) {
    if let Ok(json) = serde_json::to_vec_pretty(all) { let _ = atomic_write(&playtime_path(), &json); }
}

/// A game ended after `played` seconds: on the profile that started it.
fn add_play(all: &mut AllPlaytime, profile: &str, key: String, played: f64, now: f64) {
    let e = all.entry(profile.to_string()).or_default().entry(key).or_default();
    e.total = (e.total + played).floor();
    e.count += 1;
    e.last = now.floor();
}

// ------------------------------------------------------------------ sessions

#[derive(Clone, Debug)]
pub struct Session {
    pub pid: u32,
    pub game_id: String,
    pub title_id: String,
    pub name: String,
    pub path: String,
    pub since: f64,
    pub own: bool,
    pub log: PathBuf,
    pub stopping: bool,
    /// Runs until its whole process group has ended (PC games: the start script may exit first).
    pub group: bool,
    /// Who was playing when it started: the time goes to them, whoever plays after.
    pub profile: String,
    /// Plays in a Gamescope of its own (src/gamescope.rs), the session's process: where it writes
    /// the X display it gave the game.
    pub gamescope: Option<PathBuf>,
    /// Its frame limit, for what frame generation is told when it changes during the game.
    pub pace: Option<crate::gamescope::Pace>,
}

#[derive(Clone, Debug)]
pub struct Ended {
    pub game_id: String,
    pub name: String,
    pub exit_code: Option<i32>,
    pub stopped: bool,
    pub played: f64,
    pub log: PathBuf,
    /// Its Gamescope didn't start the game (it closed at once, never giving it a display): the
    /// game can be tried again without Gamescope.
    pub gamescope_failed: bool,
}

struct Inner {
    live: Vec<Session>,
    children: HashMap<u32, Child>,
    ended: Vec<Ended>,
    playtime: AllPlaytime,
    /// The one playing now (config::Profile::id): whose play time the screens show.
    profile: String,
}

#[derive(Clone)]
pub struct Sessions {
    inner: Arc<Mutex<Inner>>,
    library: Arc<Mutex<Vec<LocalGame>>>,
    config: Arc<Mutex<Config>>,
}

impl Sessions {
    /// `notify` is called (from a background thread) whenever sessions start or end.
    pub fn start(library: Arc<Mutex<Vec<LocalGame>>>, config: Arc<Mutex<Config>>, notify: impl Fn() + Send + 'static) -> Sessions {
        let s = Sessions {
            inner: {
                let (first, now) = { let c = config.lock().unwrap(); (c.profiles.first().map(|p| p.id.clone()).unwrap_or_default(), c.profile_id()) };
                Arc::new(Mutex::new(Inner { live: Vec::new(), children: HashMap::new(), ended: Vec::new(), playtime: load_playtime(&first), profile: now }))
            },
            library,
            config,
        };
        let me = s.clone();
        std::thread::Builder::new()
            .name("sessions".into())
            .spawn(move || loop {
                if me.tick() {
                    notify();
                }
                std::thread::sleep(Duration::from_millis(1000));
            })
            .ok();
        s
    }

    pub fn live(&self) -> Vec<Session> {
        self.inner.lock().unwrap().live.clone()
    }

    /// The one playing now's play time of a game.
    pub fn playtime(&self, key: &str) -> PlayStats {
        let inner = self.inner.lock().unwrap();
        inner.playtime.get(&inner.profile).and_then(|m| m.get(key)).copied().unwrap_or_default()
    }

    /// Someone else plays now (src/profiles.rs): the screens show their play time.
    pub fn set_profile(&self, id: &str) {
        self.inner.lock().unwrap().profile = id.to_string();
    }

    /// Someone was removed: their play history goes with them.
    pub fn forget_profile(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner.playtime.remove(id).is_some() { save_playtime(&inner.playtime); }
    }

    /// A game moved to another folder (src/games.rs): its play time goes along, everyone's (kept
    /// by its folder when it has no title ID).
    pub fn moved(&self, from: &str, to: &str) {
        let mut inner = self.inner.lock().unwrap();
        let mut any = false;
        for m in inner.playtime.values_mut() {
            if let Some(stats) = m.remove(from) { m.insert(to.to_string(), stats); any = true; }
        }
        if any { save_playtime(&inner.playtime); }
    }

    pub fn take_ended(&self) -> Vec<Ended> {
        std::mem::take(&mut self.inner.lock().unwrap().ended)
    }

    /// Start `game`; with `screen`, inside a Gamescope that size (src/gamescope.rs).
    pub fn launch(&self, game: &LocalGame, screen: Option<crate::gamescope::Screen>) -> Result<(), String> {
        // The game's own settings over everyone's (src/game_settings.rs).
        let cfg = self.config.lock().unwrap().for_game(&game.id);
        let look = match (screen, crate::gamescope::caps()) { (Some(s), Some(caps)) => crate::gamescope::Look::new(&cfg, caps, s), _ => Default::default() };
        // Under a frame limit, frame generation is told what the limit leaves it.
        let (frames, frames_hz) = match look.pace { Some(p) => { let (c, hz) = p.apply(&cfg); (c, Some(hz)) } None => (cfg.clone(), screen.map(|s| s.hz)) };
        let mut inner = self.inner.lock().unwrap();
        if let Some(s) = inner.live.first() {
            return Err(tr!("{} is already running. Stop it first.", s.name));
        }
        if game.platform == crate::platform::Platform::Pc {
            #[cfg_attr(windows, allow(unused_mut))]
            let mut command = pc_command(game)?;
            // Controllers as XInput ones: the game's own Wine prefix (a repack's), SwarmPlay's
            // prefix for it, and Proton (src/wine_pads.rs). Windows reads them as they are.
            #[cfg(unix)]
            {
            let own_prefix = crate::util::data_dir().join("prefixes").join(&game.id);
            if cfg.wine_xinput_pads {
                crate::wine_pads::prefer_sdl(&game.path);
                crate::wine_pads::prefer_sdl(&own_prefix);
                command.env("PROTON_PREFER_SDL", "1");
            } else {
                crate::wine_pads::prefer_native(&game.path);
                crate::wine_pads::prefer_native(&own_prefix);
            }
            }
            crate::pc_pads::prepare(&game.path, &cfg.pc_pad);
            crate::perf_hud::prepare(&mut command, &cfg.perf_hud);
            crate::framegen::prepare(&mut command, &frames, frames_hz);
            return self.spawn(&mut inner, game, command, true, screen.map(|s| (s, look)));
        }
        let ps4 = game.platform == crate::platform::Platform::Ps4;
        if ps4 && !crate::shad::emulator().is_file() {
            return Err(tr!("shadPS4 isn't installed yet"));
        }
        if !ps4 && !cfg.emulator_ok() {
            let path = cfg.emulator_path();
            if path.as_os_str().is_empty() { return Err(tr!("No emulator set: choose KytyPS5 in Settings")); }
            return Err(tr!("Emulator not found or not executable:\n{}", path.display()));
        }
        let emu = if ps4 { crate::shad::emulator() } else { cfg.emulator_path() };
        let mut args: Vec<String> = vec![
            "--game".into(),
            game.path.to_string_lossy().into_owned(),
            "--screen-width".into(),
            cfg.width.to_string(),
            "--screen-height".into(),
            cfg.height.to_string(),
            "--present-mode".into(),
            cfg.present_mode.clone(),
        ];
        if cfg.fullscreen {
            args.push("--fullscreen".into());
        }
        if cfg.amd_cpu {
            args.push("--amd-cpu".into());
        }
        args.extend(shell_split(&cfg.extra_args));
        if ps4 {
            // shadPS4: game folder and fullscreen; its other settings live in its own config.
            args = vec!["-g".into(), game.path.to_string_lossy().into_owned(), "-f".into(), cfg.fullscreen.to_string()];
        }
        let mut command = Command::new(&emu);
        command.args(&args).current_dir(emu.parent().unwrap_or(Path::new("/")));
        crate::perf_hud::prepare(&mut command, &cfg.perf_hud);
        crate::framegen::prepare(&mut command, &frames, frames_hz);
        // In Gamescope the emulator is one of its group: the whole group is the session.
        self.spawn(&mut inner, game, command, screen.is_some(), screen.map(|s| (s, look)))
    }

    /// Start a game's process in its own process group, logging to the game's log file.
    fn spawn(&self, inner: &mut Inner, game: &LocalGame, mut command: Command, group: bool, screen: Option<(crate::gamescope::Screen, crate::gamescope::Look)>) -> Result<(), String> {
        // In Gamescope: Gamescope is the session's process, the game its child.
        let info = screen.as_ref().map(|_| crate::gamescope::info_path());
        if let (Some((s, look)), Some(info)) = (&screen, &info) {
            // Asked of Proton and DXVK: they only offer the game HDR when told to.
            if look.hdr { command.env("DXVK_HDR", "1").env("PROTON_ENABLE_HDR", "1"); }
            command = crate::gamescope::wrap(&command, *s, look, info);
        }
        let log_dir = cache_dir().join("logs");
        let _ = std::fs::create_dir_all(&log_dir);
        let log = log_dir.join(format!("{}.log", if game.title_id.is_empty() { &game.id } else { &game.title_id }));
        let logf = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let logf2 = logf.try_clone().map_err(|e| e.to_string())?;
        crate::log!("launch: {command:?}");
        #[cfg(unix)]
        let child = {
            use crate::sys::process::CommandExt;
            command
            .stdin(Stdio::null())
            .stdout(logf)
            .stderr(logf2)
            .process_group(0)
            .spawn()
            .map_err(|e| e.to_string())?
        };
        // Its own process group and no console window (an emulator is a console program), and
        // everything it starts kept together in a job, to end as one (src/winsys.rs).
        #[cfg(windows)]
        let child = {
            crate::winsys::start_group(command.stdin(Stdio::null()).stdout(logf).stderr(logf2), crate::winsys::DETACHED).map_err(|e| {
                if crate::winsys::needs_admin(&e) { tr!("This game asks for administrator rights, which SwarmPlay can't give it: start it from its folder") } else { e.to_string() }
            })?
        };
        let pid = child.id();
        inner.children.insert(pid, child);
        let profile = inner.profile.clone();
        inner.live.push(Session {
            pid,
            game_id: game.id.clone(),
            title_id: game.title_id.clone(),
            name: game.name.clone(),
            path: game.path.to_string_lossy().into_owned(),
            since: now_secs(),
            own: true,
            log,
            stopping: false,
            group,
            profile,
            gamescope: info,
            pace: screen.and_then(|(_, look)| look.pace),
        });
        Ok(())
    }

    pub fn stop(&self, pid: u32) {
        let (own, group, own_gamescope) = {
            let mut inner = self.inner.lock().unwrap();
            let Some(s) = inner.live.iter_mut().find(|s| s.pid == pid) else { return };
            s.stopping = true;
            (s.own, s.group, s.gamescope.clone())
        };
        std::thread::spawn(move || {
            // In Gamescope: the game's window asked to close, as its close button does.
            if let Some(display) = own_gamescope.as_deref().and_then(crate::gamescope::read_display) {
                if crate::gamescope::close_game(&display) && wait_gone(pid, group, 6.0) { return; }
                return terminate(pid, own, group);
            }
            // 1) Close the window like Alt+F4 so the emulator shuts down cleanly (saves caches).
            // Gamescope has no window manager to act on Alt+F4.
            #[cfg(unix)]
            {
            let wins = if gamescope() { vec![] } else { windows_of_pid(pid) };
            if let Some(w) = wins.last() {
                xdotool(&["windowactivate", w]);
                std::thread::sleep(Duration::from_millis(250));
                xdotool(&["key", "--clearmodifiers", "alt+F4"]);
                if wait_gone(pid, group, 4.0) {
                    return;
                }
            }
            }
            // On Windows its windows are asked to close, as their close button does.
            #[cfg(windows)]
            {
            let wins = windows_of_pid(pid);
            for w in wins.iter().filter_map(|w| w.parse::<usize>().ok()) {
                crate::winsys::close(w as _);
            }
            if !wins.is_empty() && wait_gone(pid, group, 4.0) {
                return;
            }
            }
            terminate(pid, own, group);
        });
    }

    /// Bring the running game's window to the front.
    pub fn resume(&self) -> bool {
        let pids: Vec<u32> = self.inner.lock().unwrap().live.iter().map(|s| s.pid).collect();
        pids.into_iter().any(activate_pid_window)
    }

    /// A running game's window is the one in front (in Gamescope too, where the launcher's own
    /// window never learns it lost focus).
    pub fn game_in_front(&self) -> bool {
        let pids: Vec<u32> = self.inner.lock().unwrap().live.iter().map(|s| s.pid).collect();
        if pids.is_empty() { return false; }
        let active = active_window_pid();
        active != 0 && pids.iter().any(|p| *p == active || group_members(*p).contains(&active))
    }

    /// Returns true if anything changed.
    fn tick(&self) -> bool {
        if gamescope() {
            for pid in self.inner.lock().unwrap().live.iter().map(|s| s.pid).collect::<Vec<_>>() {
                gamescope_tag(pid);
            }
        }
        let extra = self.config.lock().unwrap().emulator_path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let procs = scan_emulators(&extra);
        let mut changed = false;
        let mut finished = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            // Newly detected external sessions.
            for (pid, (path, started)) in &procs {
                // One of a session's own (an emulator inside the session's Gamescope) isn't another.
                if inner.live.iter().any(|s| s.pid == *pid || (s.own && pgid_of(*pid) == Some(s.pid))) {
                    continue;
                }
                let lib = self.library.lock().unwrap();
                let canon = std::fs::canonicalize(path).ok();
                let g = lib
                    .iter()
                    .find(|g| std::fs::canonicalize(&g.path).ok() == canon && canon.is_some())
                    .cloned()
                    .or_else(|| crate::library::read_param(Path::new(path)));
                drop(lib);
                let (game_id, title_id, name) = match g {
                    Some(g) => (g.id, g.title_id, g.name),
                    None => (String::new(), String::new(), Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| tr!("Unknown game"))),
                };
                crate::log!("detected running game: {name} (pid {pid})");
                let profile = inner.profile.clone();
                inner.live.push(Session { pid: *pid, game_id, title_id, name, path: path.clone(), since: *started, own: false, log: PathBuf::new(), stopping: false, group: false, profile, gamescope: None, pace: None });
                changed = true;
            }
            // Finished sessions.
            let mut i = 0;
            while i < inner.live.len() {
                let pid = inner.live[i].pid;
                let group = inner.live[i].group;
                let (mut alive, code) = match inner.children.get_mut(&pid) {
                    Some(child) => match child.try_wait() {
                        Ok(Some(st)) => (false, st.code().or_else(|| {
                            use crate::sys::process::ExitStatusExt;
                            st.signal().map(|s| -s)
                        })),
                        Ok(None) => (true, None),
                        Err(_) => (false, None),
                    },
                    None => (procs.contains_key(&pid), None),
                };
                if group && !alive && !group_members(pid).is_empty() {
                    alive = true;
                }
                if alive {
                    i += 1;
                    continue;
                }
                let s = inner.live.remove(i);
                inner.children.remove(&pid);
                #[cfg(windows)]
                crate::winsys::forget_group(pid);
                finished.push((s, code));
                changed = true;
            }
            let now = now_secs();
            for (s, code) in &finished {
                let played = now - s.since;
                let key = if s.title_id.is_empty() { s.path.clone() } else { s.title_id.clone() };
                if played >= 3.0 && !key.is_empty() {
                    add_play(&mut inner.playtime, &s.profile, key, played, now);
                }
                crate::log!("game ended: {} exit {:?}", s.name, code);
                // Gamescope never got as far as the game (it writes the display just before it).
                let gamescope_failed = s.gamescope.as_ref().is_some_and(|info| !s.stopping && played < 10.0 && crate::gamescope::read_display(info).is_none());
                if let Some(info) = &s.gamescope { let _ = std::fs::remove_file(info); }
                inner.ended.push(Ended { game_id: s.game_id.clone(), name: s.name.clone(), exit_code: *code, stopped: s.stopping, played, log: s.log.clone(), gamescope_failed });
            }
            if !finished.is_empty() {
                save_playtime(&inner.playtime);
            }
        }
        if !finished.is_empty() && self.config.lock().unwrap().return_on_exit {
            show_launcher();
        }
        changed
    }
}

/// End a game's process tree (its job, if the launcher started it), or the one process: Windows
/// has no gentler signal than a close request, already sent.
#[cfg(windows)]
fn terminate(pid: u32, own: bool, group: bool) {
    if own { crate::winsys::end_group(pid); } else { crate::winsys::kill(pid); }
    wait_gone(pid, group, 4.0);
}

/// Terminate, then kill, a game's process (and its process group, if the launcher started it).
#[cfg(unix)]
fn terminate(pid: u32, own: bool, group: bool) {
    for (sig, wait) in [(libc::SIGTERM, 4.0), (libc::SIGKILL, 2.0)] {
        unsafe {
            if own {
                libc::killpg(pid as i32, sig);
            } else {
                libc::kill(pid as i32, sig);
            }
        }
        if wait_gone(pid, group, wait) {
            return;
        }
    }
}

/// Wait for the process to end; for a `group` session (a PC game, whose start script may already
/// have exited), for every process in its group.
fn wait_gone(pid: u32, group: bool, secs: f64) -> bool {
    let end = now_secs() + secs;
    loop {
        if !is_alive(pid) && (!group || group_members(pid).is_empty()) {
            return true;
        }
        if now_secs() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Minimal shell-like splitting with quotes (for "extra emulator arguments").
pub fn shell_split(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                has = true;
            }
            (_, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    has = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (_, c) => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_profile_has_its_own_play_time() {
        let mut all = super::AllPlaytime::new();
        super::add_play(&mut all, "p0", "CUSA1".into(), 600.0, 1000.0);
        super::add_play(&mut all, "p0", "CUSA1".into(), 60.5, 2000.0);
        super::add_play(&mut all, "p1", "CUSA2".into(), 30.0, 3000.0);
        let a = all["p0"]["CUSA1"];
        assert_eq!((a.total, a.count, a.last), (660.0, 2, 2000.0));
        assert!(!all["p1"].contains_key("CUSA1"), "someone new starts with nothing played");
        assert!(!all["p0"].contains_key("CUSA2"));
    }

    #[test]
    #[cfg(unix)]
    fn stop_kills_what_a_start_script_left_behind() {
        use crate::sys::process::CommandExt;
        // The start script exits at once; the "game" it started ignores SIGTERM.
        let mut script = std::process::Command::new("sh")
            .args(["-c", "sh -c 'trap \"\" TERM; exec sleep 60' & sleep 0.3; exit 0"])
            .process_group(0).spawn().unwrap();
        let pid = script.id();
        script.wait().unwrap();
        assert!(!super::group_members(pid).is_empty(), "the game outlives its start script");
        super::terminate(pid, true, true);
        assert!(super::group_members(pid).is_empty(), "the game was killed");
    }

    #[test]
    fn split() {
        assert_eq!(super::shell_split(r#"--a "b c" 'd' e\ f"#), vec!["--a", "b c", "d", "e f"]);
    }
}

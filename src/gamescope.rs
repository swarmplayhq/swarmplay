//! Games in Gamescope, as on a console: every game SwarmPlay starts on a desktop plays inside its
//! own Gamescope (Valve's game compositor, the one SteamOS runs), full screen on the launcher's
//! monitor. Gamescope then does what a desktop can't do well for a game:
//!
//! - The in-game overlay is a window of Gamescope's own (src/overlay_host.rs), drawn over the game
//!   by Gamescope with the game dimmed behind it, and given the input only while the panel is up.
//!   The desktop sees one window the whole time, so nothing fights over the focus, and nothing
//!   paints black behind the panel (Mutter does behind a full-screen Wayland window).
//! - The game's picture is a PipeWire stream (Gamescope's `gamescope` node): screenshots, recordings
//!   and the last minutes of play ("Save recent gameplay") come from it, encoded on the graphics card
//!   (NVENC, VA-API) with GStreamer, as a console's capture is.
//!
//! The game itself runs under `env` inside Gamescope, so what SwarmPlay sets for it (MangoHud,
//! Proton's options) reaches the game and not Gamescope; a small `sh` line first writes the
//! X display Gamescope gives it to a file, which is how SwarmPlay finds the game's screen.
//!
//! Settings → Game picture (src/picture.rs) becomes Gamescope's arguments here: `Caps` is what the
//! installed one takes, `Pace` a frame limit's place around frame generation, `Look` the arguments.

use crate::config::Config;
use crate::sys::libc;
use crate::util::{cache_dir, now_secs};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tr::tr;

/// A screen for the game: the launcher's monitor, in pixels, its refresh rate (0: unknown), and
/// what else it can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub w: u32,
    pub h: u32,
    pub hz: u32,
    pub can: crate::edid::Can,
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Gamescope is installed.
pub fn installed() -> bool {
    static I: OnceLock<bool> = OnceLock::new();
    *I.get_or_init(|| on_path("gamescope"))
}

/// Games can play in a Gamescope of their own here: it's installed, and SwarmPlay isn't already
/// running inside one (SwarmPlayOS, Steam's Game Mode: the screen is Gamescope's already).
pub fn usable() -> bool {
    use crate::overlay::Desktop;
    installed() && !matches!(crate::overlay::desktop(), Desktop::Gamescope | Desktop::SteamGameMode)
}

/// Where a session's Gamescope says which X display it gave the game: a new name each time.
pub fn info_path() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join(format!("swarmplay-gamescope-{}-{}.display", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

/// Run in the game's place: writes `$DISPLAY`, and Gamescope's own name under it, to the file named
/// first (whole, or not at all), then becomes the game.
const FIRST: &str = r#"printf '%s\n' "$DISPLAY" "$GAMESCOPE_WAYLAND_DISPLAY" > "$0.part" && mv -f "$0.part" "$0"; exec "$@""#;

/// `command`, inside a Gamescope the size of `screen`, full screen. What `command` sets in the
/// environment goes to the game alone (through `env`), so Gamescope itself doesn't load MangoHud.
pub fn wrap(command: &Command, screen: Screen, look: &Look, info: &Path) -> Command {
    let mut c = Command::new("gamescope");
    let (w, h) = (screen.w.to_string(), screen.h.to_string());
    // The game's size and the screen's: the same, so only a game drawing smaller is scaled.
    c.args(["-W", &w, "-H", &h, "-w", &w, "-h", &h]);
    let hz = look.pace.map_or(screen.hz, |p| p.refresh);
    if hz > 0 { c.args(["-r", &hz.to_string()]); }
    c.args(&look.args).args(["-f", "--", "env"]);
    let envs: Vec<(OsString, Option<OsString>)> = command.get_envs().map(|(k, v)| (k.to_os_string(), v.map(|v| v.to_os_string()))).collect();
    // `env` takes what to unset before what to set.
    for (k, _) in envs.iter().filter(|(_, v)| v.is_none()) { c.arg("-u").arg(k); }
    for (k, v) in envs.iter().filter_map(|(k, v)| v.as_ref().map(|v| (k, v))) {
        let mut pair = k.clone();
        pair.push("=");
        pair.push(v);
        c.arg(pair);
    }
    c.args(["sh", "-c", FIRST]).arg(info).arg(command.get_program()).args(command.get_args());
    if let Some(dir) = command.get_current_dir() { c.current_dir(dir); }
    c
}

/// The X display Gamescope gave the game, once it has started it.
pub fn read_display(info: &Path) -> Option<String> {
    std::fs::read_to_string(info).ok()?.lines().next().map(|s| s.trim().to_string()).filter(|s| s.starts_with(':'))
}

// ------------------------------------------------------------------ the game's picture, as Settings has it

/// What the installed Gamescope takes, by its own `--help`: an older or a trimmed one is offered less.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caps {
    pub vrr: bool,
    pub limit: bool,
    pub hdr: bool,
    pub sharp: bool,
    /// The filters, as the config names them, "Linear" (its usual one) always.
    pub filters: Vec<&'static str>,
}

/// The filters, as saved in the config.
pub const FILTERS: [&str; 5] = ["Linear", "FSR", "NIS", "Integer", "Pixel"];

impl Caps {
    fn parse(help: &str) -> Caps {
        let line = |flag: &str| help.lines().find(|l| l.split([' ', ',']).any(|w| w == flag)).unwrap_or_default();
        let names = |flag: &str, name: &str| line(flag).split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == name);
        let filters = FILTERS.into_iter().filter(|f| match *f {
            "FSR" => names("--filter", "fsr"),
            "NIS" => names("--filter", "nis"),
            "Integer" => names("--scaler", "integer") && names("--filter", "nearest"),
            "Pixel" => names("--filter", "pixel"),
            _ => true,
        }).collect();
        Caps {
            vrr: !line("--adaptive-sync").is_empty(), limit: !line("--framerate-limit").is_empty(),
            hdr: !line("--hdr-enabled").is_empty(), sharp: !line("--sharpness").is_empty(), filters,
        }
    }
}

static CAPS: OnceLock<Caps> = OnceLock::new();

/// Ask the installed Gamescope what it takes (at start, off the UI thread).
pub fn probe() {
    if !usable() { return; }
    let mut c = Command::new("gamescope");
    c.arg("--help").env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    // It says it on stderr. Read from a file: a full pipe would stop it while it's waited for.
    let Ok(mut out) = scratch_file() else { return };
    let (Ok(a), Ok(b)) = (out.try_clone(), out.try_clone()) else { return };
    let Ok(mut child) = c.stdout(a).stderr(b).spawn() else { return };
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while child.try_wait().ok().flatten().is_none() {
        if std::time::Instant::now() > end { let _ = child.kill(); let _ = child.wait(); return; }
        std::thread::sleep(Duration::from_millis(30));
    }
    use std::io::{Read, Seek};
    let mut help = Vec::new();
    if out.rewind().and_then(|_| out.read_to_end(&mut help)).is_ok() {
        let _ = CAPS.set(Caps::parse(&String::from_utf8_lossy(&help)));
    }
}

/// A file of this process's alone, already without a name.
fn scratch_file() -> std::io::Result<std::fs::File> {
    let path = info_path().with_extension("help");
    let f = std::fs::File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(f)
}

/// What the installed Gamescope takes; None: there's none, or it hasn't answered.
pub fn caps() -> Option<&'static Caps> {
    CAPS.get()
}

/// A frame limit, in the game's own frames: Gamescope limits what is *shown*, by showing on every
/// so many of its refreshes, while frame generation (src/framegen.rs) sits before it, inside the
/// game. Limiting to 30 with 2x on would leave the game 15; so the limit handed to Gamescope is the
/// game's times what's made from each, and its refresh rate a whole number of those.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub fps: u32,
    /// What Gamescope runs at: `fps` times a whole number, no more than the screen.
    pub refresh: u32,
}

impl Pace {
    /// The game held to `fps` on a screen of `hz`, `frames` shown for each of its own (1: frame
    /// generation is off). None: nothing to hold.
    pub fn new(fps: u32, hz: u32, frames: u32) -> Option<Pace> {
        let hz = if hz == 0 { 60 } else { hz };
        if fps == 0 || fps >= hz { return None; }
        let room = hz / fps;
        let steps = (1..=room).rev().find(|n| n % frames.max(1) == 0).unwrap_or(room);
        Some(Pace { fps, refresh: fps * steps })
    }

    /// The game held to `fps` in a Gamescope already running at `hz`: only a whole share of it holds
    /// evenly. None: nothing to hold, or it has to wait for the next start.
    pub fn live(fps: u32, hz: u32) -> Option<Pace> {
        (fps > 0 && fps < hz && hz % fps == 0).then_some(Pace { fps, refresh: hz })
    }

    /// How many are shown for each of the game's when `frames` are asked for: as many as fall
    /// evenly on the screen's refreshes (3x on a 60 Hz screen at 30 is 2x).
    pub fn frames(self, frames: u32) -> u32 {
        (1..=frames.max(1)).rev().find(|n| (self.refresh / self.fps) % n == 0).unwrap_or(1)
    }

    /// What Gamescope is to show in a second.
    pub fn shown(self, frames: u32) -> u32 {
        self.fps * self.frames(frames)
    }

    /// The settings as frame generation gets them under this limit, and the rate it fills.
    pub fn apply(self, cfg: &Config) -> (Config, u32) {
        let asked = frames_of(cfg);
        let mut cfg = cfg.clone();
        cfg.framegen = crate::framegen::LEVELS[self.frames(asked) as usize - 1].into();
        // Held to its limit already, even steps slow it no further.
        if self.frames(asked) > 1 { cfg.framegen_pace = crate::framegen::PACES[1].into(); }
        (cfg, self.shown(asked))
    }
}

/// How many frames are shown for each of the game's, by the settings.
fn frames_of(cfg: &Config) -> u32 {
    if crate::framegen::available() { crate::framegen::index(&cfg.framegen) as u32 + 1 } else { 1 }
}

/// How one game's Gamescope draws it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub pace: Option<Pace>,
    pub args: Vec<String>,
    /// The game is told it may draw in HDR.
    pub hdr: bool,
}

impl Look {
    /// By the game's settings, what this Gamescope takes and what the screen can do: a setting
    /// kept from another screen or another Gamescope is left out, never passed to one that can't.
    pub fn new(cfg: &Config, caps: &Caps, screen: Screen) -> Look {
        let mut look = Look::default();
        let mut add = |args: &[&str]| look.args.extend(args.iter().map(|a| a.to_string()));
        if caps.limit {
            look.pace = Pace::new(cfg.game_fps, screen.hz, frames_of(cfg));
            if let Some(p) = look.pace { add(&["--framerate-limit", &p.shown(frames_of(cfg)).to_string()]); }
        }
        if cfg.game_vrr && caps.vrr && screen.can.vrr { add(&["--adaptive-sync"]); }
        if cfg.game_hdr && caps.hdr && screen.can.hdr { add(&["--hdr-enabled"]); look.hdr = true; }
        match cfg.game_filter.as_str() {
            f if !caps.filters.contains(&f) => {}
            f @ ("FSR" | "NIS") => {
                add(&["-F", if f == "FSR" { "fsr" } else { "nis" }]);
                // Gamescope counts the other way: 0 is the sharpest.
                if caps.sharp { add(&["--sharpness", &(20 - cfg.game_sharp.min(20)).to_string()]); }
            }
            "Integer" => add(&["-S", "integer", "-F", "nearest"]),
            "Pixel" => add(&["-F", "pixel"]),
            _ => {}
        }
        look
    }
}

/// The running game's limit can change (gamescopectl comes with Gamescope).
pub fn can_set_limit() -> bool {
    static C: OnceLock<bool> = OnceLock::new();
    *C.get_or_init(|| on_path("gamescopectl"))
}

/// Tell the Gamescope of `info` to show `fps` a second, now.
pub fn set_limit(info: &Path, fps: u32) {
    let Some(name) = std::fs::read_to_string(info).ok().and_then(|s| s.lines().nth(1).map(|l| l.trim().to_string())).filter(|n| !n.is_empty()) else { return };
    std::thread::spawn(move || {
        let child = Command::new("gamescopectl").args(["debug_set_fps_limit", &fps.to_string()]).env("GAMESCOPE_WAYLAND_DISPLAY", name)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else { return };
        for _ in 0..60 {
            if child.try_wait().ok().flatten().is_some() { return; }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    });
}

// ------------------------------------------------------------------ X properties (in Gamescope)

/// `_NET_WM_WINDOW_OPACITY` fully on: how Gamescope draws an overlay window (0 hides it).
pub const OPAQUE: u32 = u32::MAX;

/// Set a 32-bit property on the window called `title`, or on the root window (`title` None), of
/// the X display in this process's environment (Gamescope's, in the overlay's helper).
pub fn set_prop(title: Option<&str>, name: &str, value: u32) -> bool {
    let mut c = Command::new("xprop");
    match title {
        Some(t) => c.args(["-name", t]),
        None => c.arg("-root"),
    };
    c.args(["-f", name, "32c", "-set", name, &value.to_string()]);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A game in exclusive fullscreen may minimize itself when the panel takes the input (GLFW's do:
/// Minecraft). Gamescope marks its window minimized, keeps showing it and doesn't mark it back, so
/// the game goes on holding itself back (Minecraft: 10 frames a second). Marks it as a normal
/// window again; true when it had to. On the X display in this process's environment, as `set_prop`
/// (but not with xprop, which can't give the property its own type: GLFW ignores any other).
#[cfg(unix)]
pub fn unminimize_game() -> bool {
    unminimize().unwrap_or(false)
}

#[cfg(windows)]
pub fn unminimize_game() -> bool { false }

#[cfg(unix)]
fn unminimize() -> Result<bool, Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    const NORMAL: u32 = 1;
    const ICONIC: u32 = 3;
    let (x, screen) = x11rb::connect(None)?;
    let root = x.setup().roots[screen].root;
    let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> { Ok(x.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let first = |window: u32, name: u32| -> Result<Option<u32>, Box<dyn std::error::Error>> {
        let reply = x.get_property(false, window, name, AtomEnum::ANY, 0, 1)?.reply()?;
        Ok(reply.value32().and_then(|mut v| v.next()))
    };
    let Some(game) = first(root, atom("GAMESCOPE_FOCUSED_WINDOW")?)?.filter(|id| *id != 0) else { return Ok(false) };
    let state = atom("WM_STATE")?;
    if first(game, state)? != Some(ICONIC) { return Ok(false); }
    x.change_property32(PropMode::REPLACE, game, state, state, &[NORMAL, 0])?.check()?;
    Ok(true)
}

/// What Gamescope's root window is told for a filter: its scaler (0: fill the screen, 1: whole
/// multiples) and its filter (0 linear, 1 nearest, 2 FSR, 3 NIS, 4 pixel).
fn filter_props(filter: &str) -> (u32, u32) {
    match filter { "FSR" => (0, 2), "NIS" => (0, 3), "Integer" => (1, 1), "Pixel" => (0, 4), _ => (0, 0) }
}

/// The running game's picture, in the Gamescope of `info`: the filter that fills the screen and how
/// sharp it is, at once.
pub fn set_filter(info: &Path, filter: &str, sharp: u32) {
    let Some(display) = read_display(info) else { return };
    let (scaler, filter) = filter_props(filter);
    // (Gamescope counts sharpness the other way: 0 is the sharpest.)
    let props = [("GAMESCOPE_NEW_SCALING_SCALER", scaler), ("GAMESCOPE_NEW_SCALING_FILTER", filter), ("GAMESCOPE_SHARPNESS", 20 - sharp.min(20))];
    std::thread::spawn(move || for (name, value) in props {
        let _ = Command::new("xprop").env("DISPLAY", &display).args(["-root", "-f", name, "32c", "-set", name, &value.to_string()])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    });
}

/// Ask the game in Gamescope's X `display` to close, as its window's close button does
/// (WM_DELETE_WINDOW: Gamescope has no window manager for Alt+F4). False: no window to ask.
pub fn close_game(display: &str) -> bool {
    let out = Command::new("xprop").env("DISPLAY", display).args(["-root", "GAMESCOPE_FOCUSED_WINDOW"])
        .stdin(Stdio::null()).stderr(Stdio::null()).output();
    let Some(id) = out.ok().and_then(|o| focused_window(&String::from_utf8_lossy(&o.stdout))) else { return false };
    Command::new("xdotool").env("DISPLAY", display).args(["windowquit", &id.to_string()])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// `GAMESCOPE_FOCUSED_WINDOW(CARDINAL) = 4194306` → the window (0: none).
fn focused_window(xprop: &str) -> Option<u64> {
    xprop.rsplit('=').next()?.trim().parse().ok().filter(|id| *id != 0)
}

// ------------------------------------------------------------------ the game's picture

/// GStreamer's command-line runner, which every capture goes through.
fn gst_ok() -> bool {
    static G: OnceLock<bool> = OnceLock::new();
    *G.get_or_init(|| on_path("gst-launch-1.0"))
}

fn has_element(name: &str) -> bool {
    Command::new("gst-inspect-1.0").args(["--exists", name]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|s| s.success())
}

/// How the video is encoded: the graphics card's encoder when there is one (true), else x264 or
/// OpenH264 on the processor (false). A keyframe each second, so the pieces are a second's play.
fn encoder() -> Option<(&'static str, bool)> {
    static E: OnceLock<Option<(&'static str, bool)>> = OnceLock::new();
    *E.get_or_init(|| {
        let all: [(&str, &str, bool); 5] = [
            ("nvh264enc", "nvh264enc gop-size=60 bitrate=20000 rc-mode=cbr", true),
            ("vah264enc", "vah264enc key-int-max=60 bitrate=20000", true),
            ("vaapih264enc", "vaapih264enc keyframe-period=60 bitrate=20000", true),
            ("x264enc", "x264enc tune=zerolatency speed-preset=veryfast key-int-max=60 bitrate=12000", false),
            ("openh264enc", "openh264enc gop-size=60 bitrate=12000000", false),
        ];
        gst_ok().then(|| all.into_iter().find(|(n, _, _)| has_element(n)).map(|(_, p, hw)| (p, hw))).flatten()
    })
}

/// The game's sound, as the speakers get it (the default output's monitor), in AAC.
fn audio_branch() -> Option<String> {
    static A: OnceLock<Option<&'static str>> = OnceLock::new();
    let enc = *A.get_or_init(|| {
        if !has_element("pulsesrc") { return None; }
        ["avenc_aac", "fdkaacenc"].into_iter().find(|e| has_element(e))
    });
    enc.map(|e| format!("pulsesrc device=@DEFAULT_MONITOR@ do-timestamp=true ! queue ! audioconvert ! audioresample ! {e} bitrate=160000 ! aacparse ! queue ! mux.audio_0"))
}

/// Gamescope `pid`'s PipeWire stream: its node's serial (two Gamescopes may run), else the name.
fn node_for(pid: u32) -> String {
    let Ok(out) = Command::new("pw-dump").stdin(Stdio::null()).stderr(Stdio::null()).output() else { return "gamescope".into() };
    serde_json::from_slice::<serde_json::Value>(&out.stdout).ok().and_then(|v| node_in(&v, pid)).unwrap_or_else(|| "gamescope".into())
}

/// In `pw-dump`'s answer, the serial of the `gamescope` video node whose client is process `pid`
/// (or one of its children: Gamescope's PipeWire thread runs in Gamescope itself).
fn node_in(dump: &serde_json::Value, pid: u32) -> Option<String> {
    let objects = dump.as_array()?;
    let props = |o: &serde_json::Value| o.get("info").and_then(|i| i.get("props")).cloned().unwrap_or_default();
    let client_pid = |id: u64| objects.iter().find(|o| o.get("id").and_then(|v| v.as_u64()) == Some(id)).map(props)
        .and_then(|p| p.get("application.process.id").or_else(|| p.get("pipewire.sec.pid")).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok())));
    let nodes: Vec<serde_json::Value> = objects.iter().map(props)
        .filter(|p| p.get("node.name").and_then(|v| v.as_str()) == Some("gamescope") && p.get("media.class").and_then(|v| v.as_str()) == Some("Video/Source"))
        .collect();
    let serial = |p: &serde_json::Value| p.get("object.serial").and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(String::from)));
    nodes.iter().find(|p| p.get("client.id").and_then(|v| v.as_u64()).and_then(client_pid) == Some(pid as u64)).and_then(serial)
        .or_else(|| (nodes.len() == 1).then(|| serial(&nodes[0])).flatten())
}

/// One frame of Gamescope `pid`'s picture, as a PNG at `path`.
pub fn screenshot(pid: u32, path: &Path) -> Result<(), String> {
    if !gst_ok() { return Err(tr!("screenshots of Gamescope need GStreamer")); }
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
    let line = format!("pipewiresrc target-object={} num-buffers=1 always-copy=true ! videoconvert ! pngenc ! filesink location=\"{}\"",
        node_for(pid), path.to_string_lossy().replace('"', "\\\""));
    let ok = run_for(&line, Duration::from_secs(5));
    if ok && path.metadata().is_ok_and(|m| m.len() > 0) { Ok(()) } else {
        let _ = std::fs::remove_file(path);
        Err(tr!("Gamescope's picture didn't come"))
    }
}

/// Run a GStreamer line to its end, `limit` at most.
fn run_for(line: &str, limit: Duration) -> bool {
    let Ok(mut child) = gst(line, false).spawn() else { return false };
    let end = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => { let _ = child.kill(); let _ = child.wait(); return false; }
        }
    }
}

/// `gst-launch-1.0` running `line`; `eos`: Ctrl+C (SIGINT) finishes the files properly.
fn gst(line: &str, eos: bool) -> Command {
    let mut c = Command::new("gst-launch-1.0");
    c.arg("-q");
    if eos { c.arg("-e"); }
    // The line is parsed by GStreamer itself (gst_parse_launch), quotes and all.
    c.args(shell_words(line)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

/// GStreamer's own words: spaces split them, except inside double quotes (kept as one, unquoted).
fn shell_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut escaped) = (String::new(), false, false);
    for ch in line.chars() {
        match ch {
            _ if escaped => { cur.push(ch); escaped = false; }
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ' ' if !quoted => if !cur.is_empty() { out.push(std::mem::take(&mut cur)); },
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() { out.push(cur); }
    out
}

// ------------------------------------------------------------------ capture: recent play, recordings

/// How long each piece of the capture is, in seconds (a recording starts and stops to the piece).
const PIECE: u64 = 2;

/// The capture of a session's game, in pieces of a couple of seconds: kept for the last minutes
/// ("Save recent gameplay"), and joined into a video for a recording.
struct Capture {
    child: Child,
    dir: PathBuf,
    /// For the recent play: how long to keep (0: only while recording).
    keep: u64,
    /// The recording going on: where it goes, and its first piece.
    recording: Option<(PathBuf, u64)>,
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

/// Videos being joined from the pieces right now: their pieces stay until they're done.
static JOINING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts a join while it lasts.
struct Joining;

impl Joining {
    fn new() -> Joining {
        JOINING.fetch_add(1, Ordering::SeqCst);
        Joining
    }
}

impl Drop for Joining {
    fn drop(&mut self) {
        JOINING.fetch_sub(1, Ordering::SeqCst);
    }
}

fn pieces_dir() -> PathBuf {
    cache_dir().join("capture")
}

/// What an earlier SwarmPlay left behind (it was closed while a game ran): gone at start.
pub fn sweep() {
    let _ = std::fs::remove_dir_all(pieces_dir());
}

/// The pieces in `dir`, oldest first, with their numbers.
fn pieces(dir: &Path) -> Vec<(u64, PathBuf)> {
    let mut all: Vec<(u64, PathBuf)> = std::fs::read_dir(dir).map(|rd| rd.flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let n = name.strip_prefix("piece")?.strip_suffix(".ts")?.parse().ok()?;
        Some((n, e.path()))
    }).collect()).unwrap_or_default();
    all.sort();
    all
}

/// The graphics card can capture all the time without the game feeling it (else the recent play
/// isn't kept, and only a recording asked for captures, on the processor).
pub fn can_keep_recent() -> bool {
    encoder().is_some_and(|(_, hw)| hw)
}

/// Start capturing Gamescope `pid`'s picture and the sound, `keep` seconds of it kept (0: only
/// for a recording about to start).
fn start(pid: u32, keep: u64) -> Result<Capture, String> {
    let (enc, _) = encoder().ok_or_else(|| tr!("recording needs GStreamer and a video encoder (nvh264enc, vah264enc or x264enc)"))?;
    let dir = pieces_dir().join(format!("{pid}-{}", now_secs() as u64));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let audio = audio_branch().unwrap_or_default();
    let line = format!(
        "splitmuxsink name=mux muxer=mpegtsmux max-size-time={} location=\"{}\" \
         pipewiresrc target-object={} do-timestamp=true ! queue ! videoconvert ! video/x-raw,format=NV12 ! {enc} ! h264parse config-interval=-1 ! queue ! mux.video {audio}",
        PIECE * 1_000_000_000, dir.join("piece%05d.ts").to_string_lossy().replace('"', "\\\""), node_for(pid));
    crate::log!("capture: {line}");
    let child = gst(&line, true).spawn().map_err(|e| e.to_string())?;
    Ok(Capture { child, dir, keep, recording: None })
}

/// Ctrl+C, then wait for GStreamer to finish its last piece.
fn finish(mut c: Capture) -> PathBuf {
    stop_child(&mut c.child);
    c.dir
}

fn stop_child(child: &mut Child) {
    if child.try_wait().ok().flatten().is_some() { return; }
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    for _ in 0..50 {
        if child.try_wait().ok().flatten().is_some() { return; }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A game started in Gamescope `pid`: keep its last `keep` seconds (0: not).
pub fn session_started(pid: u32, keep: u64) {
    if keep == 0 || !can_keep_recent() { return; }
    // Gamescope's stream comes once it is up.
    std::thread::sleep(Duration::from_millis(1500));
    let mut cap = CAPTURE.lock().unwrap();
    if cap.is_some() { return; }
    match start(pid, keep) {
        Ok(c) => *cap = Some(c),
        Err(e) => crate::log!("capture: couldn't keep the recent play: {e}"),
    }
}

/// The game ended: its capture stops and goes. A recording going on stays, its last piece
/// finished, for `record_stop` to save (it ends with the game).
pub fn session_ended() {
    let dir = {
        let mut cap = CAPTURE.lock().unwrap();
        let Some(c) = cap.as_mut() else { return };
        if c.recording.is_some() {
            stop_child(&mut c.child);
            c.keep = 0;
            return;
        }
        finish(cap.take().unwrap())
    };
    // A video being joined from these pieces finishes first.
    for _ in 0..600 {
        if JOINING.load(Ordering::SeqCst) == 0 { break; }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Old pieces go, past what's kept and not in a recording (a second's slack for the one being written).
pub fn tidy() {
    if JOINING.load(Ordering::SeqCst) > 0 { return; }
    // Never waits: a capture starting or finishing holds it a moment.
    let Ok(mut cap) = CAPTURE.try_lock() else { return };
    let Some(c) = cap.as_mut() else { return };
    // GStreamer stopped by itself (the stream went): nothing more comes.
    if c.child.try_wait().ok().flatten().is_some() && c.recording.is_none() {
        let dir = c.dir.clone();
        *cap = None;
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    let all = pieces(&c.dir);
    let keep = (c.keep / PIECE + 2) as usize;
    let first_kept = c.recording.as_ref().map_or(u64::MAX, |(_, n)| *n);
    if all.len() > keep {
        for (n, p) in &all[..all.len() - keep] {
            if *n < first_kept { let _ = std::fs::remove_file(p); }
        }
    }
}

/// Whether a recording is going on in Gamescope.
pub fn recording() -> bool {
    CAPTURE.lock().unwrap().as_ref().is_some_and(|c| c.recording.is_some())
}

/// Start recording Gamescope `pid` into `base` (without its extension: it becomes an .mp4).
pub fn record_start(pid: u32, base: &Path) -> Result<(), String> {
    let mut cap = CAPTURE.lock().unwrap();
    if cap.as_ref().is_some_and(|c| c.recording.is_some()) { return Ok(()); }
    if let Some(dir) = base.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
    let out = PathBuf::from(format!("{}.mp4", base.to_string_lossy()));
    match cap.as_mut() {
        // Capturing already (the recent play): from the piece being written.
        Some(c) => {
            let from = pieces(&c.dir).last().map_or(0, |(n, _)| *n);
            c.recording = Some((out, from));
        }
        None => {
            let mut c = start(pid, 0)?;
            c.recording = Some((out, 0));
            *cap = Some(c);
        }
    }
    Ok(())
}

/// Stop the recording: the video it made.
pub fn record_stop() -> Result<Option<PathBuf>, String> {
    let _joining = Joining::new();
    let (out, from, dir) = {
        let mut cap = CAPTURE.lock().unwrap();
        let Some(c) = cap.as_mut() else { return Ok(None) };
        let Some((out, from)) = c.recording.take() else { return Ok(None) };
        // Started for the recording alone: it ends with it, its last piece finished.
        if c.keep == 0 {
            let dir = finish(cap.take().unwrap());
            (out, from, dir)
        } else {
            (out, from, c.dir.clone())
        }
    };
    let list: Vec<PathBuf> = pieces(&dir).into_iter().filter(|(n, _)| *n >= from).map(|(_, p)| p).collect();
    let result = join(&list, &out);
    if !CAPTURE.lock().unwrap().as_ref().is_some_and(|c| c.dir == dir) { let _ = std::fs::remove_dir_all(&dir); }
    result.map(Some)
}

/// "Save recent gameplay": the last `secs` seconds into `base`.mp4.
pub fn save_recent(base: &Path, secs: u64) -> Result<PathBuf, String> {
    let _joining = Joining::new();
    let (dir, keep) = {
        let cap = CAPTURE.lock().unwrap();
        let c = cap.as_ref().ok_or_else(|| tr!("the recent play isn't being kept"))?;
        (c.dir.clone(), c.keep)
    };
    let secs = secs.min(keep).max(PIECE);
    let all = pieces(&dir);
    let n = (secs / PIECE + 1) as usize;
    let list: Vec<PathBuf> = all.iter().skip(all.len().saturating_sub(n)).map(|(_, p)| p.clone()).collect();
    if let Some(d) = base.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
    let out = PathBuf::from(format!("{}.mp4", base.to_string_lossy()));
    join(&list, &out).map(|_| out)
}

/// The pieces, one after another, into one MP4 (copied, not encoded again).
fn join(list: &[PathBuf], out: &Path) -> Result<PathBuf, String> {
    let list: Vec<&PathBuf> = list.iter().filter(|p| p.metadata().is_ok_and(|m| m.len() > 0)).collect();
    if list.is_empty() { return Err(tr!("nothing was captured")); }
    let txt = out.with_extension("txt");
    let body: String = list.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''"))).collect();
    std::fs::write(&txt, body).map_err(|e| e.to_string())?;
    let status = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i"]).arg(&txt)
        .args(["-c", "copy", "-movflags", "+faststart"]).arg(out)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = std::fs::remove_file(&txt);
    match status {
        Ok(s) if s.success() && out.is_file() => Ok(out.to_path_buf()),
        Ok(_) => Err(tr!("ffmpeg couldn't join the video")),
        Err(_) => Err(tr!("saving a video needs ffmpeg")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT_144: Screen = Screen { w: 2560, h: 1440, hz: 144, can: crate::edid::Can { vrr: true, hdr: true } };

    /// The lines that matter of 3.17's `--help`.
    const HELP: &str = "  -S, --scaler                   upscaler type (auto, integer, fit, fill, stretch)
  -F, --filter                   upscaler filter (linear, nearest, fsr, nis, pixel, sgsr)
                                     fsr => AMD FidelityFX™ Super Resolution 1.0
  --sharpness, --fsr-sharpness   upscaler sharpness from 0 (max) to 20 (min)
  --hdr-enabled                  enable HDR output (needs Gamescope WSI layer enabled for support from clients)
  --framerate-limit              Set a simple framerate limit. Used as a divisor of the refresh rate
  --adaptive-sync                Enable adaptive sync if available (variable rate refresh)";

    #[test]
    fn only_what_the_installed_gamescope_takes_is_offered() {
        let c = Caps::parse(HELP);
        assert!(c.vrr && c.limit && c.hdr && c.sharp);
        assert_eq!(c.filters, FILTERS);
        let old = Caps::parse("  -r  refresh\n  -F, --filter  upscaler filter (linear, nearest, fsr, nis)\n  --hdr-enabled-not-really\n");
        assert_eq!(old, Caps { filters: vec!["Linear", "FSR", "NIS"], ..Default::default() });
        assert_eq!(Caps::parse("").filters, ["Linear"]);
    }

    #[test]
    fn a_limit_is_the_games_own_frames_and_generated_ones_come_on_top() {
        let shown = |fps, hz, frames| Pace::new(fps, hz, frames).map(|p| (p.refresh, p.frames(frames), p.shown(frames)));
        assert_eq!(shown(0, 60, 1), None);
        assert_eq!(shown(60, 60, 2), None, "the screen holds it already");
        assert_eq!(shown(30, 60, 1), Some((60, 1, 30)));
        assert_eq!(shown(30, 60, 2), Some((60, 2, 60)), "the game's 30, shown as 60");
        assert_eq!(shown(30, 60, 4), Some((60, 2, 60)), "no room for more");
        assert_eq!(shown(30, 120, 3), Some((90, 3, 90)));
        assert_eq!(shown(60, 144, 2), Some((120, 2, 120)));
        assert_eq!(shown(45, 60, 2), Some((45, 1, 45)), "one of each fits: none made");
        assert_eq!(shown(30, 0, 2), Some((60, 2, 60)), "an unknown screen is a usual one");
        // Whatever the choices, Gamescope's limit is a whole share of its refresh (else it rounds up).
        for hz in [60, 75, 90, 120, 144, 165, 240] { for fps in 24..hz { for n in 1..=4 {
            let p = Pace::new(fps, hz, n).unwrap();
            assert!(p.refresh <= hz && p.refresh % p.shown(n) == 0 && p.shown(n) >= fps, "{fps} at {hz}, {n}x: {p:?}");
        } } }
    }

    #[test]
    fn the_settings_become_gamescopes_arguments() {
        let caps = Caps::parse(HELP);
        let args = |cfg: &Config, screen: Screen| Look::new(cfg, &caps, screen).args.join(" ");
        let mut cfg = Config::default();
        assert_eq!(args(&cfg, AT_144), "", "as it comes, nothing is asked of it");
        (cfg.game_vrr, cfg.game_hdr, cfg.game_fps, cfg.game_filter, cfg.game_sharp) = (true, true, 72, "FSR".into(), 20);
        assert_eq!(args(&cfg, AT_144), "--framerate-limit 72 --adaptive-sync --hdr-enabled -F fsr --sharpness 0");
        assert_eq!(args(&cfg, Screen { hz: 60, can: Default::default(), ..AT_144 }), "-F fsr --sharpness 0", "a plain 60 Hz screen");
        assert!(!Look::new(&cfg, &caps, Screen { can: Default::default(), ..AT_144 }).hdr);
        assert_eq!(Look::new(&cfg, &Caps::default(), AT_144), Look::default(), "an old Gamescope isn't given what it doesn't know");
        cfg = Config { game_filter: "Integer".into(), ..Default::default() };
        assert_eq!(args(&cfg, AT_144), "-S integer -F nearest");
        cfg.game_filter = "Pixel".into();
        assert_eq!(args(&cfg, AT_144), "-F pixel");
        cfg = Config { game_fps: 30, ..Default::default() };
        let look = Look::new(&cfg, &caps, Screen { hz: 100, ..AT_144 });
        let c = wrap(&Command::new("game"), Screen { hz: 100, ..AT_144 }, &look, Path::new("/x"));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[8..14], ["-r", "90", "--framerate-limit", "30", "-f", "--"], "a refresh the limit divides");
    }

    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn frame_generation_is_told_what_the_limit_leaves_it() {
        let cfg = Config { game_fps: 30, framegen: "4x".into(), ..Default::default() };
        let (told, hz) = Pace::new(30, 60, 4).unwrap().apply(&cfg);
        assert_eq!((told.framegen.as_str(), told.framegen_pace.as_str(), hz), ("2x", "Even", 60));
        let (told, hz) = Pace::new(30, 60, 1).unwrap().apply(&Config { framegen: "Off".into(), ..cfg });
        assert_eq!((told.framegen.as_str(), told.framegen_pace.as_str(), hz), ("Off", "Free", 30));
    }

    #[test]
    fn the_game_runs_inside_gamescope_with_its_own_environment() {
        let mut game = Command::new("/games/Hades/start");
        game.arg("--fast").env("MANGOHUD", "1").env_remove("LD_PRELOAD").current_dir("/games/Hades");
        let c = wrap(&game, AT_144, &Look::default(), Path::new("/run/user/1000/x.display"));
        assert_eq!(c.get_program(), "gamescope");
        let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[..12], ["-W", "2560", "-H", "1440", "-w", "2560", "-h", "1440", "-r", "144", "-f", "--"]);
        let env_at = args.iter().position(|a| a == "env").unwrap();
        assert_eq!(args[env_at + 1..env_at + 4], ["-u", "LD_PRELOAD", "MANGOHUD=1"], "unset first, then set");
        assert!(args.ends_with(&["/run/user/1000/x.display".into(), "/games/Hades/start".into(), "--fast".into()]));
        assert_eq!(c.get_envs().count(), 0, "Gamescope itself gets nothing of the game's");
        assert_eq!(c.get_current_dir(), Some(Path::new("/games/Hades")));
    }

    #[test]
    #[cfg(unix)]
    fn the_first_line_writes_the_display_then_becomes_the_game() {
        let dir = std::env::temp_dir().join(format!("swarmplay-gs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let info = dir.join("x.display");
        let out = Command::new("sh").args(["-c", FIRST]).arg(&info).args(["sh", "-c", "echo game"]).env("DISPLAY", ":7").env("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-3").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "game");
        assert_eq!(read_display(&info).as_deref(), Some(":7"));
        assert_eq!(std::fs::read_to_string(&info).unwrap().lines().nth(1), Some("gamescope-3"));
        assert_eq!(read_display(&dir.join("none")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_the_stream_of_its_own_gamescope() {
        let dump = serde_json::json!([
            { "id": 40, "type": "PipeWire:Interface:Client", "info": { "props": { "application.process.id": 111 } } },
            { "id": 41, "type": "PipeWire:Interface:Client", "info": { "props": { "pipewire.sec.pid": 222 } } },
            { "id": 50, "type": "PipeWire:Interface:Node", "info": { "props": { "node.name": "gamescope", "media.class": "Video/Source", "client.id": 40, "object.serial": 900 } } },
            { "id": 51, "type": "PipeWire:Interface:Node", "info": { "props": { "node.name": "gamescope", "media.class": "Video/Source", "client.id": 41, "object.serial": 901 } } },
            { "id": 52, "type": "PipeWire:Interface:Node", "info": { "props": { "node.name": "alsa_output", "media.class": "Audio/Sink", "client.id": 41, "object.serial": 902 } } },
        ]);
        assert_eq!(node_in(&dump, 222).as_deref(), Some("901"));
        assert_eq!(node_in(&dump, 111).as_deref(), Some("900"));
        assert_eq!(node_in(&dump, 333), None, "two streams, neither its own");
    }

    #[test]
    fn reads_the_window_gamescope_has_in_front() {
        assert_eq!(focused_window("GAMESCOPE_FOCUSED_WINDOW(CARDINAL) = 4194306"), Some(4194306));
        assert_eq!(focused_window("GAMESCOPE_FOCUSED_WINDOW(CARDINAL) = 0"), None);
        assert_eq!(focused_window("GAMESCOPE_FOCUSED_WINDOW:  not found."), None);
    }

    #[test]
    fn gstreamer_words_keep_quoted_paths_whole() {
        assert_eq!(shell_words(r#"filesink location="/a b/c \"d\".png" ! x"#), vec!["filesink", r#"location=/a b/c "d".png"#, "!", "x"]);
    }

    /// The real thing, on a PC with Gamescope, GStreamer and ffmpeg (not in CI): a headless
    /// Gamescope playing glxgears; a screenshot, a recording, the recent play saved.
    /// `cargo test -- --ignored captures_a_real_gamescope` (needs `glxgears`).
    #[test]
    #[ignore]
    fn captures_a_real_gamescope() {
        let root = std::env::temp_dir().join(format!("swarmplay-gs-live-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut gs = Command::new("gamescope").args(["--backend", "headless", "-W", "1280", "-H", "720", "--", "glxgears"])
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("gamescope");
        let pid = gs.id();
        std::thread::sleep(Duration::from_secs(3));
        let shot = root.join("shot.png");
        screenshot(pid, &shot).expect("screenshot");
        assert!(shot.metadata().unwrap().len() > 1000);
        // The recent play, kept; a recording from the middle of it.
        session_started(pid, 30);
        assert!(CAPTURE.lock().unwrap().is_some(), "capturing");
        std::thread::sleep(Duration::from_secs(5));
        record_start(pid, &root.join("rec")).unwrap();
        assert!(recording());
        std::thread::sleep(Duration::from_secs(4));
        let rec = record_stop().unwrap().expect("a video");
        let recent = save_recent(&root.join("recent"), 30).unwrap();
        tidy();
        session_ended();
        assert!(CAPTURE.lock().unwrap().is_none());
        // A recording without the recent play kept: its own capture, gone with it.
        record_start(pid, &root.join("alone")).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let alone = record_stop().unwrap().expect("a video");
        assert!(CAPTURE.lock().unwrap().is_none());
        let _ = gs.kill();
        let _ = gs.wait();
        let secs = |p: &Path| -> f64 {
            let out = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(p).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0.0)
        };
        let (r, n, a) = (secs(&rec), secs(&recent), secs(&alone));
        eprintln!("recording {r:.1} s · recent {n:.1} s · alone {a:.1} s · {}", root.display());
        assert!((3.0..9.0).contains(&r), "the recording is about its 4 s: {r}");
        assert!(n >= 8.0, "the recent play holds the whole session so far: {n}");
        assert!((1.5..6.0).contains(&a), "{a}");
        assert!(pieces_dir().read_dir().map_or(true, |mut d| d.next().is_none()), "no pieces left");
    }

    #[test]
    fn a_limit_changes_in_a_running_gamescope_only_where_it_holds_evenly() {
        assert_eq!(Pace::live(30, 60), Some(Pace { fps: 30, refresh: 60 }));
        assert_eq!(Pace::live(0, 60), None, "no limit");
        assert_eq!(Pace::live(60, 60), None, "nothing to hold");
        assert_eq!(Pace::live(48, 60), None, "waits for the next start, at a rate that fits it");
        let p = Pace::live(30, 60).unwrap();
        assert_eq!((p.shown(1), p.shown(2), p.shown(4)), (30, 60, 60), "generated frames count on top, no more than fit");
    }

    #[test]
    fn every_filter_has_its_own_picture_in_a_running_gamescope() {
        let all: std::collections::HashSet<_> = FILTERS.into_iter().map(filter_props).collect();
        assert_eq!(all.len(), FILTERS.len());
        assert_eq!(filter_props("nonsense"), filter_props("Linear"));
    }

    #[test]
    fn pieces_are_found_in_order() {
        let dir = std::env::temp_dir().join(format!("swarmplay-pieces-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in [10, 2, 1] { std::fs::write(dir.join(format!("piece{n:05}.ts")), b"x").unwrap(); }
        std::fs::write(dir.join("other.txt"), b"x").unwrap();
        assert_eq!(pieces(&dir).iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![1, 2, 10]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

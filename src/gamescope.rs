//! Games in Gamescope, as on a console: every game SwarmPlay starts on a desktop plays inside its
//! own Gamescope (Valve's game compositor, the one SteamOS runs), full screen on the launcher's
//! monitor. Gamescope then does what a desktop can't do well for a game:
//!
//! - The in-game overlay is a window of Gamescope's own (src/overlay_host.rs), drawn over the game
//!   by Gamescope with the game blurred behind it, and given the input only while the panel is up.
//!   The desktop sees one window the whole time, so nothing fights over the focus, and nothing
//!   paints black behind the panel (Mutter does behind a full-screen Wayland window).
//! - The game's picture is a PipeWire stream (Gamescope's `gamescope` node): screenshots, recordings
//!   and the last minutes of play ("Save recent gameplay") come from it, encoded on the graphics card
//!   (NVENC, VA-API) with GStreamer, as a console's capture is.
//!
//! The game itself runs under `env` inside Gamescope, so what SwarmPlay sets for it (MangoHud,
//! Proton's options) reaches the game and not Gamescope; a small `sh` line first writes the
//! X display Gamescope gives it to a file, which is how SwarmPlay finds the game's screen.

use crate::sys::libc;
use crate::util::{cache_dir, now_secs};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tr::tr;

/// A screen for the game: the launcher's monitor, in pixels, and its refresh rate (0: unknown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub w: u32,
    pub h: u32,
    pub hz: u32,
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

/// Run in the game's place: writes `$DISPLAY` to the file named first (whole, or not at all), then
/// becomes the game.
const FIRST: &str = r#"printf '%s\n' "$DISPLAY" > "$0.part" && mv -f "$0.part" "$0"; exec "$@""#;

/// `command`, inside a Gamescope the size of `screen`, full screen. What `command` sets in the
/// environment goes to the game alone (through `env`), so Gamescope itself doesn't load MangoHud.
pub fn wrap(command: &Command, screen: Screen, info: &Path) -> Command {
    let mut c = Command::new("gamescope");
    let (w, h) = (screen.w.to_string(), screen.h.to_string());
    // The game's size and the screen's: the same, so nothing is scaled.
    c.args(["-W", &w, "-H", &h, "-w", &w, "-h", &h]);
    if screen.hz > 0 { c.args(["-r", &screen.hz.to_string()]); }
    c.args(["-f", "--", "env"]);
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
    std::fs::read_to_string(info).ok().map(|s| s.trim().to_string()).filter(|s| s.starts_with(':'))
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

    #[test]
    fn the_game_runs_inside_gamescope_with_its_own_environment() {
        let mut game = Command::new("/games/Hades/start");
        game.arg("--fast").env("MANGOHUD", "1").env_remove("LD_PRELOAD").current_dir("/games/Hades");
        let c = wrap(&game, Screen { w: 2560, h: 1440, hz: 144 }, Path::new("/run/user/1000/x.display"));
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
        let out = Command::new("sh").args(["-c", FIRST]).arg(&info).args(["sh", "-c", "echo game"]).env("DISPLAY", ":7").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "game");
        assert_eq!(read_display(&info).as_deref(), Some(":7"));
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
    fn pieces_are_found_in_order() {
        let dir = std::env::temp_dir().join(format!("swarmplay-pieces-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in [10, 2, 1] { std::fs::write(dir.join(format!("piece{n:05}.ts")), b"x").unwrap(); }
        std::fs::write(dir.join("other.txt"), b"x").unwrap();
        assert_eq!(pieces(&dir).iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![1, 2, 10]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

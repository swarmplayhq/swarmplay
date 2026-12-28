//! Frame generation: between two frames of the game, the graphics card makes the ones in the
//! middle, so 30 a second show as 60 (docs/FRAMEGEN.md). The work is done by a Vulkan layer of
//! SwarmPlay's own (framegen/, embedded here), loaded into every game it starts and pointed at a
//! config file it reads again when it changes, as MangoHud is (src/perf_hud.rs): the in-game panel
//! (PS → Frames) and Settings change it while the game runs. Off, the layer passes everything on.
//!
//! It works on Vulkan games: DXVK and VKD3D under Proton or Wine, shadPS4, KytyPS5, native ones.

use crate::util::{cache_dir, config_dir, data_dir};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use crate::config::Config;

/// The layer, built by build.rs (empty where there's none: Windows, other processors).
const LAYER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/swarmplay_framegen.so"));
/// Turns the layer on, in the games SwarmPlay starts only (its manifest's enable_environment).
const ENABLE: &str = "SWARMPLAY_FRAMEGEN";

/// The choices, as saved in the config: how many frames are shown for each of the game's.
pub const LEVELS: [&str; 4] = ["Off", "2x", "3x", "4x"];
pub const QUALITIES: [&str; 2] = ["Performance", "Quality"];
/// As many as the screen has room for, the game never slowed; or always that many, evenly, the game
/// held to the pace they fit at.
pub const PACES: [&str; 2] = ["Free", "Even"];

/// What the screen SwarmPlay is on shows in a second (0: not known), for games outside a Gamescope.
static SCREEN_HZ: AtomicU32 = AtomicU32::new(0);
pub fn set_screen_hz(hz: u32) { SCREEN_HZ.store(hz, Ordering::Relaxed); }

pub fn label(level: &str) -> String {
    match index(level) { 0 => tr::tr!("Off"), i => LEVELS[i].into() }
}

pub fn quality_label(key: &str) -> String {
    if key == "Quality" { tr::tr!("Quality") } else { tr::tr!("Performance") }
}

pub fn pace_label(key: &str) -> String {
    if key == "Even" { tr::tr!("Even steps") } else { tr::tr!("Keep the game's speed") }
}

/// The choices as they come with SwarmPlay: off, light, and never in the game's way.
pub fn reset(cfg: &mut Config) {
    let new = Config::default();
    (cfg.framegen, cfg.framegen_quality, cfg.framegen_pace) = (new.framegen, new.framegen_quality, new.framegen_pace);
}

/// A choice's place in LEVELS (an unknown one is Off).
pub fn index(level: &str) -> usize {
    LEVELS.iter().position(|l| *l == level).unwrap_or(0)
}

/// The choice `dir` steps from `level`, going round.
pub fn step(level: &str, dir: i32) -> &'static str {
    LEVELS[(index(level) as i32 + dir).rem_euclid(LEVELS.len() as i32) as usize]
}

/// This build of SwarmPlay has the layer.
pub fn available() -> bool {
    !LAYER.is_empty()
}

fn config_path() -> PathBuf { config_dir().join("framegen.conf") }
fn status_path() -> PathBuf { cache_dir().join("framegen.status") }

fn config_text(cfg: &Config, hz: u32) -> String {
    format!("# Written by SwarmPlay (Settings → Screen and video → Frame generation): changes here are replaced.\nframes={}\nquality={}\npace={}\nhz={}\n",
        index(&cfg.framegen) + 1, if cfg.framegen_quality == "Quality" { "quality" } else { "performance" },
        if cfg.framegen_pace == "Even" { "even" } else { "free" }, if hz == 0 { 60 } else { hz })
}

/// The config file, at the player's choices; a running game takes them up at once.
pub fn write(cfg: &Config) {
    if !available() { return; }
    let (path, text) = (config_path(), config_text(cfg, SCREEN_HZ.load(Ordering::Relaxed)));
    if std::fs::read_to_string(&path).is_ok_and(|t| t == text) { return; }
    match put(&path, text.as_bytes()) {
        Ok(()) => crate::log!("frame generation: {}, {}, {}", cfg.framegen, cfg.framegen_quality, cfg.framegen_pace),
        Err(e) => crate::log!("couldn't write {}: {e}", path.display()),
    }
}

/// `bytes` at `path`, whole or not at all: a game may be reading it, or running it.
fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) { return Ok(()); }
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let mut part = path.as_os_str().to_owned();
    part.push(format!(".{}.part", std::process::id()));
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, path).inspect_err(|_| { let _ = std::fs::remove_file(&part); })
}

/// What the loader reads to find the layer. A path of its own, not a name: it's in no library folder.
fn manifest(library: &Path) -> String {
    serde_json::json!({ "file_format_version": "1.0.0", "layer": {
        "name": "VK_LAYER_SWARMPLAY_frame_generation", "type": "GLOBAL", "library_path": library, "api_version": "1.4.0",
        "implementation_version": "1", "description": "SwarmPlay's frame generation",
        "enable_environment": { ENABLE: "1" }, "disable_environment": { "DISABLE_SWARMPLAY_FRAMEGEN": "1" },
    } }).to_string()
}

/// The layer and its manifest in place, under `data` (~/.local/share: where the loader looks, and
/// Proton's container with it).
fn install(ours: &Path, data: &Path) -> std::io::Result<()> {
    let library = ours.join("framegen/libswarmplay_framegen.so");
    put(&library, LAYER)?;
    put(&data.join("vulkan/implicit_layer.d/VkLayer_SWARMPLAY_frame_generation.json"), manifest(&library).as_bytes())
}

/// A game's command with the layer in it, at the player's choices; `hz`: its Gamescope's, if it has one.
pub fn prepare(command: &mut Command, cfg: &Config, hz: Option<u32>) {
    if !available() { return; }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| crate::util::expand_home("~/.local/share"));
    if let Err(e) = install(&data_dir(), &data) { return crate::log!("frame generation: couldn't put the layer in place: {e}"); }
    if let Some(hz) = hz.filter(|hz| *hz > 0) { set_screen_hz(hz); }
    write(cfg);
    let _ = std::fs::remove_file(status_path());
    command.env(ENABLE, "1").env("SWARMPLAY_FRAMEGEN_CONFIG", config_path()).env("SWARMPLAY_FRAMEGEN_STATUS", status_path());
    // One of them at a time: Lossless Scaling's layer (both its versions) would make frames of ours.
    if index(&cfg.framegen) > 0 { command.env("DISABLE_LSFG", "1").env("DISABLE_LSFGVK", "1"); }
}

/// What the layer says it's doing (framegen/src/conf.rs writes it each second).
#[derive(serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Status { pub game_fps: f32, pub shown_fps: f32, pub state: String }

/// The running game's, if it presented anything in the last seconds.
pub fn status() -> Option<Status> {
    let path = status_path();
    let age = path.metadata().ok()?.modified().ok()?.elapsed().unwrap_or_default();
    if age.as_secs() >= 4 { return None; }
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The choice and how it's going, for under the panel's button: "2x · 30 → 60", or "2x · 60 fps"
/// for a game that fills the screen by itself.
pub fn words(level: &str, status: Option<&Status>) -> String {
    let name = label(level);
    match status {
        _ if index(level) == 0 => name,
        Some(s) if s.state == "on" && s.shown_fps > s.game_fps + 1.0 => format!("{name} · {:.0} → {:.0}", s.game_fps, s.shown_fps),
        Some(s) if s.state == "idle" => format!("{name} · {:.0} fps", s.game_fps),
        Some(s) if s.state == "failed" || s.state == "unsupported" => tr::tr!("Not in this game"),
        _ => name,
    }
}

/// The game alone already shows (nearly) all a screen of `hz` can: more frames would only hold it back.
pub fn needless(status: Option<&Status>, hz: u32) -> bool {
    hz > 0 && status.is_some_and(|s| s.state == "off" && s.game_fps >= hz as f32 * 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(state: &str, game_fps: f32, shown_fps: f32) -> Status { Status { state: state.into(), game_fps, shown_fps } }

    #[test]
    fn choices_go_round_and_unknown_ones_are_off() {
        assert_eq!(step("Off", 1), "2x");
        assert_eq!(step("4x", 1), "Off");
        assert_eq!(step("Off", -1), "4x");
        assert_eq!(index("8x"), 0);
        let cfg = |level: &str, quality: &str, pace: &str| Config { framegen: level.into(), framegen_quality: quality.into(), framegen_pace: pace.into(), ..Default::default() };
        assert!(config_text(&cfg("2x", "Performance", "Even"), 144).ends_with("frames=2\nquality=performance\npace=even\nhz=144\n"));
        assert!(config_text(&cfg("nonsense", "", ""), 0).ends_with("frames=1\nquality=performance\npace=free\nhz=60\n"));
    }

    #[test]
    fn as_it_comes_its_off_and_never_slows_a_game() {
        let mut cfg = Config { framegen: "4x".into(), framegen_quality: "Quality".into(), framegen_pace: "Even".into(), text_size: 130, ..Default::default() };
        reset(&mut cfg);
        assert_eq!((cfg.framegen.as_str(), cfg.framegen_quality.as_str(), cfg.framegen_pace.as_str()), ("Off", "Performance", "Free"));
        assert_eq!(cfg.text_size, 130, "nothing else changes");
    }

    #[test]
    fn the_panel_says_what_the_game_draws_and_what_shows() {
        assert_eq!(words("2x", Some(&at("on", 30.2, 60.1))), "2x · 30 → 60");
        assert_eq!(words("2x", Some(&at("idle", 59.8, 59.8))), "2x · 60 fps", "nothing to fill");
        assert_eq!(words("2x", None), "2x", "nothing heard yet");
        assert_eq!(words("2x", Some(&at("off", 60.0, 60.0))), "2x", "not taken up yet");
    }

    #[test]
    fn a_game_at_the_screens_own_rate_needs_none() {
        assert!(needless(Some(&at("off", 59.9, 59.9)), 60));
        assert!(!needless(Some(&at("off", 34.0, 34.0)), 60));
        assert!(!needless(Some(&at("on", 60.0, 120.0)), 60), "only told while it's off");
        assert!(!needless(Some(&at("off", 60.0, 60.0)), 0), "an unknown screen");
    }

    #[test]
    fn the_layer_goes_in_place_once_and_only_for_swarmplays_games() {
        let t = tempfile::tempdir().unwrap();
        let (ours, data) = (t.path().join("swarmplay"), t.path().join("share"));
        install(&ours, &data).unwrap();
        let file = data.join("vulkan/implicit_layer.d/VkLayer_SWARMPLAY_frame_generation.json");
        let m: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(m["layer"]["enable_environment"][ENABLE], "1", "inert everywhere else");
        assert_eq!(std::fs::read(m["layer"]["library_path"].as_str().unwrap()).unwrap(), LAYER);
        let first = file.metadata().unwrap().modified().unwrap();
        install(&ours, &data).unwrap();
        assert_eq!(file.metadata().unwrap().modified().unwrap(), first, "left alone when it's the same");
        assert_eq!(std::fs::read_dir(ours.join("framegen")).unwrap().count(), 1, "no parts left behind");
    }

    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn linux_builds_have_the_layer() {
        assert!(LAYER.starts_with(b"\x7fELF"));
        assert!(LAYER.windows(39).any(|w| w == b"vkNegotiateLoaderLayerInterfaceVersion\0"));
    }
}

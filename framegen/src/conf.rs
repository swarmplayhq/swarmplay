//! What the player chose, read again while the game runs, and what the layer says it's doing.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// SwarmPlay's file (src/framegen.rs writes it): `frames=2`, `quality=performance`, `pace=free` and `hz=60`, one a line.
pub const CONFIG: &str = "SWARMPLAY_FRAMEGEN_CONFIG";
/// Where the layer writes what it's doing, for SwarmPlay to show.
pub const STATUS: &str = "SWARMPLAY_FRAMEGEN_STATUS";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Frames shown for each one the game draws, at most: 1 (off) to 4.
    pub frames: u32,
    pub quality: bool,
    /// Always that many, the game held to the pace of it; or as many as fit (src/pace.rs).
    pub even: bool,
    /// What the screen shows in a second.
    pub hz: u32,
}

pub const OFF: Choice = Choice { frames: 1, quality: false, even: false, hz: 60 };

pub fn parse(text: &str) -> Choice {
    let mut c = OFF;
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        match (k.trim(), v.trim()) {
            ("frames", v) => c.frames = v.parse().map_or(1, |n: u32| n.clamp(1, 4)),
            ("quality", v) => c.quality = v == "quality",
            ("pace", v) => c.even = v == "even",
            ("hz", v) => c.hz = v.parse().ok().filter(|n| (24..=1000).contains(n)).unwrap_or(OFF.hz),
            _ => {}
        }
    }
    c
}

/// The file, looked at (its time only) a few times a second.
pub struct Watch { path: Option<PathBuf>, looked: Option<Instant>, time: Option<SystemTime>, choice: Choice }

impl Watch {
    pub fn new() -> Watch {
        Watch { path: std::env::var_os(CONFIG).map(PathBuf::from), looked: None, time: None, choice: OFF }
    }

    pub fn now(&mut self) -> Choice {
        let Some(path) = &self.path else { return OFF };
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) { return self.choice; }
        self.looked = Some(Instant::now());
        let time = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if time.is_none() || time != self.time {
            // A file caught half written reads as off for a moment, and is read again: its time is new.
            if let Ok(text) = std::fs::read_to_string(path) { self.choice = parse(&text); self.time = time; }
        }
        self.choice
    }
}

/// Counts frames, and writes a line about once a second.
pub struct Meter { path: Option<PathBuf>, since: Instant, game: u32, made: u32, ms: f32 }

impl Meter {
    pub fn new() -> Meter {
        Meter { path: std::env::var_os(STATUS).map(PathBuf::from), since: Instant::now(), game: 0, made: 0, ms: 0.0 }
    }

    /// The game presented a frame, and `made` were shown before it; `ms`: what they cost the card.
    pub fn frame(&mut self, made: u32, ms: Option<f32>, size: (u32, u32), state: &str) {
        self.game += 1;
        self.made += made;
        if let Some(ms) = ms { self.ms = if self.ms == 0.0 { ms } else { self.ms * 0.9 + ms * 0.1 }; }
        let s = self.since.elapsed().as_secs_f32();
        if s < 1.0 { return; }
        // On, with nothing to do: the game fills the screen by itself.
        let state = if state == "on" && self.made == 0 { "idle" } else { state };
        if let Some(path) = &self.path {
            let line = format!("{{\"pid\":{},\"game_fps\":{:.1},\"shown_fps\":{:.1},\"ms\":{:.2},\"w\":{},\"h\":{},\"state\":\"{state}\"}}\n",
                std::process::id(), self.game as f32 / s, (self.game + self.made) as f32 / s, self.ms, size.0, size.1);
            let part = path.with_extension("part");
            if std::fs::write(&part, line).is_ok() { let _ = std::fs::rename(&part, path); }
        }
        (self.since, self.game, self.made) = (Instant::now(), 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_read_and_nonsense_is_off() {
        assert_eq!(parse("# x\nframes=2\nquality=quality\n"), Choice { frames: 2, quality: true, ..OFF });
        assert_eq!(parse("frames = 9\nquality=performance"), Choice { frames: 4, ..OFF });
        assert_eq!(parse("frames=2\npace=even\nhz=144"), Choice { frames: 2, even: true, hz: 144, ..OFF });
        assert_eq!(parse("pace=\nhz=0"), OFF, "an unknown screen is taken for a 60 Hz one");
        assert_eq!(parse("frames=many"), OFF);
        assert_eq!(parse(""), OFF);
    }
}

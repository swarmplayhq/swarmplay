//! Settings → Screen and video → Game picture: what Gamescope does to a game's picture. A row shows
//! only when games play in Gamescope, the installed one takes it (gamescope::Caps) and, for VRR and
//! HDR, the display says it can (src/edid.rs). What they become is gamescope::Look.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::config::Config;
use crate::edid::Can;
use crate::gamescope::Caps;
use crate::settings::SId;
use crate::SettingData;
use slint::winit_030::{winit, WinitWindowAccessor};
use slint::ComponentHandle;
use tr::tr;

/// What the picture can be here.
pub struct Picture {
    pub caps: &'static Caps,
    pub can: Can,
}

impl Picture {
    pub fn vrr(&self) -> bool { self.caps.vrr && self.can.vrr }
    pub fn hdr(&self) -> bool { self.caps.hdr && self.can.hdr }
}

/// The frame limits worth offering on a screen of `hz`: those it can show evenly (every so many of
/// its refreshes), 30 and 60 always, any of them when the screen follows the game (`vrr`); and the
/// one `chosen` already. 0, no limit, first.
fn limits(hz: u32, vrr: bool, chosen: u32) -> Vec<u32> {
    let hz = if hz == 0 { 60 } else { hz };
    let mut all: Vec<u32> = [30, 36, 40, 48, 60, 72, 90, 120, 144].into_iter()
        .filter(|f| *f < hz && (vrr || hz % f == 0 || matches!(f, 30 | 60))).collect();
    if chosen > 0 && !all.contains(&chosen) { all.push(chosen); all.sort(); }
    all.insert(0, 0);
    all
}

pub fn fps_label(fps: u32) -> String {
    if fps == 0 { tr!("No limit") } else { tr!("{} fps", fps) }
}

pub fn filter_label(key: &str) -> String {
    match key {
        "FSR" => tr!("Sharp (FSR)"),
        "NIS" => tr!("Sharp (NIS)"),
        "Integer" => tr!("Whole pixels"),
        "Pixel" => tr!("Pixel art"),
        _ => tr!("Smooth"),
    }
}

pub fn fps_help(cfg: &Config) -> String {
    if cfg.game_fps > 0 && crate::framegen::index(&cfg.framegen) > 0 { tr!("The game's own frames: frame generation adds its frames on top") }
    else { tr!("Steadier, cooler and quieter · from the next game") }
}

pub fn filter_help(key: &str) -> String {
    match key {
        "Integer" => tr!("Every pixel as a whole square, with a border when it doesn't fit"),
        "Pixel" => tr!("Clean edges for old 2D games, at any size"),
        _ => tr!("For a game drawing smaller than the screen: how it's made to fill it · from the next game"),
    }
}

pub fn vrr_help() -> String {
    tr!("The screen waits for each frame: smoother, no tearing · your desktop's own VRR setting must be on too")
}

pub fn hdr_help() -> String {
    tr!("Brighter lights and richer colors, in games that have it · your desktop's own HDR setting must be on too")
}

impl App {
    /// What the screen SwarmPlay (and its games) are on can do. Gamescope passes VRR and HDR on to
    /// the desktop on Wayland only.
    pub fn screen_can(&self) -> Can {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("SWARMPLAY_DRM").is_none() { return Can::default(); }
        let name = self.ui().window().with_winit_window(|win: &winit::window::Window| win.current_monitor().or_else(|| win.primary_monitor())?.name()).flatten();
        crate::edid::display(&name.unwrap_or_default())
    }

    /// What a game's picture can be, with these settings. None: no Gamescope to do it.
    pub fn picture_can(&self, cfg: &Config) -> Option<Picture> {
        if !cfg.game_gamescope || !crate::gamescope::usable() { return None; }
        Some(Picture { caps: crate::gamescope::caps()?, can: self.screen_can() })
    }

    /// The frame limits to choose from, with these settings on this screen.
    pub fn fps_choices(&self, cfg: &Config) -> Vec<u32> {
        limits(self.screen_hz(), cfg.game_vrr && self.picture_can(cfg).is_some_and(|p| p.vrr()), cfg.game_fps)
    }

    pub fn picture_rows(&self, cfg: &Config) -> Vec<(SId, SettingData)> {
        let Some(p) = self.picture_can(cfg) else { return Vec::new() };
        let row = |kind: i32, label: String, help: String| SettingData { kind, label: label.into(), help: help.into(), ..Default::default() };
        let mut rows = Vec::new();
        if p.caps.limit {
            let mut r = row(3, tr!("Frame rate limit"), fps_help(cfg));
            r.value = fps_label(cfg.game_fps).into();
            rows.push((SId::GameFps, r));
        }
        if p.caps.filters.len() > 1 {
            let mut r = row(3, tr!("Upscaling"), filter_help(&cfg.game_filter));
            r.value = filter_label(&cfg.game_filter).into();
            rows.push((SId::GameFilter, r));
            if p.caps.sharp && matches!(cfg.game_filter.as_str(), "FSR" | "NIS") {
                let mut r = row(3, tr!("Sharpness"), tr!("Higher brings out edges, and noise with them · from the next game"));
                let sharp = cfg.game_sharp.min(20);
                (r.value, r.has_bar, r.bar) = ((sharp / 2).to_string().into(), true, sharp as f32 / 20.0);
                rows.push((SId::GameSharp, r));
            }
        }
        if p.vrr() {
            let mut r = row(2, tr!("Variable refresh rate (VRR)"), vrr_help());
            r.on = cfg.game_vrr;
            rows.push((SId::GameVrr, r));
        }
        if p.hdr() {
            let mut r = row(2, tr!("HDR"), hdr_help());
            r.on = cfg.game_hdr;
            rows.push((SId::GameHdr, r));
        }
        rows
    }

    /// A row pressed. False: not one of these.
    pub fn picture_activate(&mut self, id: SId) -> bool {
        let on = { let c = self.cfg.lock().unwrap(); match id { SId::GameVrr => c.game_vrr, SId::GameHdr => c.game_hdr, _ => false } };
        self.picture_change(id, if on { -1 } else { 1 })
    }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn picture_change(&mut self, id: SId, dir: i32) -> bool {
        let cfg = self.cfg.lock().unwrap().clone();
        let around = |at: Option<usize>, n: usize| (at.unwrap_or(0) as i32 + dir).rem_euclid(n.max(1) as i32) as usize;
        let mut heard = Sound::Move;
        match id {
            SId::GameFps => {
                let all = self.fps_choices(&cfg);
                let next = all[around(all.iter().position(|f| *f == cfg.game_fps), all.len())];
                self.save_cfg(|c| c.game_fps = next);
            }
            SId::GameFilter => {
                let all = crate::gamescope::caps().map(|c| c.filters.clone()).unwrap_or_default();
                let Some(next) = all.get(around(all.iter().position(|f| *f == cfg.game_filter), all.len())) else { return true };
                self.save_cfg(|c| c.game_filter = next.to_string());
            }
            // A level: it stops at its ends.
            SId::GameSharp => {
                let next = (cfg.game_sharp.min(20) as i32 / 2 * 2 + dir.signum() * 2).clamp(0, 20) as _;
                if next == cfg.game_sharp { return true; }
                self.save_cfg(|c| c.game_sharp = next);
            }
            SId::GameVrr | SId::GameHdr => {
                let on = dir > 0;
                self.save_cfg(|c| if id == SId::GameVrr { c.game_vrr = on } else { c.game_hdr = on });
                heard = if on { Sound::ToggleOn } else { Sound::ToggleOff };
            }
            _ => return false,
        }
        audio::play(heard);
        self.refresh_settings();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_those_the_screen_shows_evenly() {
        assert_eq!(limits(60, false, 0), [0, 30]);
        assert_eq!(limits(120, false, 0), [0, 30, 40, 60]);
        assert_eq!(limits(144, false, 0), [0, 30, 36, 48, 60, 72]);
        assert_eq!(limits(144, true, 0), [0, 30, 36, 40, 48, 60, 72, 90, 120], "a screen that follows the game takes any");
        assert_eq!(limits(0, false, 0), [0, 30], "an unknown screen");
        assert_eq!(limits(60, false, 72), [0, 30, 72], "one chosen on another screen stays");
    }
}

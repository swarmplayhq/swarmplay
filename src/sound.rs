//! Sound, in Settings → Sound: the system's volume, mute and where sound goes (PipeWire or
//! PulseAudio, through pactl), then the system sounds and the home screen music (src/audio.rs).
//! Read in the background while Settings is open (it can change from elsewhere); changed at once.

use crate::app::*;
use crate::os::system::{self, Output};
use crate::settings::SId;
use crate::SettingData;
use std::process::Command;
use tr::tr;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The default output's volume, 0–150 (None: no pactl, or no output).
    pub volume: Option<u8>,
    pub muted: bool,
    pub outputs: Vec<Output>,
    pub output: Option<usize>,
    /// The default microphone muted (None: there's none, only a speaker's monitor).
    pub mic_muted: Option<bool>,
}

fn pactl(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// "Volume: front-left: 64001 /  98% / -0.62 dB, ..." → 98.
fn parse_volume(text: &str) -> Option<u8> {
    let pct = text.split('%').next()?.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    pct.parse::<u16>().ok().map(|v| v.min(150) as u8)
}

pub fn read() -> State {
    let volume = pactl(&["get-sink-volume", "@DEFAULT_SINK@"]).and_then(|t| parse_volume(&t));
    let muted = pactl(&["get-sink-mute", "@DEFAULT_SINK@"]).is_some_and(|t| t.contains("yes"));
    let (outputs, output) = system::outputs();
    State { volume, muted, outputs, output, mic_muted: mic_muted() }
}

/// The default input's mute, when it is a microphone (with none, PipeWire's default input is an
/// output's monitor).
fn mic_muted() -> Option<bool> {
    let name = pactl(&["get-default-source"])?;
    if name.trim().is_empty() || name.trim().ends_with(".monitor") { return None; }
    pactl(&["get-source-mute", "@DEFAULT_SOURCE@"]).map(|t| t.contains("yes"))
}

/// Mute the microphone, or not.
pub fn set_mic_muted(on: bool) -> Result<(), String> {
    pactl(&["set-source-mute", "@DEFAULT_SOURCE@", if on { "1" } else { "0" }]).map(|_| ()).ok_or_else(|| "pactl failed".into())
}

fn set_volume(percent: u8) -> Result<(), String> {
    pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")]).map(|_| ()).ok_or_else(|| "pactl failed".into())
}

fn set_mute(on: bool) -> Result<(), String> {
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", if on { "1" } else { "0" }]).map(|_| ()).ok_or_else(|| "pactl failed".into())
}

impl App {
    /// Read the sound state in the background (every 3 s at most); Settings follows.
    pub fn sound_poll(&mut self) {
        let now = crate::util::now_secs();
        if self.sound_polling || now - self.sound_polled < 3.0 { return; }
        self.sound_polling = true;
        std::thread::spawn(|| {
            let state = read();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.sound_polling = false;
                app.sound_polled = crate::util::now_secs();
                if app.sound != state {
                    app.sound = state;
                    if app.overlay == Overlay::Settings && app.edit_index < 0 { app.refresh_settings(); }
                    if app.ov_open { app.ov_push(); }
                    if app.overlay == Overlay::ControlCenter { app.cc_push(); }
                }
            }));
        });
    }

    pub fn sound_rows(&self) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let s = &self.sound;
        let (ui_volume, music) = { let c = self.cfg.lock().unwrap(); (c.ui_volume(), c.home_music) };
        let mut rows = Vec::new();
        if let Some(v) = s.volume {
            let mut r = row(3, &tr!("Volume"));
            r.value = if s.muted { tr!("Muted").into() } else { format!("{v}%").into() };
            r.has_bar = true;
            r.bar = if s.muted { 0.0 } else { (v as f32 / 100.0).min(1.0) };
            r.hint = tr!("The whole system's · ◂ ▸ change it").into();
            rows.push((SId::SoundVolume, r));
            let mut r = row(2, &tr!("Mute"));
            r.on = s.muted;
            rows.push((SId::SoundMute, r));
        }
        if !s.outputs.is_empty() {
            let mut r = row(3, &tr!("Sound output"));
            r.value = s.output.and_then(|i| s.outputs.get(i)).map(|o| o.label.clone()).unwrap_or_else(|| tr!("Choose")).into();
            rows.push((SId::SoundOut, r));
        }
        let mut r = row(3, &tr!("System sounds"));
        r.value = if ui_volume == 0 { tr!("Off").into() } else { ui_volume.to_string().into() };
        r.has_bar = true;
        r.bar = ui_volume as f32 / crate::audio::MAX_VOLUME as f32;
        r.hint = tr!("Moving, selecting, opening and notifications · a little quieter over a game · ◂ ▸ change it").into();
        rows.push((SId::Sounds, r));
        let mut r = row(2, &tr!("Home screen music"));
        r.on = music;
        r.hint = tr!("Calm music on Home and in the setup · it stops when a game starts").into();
        rows.push((SId::HomeMusic, r));
        let mut r = row(4, &tr!("Hear the system sounds"));
        r.hint = tr!("A few of them in turn, at the volume set").into();
        rows.push((SId::SoundTest, r));
        rows
    }

    /// The music for what's on screen: the setup's while it's open, Home's everywhere else in
    /// SwarmPlay; none while a game runs (even paused behind Home, as a console's), over a trailer
    /// or a game starting, while the window is in the background, or with the music or the
    /// system sounds off.
    pub fn music_update(&mut self) {
        let on = { let c = self.cfg.lock().unwrap(); c.home_music && c.ui_volume() > 0 };
        let quiet = !on || !self.live.is_empty() || self.intro.covering()
            || matches!(self.overlay, Overlay::Launch | Overlay::Trailer)
            || !crate::display::window_has_focus(&self.ui());
        crate::audio::set_music(match () {
            _ if quiet => None,
            _ if self.in_setup() => Some(crate::audio::Theme::Setup),
            _ => Some(crate::audio::Theme::Home),
        });
    }

    /// A few of the system sounds in turn (Hear the system sounds).
    pub fn sound_test(&mut self) {
        use crate::audio::Sound::*;
        let tour = [(Move, -0.5), (Move, 0.0), (Tile, 0.5), (Select, 0.0), (Open, 0.0), (Notify, 0.0), (Close, 0.0), (Complete, 0.0)];
        for (i, (s, pan)) in tour.into_iter().enumerate() {
            let wait = [0u64, 180, 360, 700, 1150, 1700, 2500, 3100][i];
            slint::Timer::single_shot(std::time::Duration::from_millis(wait), move || crate::audio::play_at(s, pan));
        }
    }

    /// Left/right (or a press) on a Sound row. False: not one.
    pub fn sound_change(&mut self, id: SId, dir: i32) -> bool {
        use crate::audio::{self, Sound};
        let result = match id {
            SId::SoundVolume => {
                let Some(v) = self.sound.volume else { return true };
                let next = (v as i32 + dir.signum() * 5).clamp(0, 100) as u8;
                // Turning it up brings the sound back.
                if self.sound.muted && dir > 0 { let _ = set_mute(false); self.sound.muted = false; }
                let r = set_volume(next).map(|_| self.sound.volume = Some(next));
                // Heard at the new volume, its pitch with it.
                audio::play_step(Sound::Slider, next as usize / 10);
                r
            }
            SId::SoundMute => {
                let on = dir > 0;
                audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
                set_mute(on).map(|_| self.sound.muted = on)
            }
            SId::Sounds => {
                // 0 (off) to 10: ◂ ▸ stop at the ends; a press goes up, and round from 10 to off.
                let now = self.cfg.lock().unwrap().ui_volume() as i32;
                let max = audio::MAX_VOLUME as i32;
                let next = if dir == 2 { (now + 1) % (max + 1) } else { (now + dir.signum()).clamp(0, max) } as u8;
                self.save_cfg(|c| c.set_ui_volume(next));
                audio::set_volume(next);
                // Heard at the new level (nothing, once off).
                audio::play_step(Sound::Slider, next as usize);
                self.music_update();
                self.refresh_settings();
                return true;
            }
            SId::HomeMusic => {
                let on = dir > 0;
                self.save_cfg(|c| c.home_music = on);
                audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
                self.music_update();
                self.refresh_settings();
                return true;
            }
            SId::SoundOut if !self.sound.outputs.is_empty() => {
                let n = self.sound.outputs.len() as i32;
                let next = self.sound.output.map_or(0, |i| i as i32 + dir).rem_euclid(n) as usize;
                let r = system::set_output(&self.sound.outputs[next].name).map(|_| self.sound.output = Some(next));
                audio::play(Sound::Move);
                r
            }
            _ => return false,
        };
        if let Err(e) = result {
            audio::play(Sound::Error);
            self.note_setting(id, &tr!("Didn't change: {error}", error = e), 2);
        }
        self.refresh_settings();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::parse_volume;

    #[test]
    fn reads_the_volume_pactl_prints() {
        assert_eq!(parse_volume("Volume: front-left: 64001 /  98% / -0.62 dB,   front-right: 64001 /  98% / -0.62 dB"), Some(98));
        assert_eq!(parse_volume("Volume: mono: 0 /   0% / -inf dB"), Some(0));
        assert_eq!(parse_volume("nothing"), None);
    }
}

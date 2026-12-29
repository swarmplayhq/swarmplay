//! Settings → Sound → Microphone (which one, how loud it hears you, mute), and the test sound under
//! Volume. Read with the rest of the sound (src/sound.rs `read`); changed through pactl on a thread
//! of its own, so holding ▸ on the level never waits for the sound server.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::system::Output;
use crate::settings::SId;
use crate::SettingData;
use std::time::Duration;
use tr::tr;

/// How far one press of ◂ ▸ moves the level.
const STEP: i32 = 5;
/// The right speaker's turn after the left one's, and when the row stops saying which.
const RIGHT_AFTER: Duration = Duration::from_millis(1100);
const TEST_DONE: Duration = Duration::from_millis(2400);

/// The microphones, and which one is in use.
#[cfg(unix)]
pub fn mics() -> (Vec<Output>, Option<usize>) {
    let default = crate::sound::pactl(&["get-default-source"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let list = crate::sound::pactl(&["-f", "json", "list", "sources"]).map(|t| parse_mics(&t, &default)).unwrap_or_default();
    let at = list.iter().position(|m| m.name == default);
    (list, at)
}

/// The real ones in pactl's list of sources: every output has a "monitor" there too (what it's
/// playing), and a jack with nothing in it is listed as well (kept only while it's the one in use).
#[cfg_attr(not(unix), allow(dead_code))]
fn parse_mics(json: &str, default: &str) -> Vec<Output> {
    let Ok(serde_json::Value::Array(sources)) = serde_json::from_str(json) else { return vec![] };
    sources.iter().filter_map(|s| {
        let name = s["name"].as_str()?.to_string();
        let monitor = name.ends_with(".monitor") || s["properties"]["device.class"] == "monitor"
            || s["monitor_source"].as_str().is_some_and(|m| !m.is_empty());
        let port = s["ports"].as_array().into_iter().flatten().find(|p| p["name"] == s["active_port"]);
        let unplugged = port.is_some_and(|p| p["availability"] == "not available") && name != default;
        if monitor || unplugged { return None; }
        let description = s["description"].as_str().filter(|d| !d.is_empty()).unwrap_or(&name);
        let label = [" Analog Stereo", " Digital Stereo", " Mono"].iter().fold(description.to_string(), |d, end| d.replace(end, ""));
        Some(Output { name, label })
    }).collect()
}

/// Change something through pactl, in the order asked. Of several levels waiting only the last is
/// set (a held ▸ asks for one every few hundredths of a second).
#[cfg(unix)]
fn change(id: SId, args: Vec<String>) {
    use std::sync::{mpsc, OnceLock};
    static TX: OnceLock<mpsc::Sender<(SId, Vec<String>)>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(SId, Vec<String>)>();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut asked = vec![first];
                asked.extend(rx.try_iter());
                for (id, args) in newest(asked) {
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    if crate::sound::pactl(&args).is_some() { continue; }
                    let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                        audio::play(Sound::Error);
                        app.note_setting(id, &tr!("Couldn't change the microphone"), 2);
                        // Back to how it really stands.
                        app.sound_polled = 0.0;
                        app.sound_poll();
                    }));
                }
            }
        });
        tx
    });
    let _ = tx.send((id, args));
}

/// Of the changes waiting, those still worth making: the last of each run of the same kind.
#[cfg_attr(not(unix), allow(dead_code))]
fn newest(asked: Vec<(SId, Vec<String>)>) -> Vec<(SId, Vec<String>)> {
    let mut out: Vec<(SId, Vec<String>)> = Vec::new();
    for a in asked {
        if out.last().is_some_and(|l| l.0 == a.0) { out.pop(); }
        out.push(a);
    }
    out
}

/// (Never asked for on Windows: its page isn't shown there.)
#[cfg(not(unix))]
fn change(_: SId, _: Vec<String>) {}

impl App {
    /// Nothing without a real microphone: the page goes with its rows.
    pub fn mic_rows(&self, _cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let s = &self.sound;
        if s.mics.is_empty() { return Vec::new(); }
        let mut rows = Vec::new();
        let mut r = row(3, &tr!("Input device"));
        r.value = s.mic.and_then(|i| s.mics.get(i)).map(|m| m.label.clone()).unwrap_or_else(|| tr!("Choose")).into();
        r.help = tr!("The microphone games and voice chat listen to").into();
        rows.push((SId::MicInput, r));
        // How it's set, once it's the one in use.
        let muted = s.mic_muted.unwrap_or(false);
        if let Some(v) = s.mic_volume.filter(|_| s.mic.is_some()) {
            let mut r = row(3, &tr!("Microphone level"));
            r.value = if muted { tr!("Muted").into() } else { format!("{v}%").into() };
            r.has_bar = true;
            r.bar = if muted { 0.0 } else { (v as f32 / 100.0).min(1.0) };
            r.help = tr!("How loud others hear you · lower it if your voice breaks up").into();
            rows.push((SId::MicLevel, r));
        }
        if s.mic.is_some() && s.mic_muted.is_some() {
            let mut r = row(2, &tr!("Mute microphone"));
            r.on = muted;
            r.help = tr!("Nobody hears you, in any game or app").into();
            rows.push((SId::MicMute, r));
        }
        rows
    }

    /// "Play a test sound", for the page the output is on.
    pub fn sound_test_row(&self) -> (SId, SettingData) {
        let r = SettingData { kind: 4, label: tr!("Play a test sound").into(),
            help: tr!("First from the left, then from the right").into(), ..Default::default() };
        (SId::SoundTest, r)
    }

    /// A row pressed. False: not one of these.
    pub fn mic_activate(&mut self, id: SId) -> bool {
        match id {
            SId::MicInput | SId::MicLevel => self.mic_change(id, 1),
            SId::MicMute => { let on = self.sound.mic_muted.unwrap_or(false); self.mic_change(id, if on { -1 } else { 1 }) }
            SId::SoundTest => { self.sound_test(); true }
            _ => false,
        }
    }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn mic_change(&mut self, id: SId, dir: i32) -> bool {
        let Some(name) = self.sound.mic.and_then(|i| self.sound.mics.get(i)).map(|m| m.name.clone()).or_else(|| (id == SId::MicInput).then(String::new)) else {
            return matches!(id, SId::MicLevel | SId::MicMute);
        };
        match id {
            SId::MicInput => {
                let n = self.sound.mics.len() as i32;
                if n == 0 { return true; }
                let next = self.sound.mic.map_or(0, |i| i as i32 + dir.signum()).rem_euclid(n) as usize;
                if self.sound.mic == Some(next) { self.bump(); return true; }
                audio::play(Sound::Move);
                let name = self.sound.mics[next].name.clone();
                self.sound.mic = Some(next);
                change(id, vec!["set-default-source".into(), name]);
            }
            SId::MicLevel => {
                let Some(v) = self.sound.mic_volume else { return true };
                let next = (v as i32 + dir.signum() * STEP).clamp(0, 100) as u8;
                // Turning it up is asking to be heard.
                if dir > 0 && self.sound.mic_muted == Some(true) {
                    self.sound.mic_muted = Some(false);
                    change(SId::MicMute, vec!["set-source-mute".into(), name.clone(), "0".into()]);
                }
                if next == v { self.bump() } else { audio::play_step(Sound::Slider, next as usize / 10) }
                self.sound.mic_volume = Some(next);
                if next != v { change(id, vec!["set-source-volume".into(), name, format!("{next}%")]); }
            }
            SId::MicMute => {
                let on = dir > 0;
                audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
                self.sound.mic_muted = Some(on);
                change(id, vec!["set-source-mute".into(), name, if on { "1" } else { "0" }.into()]);
            }
            _ => return false,
        }
        // Shown at once; what's read next comes after it's done, or it would jump back for a moment.
        self.sound_polled = crate::util::now_secs();
        self.refresh_settings();
        true
    }

    /// The left speaker, then the right one, the row saying which.
    fn sound_test(&mut self) {
        // Pressed again while it plays: it's already answering.
        if self.pad.testing_sound { return; }
        self.pad.testing_sound = true;
        audio::play_test(-1.0);
        self.note_setting(SId::SoundTest, &tr!("Left speaker"), 1);
        slint::Timer::single_shot(RIGHT_AFTER, || with_app(|app| {
            audio::play_test(1.0);
            app.note_setting(SId::SoundTest, &tr!("Right speaker"), 1);
        }));
        slint::Timer::single_shot(TEST_DONE, || with_app(|app| {
            app.pad.testing_sound = false;
            app.setting_notes.remove(&SId::SoundTest);
            if app.overlay == Overlay::Settings { app.refresh_settings(); }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCES: &str = r#"[
      {"name":"alsa_output.speaker.monitor","description":"Monitor of Speaker","monitor_source":"alsa_output.speaker","active_port":"[Out] Speaker","properties":{"device.class":"monitor"},"ports":[]},
      {"name":"alsa_input.jack","description":"HD Audio Stereo Microphone","monitor_source":"","active_port":"[In] Mic2","properties":{"device.class":"sound"},"ports":[{"name":"[In] Mic2","availability":"not available"}]},
      {"name":"alsa_input.array","description":"HD Audio Digital Microphone","monitor_source":"","active_port":"[In] Mic1","properties":{"device.class":"sound"},"ports":[{"name":"[In] Mic1","availability":"availability unknown"}]},
      {"name":"alsa_input.usb","description":"Shure MV7 Mono","active_port":null}]"#;

    #[test]
    fn a_speakers_monitor_and_an_empty_jack_are_not_microphones() {
        let labels = |default: &str| parse_mics(SOURCES, default).into_iter().map(|m| m.label).collect::<Vec<_>>();
        assert_eq!(labels("alsa_input.array"), ["HD Audio Digital Microphone", "Shure MV7"]);
        assert_eq!(labels("alsa_input.jack").len(), 3, "the one in use is listed, whatever its jack says");
        assert!(parse_mics(r#"[{"name":"a.monitor","description":"x"}]"#, "a.monitor").is_empty(), "a PC with no microphone has no page");
        assert!(parse_mics("not json", "").is_empty());
    }

    #[test]
    fn of_a_held_level_only_the_last_one_is_set() {
        let ask = |id, v: &str| (id, vec![v.to_string()]);
        let left = newest(vec![ask(SId::MicMute, "0"), ask(SId::MicLevel, "50%"), ask(SId::MicLevel, "55%"), ask(SId::MicLevel, "60%"), ask(SId::MicMute, "1")]);
        assert_eq!(left, [ask(SId::MicMute, "0"), ask(SId::MicLevel, "60%"), ask(SId::MicMute, "1")]);
    }
}

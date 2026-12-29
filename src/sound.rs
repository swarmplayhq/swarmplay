//! Sound, in Settings → Sound: the system's volume, mute and where sound goes (PipeWire or
//! PulseAudio, through pactl), then the system sounds and the home screen music (src/audio.rs).
//! Read in the background while Settings is open (it can change from elsewhere); changed at once.

use crate::app::*;
use crate::audio::Theme;
use crate::music::Mood;
use crate::os::system::{self, Output};
use crate::settings::SId;
use crate::SettingData;
#[cfg(unix)]
use std::process::Command;
use std::time::{Duration, Instant};
use tr::tr;

/// How long someone stays on a game before its music comes (and the last one takes to leave).
const REST: Duration = Duration::from_millis(800);
/// The music leaving for a game starting, or with the window.
const OUT: Duration = Duration::from_millis(1000);
const OUT_FOR_TRAILER: Duration = Duration::from_millis(350);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The default output's volume, 0–150 (None: no pactl, or no output).
    pub volume: Option<u8>,
    pub muted: bool,
    pub outputs: Vec<Output>,
    pub output: Option<usize>,
    /// The default microphone muted (None: there's none, only a speaker's monitor).
    pub mic_muted: Option<bool>,
    /// The microphones there are, the default one and its level, 0–150 (src/mic_ui.rs).
    pub mics: Vec<Output>,
    pub mic: Option<usize>,
    pub mic_volume: Option<u8>,
}

/// What pactl answers, in English whatever the system's language ("Mute: yes" is "Mute: sim" on a
/// Portuguese PC, and the mute always read as off).
#[cfg(unix)]
pub(crate) fn pactl(args: &[&str]) -> Option<String> {
    ask("pactl", args)
}

/// Run a tool in English and wait a few seconds at most: a sound server that hangs would hold
/// whoever asks for ever.
#[cfg(unix)]
fn ask(program: &str, args: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = Command::new(program).args(args).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // Read as it comes: a long list doesn't fit in the pipe, and the tool would wait on us.
    let mut from = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = from.read_to_end(&mut text);
        let _ = tx.send(text);
    });
    let text = rx.recv_timeout(Duration::from_secs(4)).ok();
    if text.is_none() { let _ = child.kill(); }
    let ok = child.wait().is_ok_and(|s| s.success());
    text.filter(|_| ok).map(|t| String::from_utf8_lossy(&t).into_owned())
}

/// "Mute: yes" (asked in English: see `pactl`).
#[cfg_attr(not(unix), allow(dead_code))]
fn parse_mute(text: &str) -> bool {
    text.trim_end().ends_with("yes")
}

/// "Volume: front-left: 64001 /  98% / -0.62 dB, ..." → 98.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn parse_volume(text: &str) -> Option<u8> {
    let pct = text.split('%').next()?.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    pct.parse::<u16>().ok().map(|v| v.min(150) as u8)
}

#[cfg(unix)]
pub fn read() -> State {
    let volume = pactl(&["get-sink-volume", "@DEFAULT_SINK@"]).and_then(|t| parse_volume(&t));
    let muted = pactl(&["get-sink-mute", "@DEFAULT_SINK@"]).is_some_and(|t| parse_mute(&t));
    let (outputs, output) = system::outputs();
    let (mics, mic) = crate::mic_ui::mics();
    let mic_volume = mic.and_then(|_| pactl(&["get-source-volume", "@DEFAULT_SOURCE@"])).and_then(|t| parse_volume(&t));
    State { volume, muted, outputs, output, mic_muted: mic_muted(), mics, mic, mic_volume }
}

/// The default input's mute, when it is a microphone (with none, PipeWire's default input is an
/// output's monitor).
#[cfg(unix)]
fn mic_muted() -> Option<bool> {
    let name = pactl(&["get-default-source"])?;
    if name.trim().is_empty() || name.trim().ends_with(".monitor") { return None; }
    pactl(&["get-source-mute", "@DEFAULT_SOURCE@"]).map(|t| parse_mute(&t))
}

/// Mute the microphone, or not.
#[cfg(unix)]
pub fn set_mic_muted(on: bool) -> Result<(), String> {
    pactl(&["set-source-mute", "@DEFAULT_SOURCE@", if on { "1" } else { "0" }]).map(|_| ()).ok_or_else(|| "pactl failed".into())
}

#[cfg(unix)]
fn set_volume(percent: u8) -> Result<(), String> {
    pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")]).map(|_| ()).ok_or_else(|| "pactl failed".into())
}

#[cfg(unix)]
fn set_mute(on: bool) -> Result<(), String> {
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", if on { "1" } else { "0" }]).map(|_| ()).ok_or_else(|| "pactl failed".into())
}

/// Windows: the default speakers' and microphone's volume control (Core Audio's
/// IAudioEndpointVolume), through its COM methods by hand rather than a whole COM crate. Choosing
/// the output isn't offered: Windows has no public way to change the default device.
#[cfg(windows)]
mod endpoint {
    use std::ffi::c_void;
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};

    const CLSID_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
    const IID_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
    const IID_VOLUME: GUID = GUID::from_u128(0x5CDF2C82_841E_4546_9722_0CF74078229A);
    /// Which device: speakers (eRender) or the microphone (eCapture).
    pub const SPEAKERS: i32 = 0;
    pub const MIC: i32 = 1;

    /// Method `index` of a COM object's table (IUnknown's three come first).
    unsafe fn method<F: Copy>(obj: *mut c_void, index: usize) -> F {
        let table = *(obj as *const *const usize);
        std::mem::transmute_copy(&*table.add(index))
    }

    unsafe fn release(obj: *mut c_void) {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = method(obj, 2);
        f(obj);
    }

    /// Hold the default device's volume control for `f`, on a thread of its own (COM set up there,
    /// whatever the caller's thread has).
    pub fn with<T: Send + 'static>(flow: i32, f: impl FnOnce(*mut c_void) -> Option<T> + Send + 'static) -> Option<T> {
        /// CoUninitialize when the thread is done, whichever way it leaves (only if CoInitializeEx
        /// succeeded, as COM asks).
        struct Com(bool);
        impl Drop for Com {
            fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } }
        }
        std::thread::spawn(move || unsafe {
            let _com = Com(CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) >= 0);
            let mut e = std::ptr::null_mut();
            if CoCreateInstance(&CLSID_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_ENUMERATOR, &mut e) < 0 || e.is_null() { return None; }
            // IMMDeviceEnumerator::GetDefaultAudioEndpoint(flow, eConsole, &device)
            let default: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = method(e, 4);
            let mut device = std::ptr::null_mut();
            let hr = default(e, flow, 0, &mut device);
            release(e);
            if hr < 0 || device.is_null() { return None; }
            // IMMDevice::Activate(IID_IAudioEndpointVolume, …)
            let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = method(device, 3);
            let mut volume = std::ptr::null_mut();
            let hr = activate(device, &IID_VOLUME, CLSCTX_ALL, std::ptr::null(), &mut volume);
            release(device);
            if hr < 0 || volume.is_null() { return None; }
            let out = f(volume);
            release(volume);
            out
        }).join().ok().flatten()
    }

    /// 0.0–1.0 (GetMasterVolumeLevelScalar).
    pub unsafe fn level(v: *mut c_void) -> Option<f32> {
        let get: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = method(v, 9);
        let mut level = 0.0;
        (get(v, &mut level) >= 0).then_some(level)
    }

    pub unsafe fn set_level(v: *mut c_void, level: f32) -> bool {
        let set: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> i32 = method(v, 7);
        set(v, level.clamp(0.0, 1.0), std::ptr::null()) >= 0
    }

    pub unsafe fn muted(v: *mut c_void) -> Option<bool> {
        let get: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = method(v, 15);
        let mut on = 0;
        (get(v, &mut on) >= 0).then_some(on != 0)
    }

    pub unsafe fn set_muted(v: *mut c_void, on: bool) -> bool {
        let set: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> i32 = method(v, 14);
        set(v, on as i32, std::ptr::null()) >= 0
    }
}

#[cfg(windows)]
pub fn read() -> State {
    let speakers = endpoint::with(endpoint::SPEAKERS, |v| unsafe { Some((endpoint::level(v)?, endpoint::muted(v).unwrap_or(false))) });
    let mic_muted = endpoint::with(endpoint::MIC, |v| unsafe { endpoint::muted(v) });
    State {
        volume: speakers.map(|(level, _)| (level * 100.0).round().clamp(0.0, 100.0) as u8),
        muted: speakers.is_some_and(|(_, m)| m),
        outputs: Vec::new(),
        output: None,
        mic_muted,
        // (The Microphone page is Linux's: src/settings.rs linux_only.)
        ..Default::default()
    }
}

#[cfg(windows)]
pub fn set_mic_muted(on: bool) -> Result<(), String> {
    endpoint::with(endpoint::MIC, move |v| unsafe { endpoint::set_muted(v, on).then_some(()) }).ok_or_else(|| "no microphone".into())
}

/// Windows' volume goes to 100%.
#[cfg(windows)]
fn set_volume(percent: u8) -> Result<(), String> {
    let level = percent.min(100) as f32 / 100.0;
    endpoint::with(endpoint::SPEAKERS, move |v| unsafe { endpoint::set_level(v, level).then_some(()) }).ok_or_else(|| "no speakers".into())
}

#[cfg(windows)]
fn set_mute(on: bool) -> Result<(), String> {
    endpoint::with(endpoint::SPEAKERS, move |v| unsafe { endpoint::set_muted(v, on).then_some(()) }).ok_or_else(|| "no speakers".into())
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
            r.help = tr!("The whole PC's volume · ◂ ▸ change it").into();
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
        // Where it's heard from, once there's somewhere it can be.
        if s.volume.is_some() { rows.push(self.sound_test_row()); }
        let mut r = row(3, &tr!("System sounds"));
        r.value = if ui_volume == 0 { tr!("Off").into() } else { ui_volume.to_string().into() };
        r.has_bar = true;
        r.bar = ui_volume as f32 / crate::audio::MAX_VOLUME as f32;
        r.help = tr!("Moving, selecting and notifications · a little quieter over a game").into();
        rows.push((SId::Sounds, r));
        let mut r = row(2, &tr!("Home screen music"));
        r.on = music;
        r.help = tr!("Calm music on Home, a piece for each installed game · it stops when a game starts").into();
        rows.push((SId::HomeMusic, r));
        rows
    }

    /// The music for what's on screen: the setup's while it's open, the game's where the one shown
    /// (Home's row, or its Game Hub) is installed, else Home's; none while a game runs (even
    /// paused behind Home, as a console's), over a trailer or a game starting, while the window is
    /// in the background, or with the music off.
    pub fn music_update(&mut self) {
        let (on, volume) = { let c = self.cfg.lock().unwrap(); (c.home_music, c.music_volume()) };
        let trailer = self.overlay == Overlay::Trailer;
        let quiet = !on || !self.live.is_empty() || self.intro.covering() || trailer || self.overlay == Overlay::Launch
            || !self.window_focused();
        crate::audio::set_music_volume(volume);
        // A trailer has its own sound: out of its way at once.
        if quiet { return crate::audio::set_music(None, if trailer { OUT_FOR_TRAILER } else { OUT }); }
        let theme = self.music_theme();
        if self.music_for.is_none_or(|(t, _)| t != theme) {
            // Another game's: the last one leaves now, the new one comes once the player rests on
            // it (moving along the row isn't a medley).
            let first = self.music_for.is_none();
            let since = Instant::now();
            self.music_for = Some((theme, if first { since.checked_sub(REST).unwrap_or(since) } else { since }));
            slint::Timer::single_shot(REST + Duration::from_millis(20), || with_app(|app| app.music_update()));
        }
        let rested = self.music_for.is_some_and(|(_, at)| at.elapsed() >= REST);
        crate::audio::set_music(rested.then_some(theme), REST);
    }

    fn music_theme(&self) -> Theme {
        if self.in_setup() { return Theme::Setup; }
        let shown = match self.hub {
            Some(t) => t.local,
            None if self.view == 0 && !self.boot.active => self.row_target(self.sel).local,
            None => None,
        };
        let Some(l) = shown.and_then(|l| self.locals.get(l)) else { return Theme::Home };
        Theme::game(&l.name, Mood::of(l.cat.map_or(&[][..], |g| &self.games[g].g.genres[..])))
    }

    /// An answer to something asked for in a game (a screenshot) or told over it (a notification):
    /// heard over the game, wherever SwarmPlay's own window is.
    pub fn play_wherever(&self, s: crate::audio::Sound) {
        if self.in_game() { crate::audio::play_in_game(s) } else { crate::audio::play(s) }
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
                // Heard at the new volume, its pitch with it; at either end, the bump of an edge.
                if next == v { self.bump() } else { audio::play_step(Sound::Slider, next as usize / 10) }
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
                if next as i32 == now { self.bump() } else { audio::play_step(Sound::Slider, next as usize) }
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
    use super::*;

    #[test]
    fn reads_the_volume_pactl_prints() {
        assert_eq!(parse_volume("Volume: front-left: 64001 /  98% / -0.62 dB,   front-right: 64001 /  98% / -0.62 dB"), Some(98));
        assert_eq!(parse_volume("Volume: mono: 0 /   0% / -inf dB"), Some(0));
        assert_eq!(parse_volume("nothing"), None);
    }

    #[test]
    #[cfg(unix)]
    fn mute_is_read_whatever_language_the_pc_speaks() {
        use std::os::unix::fs::PermissionsExt;
        // A pactl on a Portuguese PC: English only for who asks for it.
        let tool = std::env::temp_dir().join(format!("swarmplay-pactl-test-{}", std::process::id()));
        let say = |muted: (&str, &str)| {
            std::fs::write(&tool, format!("#!/bin/sh\ncase \"$LC_ALL\" in C*) echo 'Mute: {}' ;; *) echo 'Mute: {}' ;; esac\n", muted.0, muted.1)).unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            ask(tool.to_str().unwrap(), &["get-sink-mute", "@DEFAULT_SINK@"]).map(|t| parse_mute(&t))
        };
        assert_eq!(say(("yes", "sim")), Some(true));
        assert_eq!(say(("no", "não")), Some(false));
        let _ = std::fs::remove_file(&tool);
        assert_eq!(ask(tool.to_str().unwrap(), &[]), None, "no such tool");
    }

    #[test]
    #[cfg(unix)]
    fn a_long_answer_is_read_whole() {
        assert_eq!(ask("sh", &["-c", "head -c 300000 /dev/zero | tr '\\0' x"]).map(|t| t.len()), Some(300_000));
        assert_eq!(ask("sh", &["-c", "echo half; exit 1"]), None, "a tool that failed has no answer");
    }
}

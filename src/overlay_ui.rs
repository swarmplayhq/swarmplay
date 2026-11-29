//! The in-game overlay, as on a console: with a game in front, the PS button brings a panel up
//! over it (ui/overlay.slint, a second window), and a tap or ○ gives the game back. Holding PS
//! goes to SwarmPlay's Home. Share opens the Create menu (a screenshot, a recording, the Media
//! gallery), as a console's; held, it takes a screenshot at once. Notifications show over the game too,
//! without taking its input. How the window gets above the game depends on the desktop
//! (src/overlay.rs); where it can't, PS brings the launcher up instead.
//!
//! The panel's window is see-through and the size of the screen, but not in the full-screen state:
//! Mutter (43 and later) paints an opaque black backdrop behind a full-screen Wayland window, which
//! would hide the game, while a normal window raised over it shows it live, as it plays, behind the
//! panel. Notifications show in a little window of their own, in the corner.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::overlay::{self, Desktop, Helper};
use crate::settings::SId;
use crate::{OverlayWindow, SettingData, ToastData};
use slint::ComponentHandle;
use slint::winit_030::{winit, WinitWindowAccessor};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tr::tr;

/// Items of the panel: the top row, then the bottom row (ui/overlay.slint's order).
const TOP: usize = 4;
const ITEMS: usize = 9;
/// The Create menu's items: Screenshot, Record, Media gallery.
const CREATE: i32 = 3;

/// A notification's card at scale 1 (ui/overlay.slint's toast card): while the panel is down the
/// window is that size, in the corner of the screen, so nothing of it covers the game.
const TOAST_W: f32 = 480.0;
const TOAST_H: f32 = 84.0;

impl App {
    /// A game is in front: one runs, and its window is the focused one (what X11 and Gamescope
    /// say; under Gamescope the launcher's own window never learns it lost focus) or the
    /// launcher's window isn't (Wayland, where nothing else can tell).
    pub fn in_game(&self) -> bool {
        !self.live.is_empty() && (self.sessions.game_in_front() || !crate::display::window_has_focus(&self.ui()))
    }

    /// Whether the overlay can show here, in the background (D-Bus at most); Settings follows.
    pub fn ov_check_helper(&mut self) {
        std::thread::spawn(|| {
            let h = overlay::helper();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                if app.ov_helper != h {
                    app.ov_helper = h;
                    if app.overlay == Overlay::Settings && app.edit_index < 0 { app.refresh_settings(); }
                }
            }));
        });
    }

    /// The overlay window, made the first time it's needed.
    fn ov_window(&mut self) -> OverlayWindow {
        if let Some(w) = &self.ov { return w.clone_strong(); }
        let w = OverlayWindow::new().expect("overlay window");
        w.on_click(|i| with_app(move |app| app.ov_click(i)));
        w.on_key(|text| with_app(move |app| app.ov_key(&text)));
        self.ov = Some(w.clone_strong());
        self.ov_style();
        w
    }

    /// The notification's window: the card, in the corner, the game going on under it. A window of
    /// its own because the panel's is full screen, and a window doesn't go back to a small size
    /// happily once it has been full screen.
    fn ov_note_window(&mut self) -> OverlayWindow {
        if let Some(w) = &self.ov_note { return w.clone_strong(); }
        let w = OverlayWindow::new().expect("overlay window");
        w.set_compact(true);
        self.ov_note = Some(w.clone_strong());
        self.ov_style();
        w
    }

    /// The overlay's own copy of the scale and the theme (each window has its own).
    pub fn ov_style(&self) {
        let Some(w) = &self.ov else { return };
        let main = self.ui();
        let (s, t) = (main.global::<crate::S>(), main.global::<crate::Theme>());
        w.global::<crate::S>().set_k(s.get_k());
        w.global::<crate::S>().set_t(s.get_t());
        w.global::<crate::Theme>().set_accent(t.get_accent());
        w.global::<crate::Theme>().set_glow(t.get_glow());
    }

    /// PS tapped (or `swarmplay --overlay`): the panel over the game, or away again. The panel takes
    /// the focus (the game behind it keeps running, and that is what lets the game show through it
    /// on GNOME); the controller reaches SwarmPlay anyway.
    pub fn ov_ps(&mut self, _keyboard: bool) {
        crate::log!("overlay: PS · open {} · in game {} · {:?} · {:?}", self.ov_open, self.in_game(), overlay::desktop(), self.ov_helper);
        if self.ov_open { return self.ov_close(true); }
        if !self.in_game() { return self.cc_from_pad(); }
        match (overlay::desktop(), self.ov_helper) {
            // Steam's Game Mode: the PS button is Steam's.
            (Desktop::SteamGameMode, _) => {}
            (_, Helper::Ready) => self.ov_show(),
            // No way above the game here: the launcher comes up, its Control Center open.
            (_, h) => {
                if matches!(h, Helper::Missing | Helper::NeedsLogin) {
                    let body = if h == Helper::Missing { tr!("For the in-game overlay, install the GNOME helper: Settings → Playing → In-game overlay") }
                        else { tr!("Log out and in once to finish setting up the in-game overlay") };
                    let _ = std::process::Command::new("notify-send").args(["SwarmPlay", body.as_str()]).spawn();
                }
                std::thread::spawn(|| { overlay::focus_main(); });
                if self.overlay != Overlay::ControlCenter { self.toggle_control_center(); }
            }
        }
    }

    /// PS outside a game: the Control Center, over whatever the launcher shows.
    fn cc_from_pad(&mut self) {
        // A notification on screen: PS opens the list on it, as on a console.
        if self.overlay == Overlay::None {
            if let Some(id) = self.popup_showing() { return self.open_notifications(Some(id)); }
        }
        if !crate::display::window_has_focus(&self.ui()) {
            std::thread::spawn(|| { overlay::focus_main(); });
        }
        self.toggle_control_center();
    }

    /// PS held (or `swarmplay --home`): SwarmPlay's Home, the game going on behind it.
    pub fn ov_home(&mut self) {
        if self.in_setup() { return; }
        if overlay::desktop() == Desktop::SteamGameMode && self.in_game() { return; }
        if self.ov_open { self.ov_close(false); }
        std::thread::spawn(|| { overlay::focus_main(); });
        if self.overlay == Overlay::ControlCenter { self.back(); }
        if self.view != 0 { self.switch_view(0, true); }
        audio::play(Sound::Select);
    }

    fn ov_show(&mut self) {
        self.ov_show_as(false);
    }

    /// Share (or the panel's Create card): the Create menu over the game, as a console's. Where the
    /// overlay can't show, Share takes a screenshot as before.
    pub fn ov_create(&mut self) {
        if self.ov_open {
            if self.ov_create_menu { return self.ov_close(true); }
            self.ov_create_menu = true;
            self.ov_idx = 0;
            audio::play(Sound::Select);
            return self.ov_push();
        }
        match (overlay::desktop(), self.ov_helper) {
            (Desktop::SteamGameMode, _) => {}
            (_, Helper::Ready) => self.ov_show_as(true),
            _ => self.ov_capture(),
        }
    }

    fn ov_show_as(&mut self, create: bool) {
        if self.ov_open { return; }
        self.ov_window();
        self.ov_style();
        self.ov_open = true;
        self.ov_create_menu = create;
        self.ov_idx = 0;
        self.ov_confirm = false;
        self.ov_vol_edit = false;
        self.ov_game = self.live.first().map(|s| s.pid);
        self.ov_push();
        audio::play(Sound::Open);
        self.ov_present(true);
    }

    /// The panel's window over the game: the screen's size, above it, the game paused if asked.
    fn ov_present(&mut self, focus: bool) {
        let w = self.ov_window();
        self.ov_style();
        w.set_open(false);
        let _ = w.show();
        Self::ov_area(&w);
        w.window().with_winit_window(|win: &winit::window::Window| {
            let _ = win.set_cursor_hittest(true);
            // X11 window managers keep it on top when asked (Wayland ones ignore this: helpers).
            win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
        });
        // The panel slides up once the window is in place. On GNOME the helper raises it over the
        // game first: until then it sits wherever the compositor put it.
        let gnome = overlay::desktop() == Desktop::Gnome;
        let w2 = w.as_weak();
        std::thread::spawn(move || {
            // Mapped first: the desktop finds it by its title.
            std::thread::sleep(Duration::from_millis(if gnome { 80 } else { 60 }));
            let raised = overlay::raise_overlay(focus, overlay::Shape::Screen);
            crate::log!("overlay: shown · above the game: {raised} · focus: {focus}");
            if gnome {
                let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                    if app.ov_open { if let Some(w) = w2.upgrade() { w.set_open(true); } }
                }));
            }
        });
        if !gnome {
            // In next frame, so the panel slides up from below.
            let w2 = w.as_weak();
            slint::Timer::single_shot(Duration::from_millis(30), move || { if let Some(w) = w2.upgrade() { w.set_open(true); } });
        }
        crate::gamepad::GRAB.store(true, Ordering::Relaxed);
        if self.cfg.lock().unwrap().overlay_pause {
            if let Some(pid) = self.ov_game { unsafe { libc::killpg(pid as i32, libc::SIGSTOP) }; self.ov_paused = Some(pid); }
        }
        // Over the game: the same sounds, a little quieter.
        audio::set_over_game(true);
    }

    /// The panel down; `to_game` gives the game its focus back.
    pub fn ov_close(&mut self, to_game: bool) {
        if !self.ov_open { return; }
        self.ov_open = false;
        audio::set_over_game(false);
        crate::gamepad::GRAB.store(false, Ordering::Relaxed);
        if let Some(pid) = self.ov_paused.take() { unsafe { libc::killpg(pid as i32, libc::SIGCONT) }; }
        audio::play(Sound::Close);
        if let Some(w) = &self.ov { w.set_open(false); }
        let game = self.ov_game;
        slint::Timer::single_shot(Duration::from_millis(380), move || with_app(move |app| {
            // Gone once it has slid away (unless it opened again, or a notification shows).
            if !app.ov_open && !app.ov.as_ref().is_some_and(|w| w.get_toast_shown()) {
                if let Some(w) = &app.ov { let _ = w.hide(); }
            }
        }));
        if to_game {
            if let Some(pid) = game { std::thread::spawn(move || { overlay::focus_game(pid); }); }
        }
    }

    /// The window as the panel: the whole screen, as a console's overlay — sized to the monitor
    /// but, on GNOME, not in the full-screen state, which the compositor fills with black (see
    /// src/overlay.rs). The desktop keeps a normal window inside the work area, so the top bar stays
    /// out of it; the panel is against the bottom of the screen anyway.
    fn ov_area(w: &OverlayWindow) {
        w.set_compact(false);
        // Asked again a moment later: right after `show` the window may not be mapped yet, and the
        // monitor it is on is only known then.
        for ms in [0u64, 120, 320] {
            let w = w.as_weak();
            slint::Timer::single_shot(Duration::from_millis(ms), move || {
                let Some(w) = w.upgrade() else { return };
                w.window().with_winit_window(|win: &winit::window::Window| {
                    let Some(mon) = win.current_monitor().or_else(|| win.available_monitors().next()) else { return };
                    let s = mon.size();
                    let sf = win.scale_factor();
                    let _ = win.request_inner_size(winit::dpi::LogicalSize::new(s.width as f64 / sf, s.height as f64 / sf));
                });
            });
        }
    }

    /// The notification's window: the card's size, in the top right corner of the screen (else the
    /// whole screen would show whenever a download finishes over a game).
    fn ov_corner(&self, w: &OverlayWindow) {
        let k = self.ui().global::<crate::S>().get_k();
        let (cw, ch) = (TOAST_W * k, TOAST_H * k);
        // Asked more than once: right after `show` the window may not be mapped yet, and the
        // monitor is only known then.
        for ms in [0u64, 80, 300] {
            let w = w.as_weak();
            slint::Timer::single_shot(Duration::from_millis(ms), move || {
                let Some(w) = w.upgrade() else { return };
                w.window().with_winit_window(move |win: &winit::window::Window| {
                    let sf = win.scale_factor();
                    let _ = win.request_inner_size(winit::dpi::LogicalSize::new(cw, ch));
                    // X11 places it here; on Wayland the GNOME helper moves it (src/overlay.rs).
                    let Some(mon) = win.current_monitor().or_else(|| win.available_monitors().next()) else { return };
                    let pos = mon.position();
                    let x = pos.x + mon.size().width as i32 - (cw * sf as f32) as i32;
                    win.set_outer_position(winit::dpi::PhysicalPosition::new(x, pos.y));
                });
            });
        }
    }

    /// What the panel shows, as it is now.
    pub fn ov_push(&mut self) {
        let Some(w) = self.ov.as_ref().map(|w| w.clone_strong()) else { return };
        let game = self.live.first();
        w.set_game_name(game.map(|s| s.name.clone()).unwrap_or_default().into());
        w.set_game_time(game.map(|s| crate::util::fmt_duration_words(crate::util::now_secs() - s.since)).unwrap_or_default().into());
        w.set_idx(self.ov_idx);
        w.set_confirm_close(self.ov_confirm);
        w.set_vol_edit(self.ov_vol_edit);
        w.set_pad_hints(self.pad_hints);
        w.set_clock(self.clock.clone().into());
        let jobs = self.downloads.snapshot();
        let active: Vec<_> = jobs.iter().filter(|j| j.state.active()).collect();
        let (title, sub, progress) = match active.first() {
            Some(j) => {
                let p = if j.total > 0 { j.done as f32 / j.total as f32 } else { 0.0 };
                (j.name.clone(), format!("{:.0}%{}", p * 100.0, if active.len() > 1 { format!(" · {}", tr!("{} more", active.len() - 1)) } else { String::new() }), p)
            }
            None => (tr!("Nothing downloading"), tr!("Open Downloads"), -1.0),
        };
        w.set_dl_title(title.into());
        w.set_dl_sub(sub.into());
        w.set_dl_progress(progress);
        w.set_create(self.ov_create_menu);
        w.set_recording(self.recording.is_some());
        let rec_time = self.recording.as_ref().map(|r| { let s = (crate::util::now_secs() - r.since).max(0.0) as u64; format!("{:02}:{:02}", s / 60, s % 60) }).unwrap_or_default();
        w.set_rec_time(rec_time.clone().into());
        w.set_capture_sub(match &self.last_capture {
            _ if self.recording.is_some() => tr!("Recording · {}", rec_time).into(),
            Some(name) => tr!("Last: {name}", name).into(),
            None => tr!("Screenshots and recordings").into(),
        });
        let v = self.sound.volume;
        w.set_volume(match v { Some(_) if self.sound.muted => tr!("Muted").into(), Some(v) => format!("{v}%").into(), None => tr!("Sound").into() });
        w.set_volume_level(if self.sound.muted { 0.0 } else { v.map_or(0.0, |v| v as f32 / 100.0) });
        let hud = self.cfg.lock().unwrap().perf_hud.clone();
        w.set_perf_level(crate::perf_hud::index(&hud) as i32);
        w.set_perf_label(if crate::perf_hud::available() { crate::perf_hud::label(&hud) } else { tr!("Not installed") }.into());
        w.set_pad_battery(crate::battery::controllers().first().map(|b| format!("{}%", b.percent)).unwrap_or_default().into());
    }

    /// The controller (or the keyboard) while the panel is up.
    pub fn ov_act(&mut self, a: Act) {
        if self.ov_create_menu { return self.ov_create_act(a); }
        let i = self.ov_idx.clamp(0, ITEMS as i32 - 1) as usize;
        // Sound, after ✕: ◂ ▸ turn the volume down and up; ✕, ○ (or moving up) are done with it.
        if self.ov_vol_edit {
            match a {
                Act::Left | Act::Right => { self.sound_change(crate::settings::SId::SoundVolume, if a == Act::Left { -1 } else { 1 }); }
                Act::Confirm | Act::Back | Act::Up | Act::Down => { self.ov_vol_edit = false; audio::play(Sound::Back); }
                _ => {}
            }
            return self.ov_push();
        }
        if let Some(to) = crate::control_center::step(ITEMS, TOP, i, a) {
            self.ov_idx = to as i32;
            self.ov_confirm = false;
            audio::play(Sound::Move);
            return self.ov_push();
        }
        match a {
            Act::Back => self.ov_close(true),
            Act::Confirm => self.ov_choose(i),
            _ => {}
        }
    }

    /// The Create menu: ◂ ▸ between its three, ✕ picks, ○ back to the game.
    fn ov_create_act(&mut self, a: Act) {
        match a {
            Act::Left if self.ov_idx > 0 => { self.ov_idx -= 1; audio::play(Sound::Move); self.ov_push(); }
            Act::Right if self.ov_idx + 1 < CREATE => { self.ov_idx += 1; audio::play(Sound::Move); self.ov_push(); }
            Act::Confirm => self.ov_create_choose(self.ov_idx),
            Act::Back => self.ov_close(true),
            _ => {}
        }
    }

    fn ov_create_choose(&mut self, i: i32) {
        match i {
            0 => self.ov_capture(),
            1 => self.ov_record(),
            _ => {
                // To SwarmPlay, the game going on behind it, the gallery open.
                self.ov_home();
                self.open_media();
            }
        }
    }

    fn ov_click(&mut self, i: i32) {
        if i < 0 { return self.ov_close(true); }
        if i >= 100 { self.ov_idx = i - 100; return self.ov_create_choose(i - 100); }
        self.ov_idx = i;
        self.ov_choose(i as usize);
    }

    fn ov_key(&mut self, text: &str) {
        use slint::platform::Key;
        let k = |key: Key| slint::SharedString::from(key) == text;
        let a = if k(Key::UpArrow) { Act::Up } else if k(Key::DownArrow) { Act::Down } else if k(Key::LeftArrow) { Act::Left }
            else if k(Key::RightArrow) { Act::Right } else if k(Key::Return) || text == " " { Act::Confirm }
            else if k(Key::Escape) || k(Key::Backspace) { Act::Back } else { return };
        if self.pad_hints { self.pad_hints = false; }
        self.ov_act(a);
    }

    fn ov_choose(&mut self, i: usize) {
        match i {
            0 => self.ov_close(true),
            1 if !self.ov_confirm => { self.ov_confirm = true; audio::play(Sound::Move); self.ov_push(); }
            1 => { self.ov_close(false); self.stop_game(None); std::thread::spawn(|| { overlay::focus_main(); }); }
            2 => { self.ov_home(); let key = self.ring_key.clone(); self.open_downloads(key.as_deref()); }
            3 => self.ov_create(),
            4 => self.ov_home(),
            5 => { self.ov_vol_edit = true; audio::play(Sound::Select); self.ov_push(); }
            // FPS: each press shows more, then none again; the game shows it at once.
            6 if crate::perf_hud::available() => {
                let next = crate::perf_hud::step(&self.cfg.lock().unwrap().perf_hud, 1);
                self.set_perf_hud(next);
                audio::play(Sound::Select);
                self.ov_push();
            }
            6 => audio::play(Sound::Move),
            7 => { self.ov_home(); self.open_settings(); }
            _ => { self.ov_home(); self.open_power_menu(); }
        }
    }

    /// Share held (or the Create menu, or `swarmplay --screenshot`): the game's picture, saved under
    /// Pictures/SwarmPlay/<game>/, the panel out of the way first.
    pub fn ov_capture(&mut self) {
        let game = self.live.first().map(|s| s.name.clone()).unwrap_or_else(|| "SwarmPlay".into());
        let was_open = self.ov_open;
        if was_open { self.ov_close(true); }
        let folder = crate::media::folder_for(&game);
        let name = format!("{}.png", crate::media::stamp_now());
        let path = crate::media::pictures_dir().join(&folder).join(&name);
        std::thread::spawn(move || {
            // The panel's slide away, before the picture.
            std::thread::sleep(Duration::from_millis(if was_open { 450 } else { 50 }));
            let result = overlay::screenshot(&path);
            let path_s = path.to_string_lossy().into_owned();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| match result {
                Ok(()) => {
                    app.last_capture = Some(name.trim_end_matches(".png").to_string());
                    audio::play(Sound::Shutter);
                    // The answer to the player's own press: shown even in a game, as on a console.
                    app.notify(crate::toast::Cat::Games, crate::toast::DONE, "check", &tr!("Screenshot saved"), &tr!("Pictures → SwarmPlay → {}", folder),
                        crate::toast::Action::Media(path_s.clone()), "", true);
                }
                Err(e) => app.toast(&tr!("No screenshot"), &e, "alert", crate::toast::FAILED),
            }));
        });
    }

    /// A notification while a game is in front: over the game, without taking its input.
    /// False when it can't show there (it shows in the launcher as always).
    pub fn ov_toast(&mut self, toast: &ToastData, seq: u64) -> bool {
        if !self.in_game() || self.ov_helper != Helper::Ready
            || overlay::desktop() == Desktop::SteamGameMode {
            return false;
        }
        crate::log!("overlay: notification over the game: {}", toast.title);
        // Over the panel's window when the panel is up, else in a card of its own.
        let w = if self.ov_open { self.ov_window() } else { self.ov_note_window() };
        self.ov_style();
        w.set_toast(toast.clone());
        w.set_toast_shown(true);
        if !self.ov_open {
            let _ = w.show();
            self.ov_corner(&w);
            // Clicks go to the game.
            w.window().with_winit_window(|win: &winit::window::Window| {
                let _ = win.set_cursor_hittest(false);
                win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
            });
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(60));
                overlay::raise_overlay(false, overlay::Shape::Corner);
            });
        }
        let weak = w.as_weak();
        slint::Timer::single_shot(Duration::from_secs(5), move || with_app(move |app| {
            if app.toast_seq != seq { return; }
            if let Some(w) = weak.upgrade() {
                w.set_toast_shown(false);
                let w2 = w.as_weak();
                // Gone once it has slid away, unless the panel opened meanwhile (it shares the
                // panel's window then).
                slint::Timer::single_shot(Duration::from_millis(400), move || with_app(move |app| {
                    if !app.ov_open && app.toast_seq == seq { if let Some(w) = w2.upgrade() { let _ = w.hide(); } }
                }));
            }
        }));
        true
    }

    /// Settings → Playing: the overlay's rows.
    pub fn overlay_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let desk = overlay::desktop();
        let mut r = row(4, &tr!("In-game overlay"));
        (r.value, r.value_kind) = match self.ov_helper {
            Helper::Ready => (tr!("Ready").into(), 1),
            Helper::Missing => (tr!("Install the GNOME helper").into(), 3),
            Helper::NeedsLogin => (tr!("Log out and in to finish").into(), 3),
            Helper::Steam => (tr!("Steam's overlay is used").into(), 0),
            Helper::Unsupported => (tr!("Not on {}", desk.label()).into(), 0),
        };
        r.hint = tr!("PS in a game: the panel over it · hold PS: Home · Share: Create (held: a screenshot) · keyboard: bind swarmplay --overlay to a key").into();
        let mut rows = vec![(SId::OverlayHelper, r)];
        let mut r = row(2, &tr!("Pause the game while the overlay is open"));
        r.on = cfg.overlay_pause;
        r.hint = tr!("The game stops under the panel (a few games' sound may stutter)").into();
        rows.push((SId::OverlayPause, r));
        let mut r = row(3, &tr!("Performance overlay"));
        if crate::perf_hud::available() {
            r.value = crate::perf_hud::label(&cfg.perf_hud).into();
            r.hint = tr!("Simple: the frame rate · Detailed: a line with the CPU, GPU and memory · Full: everything · in a game, PS → FPS changes it").into();
        } else {
            (r.value, r.value_kind) = (tr!("Install MangoHud").into(), 3);
            r.hint = tr!("SwarmPlay shows the frame rate with MangoHud: install it from your system's software store").into();
        }
        rows.push((SId::PerfHud, r));
        rows
    }

    /// The performance overlay at a level: saved, and in the running game at once (MangoHud reloads
    /// its config file when it changes).
    pub fn set_perf_hud(&mut self, level: &str) {
        self.save_cfg(|c| c.perf_hud = level.to_string());
        crate::perf_hud::write(level);
    }

    pub fn overlay_helper_pressed(&mut self) {
        match self.ov_helper {
            Helper::Missing => match overlay::install_gnome_helper() {
                Ok(()) => {
                    audio::play(Sound::Select);
                    self.ov_helper = Helper::NeedsLogin;
                    self.note_setting(SId::OverlayHelper, &tr!("Installed · log out and in once, then press PS in a game"), 1);
                    self.refresh_settings();
                }
                Err(e) => self.note_setting(SId::OverlayHelper, &tr!("Couldn't install it: {e}", e), 2),
            },
            Helper::NeedsLogin => match overlay::install_gnome_helper() {
                Ok(()) => self.note_setting(SId::OverlayHelper, &tr!("GNOME loads it at the next login: log out and in once"), 0),
                Err(e) => self.note_setting(SId::OverlayHelper, &tr!("Couldn't install it: {e}", e), 2),
            },
            Helper::Ready => self.note_setting(SId::OverlayHelper, &tr!("Ready: press PS while a game runs"), 1),
            Helper::Steam => self.note_setting(SId::OverlayHelper, &tr!("In Steam's Game Mode, the PS button opens Steam's overlay"), 0),
            Helper::Unsupported => self.note_setting(SId::OverlayHelper, &tr!("{} has no way to show it over games: PS brings SwarmPlay up instead", overlay::desktop().label()), 0),
        }
    }
}


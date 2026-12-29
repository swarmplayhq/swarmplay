//! The in-game overlay, as on a console: with a game in front, the PS button brings a panel up
//! over it (ui/overlay.slint), and a tap or ○ gives the game back. Holding PS goes to SwarmPlay's
//! Home. Share opens the Create menu (a screenshot, a recording, the last minutes saved, the Media
//! gallery), as a console's; held, it takes a screenshot at once. Notifications show over the game
//! too, without taking its input.
//!
//! Where the panel is drawn:
//! - A game in its own Gamescope (src/gamescope.rs, the usual way on a desktop): by a helper on
//!   Gamescope's display (src/overlay_host.rs), as Gamescope's own overlay, the game blurred behind
//!   it. The desktop sees one window throughout: the focus never leaves the game.
//! - Otherwise: a second window of SwarmPlay's, the size of the screen, raised over the game by the
//!   desktop (src/overlay.rs). It isn't in the full-screen state: Mutter (43 and later) paints an
//!   opaque black backdrop behind a full-screen Wayland window, which would hide the game.
//!   Notifications show in a little window of their own, in the corner. Where neither works, PS
//!   brings the launcher up instead.

use crate::sys::libc;
use crate::app::*;
use crate::audio::{self, Sound};
use crate::overlay::{self, Desktop, Helper};
use crate::overlay_host::{self, Event, Host, OvState, Toast};
use crate::settings::SId;
use crate::{OverlayWindow, SettingData, ToastData};
use slint::ComponentHandle;
use slint::winit_030::{winit, WinitWindowAccessor};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tr::tr;

/// Items of the panel: the top row, then the bottom row (ui/overlay.slint's order).
const TOP: usize = 5;
const ITEMS: usize = 13;
/// The Create menu's items: Screenshot, Record, Save recent gameplay, Media gallery.
const CREATE: i32 = 4;

/// "Save recent gameplay"'s lengths, in seconds (0: off).
pub const REPLAY_SECS: [u32; 5] = [0, 30, 60, 300, 900];

/// A notification's card at scale 1 (ui/overlay.slint's toast card): while the panel is down the
/// window is that size, in the corner of the screen, so nothing of it covers the game.
const TOAST_W: f32 = 480.0;
const TOAST_H: f32 = 84.0;

impl App {
    /// A game is in front: one runs, and its window is the focused one (what X11 and Gamescope
    /// say; under Gamescope the launcher's own window never learns it lost focus) or the
    /// launcher's window isn't (Wayland, where nothing else can tell; hidden in the background).
    pub fn in_game(&self) -> bool {
        !self.live.is_empty() && (self.sessions.game_in_front() || !self.window_focused())
    }

    /// The running game plays in a Gamescope of its own: its process.
    fn gs_pid(&self) -> Option<u32> {
        self.live.first().filter(|s| s.gamescope.is_some()).map(|s| s.pid)
    }

    /// The panel shows in the game's Gamescope: its helper is up and marked as the overlay.
    fn ov_hosted(&self) -> bool {
        self.ov_host.as_ref().is_some_and(|h| h.ready && Some(h.session) == self.gs_pid())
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

    /// Every second: the helper of the running game's Gamescope (started once Gamescope has given
    /// the game its display; gone with the game), its recent play kept, and old capture pieces gone.
    pub fn gs_tick(&mut self) {
        let session = self.live.first().filter(|s| s.own).and_then(|s| s.gamescope.clone().map(|info| (s.pid, info)));
        match session {
            Some((pid, info)) => {
                if self.ov_host.as_mut().is_some_and(|h| h.session == pid && h.alive()) { return self.gs_tidy(); }
                if self.ov_host.as_ref().is_some_and(|h| h.session != pid) { self.gs_end(); }
                // Once per session: a helper that died isn't started again and again.
                if self.gs_started == Some(pid) { return self.gs_tidy(); }
                let Some(display) = crate::gamescope::read_display(&info) else { return };
                self.gs_started = Some(pid);
                let started = Host::spawn(&display, pid, |e| {
                    let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.ov_host_event(e)));
                });
                match started {
                    Ok(h) => self.ov_host = Some(h),
                    Err(e) => crate::log!("overlay: no helper in Gamescope: {e}"),
                }
                let keep = self.cfg.lock().unwrap().replay_secs as u64;
                std::thread::spawn(move || crate::gamescope::session_started(pid, keep));
            }
            None if self.ov_host.is_some() || self.gs_started.is_some() => self.gs_end(),
            None => {}
        }
    }

    /// The game's Gamescope closed: its helper and its capture go.
    fn gs_end(&mut self) {
        if self.ov_open && self.ov_host.is_some() { self.ov_open = false; crate::gamepad::GRAB.store(false, Ordering::Relaxed); audio::set_over_game(false); }
        self.ov_host = None;
        self.gs_started = None;
        std::thread::spawn(crate::gamescope::session_ended);
    }

    fn gs_tidy(&self) {
        std::thread::spawn(crate::gamescope::tidy);
    }

    /// What the helper in Gamescope says.
    fn ov_host_event(&mut self, e: Event) {
        match e {
            Event::Ready => {
                if let Some(h) = self.ov_host.as_mut() { h.ready = true; }
                crate::log!("overlay: helper ready in Gamescope");
                self.ov_push();
            }
            Event::Click { i } if self.ov_open => self.ov_click(i),
            Event::Key { text } if self.ov_open => self.ov_key(&text),
            _ => {}
        }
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
        let main = self.ui();
        let (s, t) = (main.global::<crate::S>(), main.global::<crate::Theme>());
        for w in [&self.ov, &self.ov_note].into_iter().flatten() {
            w.global::<crate::S>().set_k(s.get_k());
            w.global::<crate::S>().set_t(s.get_t());
            w.global::<crate::Theme>().set_accent(t.get_accent());
            w.global::<crate::Theme>().set_glow(t.get_glow());
            w.global::<crate::MotionPrefs>().set_k(main.global::<crate::MotionPrefs>().get_k());
            w.global::<crate::FocusPrefs>().set_big(main.global::<crate::FocusPrefs>().get_big());
            w.global::<crate::LookPrefs>().set_contrast(main.global::<crate::LookPrefs>().get_contrast());
            w.global::<crate::LookPrefs>().set_bold(main.global::<crate::LookPrefs>().get_bold());
        }
    }

    /// PS tapped (or `swarmplay --overlay`): the panel over the game, or away again. The controller
    /// reaches SwarmPlay anyway.
    pub fn ov_ps(&mut self, _keyboard: bool) {
        crate::log!("overlay: PS · open {} · in game {} · in Gamescope {} · {:?} · {:?}", self.ov_open, self.in_game(), self.ov_hosted(), overlay::desktop(), self.ov_helper);
        if self.ov_open { return self.ov_close(true); }
        if !self.in_game() { return self.cc_from_pad(); }
        if self.ov_hosted() { return self.ov_show(); }
        match (overlay::desktop(), self.ov_helper) {
            // Steam's Game Mode: the PS button is Steam's.
            (Desktop::SteamGameMode, _) => {}
            (_, Helper::Ready) => self.ov_show(),
            // No way above the game here: the launcher comes up, its Control Center open.
            (_, h) => {
                // (The GNOME helper is Linux's; on Windows the launcher just comes up.)
                if cfg!(unix) && matches!(h, Helper::Missing | Helper::NeedsLogin) {
                    let body = if h == Helper::Missing { tr!("For the in-game overlay, install the GNOME helper: Settings → Captures and overlay → In-game overlay") }
                        else { tr!("Log out and in once to finish setting up the in-game overlay") };
                    let _ = std::process::Command::new("notify-send").args(["SwarmPlay", body.as_str()]).spawn();
                }
                if self.hidden { self.show_window(false); } else { std::thread::spawn(|| { overlay::focus_main(); }); }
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
        // Hidden in the background (`swarmplay --overlay` with no game): up as the PS button brings it.
        if self.hidden { return self.show_window(true); }
        if !self.window_focused() {
            std::thread::spawn(|| { overlay::focus_main(); });
        }
        self.toggle_control_center();
    }

    /// PS held (or `swarmplay --home`): SwarmPlay's Home, the game going on behind it.
    pub fn ov_home(&mut self) {
        if self.in_setup() { return if self.hidden { self.show_window(false) }; }
        if overlay::desktop() == Desktop::SteamGameMode && self.in_game() { return; }
        if self.ov_open { self.ov_close(false); }
        if self.hidden {
            // Out of the background: woken as the PS button wakes it when no game runs (the start
            // screen may still be waiting); with one, straight to Home.
            if self.live.is_empty() { return self.show_window(true); }
            self.show_window(false);
        } else {
            std::thread::spawn(|| { overlay::focus_main(); });
        }
        self.go_home();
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
        if self.ov_hosted() && self.in_game() { return self.ov_show_as(true); }
        match (overlay::desktop(), self.ov_helper) {
            (Desktop::SteamGameMode, _) => {}
            (_, Helper::Ready) => self.ov_show_as(true),
            _ => self.ov_capture(),
        }
    }

    fn ov_show_as(&mut self, create: bool) {
        if self.ov_open { return; }
        self.ov_open = true;
        self.ov_create_menu = create;
        self.ov_idx = 0;
        self.ov_confirm = false;
        self.ov_vol_edit = false;
        self.ov_game = self.live.first().map(|s| s.pid);
        // The microphone and the volume as they are now (read in the background).
        self.sound_polled = 0.0;
        self.sound_poll();
        audio::play(Sound::Open);
        if self.ov_hosted() {
            self.ov_push();
            // Gamescope's window to the front, should another be (the panel is in it).
            if self.ov_helper == Helper::Ready {
                if let Some(pid) = self.ov_game { std::thread::spawn(move || { overlay::focus_game(pid); }); }
            }
        } else {
            self.ov_window();
            self.ov_style();
            self.ov_push();
            self.ov_present(true);
        }
        crate::gamepad::GRAB.store(true, Ordering::Relaxed);
        self.ov_pause();
        // Over the game: the same sounds, a little quieter.
        audio::set_over_game(true);
    }

    /// The game stopped under the panel, when asked (Settings → Playing). In Gamescope, the game
    /// alone: Gamescope draws the panel.
    fn ov_pause(&mut self) {
        if !self.cfg.lock().unwrap().overlay_pause { return; }
        let Some(pid) = self.ov_game else { return };
        let procs = crate::sessions::game_processes(pid, self.gs_pid() == Some(pid));
        for p in &procs { unsafe { libc::kill(*p as i32, libc::SIGSTOP) }; }
        self.ov_paused = procs;
    }

    /// The panel's window over the game: the screen's size, above it.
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
    }

    /// The panel down; `to_game` gives the game its focus back.
    pub fn ov_close(&mut self, to_game: bool) {
        if !self.ov_open { return; }
        self.ov_open = false;
        // Still over the game: as quiet as the panel was, and heard with SwarmPlay hidden.
        audio::play(Sound::Close);
        audio::set_over_game(false);
        crate::gamepad::GRAB.store(false, Ordering::Relaxed);
        for p in std::mem::take(&mut self.ov_paused) { unsafe { libc::kill(p as i32, libc::SIGCONT) }; }
        if self.ov_hosted() {
            // Gamescope gives the game the input back as the panel goes; the desktop's focus never left it.
            return self.ov_push();
        }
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

    /// "Save recent gameplay" as the Create menu says it: possible, and what it keeps (or why not).
    fn replay_words(&self) -> (bool, String) {
        let secs = self.cfg.lock().unwrap().replay_secs;
        if self.gs_pid().is_none() { return (false, tr!("Needs the game in Gamescope")); }
        if secs == 0 { return (false, tr!("Off · Settings → Captures and overlay")); }
        if !crate::gamescope::can_keep_recent() { return (false, tr!("Needs a graphics card encoder")); }
        (true, tr!("The last {}", crate::util::fmt_duration_words(secs as f64)))
    }

    /// The running game's activity: how long it has been played, and how many times (this one too).
    fn activity_words(&self) -> (String, String) {
        let Some(s) = self.live.first() else { return (String::new(), String::new()) };
        let now = crate::util::now_secs() - s.since;
        let stats = self.locals.iter().find(|l| l.l.id == s.game_id).map(|l| self.playtime(&l.l)).unwrap_or_default();
        let n = stats.count + 1;
        (tr!("{} played", crate::util::fmt_duration_words(stats.total + now)),
            format!("{} · {}", tr!("Played {n} time" | "Played {n} times" % n), tr!("Game Hub")))
    }

    /// What the panel shows, as it is now.
    fn ov_state(&self) -> OvState {
        let game = self.live.first();
        let jobs = self.downloads.snapshot();
        let active: Vec<_> = jobs.iter().filter(|j| j.state.active()).collect();
        let (dl_title, dl_sub, dl_progress) = match active.first() {
            Some(j) => {
                let p = if j.total > 0 { j.done as f32 / j.total as f32 } else { 0.0 };
                (j.name.clone(), format!("{:.0}%{}", p * 100.0, if active.len() > 1 { format!(" · {}", tr!("{} more", active.len() - 1)) } else { String::new() }), p)
            }
            None => (tr!("Nothing downloading"), tr!("Open Downloads"), -1.0),
        };
        let rec_time = self.recording.as_ref().map(|r| { let s = (crate::util::now_secs() - r.since).max(0.0) as u64; format!("{:02}:{:02}", s / 60, s % 60) }).unwrap_or_default();
        let capture_sub = match &self.last_capture {
            _ if self.recording.is_some() => tr!("Recording · {}", rec_time),
            Some(name) => tr!("Last: {name}", name),
            None => tr!("Screenshots and recordings"),
        };
        let v = self.sound.volume;
        // The settings read once: a guard taken inside the struct below lives to its end, so a
        // second lock there (text_k() takes one too) would wait for itself, freezing the launcher.
        let (reduce_motion, big_focus, high_contrast, bold_text) = { let c = self.cfg.lock().unwrap(); (c.reduce_motion, c.big_focus, c.high_contrast, c.bold_text) };
        let (hud, frames) = { let c = self.playing_cfg(); (c.perf_hud, c.framegen) };
        let text_k = self.text_k();
        let (replay_ok, replay_sub) = self.replay_words();
        let (activity_title, activity_sub) = self.activity_words();
        let unread = self.notes.unread();
        let ui = self.ui();
        let theme = ui.global::<crate::Theme>();
        OvState {
            open: self.ov_open,
            create: self.ov_create_menu,
            idx: self.ov_idx,
            pad_hints: self.pad_hints,
            pad_xbox: crate::pad_kind::xbox(),
            game_name: game.map(|s| s.name.clone()).unwrap_or_default(),
            game_time: game.map(|s| crate::util::fmt_duration_words(crate::util::now_secs() - s.since)).unwrap_or_default(),
            confirm_close: self.ov_confirm,
            vol_edit: self.ov_vol_edit,
            dl_title, dl_sub, dl_progress,
            capture_sub,
            recording: self.recording.is_some(),
            rec_time,
            replay_sub, replay_ok,
            activity_title, activity_sub,
            notif_count: unread as i32,
            notif_sub: self.notes.notes.iter().find(|n| !n.read).map(|n| n.title.clone()).unwrap_or_default(),
            volume: match v { Some(_) if self.sound.muted => tr!("Muted"), Some(v) => format!("{v}%"), None => tr!("Sound") },
            volume_level: if self.sound.muted { 0.0 } else { v.map_or(0.0, |v| v as f32 / 100.0) },
            mic: match self.sound.mic_muted { None => -1, Some(false) => 0, Some(true) => 1 },
            perf_level: crate::perf_hud::index(&hud) as i32,
            perf_label: if crate::perf_hud::available() { crate::perf_hud::label(&hud) } else { tr!("Not installed") },
            gen_level: crate::framegen::index(&frames) as i32,
            gen_label: if crate::framegen::available() { crate::framegen::words(&frames, crate::framegen::status().as_ref()) } else { tr!("Not installed") },
            pad_battery: crate::battery::controllers().first().map(|b| format!("{}%", b.percent)).unwrap_or_default(),
            clock: self.clock.clone(),
            toast: self.ov_toast_now.clone(),
            toast_shown: self.ov_toast_shown,
            blurred: self.ov_hosted(),
            accent: theme.get_accent().as_argb_encoded(),
            glow: theme.get_glow().as_argb_encoded(),
            reduce_motion,
            text_k,
            big_focus,
            high_contrast,
            bold_text,
        }
    }

    /// The panel as it is now, on whichever window shows it.
    pub fn ov_push(&mut self) {
        let s = self.ov_state();
        if self.ov_hosted() {
            if let Some(h) = self.ov_host.as_mut() { h.send(&s); }
            return;
        }
        let Some(w) = self.ov.as_ref().map(|w| w.clone_strong()) else { return };
        // The panel's window carries its own notification (ov_toast), not the helper's.
        // Opening and closing go through ov_present / ov_close (the slide follows the window).
        let (toast, shown, open) = (w.get_toast(), w.get_toast_shown(), w.get_open());
        overlay_host::apply(&w, &s);
        w.set_blurred(false);
        w.set_toast(toast);
        w.set_toast_shown(shown);
        w.set_open(self.ov_open && open);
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
            // The panel's edge.
            Act::Up | Act::Down | Act::Left | Act::Right => audio::play(Sound::Boundary),
            _ => {}
        }
    }

    /// The Create menu: ◂ ▸ between its four, ✕ picks, ○ back to the game.
    fn ov_create_act(&mut self, a: Act) {
        match a {
            Act::Left if self.ov_idx > 0 => { self.ov_idx -= 1; audio::play(Sound::Move); self.ov_push(); }
            Act::Right if self.ov_idx + 1 < CREATE => { self.ov_idx += 1; audio::play(Sound::Move); self.ov_push(); }
            Act::Confirm => self.ov_create_choose(self.ov_idx),
            Act::Back => self.ov_close(true),
            Act::Left | Act::Right => audio::play(Sound::Boundary),
            _ => {}
        }
    }

    fn ov_create_choose(&mut self, i: i32) {
        match i {
            0 => self.ov_capture(),
            1 => self.ov_record(),
            2 => self.ov_save_recent(),
            _ => {
                // To SwarmPlay, the game going on behind it, the gallery open.
                self.ov_home();
                self.open_media();
            }
        }
    }

    fn ov_click(&mut self, i: i32) {
        if !self.ov_open { return; }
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
        if crate::pad_kind::forced().is_none() { self.pad_hints = false; }
        self.ov_act(a);
    }

    fn ov_choose(&mut self, i: usize) {
        match i {
            0 => self.ov_close(true),
            1 if !self.ov_confirm => { self.ov_confirm = true; audio::play(Sound::Select); self.ov_push(); }
            1 => { self.ov_close(false); self.stop_game(None); std::thread::spawn(|| { overlay::focus_main(); }); }
            // The game's activity: its page in SwarmPlay (Game Hub).
            2 => {
                let local = self.live.first().and_then(|s| self.locals.iter().position(|l| l.l.id == s.game_id));
                self.ov_home();
                if let Some(l) = local { self.open_hub(Target { game: self.locals[l].cat, local: Some(l) }); }
            }
            3 => { self.ov_home(); let key = self.ring_key.clone(); self.open_downloads(key.as_deref()); }
            4 => self.ov_create(),
            5 => self.ov_home(),
            6 => { self.ov_home(); self.open_notifications(None); }
            7 => { self.ov_vol_edit = true; audio::play(Sound::Select); self.ov_push(); }
            // The microphone: muted, or not.
            8 => match self.sound.mic_muted {
                Some(m) => {
                    audio::play(if m { Sound::ToggleOn } else { Sound::ToggleOff });
                    if crate::sound::set_mic_muted(!m).is_ok() { self.sound.mic_muted = Some(!m); }
                    self.ov_push();
                }
                None => audio::play(Sound::Error),
            },
            // FPS: each press shows more, then none again; the game shows it at once.
            9 if crate::perf_hud::available() => {
                let next = crate::perf_hud::step(&self.playing_cfg().perf_hud, 1);
                self.change_playing(|o| o.perf_hud.is_some(), |o| o.perf_hud = Some(next.into()), |c| c.perf_hud = next.into());
                audio::play(Sound::Select);
                self.ov_push();
            }
            9 => audio::play(Sound::Error),
            // Frames: none made, then 2, 3, 4 shown for each of the game's; the game takes it up at once.
            10 if crate::framegen::available() => {
                let (now, even) = { let c = self.playing_cfg(); (c.framegen, c.framegen_pace == "Even") };
                // In even steps the game is held to a share of the screen's rate: asked before it's on.
                let hz = self.screen_hz();
                if even && crate::framegen::index(&now) == 0 && crate::framegen::needless(crate::framegen::status().as_ref(), hz) {
                    // The answer to the player's own press: shown over the game, whatever else is kept quiet.
                    self.notify(crate::toast::Cat::Games, crate::toast::INFO, "film", &tr!("This game already runs at {} fps", hz),
                        &tr!("This may put it in slow motion"), crate::toast::Action::None, "framegen", true);
                }
                let next = crate::framegen::step(&now, 1);
                self.change_playing(|o| o.framegen.is_some(), |o| o.framegen = Some(next.into()), |c| c.framegen = next.into());
                audio::play(Sound::Select);
                self.ov_push();
            }
            10 => audio::play(Sound::Move),
            11 => { self.ov_home(); self.open_settings(); }
            _ => { self.ov_home(); self.open_power_menu(); }
        }
    }

    /// Share held (or the Create menu, or `swarmplay --screenshot`): the game's picture, saved under
    /// Pictures/SwarmPlay/<game>/, the panel out of the way first. In Gamescope, the game's own
    /// picture (its PipeWire stream); else the screen, through the desktop.
    pub fn ov_capture(&mut self) {
        let game = self.live.first().map(|s| s.name.clone()).unwrap_or_else(|| "SwarmPlay".into());
        let was_open = self.ov_open;
        if was_open { self.ov_close(true); }
        let folder = crate::media::folder_for(&game);
        let name = format!("{}.png", crate::media::stamp_now());
        let path = crate::media::pictures_dir().join(&folder).join(&name);
        let gs = self.gs_pid();
        std::thread::spawn(move || {
            // The panel's slide away (and Gamescope hiding it), before the picture.
            std::thread::sleep(Duration::from_millis(if was_open { 480 } else { 50 }));
            let result = match gs {
                Some(pid) => crate::gamescope::screenshot(pid, &path).or_else(|e| { crate::log!("screenshot: Gamescope: {e}"); overlay::screenshot(&path) }),
                None => overlay::screenshot(&path),
            };
            let path_s = path.to_string_lossy().into_owned();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| match result {
                Ok(()) => {
                    app.last_capture = Some(name.trim_end_matches(".png").to_string());
                    app.play_wherever(Sound::Shutter);
                    // The answer to the player's own press: shown even in a game, as on a console.
                    app.notify(crate::toast::Cat::Games, crate::toast::DONE, "check", &tr!("Screenshot saved"), &tr!("Pictures → SwarmPlay → {}", folder),
                        crate::toast::Action::Media(path_s.clone()), "", true);
                }
                Err(e) => app.toast(&tr!("No screenshot"), &e, "alert", crate::toast::FAILED),
            }));
        });
    }

    /// Create → Save recent gameplay: the last minutes Gamescope's capture kept, as a video in
    /// Videos/SwarmPlay/<game>/.
    pub fn ov_save_recent(&mut self) {
        let (ok, why) = self.replay_words();
        if !ok {
            audio::play(Sound::Error);
            return self.toast(&tr!("Can't save recent gameplay"), &why, "alert", crate::toast::FAILED);
        }
        let secs = self.cfg.lock().unwrap().replay_secs as u64;
        let game = self.live.first().map(|s| s.name.clone()).unwrap_or_else(|| "SwarmPlay".into());
        let folder = crate::media::folder_for(&game);
        let base = crate::media::videos_dir().join(&folder).join(crate::media::stamp_now());
        self.ov_close(true);
        audio::play(Sound::Select);
        std::thread::spawn(move || {
            let result = crate::gamescope::save_recent(&base, secs);
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| match result {
                Ok(path) => {
                    app.play_wherever(Sound::Shutter);
                    app.notify(crate::toast::Cat::Games, crate::toast::DONE, "check", &tr!("Recent gameplay saved"), &tr!("Videos → SwarmPlay → {}", folder),
                        crate::toast::Action::Media(path.to_string_lossy().into_owned()), "", true);
                }
                Err(e) => app.toast(&tr!("Can't save recent gameplay"), &e, "alert", crate::toast::FAILED),
            }));
        });
    }

    /// A notification while a game is in front: over the game, without taking its input.
    /// False when it can't show there (it shows in the launcher as always).
    pub fn ov_toast(&mut self, toast: &ToastData, seq: u64) -> bool {
        if !self.in_game() || overlay::desktop() == Desktop::SteamGameMode { return false; }
        if self.ov_hosted() {
            crate::log!("overlay: notification over the game, in Gamescope: {}", toast.title);
            self.ov_toast_now = Toast::from(toast);
            self.ov_toast_shown = true;
            self.ov_push();
            slint::Timer::single_shot(Duration::from_secs(5), move || with_app(move |app| {
                if app.toast_seq != seq { return; }
                app.ov_toast_shown = false;
                app.ov_push();
            }));
            return true;
        }
        if self.ov_helper != Helper::Ready { return false; }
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

    /// Start `game` (one of the library's): in a Gamescope of its own when that's on and works
    /// here (and didn't fail for this game since SwarmPlay started).
    pub fn game_screen(&self, game_id: &str) -> Option<crate::gamescope::Screen> {
        if !self.cfg.lock().unwrap().for_game(game_id).game_gamescope || !crate::gamescope::usable() || self.gs_skip.contains(game_id) { return None; }
        let can = self.screen_can();
        let ui = self.ui();
        ui.window().with_winit_window(|win: &winit::window::Window| {
            let mon = win.current_monitor().or_else(|| win.primary_monitor())?;
            let s = mon.size();
            let hz = mon.refresh_rate_millihertz().map_or(0, |m| (m + 500) / 1000);
            (s.width >= 640 && s.height >= 360).then_some(crate::gamescope::Screen { w: s.width, h: s.height, hz, can })
        }).flatten()
    }

    /// Settings → Screen and video: games in Gamescope, where SwarmPlay isn't in Gamescope
    /// already.
    pub fn gamescope_row(&self, cfg: &crate::config::Config) -> Option<(SId, SettingData)> {
        if matches!(overlay::desktop(), Desktop::Gamescope | Desktop::SteamGameMode) { return None; }
        let mut r = SettingData { kind: 2, label: tr!("Play games in Gamescope").into(), ..Default::default() };
        r.on = cfg.game_gamescope && crate::gamescope::installed();
        if crate::gamescope::installed() {
            r.help = tr!("Valve's game compositor: the overlay over your game and video capture · from the next game").into();
        } else {
            r.hint = tr!("Install Gamescope from your system's software store for the best overlay and video capture").into();
        }
        Some((SId::GameGamescope, r))
    }

    /// Settings → Captures and overlay.
    pub fn overlay_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let desk = overlay::desktop();
        let mut rows = Vec::new();
        let mut r = row(4, &tr!("In-game overlay"));
        (r.value, r.value_kind) = match self.ov_helper {
            _ if cfg.game_gamescope && crate::gamescope::usable() => (tr!("Ready").into(), 1),
            Helper::Ready => (tr!("Ready").into(), 1),
            Helper::Missing => (tr!("Install the GNOME helper").into(), 3),
            Helper::NeedsLogin => (tr!("Log out and in to finish").into(), 3),
            Helper::Steam => (tr!("Steam's overlay is used").into(), 0),
            Helper::Unsupported => (tr!("Not on {}", desk.label()).into(), 0),
        };
        r.help = crate::pad_kind::pick(tr!("PS in a game: the panel over it · hold PS: Home · Create: a screenshot or a clip"), tr!("The Xbox button in a game: the panel over it · hold it: Home · View: a screenshot or a clip")).into();
        rows.push((SId::OverlayHelper, r));
        let mut r = row(2, &tr!("Pause the game while the overlay is open"));
        r.on = cfg.overlay_pause;
        r.help = tr!("The game stops under the panel (a few games' sound may stutter)").into();
        rows.push((SId::OverlayPause, r));
        let mut r = row(3, &tr!("Save recent gameplay"));
        r.value = replay_label(cfg.replay_secs).into();
        if crate::gamescope::can_keep_recent() {
            r.help = tr!("The last minutes of games in Gamescope, to save from Create · from the next game").into();
        } else {
            r.hint = tr!("Needs Gamescope, GStreamer and a graphics card encoder (NVENC, VA-API)").into();
        }
        rows.push((SId::ReplayLength, r));
        let mut r = row(3, &tr!("Performance overlay"));
        if crate::perf_hud::available() {
            r.value = crate::perf_hud::label(&cfg.perf_hud).into();
            r.help = crate::pad_kind::pick(tr!("Simple: the frame rate · Detailed: CPU, GPU and memory · in a game, PS → FPS changes it"), tr!("Simple: the frame rate · Detailed: CPU, GPU and memory · in a game, Xbox button → FPS changes it")).into();
        } else {
            (r.value, r.value_kind) = (tr!("Install MangoHud").into(), 3);
            r.help = tr!("SwarmPlay shows the frame rate with MangoHud: install it from your system's software store").into();
        }
        rows.push((SId::PerfHud, r));
        rows
    }

    /// The performance overlay at a level: saved, and in the running game at once (MangoHud reloads
    /// its config file when it changes).
    pub fn set_perf_hud(&mut self, level: &str) {
        self.save_cfg(|c| c.perf_hud = level.to_string());
        self.play_files();
    }

    /// The refresh rate of the screen SwarmPlay (and its games) are on; 0: unknown.
    pub fn screen_hz(&self) -> u32 {
        self.ui().window().with_winit_window(|win: &winit::window::Window| {
            win.current_monitor().or_else(|| win.primary_monitor())?.refresh_rate_millihertz().map(|m| (m + 500) / 1000)
        }).flatten().unwrap_or(0)
    }

    /// Settings → Screen and video: frame generation, how carefully, at whose pace, and back to how it came.
    pub fn framegen_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        if !crate::framegen::available() { return Vec::new(); }
        let mut r = SettingData { kind: 3, label: tr!("Frame generation").into(), ..Default::default() };
        r.value = crate::framegen::label(&cfg.framegen).into();
        r.help = crate::pad_kind::pick(tr!("Makes frames between the game's, up to this many for each: 30 a second look like 60 · adds a little delay · in a game, PS → Frames changes it"), tr!("Makes frames between the game's, up to this many for each: 30 a second look like 60 · adds a little delay · in a game, Xbox button → Frames changes it")).into();
        let mut rows = vec![(SId::FrameGen, r)];
        let mut r = SettingData { kind: 3, label: tr!("Frame generation quality").into(), ..Default::default() };
        r.value = crate::framegen::quality_label(&cfg.framegen_quality).into();
        r.help = tr!("Quality follows small things better, and takes more of the graphics card").into();
        rows.push((SId::FrameGenQuality, r));
        let mut r = SettingData { kind: 3, label: tr!("Frame generation pace").into(), ..Default::default() };
        r.value = crate::framegen::pace_label(&cfg.framegen_pace).into();
        r.help = tr!("Keep the game's speed: only fills what the screen has room for · Even steps: smoother, but slows a game the screen can't fit").into();
        rows.push((SId::FrameGenPace, r));
        let mut r = SettingData { kind: 4, label: tr!("Restore frame generation defaults").into(), ..Default::default() };
        r.help = tr!("Off, Performance and Keep the game's speed: how SwarmPlay comes").into();
        rows.push((SId::FrameGenReset, r));
        rows
    }

    /// Frame generation at a choice: saved, and in the running game at once.
    pub fn set_framegen(&mut self, level: &str) {
        self.framegen_change(|c| c.framegen = level.to_string());
    }

    pub fn framegen_change(&mut self, f: impl FnOnce(&mut crate::config::Config)) {
        self.save_cfg(f);
        self.play_files();
    }

    /// The files a running game's overlay and frame generation read again when they change, as the
    /// game playing has its settings (its own over everyone's).
    pub fn play_files(&self) {
        let mut cfg = self.playing_cfg();
        crate::perf_hud::write(&cfg.perf_hud);
        match self.live.first() {
            // A running game's screen was told when it started (its Gamescope may show fewer).
            None => crate::framegen::set_screen_hz(self.screen_hz()),
            // Under a frame limit, more or fewer frames made means Gamescope showing more or fewer.
            Some(s) => if let (Some(pace), Some(info)) = (s.pace, &s.gamescope) {
                if crate::gamescope::can_set_limit() {
                    let (told, shown) = pace.apply(&cfg);
                    cfg = told;
                    crate::framegen::set_screen_hz(shown);
                    crate::gamescope::set_limit(info, shown);
                } else {
                    // It keeps showing what it started with: frames are made only where there's room.
                    cfg.framegen_pace = crate::framegen::PACES[0].into();
                }
            },
        }
        crate::framegen::write(&cfg);
    }

    pub fn overlay_helper_pressed(&mut self) {
        match self.ov_helper {
            Helper::Missing => match overlay::install_gnome_helper() {
                Ok(()) => {
                    audio::play(Sound::Select);
                    self.ov_helper = Helper::NeedsLogin;
                    self.note_setting(SId::OverlayHelper, &crate::pad_kind::pick(tr!("Installed · log out and in once, then press PS in a game"), tr!("Installed · log out and in once, then press the Xbox button in a game")), 1);
                    self.refresh_settings();
                }
                Err(e) => self.note_setting(SId::OverlayHelper, &tr!("Couldn't install it: {e}", e), 2),
            },
            Helper::NeedsLogin => match overlay::install_gnome_helper() {
                Ok(()) => self.note_setting(SId::OverlayHelper, &tr!("GNOME loads it at the next login: log out and in once"), 0),
                Err(e) => self.note_setting(SId::OverlayHelper, &tr!("Couldn't install it: {e}", e), 2),
            },
            Helper::Ready => self.note_setting(SId::OverlayHelper, &crate::pad_kind::pick(tr!("Ready: press PS while a game runs"), tr!("Ready: press the Xbox button while a game runs")), 1),
            Helper::Steam => self.note_setting(SId::OverlayHelper, &crate::pad_kind::pick(tr!("In Steam's Game Mode, the PS button opens Steam's overlay"), tr!("In Steam's Game Mode, the Xbox button opens Steam's overlay")), 0),
            Helper::Unsupported => self.note_setting(SId::OverlayHelper, &crate::pad_kind::pick(tr!("{} has no way to show it over games: PS brings SwarmPlay up instead", overlay::desktop().label()), tr!("{} has no way to show it over games: the Xbox button brings SwarmPlay up instead", overlay::desktop().label())), 0),
        }
    }
}

/// A length of "Save recent gameplay", as shown.
pub fn replay_label(secs: u32) -> String {
    if secs == 0 { tr!("Off") } else { tr!("The last {}", crate::util::fmt_duration_words(secs as f64)) }
}

/// The length `dir` steps from `secs`, going round.
pub fn replay_step(secs: u32, dir: i32) -> u32 {
    let at = REPLAY_SECS.iter().position(|s| *s == secs).unwrap_or(2) as i32;
    REPLAY_SECS[(at + dir).rem_euclid(REPLAY_SECS.len() as i32) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_gameplay_lengths_go_round() {
        assert_eq!(replay_step(60, 1), 300);
        assert_eq!(replay_step(900, 1), 0, "past the longest, off");
        assert_eq!(replay_step(0, -1), 900);
        assert_eq!(replay_step(45, 1), 300, "an unknown one counts as a minute");
    }

    #[test]
    fn the_panel_rows_match_the_window() {
        // ui/overlay.slint: Back, Close, Activity, Downloads, Create | Home, Notifications, Sound, Mic, FPS, Frames, Settings, Power.
        assert_eq!((TOP, ITEMS), (5, 13));
        assert_eq!(crate::control_center::step(ITEMS, TOP, 4, Act::Right), None, "the top row ends at Create");
        assert_eq!(crate::control_center::step(ITEMS, TOP, 3, Act::Down), Some(5), "down lands on Home");
        assert_eq!(crate::control_center::step(ITEMS, TOP, 12, Act::Up), Some(0), "up lands on Back to game");
    }
}

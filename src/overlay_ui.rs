//! The in-game overlay, as on a console: with a game in front, the PS button brings a panel up
//! over it (ui/overlay.slint), and a tap or ○ gives the game back. Holding PS goes to SwarmPlay's
//! Home. Share opens the Create menu (the latest captures, a screenshot, a recording, the last
//! minutes saved, the Media gallery), as a console's; held, it takes a screenshot at once.
//! Notifications show over the game too, without taking its input.
//!
//! The panel is the launcher's Control Center (src/control_center.rs) over the game: a card for each
//! thing going on, then a row of icons in the same order (`panel_items`). What an icon has to show
//! opens in a card over the row (`Open`), so the game is left only for a page of the launcher's.
//!
//! Where the panel is drawn:
//! - A game in its own Gamescope (src/gamescope.rs, the usual way on a desktop): by a helper on
//!   Gamescope's display (src/overlay_host.rs), as Gamescope's own overlay, the game dimmed behind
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
use crate::os::power::Power;
use crate::overlay_host::{self, Card, Event, Host, Item, OvState, Row, Sheet, Shot, Toast};
use crate::settings::SId;
use crate::{OverlayWindow, SettingData, ToastData};
use slint::ComponentHandle;
use slint::winit_030::{winit, WinitWindowAccessor};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tr::tr;

/// Rows of an open card that show at once (the notifications can be a hundred).
const ROWS: usize = 6;
/// The Create menu's captures, at most.
const SHOTS: usize = 10;

/// What the panel has to show now, for `panel_items`.
#[derive(Clone, Copy, Default)]
struct Has { recording: bool, downloading: bool, sound: bool, mic: bool, pad: bool, fps: bool, frames: bool }

/// The panel's items in focus order: the game's two buttons and a card for each thing going on, then
/// the round icons, in the Control Center's order; the count returned is how many come before the
/// icons. What this PC doesn't have (a microphone, MangoHud) has no icon.
fn panel_items(h: Has) -> (Vec<&'static str>, usize) {
    let mut items = vec!["resume", "stop", "activity"];
    if h.recording { items.push("recording"); }
    if h.downloading { items.push("downloading"); }
    let top = items.len();
    let icons = [("home", true), ("notes", true), ("downloads", true), ("sound", h.sound), ("mic", h.mic), ("pad", h.pad), ("create", true),
        ("fps", h.fps), ("frames", h.frames), ("settings", true), ("power", true)];
    items.extend(icons.iter().filter(|(_, on)| *on).map(|(id, _)| *id));
    (items, top)
}

/// Where the focus goes when the items change under it (the microphone read a moment after the panel
/// opened, a recording stopped): it stays on the same one; if that's gone, on what took its place.
fn follow<T: PartialEq>(was: &[T], now: &[T], idx: usize) -> usize {
    was.get(idx).and_then(|id| now.iter().position(|n| n == id)).unwrap_or(idx.min(now.len().saturating_sub(1)))
}

/// The first row shown of `n`, `ROWS` at a time, so that `sel` is among them: moved only as far as needed.
fn first_shown(first: usize, sel: usize, n: usize) -> usize {
    first.min(sel).max((sel + 1).saturating_sub(ROWS)).min(n.saturating_sub(ROWS))
}

/// What an icon (or Close game) opened over the row.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Open {
    Notes,
    Downloads,
    Sound,
    Pads,
    /// Frame generation, the frame limit and the picture: everything that changes while the game runs.
    Frames,
    Power,
    /// Turn off or restart the PC: asked first.
    Sure(Power),
    /// Close the game: asked first.
    Close,
}

/// The panel's own state (App::ov_panel).
#[derive(Default)]
pub struct Panel {
    /// The items as last shown, for the focus to follow (`follow`): the panel's, or the Create menu's.
    items: Vec<String>,
    open: Option<Open>,
    /// The row chosen on the open card, and the first one shown.
    sel: usize,
    first: usize,
    /// The card as last shown: it keeps its words while it fades out.
    last: Sheet,
    /// Notifications not read before the card opened: marked on it still.
    fresh: Vec<u64>,
    /// Whether there's a downloads card is settled as the panel opens: one that finished under your
    /// thumb would move every item along.
    downloading: bool,
    /// The latest captures, on the Create menu.
    shots: Vec<Shot>,
    paths: Vec<String>,
    /// The Create menu was opened from the panel: ○ goes back to it.
    from_panel: bool,
    /// The recent play is being saved: a second press waits for it.
    saving: bool,
    /// When it last began to close: a screenshot waits for it to be off the screen.
    closed: Option<std::time::Instant>,
}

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
        // The sound and the microphone read once before the panel first opens: its icons are right at once.
        if !self.live.is_empty() && self.sound_polled == 0.0 { self.sound_poll(); }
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
                self.to_front();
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
        if !self.window_focused() { self.to_front(); }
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
        }
        self.to_front();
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
            return self.ov_to_create(true);
        }
        if self.ov_hosted() && self.in_game() { return self.ov_show_as(true); }
        match (overlay::desktop(), self.ov_helper) {
            (Desktop::SteamGameMode, _) => {}
            (_, Helper::Ready) => self.ov_show_as(true),
            _ => self.ov_capture(),
        }
    }

    /// The Create menu in the panel's place, on Take screenshot.
    fn ov_to_create(&mut self, from_panel: bool) {
        self.ov_panel.open = None;
        self.ov_panel.from_panel = from_panel;
        self.ov_create_menu = true;
        self.ov_panel.items = self.create_items();
        self.ov_idx = self.ov_panel.shots.len() as i32;
        if from_panel { audio::play(Sound::Select); }
        self.ov_push();
        self.ov_read_shots();
    }

    /// The latest captures, in the background (a folder of hundreds takes a moment).
    fn ov_read_shots(&self) {
        std::thread::spawn(|| {
            let found: Vec<_> = crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()]).into_iter().take(SHOTS).collect();
            let paths: Vec<String> = found.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            let shots: Vec<Shot> = found.iter().map(|p| {
                let video = crate::media::is_video(&p.to_string_lossy());
                let file = if video { crate::media::still_of(p) } else { p.clone() };
                Shot { file: if file.is_file() { file.to_string_lossy().into_owned() } else { String::new() }, video, words: crate::media::caption(p) }
            }).collect();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                if app.ov_panel.shots == shots { return; }
                (app.ov_panel.shots, app.ov_panel.paths) = (shots, paths);
                if app.ov_open { app.ov_push(); }
            }));
        });
    }

    fn ov_show_as(&mut self, create: bool) {
        if self.ov_open { return; }
        self.ov_open = true;
        self.ov_create_menu = create;
        self.ov_idx = 0;
        self.ov_panel.open = None;
        self.ov_panel.last.on = false;
        self.ov_panel.downloading = self.downloads.snapshot().iter().any(|j| j.state.active());
        self.ov_panel.items.clear();
        self.ov_game = self.live.first().map(|s| s.pid);
        if create {
            self.ov_panel.from_panel = false;
            self.ov_panel.items = self.create_items();
            self.ov_idx = self.ov_panel.shots.len() as i32;
        }
        self.ov_read_shots();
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
        self.ov_panel.closed = Some(std::time::Instant::now());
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

    /// The panel's items now, and how many come before the icons.
    fn panel_now(&self) -> (Vec<&'static str>, usize) {
        panel_items(Has {
            recording: self.recording.is_some(),
            downloading: self.ov_panel.downloading,
            sound: self.sound.volume.is_some(),
            mic: self.sound.mic_muted.is_some(),
            pad: !crate::gamepad::connected().is_empty(),
            fps: crate::perf_hud::available(),
            frames: crate::framegen::available(),
        })
    }

    /// What the Create menu can do, after the captures. Without a graphics card encoder nothing is
    /// ever kept to save, so that one isn't there; off, or a game out of Gamescope, it says so.
    fn create_acts(&self) -> Vec<&'static str> {
        let mut acts = vec!["shot", "record", "recent", "gallery"];
        if !crate::gamescope::can_keep_recent() { acts.retain(|a| *a != "recent"); }
        acts
    }

    fn create_items(&self) -> Vec<String> {
        self.ov_panel.paths.iter().cloned().chain(self.create_acts().into_iter().map(String::from)).collect()
    }

    fn rec_time(&self) -> String {
        self.recording.as_ref().map(|r| { let s = (crate::util::now_secs() - r.since).max(0.0) as u64; format!("{:02}:{:02}", s / 60, s % 60) }).unwrap_or_default()
    }

    /// The first download going on: its name, how far, and its bar.
    fn download_card(&self) -> Card {
        let jobs = self.downloads.snapshot();
        let active: Vec<_> = jobs.iter().filter(|j| j.state.active()).collect();
        let (title, sub, frac) = match active.first() {
            Some(j) => {
                let more = if active.len() > 1 { format!(" · {}", tr!("{} more", active.len() - 1)) } else { String::new() };
                (j.name.clone(), format!("{:.0}%{more}", j.progress() * 100.0), j.progress())
            }
            None => (tr!("Nothing downloading"), String::new(), -1.0),
        };
        Card { icon: "download".into(), kicker: tr!("Downloads"), title, sub, frac, hot: false }
    }

    fn panel_card(&self, id: &str) -> Card {
        match id {
            "recording" => Card { icon: "record".into(), kicker: tr!("Recording"), title: self.rec_time(), sub: tr!("Stop recording"), frac: -1.0, hot: true },
            "downloading" => self.download_card(),
            _ => {
                let (title, sub) = self.activity_words();
                Card { icon: "sparkle".into(), kicker: tr!("Activity"), title, sub, frac: -1.0, hot: false }
            }
        }
    }

    fn panel_icon(&self, id: &str) -> Item {
        let s = &self.sound;
        let (icon, label, sub) = match id {
            "home" => ("home", tr!("Home"), String::new()),
            "notes" => ("bell", tr!("Notifications"), self.notes.notes.first().map(|n| n.title.clone()).unwrap_or_else(|| tr!("Nothing new"))),
            "downloads" => { let c = self.download_card(); ("download", tr!("Downloads"), if c.frac >= 0.0 { format!("{} · {}", c.title, c.sub) } else { c.title }) }
            "sound" => ("sound", tr!("Sound"), self.volume_words()),
            "mic" if s.mic_muted == Some(true) => ("mic-off", tr!("Microphone"), tr!("Muted")),
            "mic" => ("mic", tr!("Microphone"), tr!("On")),
            "pad" => ("gamepad", tr!("Controllers"), crate::battery::controllers().first().map(|b| battery_words(*b)).unwrap_or_default()),
            "create" => ("camera", tr!("Create"), if self.recording.is_some() { tr!("Recording · {}", self.rec_time()) } else { String::new() }),
            "fps" => ("gauge", "FPS".into(), crate::perf_hud::label(&self.playing_cfg().perf_hud)),
            "frames" => { let now = self.playing_cfg().framegen; ("film", tr!("Frames"), crate::framegen::words(&now, crate::framegen::status().as_ref())) }
            "settings" => ("gear", tr!("Settings"), String::new()),
            _ => ("power", tr!("Power"), String::new()),
        };
        Item {
            icon: icon.into(), label, sub, off: false,
            badge: if id == "notes" { self.notes.unread() as i32 } else { 0 },
            hot: icon == "mic-off" || (id == "create" && self.recording.is_some()),
        }
    }

    fn create_act(&self, id: &str) -> Item {
        let item = |icon: &str, label: String| Item { icon: icon.into(), label, ..Default::default() };
        match id {
            "shot" => item("camera", tr!("Take screenshot")),
            "record" if self.recording.is_some() => Item { hot: true, ..item("stop", tr!("Stop recording")) },
            "record" => item("record", tr!("Start new recording")),
            "recent" => { let (ok, sub) = self.replay_words(); Item { sub, off: !ok, ..item("retry", tr!("Save recent gameplay")) } }
            _ => item("gallery", tr!("Media gallery")),
        }
    }

    fn volume_words(&self) -> String {
        match self.sound.volume { Some(_) if self.sound.muted => tr!("Muted"), Some(v) => format!("{v}%"), None => tr!("Not available") }
    }

    /// The open card: every row of it (`sheet_now` shows those that fit).
    fn sheet_rows(&self, open: Open) -> (String, String, Vec<Row>) {
        let choice = |icon: &str, label: String| Row { icon: icon.into(), label, ..Default::default() };
        let cancel = || Row { label: tr!("Cancel"), ..Default::default() };
        match open {
            Open::Notes => {
                let now = crate::util::now_secs();
                let mut rows: Vec<Row> = self.notes.notes.iter().map(|n| Row { sub: n.body.clone(), value: crate::toast::age(now, n.time), kind: n.kind,
                    unread: self.ov_panel.fresh.contains(&n.id), ..choice(&n.icon, n.title.clone()) }).collect();
                let none = rows.is_empty();
                if !none { rows.push(Row { danger: true, ..choice("trash", tr!("Clear all")) }); }
                (tr!("Notifications"), if none { tr!("No notifications") } else { String::new() }, rows)
            }
            Open::Downloads => {
                let mut rows: Vec<Row> = self.ov_jobs().into_iter().map(|j| {
                    let pct = format!("{:.0}%", j.progress() * 100.0);
                    Row { sub: if j.state.active() { if j.eta.is_empty() { tr!("Downloading") } else { j.eta.clone() } } else { tr!("Paused") },
                        value: pct, bar: j.progress(), ..choice("download", j.name) }
                }).collect();
                let none = rows.is_empty();
                rows.push(choice("more", tr!("Open Downloads")));
                (tr!("Downloads"), if none { tr!("Nothing downloading") } else { String::new() }, rows)
            }
            Open::Sound => {
                let level = if self.sound.muted { 0.0 } else { self.sound.volume.map_or(0.0, |v| v as f32 / 100.0) };
                let mut rows = vec![Row { value: self.volume_words(), bar: level, steps: true, ..choice("sound", tr!("Volume")) }];
                if !self.sound.outputs.is_empty() {
                    let now = self.sound.output.and_then(|i| self.sound.outputs.get(i)).map(|o| o.label.clone()).unwrap_or_else(|| tr!("Choose"));
                    rows.push(Row { value: now, steps: true, ..choice("tv", tr!("Sound output")) });
                }
                (tr!("Sound"), String::new(), rows)
            }
            Open::Pads => {
                let (names, levels) = (crate::gamepad::connected(), crate::battery::controllers());
                // Which battery is whose isn't known: said only when there's no doubt.
                let mut rows: Vec<Row> = names.iter().map(|n| Row { value: if names.len() == 1 && levels.len() == 1 { battery_words(levels[0]) } else { String::new() },
                    ..choice("gamepad", n.clone()) }).collect();
                rows.push(choice("gear", tr!("Controller settings")));
                (tr!("Controllers"), String::new(), rows)
            }
            Open::Frames => (tr!("Frames and picture"), self.frames_words(), self.frames_rows().into_iter().map(|(_, r)| r).collect()),
            Open::Power => (tr!("Power"), String::new(), self.ov_power().into_iter().map(|(id, label)| choice(if id == "power_restart" { "retry" } else { "power" }, label)).collect()),
            Open::Sure(what) => {
                let (title, text, yes) = crate::os::power::pc_words(what, false, crate::os::system::on_os(), true).unwrap_or_default();
                (title, text, vec![Row { danger: true, label: yes, ..Default::default() }, cancel()])
            }
            Open::Close => (tr!("Close {game}?", game = self.live.first().map(|s| s.name.clone()).unwrap_or_default()), tr!("Progress you haven't saved in the game is lost."),
                vec![Row { danger: true, label: tr!("Close game"), ..Default::default() }, cancel()]),
        }
    }

    /// Under the Frames card's title: what the game draws, what shows, and the most this screen can.
    fn frames_words(&self) -> String {
        let hz = self.game_hz();
        match crate::framegen::status() {
            Some(s) if s.state == "failed" || s.state == "unsupported" => tr!("Frame generation doesn't work in this game"),
            Some(s) if hz > 0 => tr!("The game draws {game} fps · {shown} show · this screen's most is {most}",
                game = format!("{:.0}", s.game_fps), shown = format!("{:.0}", s.shown_fps.min(hz as f32)), most = hz),
            _ => String::new(),
        }
    }

    /// The refreshes a second of what the game is on: its Gamescope's, or the screen's (as it was
    /// when the game started, while SwarmPlay's window is on none).
    fn game_hz(&self) -> u32 {
        self.live.first().and_then(|s| s.pace).map_or_else(|| match self.screen_hz() { 0 => self.game_screen_hz.get(), hz => hz }, |p| p.refresh)
    }

    /// Everything about the game's frames and picture that changes while it runs.
    fn frames_rows(&self) -> Vec<(SId, Row)> {
        let cfg = self.playing_cfg();
        let row = |icon: &str, label: String, sub: String, value: String| Row { icon: icon.into(), label, sub, value, steps: true, ..Default::default() };
        let mut rows = Vec::new();
        if crate::framegen::available() {
            rows.push((SId::FrameGen, row("film", tr!("Frame generation"), tr!("Frames made between the game's"), crate::framegen::label(&cfg.framegen))));
            rows.push((SId::FrameGenQuality, row("sparkle", tr!("Quality of the frames made"), tr!("Quality takes more of the graphics card"), crate::framegen::quality_label(&cfg.framegen_quality))));
            let even = cfg.framegen_pace == "Even";
            rows.push((SId::FrameGenPace, row("gauge", tr!("Pace"), if even { tr!("Can slow the game down") } else { tr!("Only what fits the screen") },
                crate::framegen::pace_label(&cfg.framegen_pace))));
        }
        // The rest is Gamescope's.
        if let (Some(_), Some(p)) = (self.gs_pid(), self.picture_can(&cfg)) {
            if p.caps.limit && crate::gamescope::can_set_limit() {
                rows.push((SId::GameFps, row("play", tr!("Frame rate limit"), tr!("Fewer, but steady and cooler"), crate::picture::fps_label(cfg.game_fps))));
            }
            if p.caps.filters.len() > 1 {
                rows.push((SId::GameFilter, row("tv", tr!("Upscaling"), tr!("For a game drawn smaller"), crate::picture::filter_label(&cfg.game_filter))));
                if p.caps.sharp && matches!(cfg.game_filter.as_str(), "FSR" | "NIS") {
                    let sharp = cfg.game_sharp.min(20);
                    rows.push((SId::GameSharp, Row { bar: sharp as f32 / 20.0, ..row("sliders", tr!("Sharpness"), String::new(), (sharp / 2).to_string()) }));
                }
            }
        }
        if crate::framegen::available() {
            rows.push((SId::FrameGenReset, Row { steps: false, ..row("retry", tr!("Restore frame generation defaults"), String::new(), String::new()) }));
        }
        rows
    }

    /// The limits that hold in the running Gamescope, `chosen` among them.
    fn live_limits(&self, cfg: &crate::config::Config) -> Vec<u32> {
        let hz = self.game_hz();
        self.fps_choices(cfg).into_iter().filter(|f| *f == 0 || *f == cfg.game_fps || crate::gamescope::Pace::live(*f, hz).is_some()).collect()
    }

    /// ◂ ▸ (or ✕) on a row of the Frames card: the game takes it up at once.
    fn frames_change(&mut self, sel: usize, dir: i32) {
        let Some(id) = self.frames_rows().get(sel).map(|(id, _)| *id) else { return };
        let cfg = self.playing_cfg();
        let around = |at: Option<usize>, n: usize| (at.unwrap_or(0) as i32 + dir).rem_euclid(n.max(1) as i32) as usize;
        match id {
            SId::FrameGen => {
                // In even steps the game is held to a share of the screen's rate: said before it's on.
                let hz = self.game_hz();
                if cfg.framegen_pace == "Even" && crate::framegen::index(&cfg.framegen) == 0 && crate::framegen::needless(crate::framegen::status().as_ref(), hz) {
                    // The answer to the player's own press: shown over the game, whatever else is kept quiet.
                    self.notify(crate::toast::Cat::Games, crate::toast::INFO, "film", &tr!("This game already runs at {} fps", hz),
                        &tr!("This may put it in slow motion"), crate::toast::Action::None, "framegen", true);
                }
                let next = crate::framegen::step(&cfg.framegen, dir);
                self.change_playing(|o| o.framegen.is_some(), |o| o.framegen = Some(next.into()), |c| c.framegen = next.into());
            }
            SId::FrameGenQuality => {
                let next = crate::framegen::QUALITIES[(cfg.framegen_quality != "Quality") as usize];
                self.framegen_change(|c| c.framegen_quality = next.into());
            }
            SId::FrameGenPace => {
                let next = crate::framegen::PACES[(cfg.framegen_pace != "Even") as usize];
                self.framegen_change(|c| c.framegen_pace = next.into());
            }
            SId::GameFps => {
                let all = self.live_limits(&cfg);
                let next = all[around(all.iter().position(|f| *f == cfg.game_fps), all.len())];
                self.change_playing(|o| o.fps.is_some(), |o| o.fps = Some(next), |c| c.game_fps = next);
            }
            SId::GameFilter => {
                let all = crate::gamescope::caps().map(|c| c.filters.clone()).unwrap_or_default();
                let Some(next) = all.get(around(all.iter().position(|f| *f == cfg.game_filter), all.len())) else { return };
                self.change_playing(|o| o.filter.is_some(), |o| o.filter = Some(next.to_string()), |c| c.game_filter = next.to_string());
                self.live_filter();
            }
            // A level: it stops at its ends.
            SId::GameSharp => {
                let next = (cfg.game_sharp.min(20) as i32 / 2 * 2 + dir * 2).clamp(0, 20) as _;
                if next == cfg.game_sharp { return audio::play(Sound::Boundary); }
                self.save_cfg(|c| c.game_sharp = next);
                self.live_filter();
            }
            _ if dir < 0 => return audio::play(Sound::Boundary),
            _ => {
                // The game's own choice goes too: it would hide the default.
                self.change_playing(|o| o.framegen.is_some(), |o| o.framegen = None, |_| {});
                self.framegen_change(crate::framegen::reset);
            }
        }
        audio::play(Sound::Move);
    }

    fn live_filter(&self) {
        let cfg = self.playing_cfg();
        if let Some(info) = self.live.first().and_then(|s| s.gamescope.as_ref()) { crate::gamescope::set_filter(info, &cfg.game_filter, cfg.game_sharp as u32); }
    }

    /// The downloads the card lists: going on first, then paused.
    fn ov_jobs(&self) -> Vec<crate::downloads::Job> {
        let mut jobs: Vec<_> = self.downloads.snapshot().into_iter().filter(|j| j.state.active() || j.state == crate::downloads::State::Paused).collect();
        jobs.sort_by_key(|j| !j.state.active());
        jobs
    }

    /// The Power menu's choices for the PC. SwarmPlay's own wait for the game to be closed: they
    /// aren't here.
    fn ov_power(&self) -> Vec<(&'static str, String)> {
        crate::control_center::power_menu(crate::os::system::on_os()).into_iter().filter(|(id, _)| id.starts_with("power_")).collect()
    }

    /// The open card as it shows; closed, as it last was, going away.
    fn sheet_now(&mut self, items: &[&str], top: usize) -> Sheet {
        let Some(open) = self.ov_panel.open else { self.ov_panel.last.on = false; return self.ov_panel.last.clone() };
        let (title, text, rows) = self.sheet_rows(open);
        let n = rows.len();
        let p = &mut self.ov_panel;
        p.sel = p.sel.min(n.saturating_sub(1));
        p.first = first_shown(p.first, p.sel, n);
        let id = match open { Open::Notes => "notes", Open::Downloads => "downloads", Open::Sound => "sound", Open::Pads => "pad", Open::Frames => "frames", Open::Close => "", _ => "power" };
        p.last = Sheet {
            on: true, title, text,
            at: items.iter().position(|i| *i == id).map_or(-1, |i| i as i32 - top as i32),
            count: if n > ROWS { tr!("{0} of {1}", p.sel + 1, n) } else { String::new() },
            sel: (p.sel - p.first) as i32,
            keys: match open { Open::Notes if n > 0 => 1, Open::Sound | Open::Frames => 2, _ => 0 },
            rows: rows.into_iter().skip(p.first).take(ROWS).collect(),
        };
        p.last.clone()
    }

    /// What the panel shows, as it is now. The focus follows its item when others come or go.
    fn ov_state(&mut self) -> OvState {
        let (items, top) = self.panel_now();
        let now: Vec<String> = if self.ov_create_menu { self.create_items() } else { items.iter().map(|i| i.to_string()).collect() };
        self.ov_idx = follow(&self.ov_panel.items, &now, self.ov_idx.max(0) as usize) as i32;
        self.ov_panel.items = now;
        let sheet = self.sheet_now(&items, top);
        let game = self.live.first();
        // The settings read once: a guard taken inside the struct below lives to its end, so a
        // second lock there (text_k() takes one too) would wait for itself, freezing the launcher.
        let (reduce_motion, big_focus, high_contrast, bold_text) = { let c = self.cfg.lock().unwrap(); (c.reduce_motion, c.big_focus, c.high_contrast, c.bold_text) };
        let text_k = self.text_k();
        let ui = self.ui();
        let theme = ui.global::<crate::Theme>();
        OvState {
            open: self.ov_open,
            idx: self.ov_idx,
            pad_hints: self.pad_hints,
            pad_xbox: crate::pad_kind::xbox(),
            game_name: game.map(|s| s.name.clone()).unwrap_or_default(),
            game_time: game.map(|s| crate::util::fmt_duration_words(crate::util::now_secs() - s.since)).unwrap_or_default(),
            cards: items[2..top].iter().map(|id| self.panel_card(id)).collect(),
            items: items[top..].iter().map(|id| self.panel_icon(id)).collect(),
            sheet,
            create: self.ov_create_menu,
            create_back: self.ov_panel.from_panel,
            shots: self.ov_panel.shots.clone(),
            acts: self.create_acts().into_iter().map(|id| self.create_act(id)).collect(),
            recording: self.recording.is_some(),
            rec_time: self.rec_time(),
            pad_battery: crate::battery::controllers().first().map(|b| format!("{}%", b.percent)).unwrap_or_default(),
            clock: self.clock.clone(),
            toast: self.ov_toast_now.clone(),
            toast_shown: self.ov_toast_shown,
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
        w.set_toast(toast);
        w.set_toast_shown(shown);
        w.set_open(self.ov_open && open);
    }

    /// The controller (or the keyboard) while the panel is up.
    pub fn ov_act(&mut self, a: Act) {
        if self.ov_create_menu { return self.ov_create_act(a); }
        if let Some(open) = self.ov_panel.open { return self.ov_sheet_act(open, a); }
        let (items, top) = self.panel_now();
        let i = (self.ov_idx.max(0) as usize).min(items.len() - 1);
        if let Some(to) = crate::control_center::step(items.len(), top, i, a) { return self.ov_move(to); }
        match a {
            Act::Back => self.ov_close(true),
            Act::Confirm => self.ov_choose(items[i]),
            // The panel's edge.
            Act::Up | Act::Down | Act::Left | Act::Right => audio::play(Sound::Boundary),
            _ => {}
        }
    }

    fn ov_move(&mut self, to: usize) {
        self.ov_idx = to as i32;
        audio::play(Sound::Move);
        self.ov_push();
    }

    /// The Create menu: the captures, what it can do under them; ○ back to the panel, or the game.
    fn ov_create_act(&mut self, a: Act) {
        let items = self.create_items();
        let (i, top) = ((self.ov_idx.max(0) as usize).min(items.len() - 1), self.ov_panel.paths.len());
        if let Some(to) = crate::control_center::step(items.len(), top, i, a) { return self.ov_move(to); }
        match a {
            Act::Confirm => self.ov_create_choose(&items[i]),
            Act::Back if self.ov_panel.from_panel => {
                let (items, _) = self.panel_now();
                self.ov_create_menu = false;
                self.ov_idx = items.iter().position(|i| *i == "create").unwrap_or(0) as i32;
                self.ov_panel.items = items.iter().map(|i| i.to_string()).collect();
                audio::play(Sound::Back);
                self.ov_push();
            }
            Act::Back => self.ov_close(true),
            Act::Up | Act::Down | Act::Left | Act::Right => audio::play(Sound::Boundary),
            _ => {}
        }
    }

    fn ov_create_choose(&mut self, id: &str) {
        match id {
            "shot" => self.ov_capture(),
            "record" => self.ov_record(),
            "recent" => self.ov_save_recent(),
            // To SwarmPlay, the game going on behind it, the gallery open: on the capture chosen.
            "gallery" => { self.ov_home(); self.open_media(); }
            path => { let path = path.to_string(); self.ov_home(); self.open_gallery_at(Some(&path)); }
        }
    }

    /// The open card has the controller: ▴ ▾ its rows, ✕ picks one, ◂ ▸ change a level, ○ closes it.
    fn ov_sheet_act(&mut self, open: Open, a: Act) {
        let n = self.sheet_rows(open).2.len();
        let sel = self.ov_panel.sel;
        match a {
            Act::Up if sel > 0 => { self.ov_panel.sel -= 1; audio::play(Sound::Move); }
            Act::Down if sel + 1 < n => { self.ov_panel.sel += 1; audio::play(Sound::Move); }
            Act::Left | Act::Right if open == Open::Sound => {
                self.sound_change(if sel == 0 { SId::SoundVolume } else { SId::SoundOut }, if a == Act::Left { -1 } else { 1 });
            }
            Act::Left | Act::Right if open == Open::Frames => self.frames_change(sel, if a == Act::Left { -1 } else { 1 }),
            Act::Up | Act::Down | Act::Left | Act::Right => return audio::play(Sound::Boundary),
            // Turning off asked, then not: back to Power's choices.
            Act::Back if matches!(open, Open::Sure(_)) => { self.ov_open_sheet(Open::Power); return audio::play(Sound::Back); }
            Act::Back => { self.ov_panel.open = None; audio::play(Sound::Back); }
            // □: this notification goes.
            Act::Trailer if open == Open::Notes && sel < self.notes.notes.len() => {
                self.notes.notes.remove(sel);
                self.notes.save();
                audio::play(Sound::Erase);
                self.push_notes();
            }
            Act::Confirm if n > 0 => return self.ov_sheet_choose(open, sel),
            _ => return,
        }
        self.ov_push();
    }

    fn ov_open_sheet(&mut self, open: Open) {
        // A question opens on Cancel: ✕ is pressed by habit.
        (self.ov_panel.sel, self.ov_panel.first) = (if matches!(open, Open::Sure(_) | Open::Close) { 1 } else { 0 }, 0);
        self.ov_panel.open = Some(open);
        if open == Open::Notes {
            // Seen: no longer counted as new.
            self.ov_panel.fresh = self.notes.notes.iter().filter(|n| !n.read).map(|n| n.id).collect();
            for n in &mut self.notes.notes { n.read = true; }
            self.notes.save();
            self.push_notes();
        }
        self.ov_push();
    }

    fn ov_sheet_choose(&mut self, open: Open, sel: usize) {
        match open {
            Open::Notes => match self.notes.notes.get(sel).map(|n| n.action.clone()) {
                // One that only says something leads nowhere.
                Some(crate::toast::Action::None) => audio::play(Sound::Boundary),
                Some(action) => { self.ov_home(); self.run_note_action(&action); }
                None => { self.notes.notes.clear(); self.notes.save(); audio::play(Sound::Erase); self.push_notes(); self.ov_push(); }
            },
            Open::Downloads => { let key = self.ov_jobs().get(sel).map(|j| j.key.clone()); self.ov_home(); self.open_downloads(key.as_deref()); }
            // ✕ on the volume is done with it; on the output, the next one.
            Open::Sound if sel == 0 => { self.ov_panel.open = None; audio::play(Sound::Back); self.ov_push(); }
            Open::Sound => { self.sound_change(SId::SoundOut, 1); self.ov_push(); }
            Open::Frames => { self.frames_change(sel, 1); self.ov_push(); }
            Open::Pads if sel < crate::gamepad::connected().len() => audio::play(Sound::Boundary),
            Open::Pads => { self.ov_home(); self.run_note_action(&crate::toast::Action::Settings("CONTROLLERS".into())); }
            Open::Power => match self.ov_power().get(sel).map(|(id, _)| *id) {
                // Rest mode at once, the game kept as it is, as everywhere.
                Some("power_rest") => { self.ov_close(true); self.power_ask(Power::Rest); }
                Some("power_off") => { audio::play(Sound::Warning); self.ov_open_sheet(Open::Sure(Power::ShutDown)); }
                Some(_) => { audio::play(Sound::Warning); self.ov_open_sheet(Open::Sure(Power::Restart)); }
                None => {}
            },
            Open::Sure(_) if sel == 1 => { audio::play(Sound::Back); self.ov_open_sheet(Open::Power); }
            Open::Sure(what) => { self.ov_close(false); self.power_now(what); self.ov_front(); }
            Open::Close if sel == 1 => { self.ov_panel.open = None; audio::play(Sound::Back); self.ov_push(); }
            Open::Close => { self.ov_close(false); self.stop_game(None); self.ov_front(); }
        }
    }

    /// The launcher in front: the game is closing.
    fn ov_front(&mut self) {
        self.to_front();
    }

    /// Clicked: an item, 100 + one of the Create menu's, 200 + a row of the open card (as shown), or
    /// (below 0) outside, which closes what's open.
    fn ov_click(&mut self, i: i32) {
        if !self.ov_open { return; }
        match (i, self.ov_panel.open) {
            (..0, Some(_)) => { self.ov_panel.open = None; audio::play(Sound::Back); self.ov_push(); }
            (..0, None) => self.ov_close(true),
            (200.., Some(open)) => {
                self.ov_panel.sel = self.ov_panel.first + (i - 200) as usize;
                self.ov_sheet_choose(open, self.ov_panel.sel);
            }
            (200.., None) => {}
            (100.., _) => if let Some(id) = self.create_items().get(i as usize - 100).cloned() {
                self.ov_idx = i - 100;
                self.ov_create_choose(&id);
            },
            (_, _) => if let Some(id) = self.panel_now().0.get(i as usize).copied() {
                self.ov_idx = i;
                self.ov_panel.open = None;
                self.ov_choose(id);
            },
        }
    }

    fn ov_key(&mut self, text: &str) {
        use slint::platform::Key;
        let k = |key: Key| slint::SharedString::from(key) == text;
        let a = if k(Key::UpArrow) { Act::Up } else if k(Key::DownArrow) { Act::Down } else if k(Key::LeftArrow) { Act::Left }
            else if k(Key::RightArrow) { Act::Right } else if k(Key::Return) || text == " " { Act::Confirm }
            else if k(Key::Escape) || k(Key::Backspace) { Act::Back } else if text.eq_ignore_ascii_case("t") { Act::Trailer } else { return };
        if crate::pad_kind::forced().is_none() { self.pad_hints = false; }
        self.ov_act(a);
    }

    fn ov_choose(&mut self, id: &str) {
        let sheet = |app: &mut App, open: Open| { audio::play(Sound::Select); app.ov_open_sheet(open) };
        match id {
            "resume" => self.ov_close(true),
            "stop" => { audio::play(Sound::Warning); self.ov_open_sheet(Open::Close); }
            // The game's activity: its page in SwarmPlay (Game Hub).
            "activity" => {
                let local = self.live.first().and_then(|s| self.locals.iter().position(|l| l.l.id == s.game_id));
                self.ov_home();
                if let Some(l) = local { self.open_hub(Target { game: self.locals[l].cat, local: Some(l) }); }
            }
            "recording" => self.ov_record_stop(),
            "downloading" | "downloads" => sheet(self, Open::Downloads),
            "create" => self.ov_create(),
            "home" => self.ov_home(),
            "notes" => sheet(self, Open::Notes),
            "sound" => sheet(self, Open::Sound),
            "pad" => sheet(self, Open::Pads),
            // The microphone: muted, or not.
            "mic" => if let Some(m) = self.sound.mic_muted {
                audio::play(if m { Sound::ToggleOn } else { Sound::ToggleOff });
                if crate::sound::set_mic_muted(!m).is_ok() { self.sound.mic_muted = Some(!m); }
                self.ov_push();
            },
            // FPS: each press shows more, then none again; the game shows it at once.
            "fps" => {
                let next = crate::perf_hud::step(&self.playing_cfg().perf_hud, 1);
                self.change_playing(|o| o.perf_hud.is_some(), |o| o.perf_hud = Some(next.into()), |c| c.perf_hud = next.into());
                audio::play(Sound::Select);
                self.ov_push();
            }
            "frames" => sheet(self, Open::Frames),
            "settings" => { self.ov_home(); self.open_settings(); }
            _ => sheet(self, Open::Power),
        }
    }

    /// Share held (or the Create menu, or `swarmplay --screenshot`): the game's picture, saved under
    /// Pictures/SwarmPlay/<game>/, the panel out of the way first. In Gamescope, the game's own
    /// picture (its PipeWire stream); else the screen, through the desktop.
    pub fn ov_capture(&mut self) {
        let game = self.live.first().map(|s| s.name.clone()).unwrap_or_else(|| "SwarmPlay".into());
        self.ov_close(true);
        // The panel slides away in 0.38 s (just now, or a moment ago), then its window goes.
        let wait = self.ov_panel.closed.map_or(Duration::ZERO, |t| Duration::from_millis(600).saturating_sub(t.elapsed())).max(Duration::from_millis(50));
        let folder = crate::media::folder_for(&game);
        let name = format!("{}.png", crate::media::stamp_now());
        let path = crate::media::pictures_dir().join(&folder).join(&name);
        let gs = self.gs_pid();
        std::thread::spawn(move || {
            // The panel's slide away (and Gamescope hiding it), before the picture.
            std::thread::sleep(wait);
            let result = match gs {
                Some(pid) => crate::gamescope::screenshot(pid, &path).or_else(|e| { crate::log!("screenshot: Gamescope: {e}"); overlay::screenshot(&path) }),
                None => overlay::screenshot(&path),
            };
            let path_s = path.to_string_lossy().into_owned();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| match result {
                Ok(()) => {
                    app.play_wherever(Sound::Shutter);
                    // The answer to the player's own press: shown even in a game, as on a console.
                    app.notify(crate::toast::Cat::Games, crate::toast::DONE, "check", &tr!("Screenshot saved"), &tr!("Pictures → SwarmPlay → {}", folder),
                        crate::toast::Action::Media(path_s.clone()), "", true);
                }
                Err(e) => app.ov_failed(&tr!("No screenshot"), &e),
            }));
        });
    }

    /// Something asked for over the game didn't work: said over it, whatever else is kept quiet there.
    pub fn ov_failed(&mut self, title: &str, why: &str) {
        self.notify(crate::toast::Cat::Games, crate::toast::FAILED, "alert", title, why, crate::toast::Action::None, &format!("sys:{title}"), true);
    }

    /// Create pressed twice, or its menu's Save recent gameplay: the last minutes Gamescope's capture
    /// kept, as a video in Videos/SwarmPlay/<game>/. Said over the game at once and again when it's
    /// there (one notification, the second in the first's place), or why it can't be.
    pub fn ov_save_recent(&mut self) {
        let (ok, why) = self.replay_words();
        if !ok { return self.ov_failed(&tr!("Can't save recent gameplay"), &why); }
        if std::mem::replace(&mut self.ov_panel.saving, true) { return; }
        let secs = self.cfg.lock().unwrap().replay_secs as u64;
        let game = self.live.first().map(|s| s.name.clone()).unwrap_or_else(|| "SwarmPlay".into());
        let folder = crate::media::folder_for(&game);
        let base = crate::media::videos_dir().join(&folder).join(crate::media::stamp_now());
        self.ov_close(true);
        self.notify(crate::toast::Cat::Games, crate::toast::INFO, "film", &tr!("Saving recent gameplay…"), &replay_label(secs as u32), crate::toast::Action::None, "recent", true);
        std::thread::spawn(move || {
            let result = crate::gamescope::save_recent(&base, secs);
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.ov_panel.saving = false;
                match result {
                    Ok(path) => {
                        app.play_wherever(Sound::Shutter);
                        app.notify(crate::toast::Cat::Games, crate::toast::DONE, "check", &tr!("Recent gameplay saved"),
                            &format!("{} · {}", replay_label(secs as u32), tr!("Videos → SwarmPlay → {}", folder)),
                            crate::toast::Action::Media(path.to_string_lossy().into_owned()), "recent", true);
                    }
                    Err(e) => {
                        // "Saving…" isn't left in the list beside why it didn't.
                        app.notes.notes.retain(|n| n.key != "recent");
                        app.ov_failed(&tr!("Can't save recent gameplay"), &e);
                    }
                }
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
            self.game_screen_hz.set(hz);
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
            // The limit holds in the running Gamescope too. Under one, more or fewer frames made means
            // Gamescope showing more or fewer.
            Some(s) => if let Some(info) = &s.gamescope {
                let hz = self.game_hz();
                if crate::gamescope::can_set_limit() {
                    let held = crate::gamescope::Pace::live(cfg.game_fps, hz);
                    let shown = match held {
                        Some(p) => { let (told, shown) = p.apply(&cfg); cfg = told; shown }
                        None => hz,
                    };
                    if hz > 0 { crate::framegen::set_screen_hz(shown); }
                    let (limit, was) = (if held.is_some() { shown } else { 0 }, self.ov_limit.get());
                    // One that never had a limit isn't told there's none.
                    if (held.is_some() || cfg.game_fps == 0) && was != Some((s.pid, limit)) && (limit > 0 || s.pace.is_some() || was.is_some_and(|w| w.0 == s.pid)) {
                        self.ov_limit.set(Some((s.pid, limit)));
                        crate::gamescope::set_limit(info, limit);
                    }
                } else if s.pace.is_some() {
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

/// A controller's battery as the panel says it: "70%", "70% · Charging".
fn battery_words(b: crate::battery::Battery) -> String {
    if b.plugged { tr!("{} · Charging", format!("{}%", b.percent)) } else { format!("{}%", b.percent) }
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
    fn the_panel_reads_as_the_control_center_with_a_game_in_front() {
        let all = Has { recording: true, downloading: true, sound: true, mic: true, pad: true, fps: true, frames: true };
        let (items, top) = panel_items(all);
        assert_eq!(items[..top], ["resume", "stop", "activity", "recording", "downloading"], "PS, then ✕, goes back to the game");
        assert_eq!(items[top..], ["home", "notes", "downloads", "sound", "mic", "pad", "create", "fps", "frames", "settings", "power"]);
        // The icons both have come in the same order.
        let (cc, cc_top) = crate::control_center::items(true, false, true, &crate::control_center::ICONS);
        let cc: Vec<&str> = cc[cc_top..].iter().map(|i| if *i == "notifications" { "notes" } else { *i }).collect();
        let mine: Vec<&str> = items[top..].iter().copied().filter(|i| cc.contains(i)).collect();
        assert_eq!(mine, cc.into_iter().filter(|i| items[top..].contains(i)).collect::<Vec<_>>());
        let (few, top) = panel_items(Has::default());
        assert_eq!((few[top..].to_vec(), top), (vec!["home", "notes", "downloads", "create", "settings", "power"], 3), "nothing this PC doesn't have");
    }

    #[test]
    fn the_focus_moves_between_the_cards_and_the_icons() {
        let (items, top) = panel_items(Has { sound: true, ..Default::default() });
        let step = |i, a| crate::control_center::step(items.len(), top, i, a);
        assert_eq!(step(top - 1, Act::Right), None, "the cards end at the last one");
        assert_eq!(step(1, Act::Down), Some(top), "down lands on Home");
        assert_eq!(step(items.len() - 1, Act::Up), Some(0), "up lands on Back to game");
    }

    #[test]
    fn the_focus_stays_on_its_item_when_others_come_and_go() {
        let (was, now) = (["home", "sound", "power"], ["home", "sound", "mic", "power"]);
        assert_eq!(follow(&was, &now, 2), 3, "the microphone came in before Power");
        assert_eq!(follow(&now, &was, 2), 2, "its own item gone: what took its place");
        assert_eq!(follow(&now[..2], &now[..1], 1), 0, "never past the end");
        assert_eq!(follow(&[], &now, 1), 1, "just opened: where it was put");
    }

    #[test]
    fn a_long_card_scrolls_only_as_far_as_the_chosen_row() {
        assert_eq!(first_shown(0, 5, 20), 0, "the sixth still fits");
        assert_eq!(first_shown(0, 6, 20), 1);
        assert_eq!(first_shown(10, 12, 20), 10, "in view already: it holds still");
        assert_eq!(first_shown(10, 4, 20), 4, "up past the first one shown");
        assert_eq!(first_shown(14, 13, 14), 8, "the last ones deleted: no empty rows at the end");
        assert_eq!(first_shown(0, 2, 3), 0);
    }
}

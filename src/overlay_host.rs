//! The in-game overlay inside a game's Gamescope (src/gamescope.rs). Gamescope only draws windows of
//! its own X display over the game, and a program has one display, so the panel there is drawn by a
//! small second SwarmPlay, `swarmplay --overlay-host`, started on the game's display. It only shows:
//! SwarmPlay sends it what the panel shows (an `OvState`, one JSON line on its input, whenever it
//! changes) and it answers with what was clicked or typed (`Event`s, a JSON line each, on its
//! output). The controller stays SwarmPlay's own, as everywhere.
//!
//! Its window is the size of Gamescope's screen, marked as Gamescope's overlay (STEAM_OVERLAY) and
//! never taken down: it is shown and hidden with its opacity, so the panel is up at once. While the
//! panel is up it also takes the keyboard and mouse (STEAM_INPUT_FOCUS) and Gamescope blurs the
//! game behind it (GAMESCOPE_BLUR_MODE); a notification alone leaves the input with the game.

use crate::gamescope::{self, OPAQUE};
use crate::{OverlayWindow, ToastData};
use serde::{Deserialize, Serialize};
use slint::ComponentHandle;
use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

/// Everything the panel shows (ui/overlay.slint's properties), the same for the window SwarmPlay
/// shows itself (src/overlay_ui.rs) and the one in Gamescope.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct OvState {
    pub open: bool,
    pub create: bool,
    pub idx: i32,
    pub pad_hints: bool,
    /// Xbox buttons in the hints (src/pad_kind.rs).
    pub pad_xbox: bool,
    pub game_name: String,
    pub game_time: String,
    pub confirm_close: bool,
    pub vol_edit: bool,
    pub dl_title: String,
    pub dl_sub: String,
    pub dl_progress: f32,
    pub capture_sub: String,
    pub recording: bool,
    pub rec_time: String,
    pub replay_sub: String,
    pub replay_ok: bool,
    pub activity_title: String,
    pub activity_sub: String,
    pub notif_count: i32,
    pub notif_sub: String,
    pub volume: String,
    pub volume_level: f32,
    pub mic: i32,
    pub perf_level: i32,
    pub perf_label: String,
    pub gen_level: i32,
    pub gen_label: String,
    pub pad_battery: String,
    pub clock: String,
    pub toast: Toast,
    pub toast_shown: bool,
    /// Gamescope blurs the game behind the panel: the scrim over it can be lighter.
    pub blurred: bool,
    /// The theme's colours (ARGB), the same as the launcher's.
    pub accent: u32,
    pub glow: u32,
    /// Settings → Accessibility → Reduce motion: the panel appears in place too.
    pub reduce_motion: bool,
    /// Settings → Accessibility → Text size (a factor on the text scale; 0 from an older
    /// SwarmPlay counts as 1) and Bigger focus highlight.
    pub text_k: f32,
    pub big_focus: bool,
    /// And High contrast and Bold text.
    pub high_contrast: bool,
    pub bold_text: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Toast {
    pub title: String,
    pub sub: String,
    pub icon: String,
    pub kind: i32,
    pub id: i32,
    pub time: String,
}

impl From<&ToastData> for Toast {
    fn from(t: &ToastData) -> Self {
        Toast { title: t.title.to_string(), sub: t.sub.to_string(), icon: t.icon.to_string(), kind: t.kind, id: t.id, time: t.time.to_string() }
    }
}

impl OvState {
    /// Something shows: the panel, or a notification.
    pub fn visible(&self) -> bool {
        self.open || self.toast_shown
    }
}

/// Put `s` on the window.
pub fn apply(w: &OverlayWindow, s: &OvState) {
    w.set_open(s.open);
    w.set_create(s.create);
    w.set_idx(s.idx);
    w.set_pad_hints(s.pad_hints);
    w.global::<crate::Pads>().set_xbox(s.pad_xbox);
    w.set_game_name(s.game_name.as_str().into());
    w.set_game_time(s.game_time.as_str().into());
    w.set_confirm_close(s.confirm_close);
    w.set_vol_edit(s.vol_edit);
    w.set_dl_title(s.dl_title.as_str().into());
    w.set_dl_sub(s.dl_sub.as_str().into());
    w.set_dl_progress(s.dl_progress);
    w.set_capture_sub(s.capture_sub.as_str().into());
    w.set_recording(s.recording);
    w.set_rec_time(s.rec_time.as_str().into());
    w.set_replay_sub(s.replay_sub.as_str().into());
    w.set_replay_ok(s.replay_ok);
    w.set_activity_title(s.activity_title.as_str().into());
    w.set_activity_sub(s.activity_sub.as_str().into());
    w.set_notif_count(s.notif_count);
    w.set_notif_sub(s.notif_sub.as_str().into());
    w.set_volume(s.volume.as_str().into());
    w.set_volume_level(s.volume_level);
    w.set_mic(s.mic);
    w.set_perf_level(s.perf_level);
    w.set_perf_label(s.perf_label.as_str().into());
    w.set_gen_level(s.gen_level);
    w.set_gen_label(s.gen_label.as_str().into());
    w.set_pad_battery(s.pad_battery.as_str().into());
    w.set_clock(s.clock.as_str().into());
    w.set_toast(ToastData { title: s.toast.title.as_str().into(), sub: s.toast.sub.as_str().into(), icon: s.toast.icon.as_str().into(),
        kind: s.toast.kind, id: s.toast.id, time: s.toast.time.as_str().into(), leaving: false });
    w.set_toast_shown(s.toast_shown);
    w.set_blurred(s.blurred);
    let theme = w.global::<crate::Theme>();
    if s.accent != 0 { theme.set_accent(slint::Color::from_argb_encoded(s.accent)); }
    if s.glow != 0 { theme.set_glow(slint::Color::from_argb_encoded(s.glow)); }
    w.global::<crate::MotionPrefs>().set_k(if s.reduce_motion { 0.0 } else { 1.0 });
    w.global::<crate::FocusPrefs>().set_big(s.big_focus);
    w.global::<crate::LookPrefs>().set_contrast(s.high_contrast);
    w.global::<crate::LookPrefs>().set_bold(s.bold_text);
    let text_k = if s.text_k > 0.0 { s.text_k } else { 1.0 };
    TEXT_K.store(text_k.to_bits(), std::sync::atomic::Ordering::Relaxed);
    let sc = w.global::<crate::S>();
    sc.set_t(sc.get_k().max(crate::present::TEXT_SCALE_MIN) * text_k);
}

/// The text size last asked for, for when the window is sized again (1.0 as bits until then).
static TEXT_K: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// What the helper says back: a click on an item (ui/overlay.slint's numbers), a key.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "e", rename_all = "lowercase")]
pub enum Event {
    Click { i: i32 },
    Key { text: String },
    /// Its window is up and marked as Gamescope's overlay.
    Ready,
}

// ------------------------------------------------------------------ SwarmPlay's side

/// The helper of a game's Gamescope, as SwarmPlay sees it.
pub struct Host {
    child: Child,
    input: ChildStdin,
    last: Option<OvState>,
    /// The game's session (its Gamescope's process).
    pub session: u32,
    pub ready: bool,
}

impl Host {
    /// Start the helper on Gamescope's X `display`; `event` gets what it says (on a thread of its own).
    pub fn spawn(display: &str, session: u32, event: impl Fn(Event) + Send + 'static) -> Result<Host, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(exe).arg("--overlay-host")
            .env("DISPLAY", display)
            // X11 for winit: Gamescope's own display, not the desktop's Wayland.
            .env_remove("WAYLAND_DISPLAY")
            .env("SWARMPLAY_NO_PAD", "1")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .spawn().map_err(|e| e.to_string())?;
        let input = child.stdin.take().ok_or("no input")?;
        let output = child.stdout.take().ok_or("no output")?;
        std::thread::Builder::new().name("overlay-host".into()).spawn(move || {
            for line in std::io::BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(e) = serde_json::from_str::<Event>(&line) { event(e); }
            }
        }).map_err(|e| e.to_string())?;
        crate::log!("overlay: helper started on Gamescope's display {display} (pid {})", child.id());
        Ok(Host { child, input, last: None, session, ready: false })
    }

    /// Show `s` (sent only when something changed).
    pub fn send(&mut self, s: &OvState) {
        if self.last.as_ref() == Some(s) { return; }
        let Ok(mut line) = serde_json::to_string(s) else { return };
        line.push('\n');
        if self.input.write_all(line.as_bytes()).and_then(|_| self.input.flush()).is_ok() { self.last = Some(s.clone()); }
    }

    /// Still running (its Gamescope closing takes it along).
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ------------------------------------------------------------------ the helper itself

thread_local! {
    static WINDOW: std::cell::RefCell<Option<slint::Weak<OverlayWindow>>> = const { std::cell::RefCell::new(None) };
    static SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A change to the window's Gamescope properties, done in order on a thread of their own (each is
/// a short `xprop`).
enum Prop {
    /// Shown (opaque) or not.
    Shown(bool),
    /// The keyboard and mouse to the panel, the game blurred behind it.
    Panel(bool, bool),
}

fn say(e: &Event) {
    if let Ok(line) = serde_json::to_string(e) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

/// `swarmplay --overlay-host`: the panel on Gamescope's display, until SwarmPlay closes its input.
pub fn run() {
    std::env::remove_var("WAYLAND_DISPLAY");
    if std::env::var_os("SLINT_SCALE_FACTOR").is_none() { std::env::set_var("SLINT_SCALE_FACTOR", "1"); }
    // Drawn by the processor, not the graphics card: a heavy game can fill the card's memory
    // (The Last of Us Part II took 6.8 of 8 GB, 10 MB left), and the panel's OpenGL window then
    // stays empty: the game looked frozen behind an invisible panel. The panel is simple and still
    // between its slides, so the processor draws it easily, and it takes nothing from the game's
    // memory. (The launcher's own SLINT_BACKEND is inherited: always set here.)
    // SWARMPLAY_OVERLAY_GL=1 brings the OpenGL one back.
    let gl = std::env::var_os("SWARMPLAY_OVERLAY_GL").is_some_and(|v| v == "1");
    std::env::set_var("SLINT_BACKEND", if gl { "winit-femtovg" } else { "winit-software" });
    let w = match OverlayWindow::new() {
        Ok(w) => w,
        Err(e) => { eprintln!("overlay helper: no window: {e}"); std::process::exit(1); }
    };
    w.set_compact(false);
    w.on_click(|i| say(&Event::Click { i }));
    w.on_key(|text| say(&Event::Key { text: text.to_string() }));
    WINDOW.with(|c| *c.borrow_mut() = Some(w.as_weak()));

    let (props, rx) = std::sync::mpsc::channel::<Prop>();
    std::thread::spawn(move || {
        let title = Some(crate::overlay::OVERLAY_TITLE);
        // Marked as the overlay as soon as it's there (mapped), hidden and without the input.
        let mut marked = false;
        for _ in 0..60 {
            if gamescope::set_prop(title, "STEAM_OVERLAY", 1) { marked = true; break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        gamescope::set_prop(title, "_NET_WM_WINDOW_OPACITY", 0);
        gamescope::set_prop(title, "STEAM_INPUT_FOCUS", 0);
        // The game behind the panel as blurred as Gamescope goes (34 px: its largest radius),
        // easing in and out with the panel's slide.
        gamescope::set_prop(None, "GAMESCOPE_BLUR_RADIUS", 34);
        gamescope::set_prop(None, "GAMESCOPE_BLUR_FADE_DURATION", 250);
        if marked { say(&Event::Ready); } else { eprintln!("overlay helper: Gamescope didn't take the window"); }
        for p in rx {
            match p {
                Prop::Shown(on) => { gamescope::set_prop(title, "_NET_WM_WINDOW_OPACITY", if on { OPAQUE } else { 0 }); }
                Prop::Panel(input, blur) => {
                    gamescope::set_prop(title, "STEAM_INPUT_FOCUS", input as u32);
                    // 1: blur the game when something is over it.
                    gamescope::set_prop(None, "GAMESCOPE_BLUR_MODE", blur as u32);
                }
            }
        }
    });

    let _ = w.show();
    // The whole of Gamescope's screen, at the launcher's scale for that size (asked again a moment
    // later: right after `show` the window may not be mapped yet).
    for ms in [0u64, 150, 400] {
        let w = w.as_weak();
        slint::Timer::single_shot(Duration::from_millis(ms), move || {
            let Some(w) = w.upgrade() else { return };
            use slint::winit_030::{winit, WinitWindowAccessor};
            w.window().with_winit_window(|win: &winit::window::Window| {
                let Some(mon) = win.current_monitor().or_else(|| win.available_monitors().next()) else { return };
                let s = mon.size();
                let _ = win.request_inner_size(winit::dpi::PhysicalSize::new(s.width, s.height));
                win.set_outer_position(winit::dpi::PhysicalPosition::new(0, 0));
                let k = (s.width as f32 / 1920.0).min(s.height as f32 / 1080.0).clamp(0.3, 4.0);
                w.global::<crate::S>().set_k(k);
                let text_k = f32::from_bits(TEXT_K.load(std::sync::atomic::Ordering::Relaxed));
                w.global::<crate::S>().set_t(k.max(crate::present::TEXT_SCALE_MIN) * text_k);
            });
        });
    }

    // SwarmPlay's lines: the state to show. Its input closing (SwarmPlay gone) ends the helper.
    std::thread::spawn(move || {
        let mut last_panel: Option<(bool, bool)> = None;
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(s) = serde_json::from_str::<OvState>(&line) else { continue };
            let panel = (s.open, s.open && s.blurred);
            if last_panel != Some(panel) { let _ = props.send(Prop::Panel(panel.0, panel.1)); last_panel = Some(panel); }
            let props = props.clone();
            let _ = slint::invoke_from_event_loop(move || show(&s, &props));
        }
        let _ = slint::invoke_from_event_loop(|| { let _ = slint::quit_event_loop(); });
    });
    let _ = slint::run_event_loop_until_quit();
}

/// The state on the helper's window: made opaque first when something comes, hidden once what
/// showed has slid away.
fn show(s: &OvState, props: &std::sync::mpsc::Sender<Prop>) {
    let Some(w) = WINDOW.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) else { return };
    let visible = s.visible();
    if visible && !SHOWN.get() {
        SHOWN.set(true);
        let _ = props.send(Prop::Shown(true));
        // From hidden: the panel slides up from below, so it starts down on this frame.
        let mut first = s.clone();
        first.open = false;
        first.toast_shown = false;
        apply(&w, &first);
        let s = s.clone();
        slint::Timer::single_shot(Duration::from_millis(40), move || {
            if let Some(w) = WINDOW.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) { apply(&w, &s); }
        });
        return;
    }
    apply(&w, s);
    if !visible && SHOWN.get() {
        let props = props.clone();
        slint::Timer::single_shot(Duration::from_millis(430), move || {
            let Some(w) = WINDOW.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) else { return };
            if !w.get_open() && !w.get_toast_shown() && SHOWN.get() {
                SHOWN.set(false);
                let _ = props.send(Prop::Shown(false));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_goes_over_a_line_and_back() {
        let s = OvState { open: true, idx: 3, game_name: "Hades".into(), toast: Toast { title: "Saved".into(), ..Default::default() }, accent: 0xff0a6cff, ..Default::default() };
        let line = serde_json::to_string(&s).unwrap();
        assert!(!line.contains('\n'), "one line");
        assert_eq!(serde_json::from_str::<OvState>(&line).unwrap(), s);
        assert_eq!(serde_json::from_str::<OvState>("{\"open\":true}").unwrap().idx, 0, "what's missing is the default");
    }

    #[test]
    fn events_read_as_sent() {
        for e in [Event::Click { i: 7 }, Event::Key { text: "\u{f700}".into() }, Event::Ready] {
            assert_eq!(serde_json::from_str::<Event>(&serde_json::to_string(&e).unwrap()).unwrap(), e);
        }
        assert_eq!(serde_json::to_string(&Event::Click { i: 2 }).unwrap(), r#"{"e":"click","i":2}"#);
    }

    #[test]
    fn something_shows_with_the_panel_or_a_notification() {
        assert!(!OvState::default().visible());
        assert!(OvState { open: true, ..Default::default() }.visible());
        assert!(OvState { toast_shown: true, ..Default::default() }.visible());
    }
}

//! The in-game overlay inside a game's Gamescope (src/gamescope.rs). Gamescope only draws windows of
//! its own X display over the game, and a program has one display, so the panel there is drawn by a
//! small second SwarmPlay, `swarmplay --overlay-host`, started on the game's display. It only shows:
//! SwarmPlay sends it what the panel shows (an `OvState`, one JSON line on its input, whenever it
//! changes) and it answers with what was clicked or typed (`Event`s, a JSON line each, on its
//! output). The controller stays SwarmPlay's own, as everywhere.
//!
//! Its window is the size of Gamescope's screen, marked as Gamescope's overlay (STEAM_OVERLAY) and
//! never taken down: it is shown and hidden with its opacity, so the panel is up at once. While the
//! panel is up it also takes the keyboard and mouse (STEAM_INPUT_FOCUS); a notification alone
//! leaves the input with the game. The game behind it is dimmed, not blurred: Gamescope's blur
//! covers the whole screen on every frame, and on a graphics card a game already fills the panel
//! then moved at 30 frames a second, with stalls of 50 ms (60 without it).

use crate::gamescope::{self, OPAQUE};
use crate::{OverlayWindow, ToastData};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

/// How long after the input changes hands the game may still minimize itself.
const WATCH: Duration = Duration::from_millis(1500);

/// Everything the panel shows (ui/overlay.slint's properties), the same for the window SwarmPlay
/// shows itself (src/overlay_ui.rs) and the one in Gamescope.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct OvState {
    pub open: bool,
    pub idx: i32,
    pub pad_hints: bool,
    /// Xbox buttons in the hints (src/pad_kind.rs).
    pub pad_xbox: bool,
    pub game_name: String,
    pub game_time: String,
    pub cards: Vec<Card>,
    pub items: Vec<Item>,
    /// The card an icon opened.
    pub sheet: Sheet,
    /// The Create menu, and whether ○ on it goes back to the panel.
    pub create: bool,
    pub create_back: bool,
    pub shots: Vec<Shot>,
    pub acts: Vec<Item>,
    pub recording: bool,
    pub rec_time: String,
    pub pad_battery: String,
    pub clock: String,
    pub toast: Toast,
    pub toast_shown: bool,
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

/// A round icon of the panel, or a choice of the Create menu (ui/overlay.slint OvItem).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Item { pub icon: String, pub label: String, pub sub: String, pub badge: i32, pub off: bool, pub hot: bool }

/// A card for something going on (OvCard).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Card { pub icon: String, pub kicker: String, pub title: String, pub sub: String, pub frac: f32, pub hot: bool }

/// The card an icon opened, over the row: only the rows that fit are in it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Sheet {
    pub on: bool,
    pub at: i32,
    pub title: String,
    pub text: String,
    pub count: String,
    pub rows: Vec<Row>,
    pub sel: i32,
    pub keys: i32,
}

/// A line of it (OvRow).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Row {
    pub icon: String, pub label: String, pub sub: String, pub value: String,
    pub bar: f32, pub kind: i32, pub unread: bool, pub danger: bool, pub steps: bool,
}

impl Default for Row {
    fn default() -> Self {
        Row { icon: String::new(), label: String::new(), sub: String::new(), value: String::new(), bar: -1.0, kind: -1, unread: false, danger: false, steps: false }
    }
}

/// One of the latest captures: the picture's file (a recording's still; empty: none yet), read by
/// whoever draws it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Shot { pub file: String, pub video: bool, pub words: String }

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
    w.set_pad_hints(s.pad_hints);
    w.global::<crate::Pads>().set_xbox(s.pad_xbox);
    w.set_game_name(s.game_name.as_str().into());
    w.set_game_time(s.game_time.as_str().into());
    put(w.get_cards(), s.cards.iter().map(|c| crate::OvCard { icon: c.icon.as_str().into(), kicker: c.kicker.as_str().into(), title: c.title.as_str().into(),
        sub: c.sub.as_str().into(), frac: c.frac, hot: c.hot }).collect(), |m| w.set_cards(m));
    let item = |i: &Item| crate::OvItem { icon: i.icon.as_str().into(), label: i.label.as_str().into(), sub: i.sub.as_str().into(), badge: i.badge, off: i.off, hot: i.hot };
    put(w.get_items(), s.items.iter().map(item).collect(), |m| w.set_items(m));
    put(w.get_acts(), s.acts.iter().map(item).collect(), |m| w.set_acts(m));
    w.set_sheet_at(s.sheet.at);
    w.set_sheet_title(s.sheet.title.as_str().into());
    w.set_sheet_text(s.sheet.text.as_str().into());
    w.set_sheet_count(s.sheet.count.as_str().into());
    put(w.get_sheet_rows(), s.sheet.rows.iter().map(|r| crate::OvRow { icon: r.icon.as_str().into(), label: r.label.as_str().into(), sub: r.sub.as_str().into(),
        value: r.value.as_str().into(), bar: r.bar, kind: r.kind, unread: r.unread, danger: r.danger, steps: r.steps }).collect(), |m| w.set_sheet_rows(m));
    w.set_sheet_sel(s.sheet.sel);
    w.set_sheet_keys(s.sheet.keys);
    w.set_sheet_on(s.sheet.on);
    put_shots(w, &s.shots);
    w.set_create_back(s.create_back);
    w.set_recording(s.recording);
    w.set_rec_time(s.rec_time.as_str().into());
    w.set_pad_battery(s.pad_battery.as_str().into());
    w.set_clock(s.clock.as_str().into());
    w.set_create(s.create);
    w.set_idx(s.idx);
    w.set_open(s.open);
    w.set_toast(ToastData { title: s.toast.title.as_str().into(), sub: s.toast.sub.as_str().into(), icon: s.toast.icon.as_str().into(),
        kind: s.toast.kind, id: s.toast.id, time: s.toast.time.as_str().into(), leaving: false });
    w.set_toast_shown(s.toast_shown);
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

/// `rows` on the window's list: only what changed, so nothing else is drawn again (the clock ticking
/// would otherwise make the whole panel anew each second, and its icons rise again).
fn put<T: Clone + PartialEq + 'static>(now: ModelRc<T>, rows: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if now.row_count() != rows.len() { return set(ModelRc::new(VecModel::from(rows))); }
    for (i, r) in rows.into_iter().enumerate() {
        if now.row_data(i).as_ref() != Some(&r) { now.set_row_data(i, r); }
    }
}

/// The Create menu's captures at the size they show at, at scale 1 (ui/overlay.slint).
const SHOT: (f32, f32, f32) = (224.0, 126.0, 14.0);

thread_local! {
    /// The captures' small pictures already read, by file and width. None: being read, or it can't be.
    static SHOTS: std::cell::RefCell<std::collections::HashMap<(String, u32), Option<slint::Image>>> = Default::default();
}

/// The captures' strip; a picture not read yet comes in when it is.
fn put_shots(w: &OverlayWindow, shots: &[Shot]) {
    let k = w.global::<crate::S>().get_k();
    let (sw, sh, r) = ((SHOT.0 * k).round().max(1.0) as u32, (SHOT.1 * k).round().max(1.0) as u32, SHOT.2 * k);
    let mut todo = Vec::new();
    let rows = SHOTS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 60 { c.clear(); }
        shots.iter().map(|s| {
            let key = (s.file.clone(), sw);
            if !s.file.is_empty() && !c.contains_key(&key) { c.insert(key.clone(), None); todo.push(s.file.clone()); }
            let image = c.get(&key).cloned().flatten();
            crate::OvShot { loaded: image.is_some(), image: image.unwrap_or_default(), video: s.video, words: s.words.as_str().into() }
        }).collect()
    });
    put(w.get_shots(), rows, |m| w.set_shots(m));
    if todo.is_empty() { return; }
    let (w, shots) = (w.as_weak(), shots.to_vec());
    std::thread::spawn(move || for file in todo {
        let Some(buf) = small_round(std::path::Path::new(&file), sw, sh, r) else { continue };
        let (w, shots) = (w.clone(), shots.clone());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = w.upgrade() else { return };
            let image = slint::Image::from_rgba8(buf);
            SHOTS.with(|c| c.borrow_mut().insert((file.clone(), sw), Some(image.clone())));
            // On its row, if the strip is still the same one.
            let m = w.get_shots();
            for (i, _) in shots.iter().enumerate().filter(|(_, s)| s.file == file) {
                if m.row_count() != shots.len() { return; }
                if let Some(mut row) = m.row_data(i) { (row.image, row.loaded) = (image.clone(), true); m.set_row_data(i, row); }
            }
        });
    });
}

/// A picture file filling `w`×`h`, its corners rounded: the software renderer can't cut an image round,
/// and one at its exact size is copied, not scaled again on every frame.
fn small_round(file: &std::path::Path, w: u32, h: u32, r: f32) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let mut img = image::open(file).ok()?.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgba8();
    for (x, y, p) in img.enumerate_pixels_mut() { p.0[3] = (p.0[3] as f32 * round_cover(x, y, w, h, r)) as u8; }
    Some(slint::SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h))
}

/// How much of pixel (x, y) is inside a w×h rectangle with corners of radius `r` (0–1).
fn round_cover(x: u32, y: u32, w: u32, h: u32, r: f32) -> f32 {
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    let (dx, dy) = ((r - x).max(x - (w as f32 - r)).max(0.0), (r - y).max(y - (h as f32 - r)).max(0.0));
    (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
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
    /// The keyboard and mouse to the panel, or back to the game.
    Input(bool),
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
        if marked { say(&Event::Ready); } else { eprintln!("overlay helper: Gamescope didn't take the window"); }
        // The input changing hands (this window appearing too) can make the game minimize itself, a
        // moment later: watched for a little while each time, and undone.
        let mut watch = Some(Instant::now() + WATCH);
        loop {
            let p = match watch {
                Some(until) => match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(p) => p,
                    Err(RecvTimeoutError::Timeout) => {
                        if gamescope::unminimize_game() || Instant::now() >= until { watch = None; }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match rx.recv() { Ok(p) => p, Err(_) => break },
            };
            if matches!(p, Prop::Input(_)) { watch = Some(Instant::now() + WATCH); }
            match p {
                Prop::Shown(on) => { gamescope::set_prop(title, "_NET_WM_WINDOW_OPACITY", if on { OPAQUE } else { 0 }); }
                Prop::Input(on) => { gamescope::set_prop(title, "STEAM_INPUT_FOCUS", on as u32); }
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
        let mut last_open: Option<bool> = None;
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(s) = serde_json::from_str::<OvState>(&line) else { continue };
            if last_open != Some(s.open) { let _ = props.send(Prop::Input(s.open)); last_open = Some(s.open); }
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
        let s = OvState { open: true, idx: 3, game_name: "Hades".into(), items: vec![Item { icon: "bell".into(), badge: 2, ..Default::default() }],
            sheet: Sheet { on: true, rows: vec![Row { label: "Volume".into(), bar: 0.6, steps: true, ..Default::default() }], ..Default::default() },
            shots: vec![Shot { file: "/a.png".into(), ..Default::default() }], toast: Toast { title: "Saved".into(), ..Default::default() }, accent: 0xff0a6cff, ..Default::default() };
        let line = serde_json::to_string(&s).unwrap();
        assert!(!line.contains('\n'), "one line");
        assert_eq!(serde_json::from_str::<OvState>(&line).unwrap(), s);
        assert_eq!(serde_json::from_str::<OvState>("{\"open\":true}").unwrap().idx, 0, "what's missing is the default");
    }

    #[test]
    fn a_list_changes_only_where_it_differs() {
        let m: ModelRc<i32> = ModelRc::new(VecModel::from(vec![1, 2, 3]));
        put(m.clone(), vec![1, 5, 3], |_| panic!("as many rows: the same list, its rows changed"));
        assert_eq!(m.iter().collect::<Vec<_>>(), [1, 5, 3]);
        let mut made = None;
        put(m, vec![1], |n| made = Some(n));
        assert_eq!(made.unwrap().row_count(), 1, "fewer rows: a new list");
    }

    #[test]
    fn a_captures_corners_are_cut_round_and_its_sides_are_whole() {
        assert_eq!(round_cover(0, 0, 224, 126, 14.0), 0.0, "the corner is gone");
        assert_eq!(round_cover(223, 125, 224, 126, 14.0), 0.0);
        assert_eq!(round_cover(112, 0, 224, 126, 14.0), 1.0, "the top edge is whole");
        assert_eq!(round_cover(0, 60, 224, 126, 14.0), 1.0);
        let on_the_curve = round_cover(3, 4, 224, 126, 14.0);
        assert!(on_the_curve > 0.0 && on_the_curve < 1.0, "smooth, not in steps: {on_the_curve}");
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

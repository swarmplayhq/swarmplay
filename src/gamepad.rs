//! Controller input straight from evdev (/dev/input/event*). No udev/SDL dependency.
//! Works for DualSense, DualShock 4, Xbox and most pads with the standard Linux mapping,
//! and keeps working while a game has focus (needed for the PS button toggle).
//! On Windows, through gilrs (Windows.Gaming.Input: Xbox, DualSense, DualShock 4 and most pads),
//! the Guide button of Xbox pads through XInput (see `win`). Nothing grabs a pad there.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use crate::sys::libc;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pad {
    Up,
    Down,
    Left,
    Right,
    Confirm,  // ✕ / A
    Back,     // ○ / B
    Square,   // □ / X
    Triangle, // △ / Y
    L1,
    R1,
    L2,
    R2,
    Options,
    /// The PS / Guide button, let go before `ps_hold`: the Control Center (or, in a game, the overlay).
    Ps,
    /// The PS / Guide button held for `ps_hold`: Home.
    PsHold,
    /// The PS / Guide button twice in a row, told apart only while `DOUBLE_PS` asks for it (a
    /// single press then waits `DOUBLE` to be sure it's alone).
    PsDouble,
    /// Share / Create (Select on other pads), let go before `HOLD`: in a game, the Create menu.
    Share,
    /// Share / Create held for `HOLD`: a screenshot at once, as a console's.
    ShareHold,
    /// Share / Create twice in a row, while a game runs (`DOUBLE_SHARE`): the recent gameplay saved,
    /// as a console's.
    ShareDouble,
}

/// A press from a controller, or a held direction's (or L2's, R2's) next step: `again`.
pub struct Press {
    pub pad: Pad,
    pub again: bool,
    _turn: Turn,
}

/// Steps handed to the window that it hasn't got to yet. While there's one, a held direction waits:
/// a list too busy to keep up would otherwise run on after the stick is let go.
static BEHIND: AtomicU32 = AtomicU32::new(0);

/// Counted for as long as the press is on its way, however it ends.
struct Turn;
impl Turn {
    fn new() -> Turn { BEHIND.fetch_add(1, Ordering::Relaxed); Turn }
}
impl Drop for Turn {
    fn drop(&mut self) { BEHIND.fetch_sub(1, Ordering::Relaxed); }
}

/// How long Share is held to mean a screenshot at once.
const HOLD: Duration = Duration::from_millis(600);
/// Two presses this close are one double press.
const DOUBLE: Duration = Duration::from_millis(300);

/// How long the PS button is held to mean Home rather than the Control Center, in milliseconds
/// (Settings → Controllers, src/pad_ui.rs).
pub static PS_HOLD_MS: AtomicU32 = AtomicU32::new(600);

/// The same for the controller's PS button and the keyboard's F1.
pub fn ps_hold() -> Duration {
    Duration::from_millis(PS_HOLD_MS.load(Ordering::Relaxed) as u64)
}

/// Whether a double press of Share (or PS) means something now. Telling one apart holds a single
/// press back for `DOUBLE`, so it's asked for only where it's used: Share's while a game runs,
/// nobody's PS so far.
pub static DOUBLE_SHARE: AtomicBool = AtomicBool::new(false);
pub static DOUBLE_PS: AtomicBool = AtomicBool::new(false);

/// Which held directions keep an even pace instead of speeding up: `PACE_LISTS` sideways ones (a
/// value, a row of covers), `PACE_ROW` all (Home's row, a carousel), `PACE_GRID` none.
pub static PACE: AtomicU8 = AtomicU8::new(PACE_LISTS);
pub const PACE_LISTS: u8 = 0;
pub const PACE_ROW: u8 = 1;
pub const PACE_GRID: u8 = 2;

/// A button that says one thing tapped, another held, and a third pressed twice.
#[derive(Default)]
struct Tapped {
    down: Option<Instant>,
    held: bool,
    /// A tap waiting to see whether another follows.
    tapped: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told { Tap, Hold, Double }

impl Tapped {
    fn press(&mut self, now: Instant) -> Option<Told> {
        if self.tapped.take().is_some() { return Some(Told::Double); }
        (self.down, self.held) = (Some(now), false);
        None
    }

    /// Let go. `double`: a second press may follow, and mean something of its own.
    fn release(&mut self, now: Instant, double: bool) -> Option<Told> {
        if self.down.take().is_none() || self.held { return None; }
        if double { self.tapped = Some(now); return None; }
        Some(Told::Tap)
    }

    /// What time alone decides: held long enough (at once, without waiting for it to be let go),
    /// or tapped and no second press came.
    fn due(&mut self, now: Instant, hold: Duration) -> Option<Told> {
        if self.tapped.is_some_and(|t| now.duration_since(t) >= DOUBLE) { self.tapped = None; return Some(Told::Tap); }
        if !self.held && self.down.is_some_and(|t| now.duration_since(t) >= hold) { self.held = true; return Some(Told::Hold); }
        None
    }

    /// When `due` has something to say, unless something is pressed first.
    fn next(&self, hold: Duration) -> Option<Instant> {
        self.tapped.map(|t| t + DOUBLE).or(self.down.filter(|_| !self.held).map(|t| t + hold))
    }
}

/// The PS and Share buttons, the same for every controller and system.
#[derive(Default)]
struct Special { ps: Tapped, share: Tapped }

impl Special {
    fn ps(told: Told) -> Pad {
        match told { Told::Tap => Pad::Ps, Told::Hold => Pad::PsHold, Told::Double => Pad::PsDouble }
    }

    fn share(told: Told) -> Pad {
        match told { Told::Tap => Pad::Share, Told::Hold => Pad::ShareHold, Told::Double => Pad::ShareDouble }
    }

    /// The button (`Pad::Ps` or `Pad::Share`) went down or up.
    fn set(&mut self, which: Pad, down: bool, now: Instant) -> Option<Pad> {
        if which == Pad::Ps {
            if down { self.ps.press(now) } else { self.ps.release(now, DOUBLE_PS.load(Ordering::Relaxed)) }.map(Self::ps)
        } else {
            if down { self.share.press(now) } else { self.share.release(now, DOUBLE_SHARE.load(Ordering::Relaxed)) }.map(Self::share)
        }
    }

    fn due(&mut self, now: Instant) -> [Option<Pad>; 2] {
        [self.ps.due(now, ps_hold()).map(Self::ps), self.share.due(now, HOLD).map(Self::share)]
    }

    fn next(&self) -> Option<Instant> {
        self.ps.next(ps_hold()).into_iter().chain(self.share.next(HOLD)).min()
    }
}

/// Before a held direction starts to repeat.
const FIRST: Duration = Duration::from_millis(380);

/// The wait after a held button's `n`th step. Directions gather speed, as a console's: a few steps
/// to stop on what's near, then through a long list; an `even` one keeps its first pace. L2 and R2
/// turn a page at a time, slower.
fn pace(p: Pad, n: u32, even: bool) -> Duration {
    Duration::from_millis(match (p, n) {
        (Pad::L2 | Pad::R2, _) => 190,
        (_, 0..=6) => 85,
        _ if even => 85,
        (_, 7..=16) => 55,
        _ => 35,
    })
}

fn even(p: Pad, pace: u8) -> bool {
    match pace {
        PACE_ROW => true,
        PACE_GRID => false,
        _ => matches!(p, Pad::Left | Pad::Right),
    }
}

/// The buttons that repeat while held: when each one's next step is, and how many it made.
#[derive(Default)]
struct Repeats(HashMap<Pad, (Instant, u32)>);

impl Repeats {
    /// How the button is now. Some: a press (false), or its next step (true).
    fn set(&mut self, p: Pad, down: bool, now: Instant) -> Option<bool> {
        if !down { self.0.remove(&p); return None; }
        let Some((next, n)) = self.0.get_mut(&p) else {
            self.0.insert(p, (now + FIRST, 0));
            return Some(false);
        };
        if now < *next { return None; }
        // The window hasn't got to the last one: a moment later.
        if BEHIND.load(Ordering::Relaxed) > 0 { *next = now + Duration::from_millis(10); return None; }
        *n += 1;
        *next = now + pace(p, *n, even(p, PACE.load(Ordering::Relaxed)));
        Some(true)
    }

    fn next(&self) -> Option<Instant> {
        self.0.values().map(|(t, _)| *t).min()
    }
}

/// How a controller stands this moment, for the screen that tries its buttons (src/pad_ui.rs).
/// Sticks go from -1 to 1 (down and right are +), triggers from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// Which controller (`Connected::id`): the one last touched.
    pub id: String,
    /// A bit for each of `BUTTONS`.
    pub down: u32,
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub l2: f32,
    pub r2: f32,
}

/// The buttons a controller has, in the order of `Live::down`'s bits (ui/screens/pad-test.slint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Button { Up, Down, Left, Right, Cross, Circle, Square, Triangle, L1, R1, L2, R2, L3, R3, Create, Options, Ps }
pub const BUTTONS: usize = 17;

impl Live {
    pub fn is(&self, b: Button) -> bool { self.down >> b as u8 & 1 == 1 }
    /// Someone has it in their hands: a button down or a stick pushed, not one trembling at rest.
    fn in_use(&self) -> bool {
        self.down != 0 || [self.left.0, self.left.1, self.right.0, self.right.1].iter().any(|v| v.abs() > 0.5)
    }
    fn put(&mut self, b: Button, on: bool) { if on { self.down |= 1 << b as u8 } else { self.down &= !(1 << b as u8) } }
}

/// While true the reader keeps `LIVE` up to date and calls its `live` when it changed.
pub static WATCH: AtomicBool = AtomicBool::new(false);
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
/// `live` was called and the window hasn't looked yet: it will find the latest.
static LIVE_TOLD: AtomicBool = AtomicBool::new(false);

/// How the controller last touched stands now.
pub fn live() -> Option<Live> {
    LIVE_TOLD.store(false, Ordering::Release);
    LIVE.lock().ok()?.clone()
}

fn show_live(now: Option<Live>, tell: &impl Fn()) {
    let Ok(mut l) = LIVE.lock() else { return };
    if *l == now { return; }
    *l = now;
    drop(l);
    if !LIVE_TOLD.swap(true, Ordering::AcqRel) { tell(); }
}

/// A controller that's connected.
#[derive(Clone, Debug, PartialEq)]
pub struct Connected {
    pub name: String,
    /// USB vendor id, 4 hex digits.
    pub vendor: String,
    /// Which one it is while it stays connected (its event node; on Windows, gilrs' number).
    pub id: String,
}

/// Stand-in controllers, for tests and screenshots (`SWARMPLAY_PADS`, a folder): read instead of the
/// PC's. `devices` is in the format of /proc/bus/input/devices; `event0`… are pipes the events are
/// written to, `power/event0/{capacity,status}` its battery, and in `rumble`, if it's there, goes
/// what it would feel.
#[cfg(unix)]
pub fn stand_in() -> Option<&'static std::path::Path> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("SWARMPLAY_PADS").map(Into::into)).as_deref()
}

/// While true, every controller is read by the launcher alone (EVIOCGRAB): the in-game overlay
/// is open and the game must not move under it. Games that read the pad through hidraw still see
/// it (src/overlay.rs says when to pause them instead).
pub static GRAB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
fn set_grab(fd: RawFd, on: bool) {
    // EVIOCGRAB = _IOW('E', 0x90, int)
    let req = (1u64 << 30) | (4u64 << 16) | ((b'E' as u64) << 8) | 0x90;
    unsafe { libc::ioctl(fd, req as _, if on { 1 } else { 0 } as libc::c_int) };
}

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_SOUTH: u16 = 0x130;
const BTN_MODE: u16 = 0x13c;

/// An evdev key code as a button, the two side face buttons by place (0x133 is the top one). Drivers
/// that go by letter instead are evened out before (src/pad_kind.rs `Who::code`), and only there.
#[cfg_attr(not(unix), allow(dead_code))]
fn button_of(code: u16) -> Option<Button> {
    Some(match code {
        0x130 => Button::Cross,
        0x131 => Button::Circle,
        0x133 => Button::Triangle,
        0x134 => Button::Square,
        0x136 => Button::L1,
        0x137 => Button::R1,
        0x138 => Button::L2,
        0x139 => Button::R2,
        0x13a => Button::Create,
        0x13b => Button::Options,
        0x13c => Button::Ps,
        0x13d => Button::L3,
        0x13e => Button::R3,
        0x220 => Button::Up,
        0x221 => Button::Down,
        0x222 => Button::Left,
        0x223 => Button::Right,
        _ => return None,
    })
}

/// What pressing it is, for those that are one thing however long they're held. (The PS button and
/// Share are `Special`, the directions and L2, R2 are `Repeats`; the sticks' presses do nothing.)
#[cfg_attr(not(unix), allow(dead_code))]
fn plain(b: Button) -> Option<Pad> {
    Some(match b {
        Button::Cross => Pad::Confirm,
        Button::Circle => Pad::Back,
        Button::Square => Pad::Square,
        Button::Triangle => Pad::Triangle,
        Button::L1 => Pad::L1,
        Button::R1 => Pad::R1,
        Button::Options => Pad::Options,
        _ => return None,
    })
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[cfg(unix)]
fn abs_info(fd: RawFd, axis: u16) -> Option<AbsInfo> {
    // EVIOCGABS(axis) = _IOR('E', 0x40 + axis, struct input_absinfo)
    let req = (2u64 << 30) | ((std::mem::size_of::<AbsInfo>() as u64) << 16) | ((b'E' as u64) << 8) | (0x40 + axis as u64);
    let mut info = AbsInfo::default();
    let r = unsafe { libc::ioctl(fd, req as _, &mut info as *mut AbsInfo) };
    (r >= 0 && info.maximum > info.minimum).then_some(info)
}

/// Sticks further than this are a direction; triggers further than this are pressed, until they come
/// back under `LET_GO` (so a finger resting on one doesn't chatter).
const STICK: f32 = 0.55;
const TRIGGER: f32 = 0.35;
const LET_GO: f32 = 0.2;

/// The axes read: the left stick, then the four that are the right stick and the triggers one way
/// or the other (`Axes`), and the d-pad where it's a hat.
#[cfg(unix)]
const AXES: [u16; 10] = [0, 1, 2, 3, 4, 5, 9, 10, 16, 17];

/// How a controller's axes stand, each from its own lowest (0) to its highest (1).
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Default)]
struct Axes {
    ranges: HashMap<u16, (i32, i32)>,
    at: HashMap<u16, f32>,
    /// The triggers pressed (left, right), as `TRIGGER` and `LET_GO` say.
    pulled: [bool; 2],
}

#[cfg_attr(not(unix), allow(dead_code))]
impl Axes {
    fn new(ranges: HashMap<u16, (i32, i32)>) -> Axes { Axes { ranges, ..Default::default() } }

    fn set(&mut self, code: u16, value: i32) {
        // A hat is -1, 0 or 1 whatever it says of its range.
        let v = if code >= 16 { value.signum() as f32 / 2.0 + 0.5 }
            else { match self.ranges.get(&code) { Some(&(lo, hi)) => ((value - lo) as f32 / (hi - lo) as f32).clamp(0.0, 1.0), None => return } };
        self.at.insert(code, v);
        let (l, r) = self.triggers();
        for (on, v) in self.pulled.iter_mut().zip([l, r]) { *on = v > if *on { LET_GO } else { TRIGGER }; }
    }

    /// From -1 to 1, 0 until it says otherwise.
    fn stick(&self, code: u16) -> f32 { self.at.get(&code).map_or(0.0, |v| v * 2.0 - 1.0) }
    fn trigger(&self, code: u16) -> f32 { self.at.get(&code).copied().unwrap_or(0.0) }

    /// The right stick is RX and RY, and the triggers Z and RZ, on most; pads without RX (Xbox ones
    /// over Bluetooth) have the stick on Z and RZ. Triggers on Brake and Gas are always those.
    fn right(&self) -> (f32, f32) {
        if self.ranges.contains_key(&3) { (self.stick(3), self.stick(4)) } else { (self.stick(2), self.stick(5)) }
    }

    fn triggers(&self) -> (f32, f32) {
        if self.ranges.contains_key(&3) && !self.ranges.contains_key(&10) { (self.trigger(2), self.trigger(5)) } else { (self.trigger(10), self.trigger(9)) }
    }
}

/// The controller as `Live` shows it: the buttons that are keys, and those its axes press.
#[cfg_attr(not(unix), allow(dead_code))]
fn stands(id: &str, keys: u32, axes: &Axes) -> Live {
    let mut l = Live { id: id.to_string(), down: keys, left: (axes.stick(0), axes.stick(1)), right: axes.right(), ..Default::default() };
    (l.l2, l.r2) = axes.triggers();
    for (b, on) in [(Button::L2, axes.pulled[0]), (Button::R2, axes.pulled[1]), (Button::Up, axes.stick(17) < -0.5), (Button::Down, axes.stick(17) > 0.5),
        (Button::Left, axes.stick(16) < -0.5), (Button::Right, axes.stick(16) > 0.5)] {
        if on { l.put(b, true); }
    }
    // Pads whose triggers only click: all the way when they do.
    if l.is(Button::L2) && l.l2 == 0.0 { l.l2 = 1.0; }
    if l.is(Button::R2) && l.r2 == 0.0 { l.r2 = 1.0; }
    l
}

/// The buttons that repeat, as the controllers together hold them (the left stick is a d-pad too).
fn holding(pads: &[Live]) -> [(Pad, bool); 6] {
    let any = |f: &dyn Fn(&Live) -> bool| pads.iter().any(f);
    [
        (Pad::Up, any(&|l| l.is(Button::Up) || l.left.1 < -STICK)),
        (Pad::Down, any(&|l| l.is(Button::Down) || l.left.1 > STICK)),
        (Pad::Left, any(&|l| l.is(Button::Left) || l.left.0 < -STICK)),
        (Pad::Right, any(&|l| l.is(Button::Right) || l.left.0 > STICK)),
        (Pad::L2, any(&|l| l.is(Button::L2))),
        (Pad::R2, any(&|l| l.is(Button::R2))),
    ]
}

#[cfg(unix)]
struct Device {
    fd: RawFd,
    path: String,
    axes: Axes,
    /// The keys that are down (`Button` bits).
    keys: u32,
    /// Its family, and what its driver does its own way.
    who: crate::pad_kind::Who,
    grabbed: bool,
    /// Something came from it since the last look.
    fresh: bool,
}

/// The controllers in the kernel's list of input devices: those with a joystick handler and a south
/// face button (or a PS button). One that lists itself twice under the same address is one.
#[cfg_attr(not(unix), allow(dead_code))]
fn listed(text: &str, dir: &str) -> Vec<Connected> {
    let mut out: Vec<(Connected, &str)> = Vec::new();
    for block in text.split("\n\n") {
        let (mut name, mut handlers, mut keys, mut vendor, mut address) = ("", "", "", "", "");
        for line in block.lines() {
            if let Some(i) = line.strip_prefix("I: ") {
                vendor = i.split_whitespace().find_map(|w| w.strip_prefix("Vendor=")).unwrap_or("");
            } else if let Some(n) = line.strip_prefix("N: Name=") {
                name = n.trim_matches('"');
            } else if let Some(u) = line.strip_prefix("U: Uniq=") {
                address = u.trim();
            } else if let Some(h) = line.strip_prefix("H: Handlers=") {
                handlers = h;
            } else if let Some(k) = line.strip_prefix("B: KEY=") {
                keys = k;
            }
        }
        if keys.is_empty() || !handlers.split_whitespace().any(|h| h.starts_with("js")) {
            continue;
        }
        // KEY bitmap: space-separated 64-bit words, most significant first.
        let words: Vec<u64> = keys.split_whitespace().filter_map(|w| u64::from_str_radix(w, 16).ok()).collect();
        let bit = |n: u16| {
            let (w, b) = ((n / 64) as usize, n % 64);
            words.len() > w && words[words.len() - 1 - w] >> b & 1 == 1
        };
        if !(bit(BTN_SOUTH) || bit(BTN_MODE)) || (!address.is_empty() && out.iter().any(|(_, a)| *a == address)) { continue; }
        let Some(ev) = handlers.split_whitespace().find(|h| h.starts_with("event")) else { continue };
        out.push((Connected { name: name.to_string(), vendor: vendor.to_ascii_lowercase(), id: format!("{dir}/{ev}") }, address));
    }
    out.into_iter().map(|(c, _)| c).collect()
}

/// Every controller connected. Works even without permission to open them.
#[cfg(unix)]
pub fn controllers() -> Vec<Connected> {
    match stand_in() {
        Some(dir) => listed(&std::fs::read_to_string(dir.join("devices")).unwrap_or_default(), &dir.to_string_lossy()),
        None => listed(&std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default(), "/dev/input"),
    }
}

/// Names of the connected controllers, for showing whether games will get one. Reads the same
/// device list the reader does, so it works even without permission to open the devices.
pub fn connected() -> Vec<String> {
    pads().into_iter().map(|(name, _)| name).collect()
}

/// Whether the first connected controller is a Sony one (DualShock, DualSense): PC games that
/// can tell show PlayStation buttons for it (src/pc_pads.rs).
pub fn sony_first() -> Option<bool> {
    pads().first().map(|(_, vendor)| vendor == "054c")
}

/// The connected controllers: name and USB vendor id (4 hex digits), one per name.
fn pads() -> Vec<(String, String)> {
    let mut names: Vec<(String, String)> = Vec::new();
    for c in controllers() {
        if !c.name.is_empty() && !names.iter().any(|(n, _)| *n == c.name) { names.push((c.name, c.vendor)); }
    }
    names
}

/// "DualSense Wireless Controller connected" or "No controller connected".
pub fn status() -> String {
    match connected().first() {
        Some(name) => tr::tr!("{name} connected", name),
        None => tr::tr!("No controller connected"),
    }
}

#[cfg(unix)]
fn open_device(pad: &Connected) -> Option<Device> {
    let path = &pad.id;
    let c = std::ffi::CString::new(path.as_str()).ok()?;
    let open = |how| unsafe { libc::open(c.as_ptr(), how | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    // For writing too, or it can't be made to vibrate; one that may only be read is still a controller.
    let mut fd = open(libc::O_RDWR);
    if fd < 0 { fd = open(libc::O_RDONLY); }
    if fd < 0 {
        return None;
    }
    let mut ranges = HashMap::new();
    for axis in AXES {
        if let Some(i) = abs_info(fd, axis) {
            ranges.insert(axis, (i.minimum, i.maximum));
        }
    }
    match stand_in() {
        None => crate::haptics::add(path, fd),
        // A DualSense's axes.
        Some(dir) => {
            ranges.extend((0..6).map(|a| (a, (0, 255))));
            crate::haptics::add_stand_in(path, dir.join("rumble"));
        }
    }
    let who = crate::pad_kind::Who::of_pad(pad);
    crate::log!("controller connected: {path} · {:?}", who.kind);
    Some(Device { fd, path: path.to_string(), who, axes: Axes::new(ranges), keys: 0, grabbed: false, fresh: false })
}

/// Spawns the input thread. `emit` receives presses (directions and L2, R2 repeat while held);
/// `live` is called when `live()` changed, while `WATCH` is on.
pub fn spawn(emit: impl Fn(Press) + Send + 'static, live: impl Fn() + Send + 'static) {
    // Screenshot runs and tests: never the real controller (they'd read it, and the overlay would
    // grab it away from a game being played).
    #[cfg(unix)]
    let pretend = stand_in().is_some();
    #[cfg(not(unix))]
    let pretend = false;
    if std::env::var_os("SWARMPLAY_NO_PAD").is_some() && !pretend { return; }
    std::thread::Builder::new()
        .name("gamepad".into())
        .spawn(move || run(move |pad, again| emit(Press { pad, again, _turn: Turn::new() }), live))
        .ok();
}

/// The longest the reader waits: soon enough to notice the overlay asking for the controller.
const WAIT: Duration = Duration::from_millis(150);

/// Until the next thing time decides, at most `most`. Rounded up: a wait that ends a hair early
/// would only go round again.
fn wait(repeats: &Repeats, special: &Special, now: Instant, most: Duration) -> Duration {
    repeats.next().into_iter().chain(special.next()).min().map_or(most, |t| t.saturating_duration_since(now) + Duration::from_millis(1)).min(most)
}

#[cfg(unix)]
fn run(emit: impl Fn(Pad, bool), tell: impl Fn()) {
    let mut devices: Vec<Device> = Vec::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    let mut repeats = Repeats::default();
    let mut special = Special::default();
    // The controller last touched, for the screen that shows one.
    let mut touched = String::new();
    let mut buf = [0u8; 24 * 64];
    let mut scanned = false;
    loop {
        // The overlay opened or closed: grab or let go of every controller.
        let grab = GRAB.load(Ordering::Relaxed);
        for d in devices.iter_mut().filter(|d| d.grabbed != grab) {
            set_grab(d.fd, grab);
            d.grabbed = grab;
        }
        if last_scan.elapsed() > Duration::from_secs(3) {
            // The ones there at start are found quietly; one turned on later is heard.
            let first = !scanned;
            scanned = true;
            last_scan = Instant::now();
            let had = devices.len();
            for p in controllers() {
                if !devices.iter().any(|d| d.path == p.id) {
                    if let Some(d) = open_device(&p) {
                        devices.push(d);
                    }
                }
            }
            if first || devices.len() > had {
                let kinds: Vec<_> = devices.iter().map(|d| d.who.kind).collect();
                crate::pad_kind::connected(&kinds, if first { None } else { kinds.last().copied() });
            }
            if !first && devices.len() > had { crate::audio::play(crate::audio::Sound::PadOn); }
        }
        if devices.is_empty() {
            std::thread::sleep(Duration::from_secs(3));
            continue;
        }
        // Wait for input, or until the next key-repeat (or a button held long enough) is due.
        let timeout = wait(&repeats, &special, Instant::now(), WAIT);
        let mut fds: Vec<libc::pollfd> = devices.iter().map(|d| libc::pollfd { fd: d.fd, events: libc::POLLIN, revents: 0 }).collect();
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout.as_millis() as i32) };

        let now = Instant::now();
        special.due(now).into_iter().flatten().for_each(|p| emit(p, false));
        let mut gone = Vec::new();
        for (i, pfd) in fds.iter().enumerate() {
            if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                gone.push(i);
                continue;
            }
            if pfd.revents & libc::POLLIN == 0 {
                continue;
            }
            let dev = &mut devices[i];
            dev.fresh = true;
            let n = unsafe { libc::read(dev.fd, buf.as_mut_ptr() as *mut _, buf.len()) };
            if n <= 0 {
                if n < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN) {
                    gone.push(i);
                }
                continue;
            }
            for ev in buf[..n as usize].chunks_exact(24) {
                let typ = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                match typ {
                    EV_KEY => {
                        let Some(b) = button_of(dev.who.code(code)).filter(|_| value < 2) else { continue };
                        let down = value == 1;
                        if down { crate::pad_kind::in_hand(dev.who.kind); dev.keys |= 1 << b as u8 } else { dev.keys &= !(1 << b as u8) }
                        // PS: a tap is told apart from a hold when it's let go. Share too: a tap is
                        // the Create menu, a hold a screenshot.
                        let told = match b {
                            Button::Ps => special.set(Pad::Ps, down, now),
                            Button::Create => special.set(Pad::Share, down, now),
                            b => plain(b).filter(|_| down),
                        };
                        if let Some(p) = told { emit(p, false); }
                    }
                    EV_ABS if AXES.contains(&code) => {
                        dev.axes.set(code, value);
                    }
                    _ => {}
                }
            }
        }
        if !gone.is_empty() {
            crate::audio::play(crate::audio::Sound::PadOff);
            // Whatever it was holding down is let go, not held for ever.
            special = Special::default();
        }
        for i in gone.into_iter().rev() {
            crate::log!("controller disconnected: {}", devices[i].path);
            crate::haptics::gone(&devices[i].path);
            unsafe { libc::close(devices[i].fd) };
            devices.remove(i);
            crate::pad_kind::connected(&devices.iter().map(|d| d.who.kind).collect::<Vec<_>>(), None);
        }

        let stand: Vec<Live> = devices.iter().map(|d| stands(&d.path, d.keys, &d.axes)).collect();
        for (d, l) in devices.iter_mut().zip(&stand) {
            if std::mem::take(&mut d.fresh) && l.in_use() && touched != l.id { touched = l.id.clone(); }
            d.who.moved(holding(std::slice::from_ref(l)).iter().any(|(_, down)| *down));
        }
        // The d-pad (hat or buttons) and the left stick as directions, and the triggers, repeating.
        for (p, down) in holding(&stand) {
            if let Some(again) = repeats.set(p, down, now) { emit(p, again); }
        }
        if WATCH.load(Ordering::Relaxed) {
            show_live(stand.iter().find(|l| l.id == touched).or(stand.first()).cloned(), &tell);
        }
    }
}

/// The controllers gilrs sees, with their batteries (percent, plugged in; wired ones and unknown
/// levels have none), kept by the input thread.
#[cfg(windows)]
static PADS: Mutex<Vec<(Connected, Option<(u8, bool)>)>> = Mutex::new(Vec::new());

#[cfg(windows)]
pub fn controllers() -> Vec<Connected> {
    PADS.lock().map(|p| p.iter().map(|(c, _)| c.clone()).collect()).unwrap_or_default()
}

/// For src/battery.rs: a controller's battery (`Connected::id`) as gilrs last reported it.
#[cfg(windows)]
pub fn battery_of(id: &str) -> Option<(u8, bool)> {
    PADS.lock().ok()?.iter().find(|(c, _)| c.id == id).and_then(|(_, b)| *b)
}

/// Every controller's that says.
#[cfg(windows)]
pub fn batteries() -> Vec<(u8, bool)> {
    PADS.lock().map(|p| p.iter().filter_map(|(_, b)| *b).collect()).unwrap_or_default()
}

#[cfg(windows)]
use win::run;

#[cfg(windows)]
mod win {
    use super::{holding, show_live, wait, Connected, Live, Pad, Repeats, Special, PADS, TRIGGER, WATCH};
    use gilrs::{Axis, Button, EventType, Gamepad, Gilrs};
    use std::collections::HashMap;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn map_button(b: Button) -> Option<Pad> {
        Some(match b {
            Button::South => Pad::Confirm,
            Button::East => Pad::Back,
            Button::West => Pad::Square,
            Button::North => Pad::Triangle,
            Button::LeftTrigger => Pad::L1,
            Button::RightTrigger => Pad::R1,
            Button::Start => Pad::Options,
            _ => return None,
        })
    }

    /// The Guide button of XInput pads (Xbox ones): Windows.Gaming.Input never reports it, so it's
    /// read with XInput's unnamed XInputGetStateEx (ordinal 100 of xinput1_4.dll, what Steam and
    /// SDL read too). XInput answers whichever window has focus, so it works over a game as well.
    struct Guide {
        _lib: libloading::Library,
        get_state: unsafe extern "system" fn(u32, *mut XInputState) -> u32,
        /// Slots that answered at the last look; the others are asked again every few seconds
        /// (asking an empty slot is slow).
        slots: [bool; 4],
        scanned: Option<Instant>,
    }

    #[repr(C)]
    #[derive(Default)]
    struct XInputState { packet: u32, buttons: u16, left_trigger: u8, right_trigger: u8, thumbs: [i16; 4] }

    const XINPUT_GUIDE: u16 = 0x0400;

    impl Guide {
        fn load() -> Option<Guide> {
            unsafe {
                let lib = libloading::os::windows::Library::new("xinput1_4.dll").ok()?;
                let get_state = *lib.get_ordinal::<unsafe extern "system" fn(u32, *mut XInputState) -> u32>(100).ok()?;
                Some(Guide { _lib: lib.into(), get_state, slots: [false; 4], scanned: None })
            }
        }

        fn down(&mut self) -> bool {
            let rescan = self.scanned.is_none_or(|t| t.elapsed() > Duration::from_secs(3));
            if rescan { self.scanned = Some(Instant::now()); }
            let mut down = false;
            for slot in 0..4 {
                if !self.slots[slot as usize] && !rescan { continue; }
                let mut state = XInputState::default();
                let ok = unsafe { (self.get_state)(slot, &mut state) } == 0;
                self.slots[slot as usize] = ok;
                down |= ok && state.buttons & XINPUT_GUIDE != 0;
            }
            down
        }
    }

    /// A controller's family. XInput ones that don't say (no vendor, a plain name) count as Xbox ones:
    /// that's what they are to Windows.
    fn kind_of(pad: &gilrs::Gamepad) -> Option<crate::pad_kind::Kind> {
        crate::pad_kind::of(pad.vendor_id().unwrap_or(0), pad.product_id().unwrap_or(0), "", pad.name())
    }

    /// Who's connected, told to src/pad_kind.rs; `came`: the one just turned on.
    fn tell_kinds(gilrs: &Gilrs, came: Option<gilrs::GamepadId>) {
        let kinds: Vec<_> = gilrs.gamepads().map(|(_, p)| kind_of(&p)).collect();
        crate::pad_kind::connected(&kinds, came.map(|id| kind_of(&gilrs.gamepad(id))));
    }

    fn remember_pads(gilrs: &Gilrs) {
        let list = gilrs.gamepads().map(|(id, pad)| {
            let vendor = pad.vendor_id().map(|v| format!("{v:04x}")).unwrap_or_default();
            (Connected { name: pad.name().to_string(), vendor, id: format!("{id:?}") }, battery(pad.power_info()))
        }).collect();
        if let Ok(mut pads) = PADS.lock() { *pads = list; }
    }

    /// How a pad stands now, as the Linux reader says it (gilrs: up is + on its axes).
    fn stands(id: String, p: &Gamepad<'_>) -> Live {
        use super::Button as B;
        let ax = |a: Axis| p.value(a);
        let how_far = |b: Button| p.button_data(b).map_or(0.0, |d| d.value());
        let mut l = Live {
            id,
            down: 0,
            left: (ax(Axis::LeftStickX), -ax(Axis::LeftStickY)),
            right: (ax(Axis::RightStickX), -ax(Axis::RightStickY)),
            l2: how_far(Button::LeftTrigger2),
            r2: how_far(Button::RightTrigger2),
        };
        for (ours, theirs) in [(B::Cross, Button::South), (B::Circle, Button::East), (B::Square, Button::West), (B::Triangle, Button::North),
            (B::L1, Button::LeftTrigger), (B::R1, Button::RightTrigger), (B::L2, Button::LeftTrigger2), (B::R2, Button::RightTrigger2),
            (B::L3, Button::LeftThumb), (B::R3, Button::RightThumb), (B::Create, Button::Select), (B::Options, Button::Start), (B::Ps, Button::Mode),
            (B::Up, Button::DPadUp), (B::Down, Button::DPadDown), (B::Left, Button::DPadLeft), (B::Right, Button::DPadRight)] {
            if p.is_pressed(theirs) { l.put(ours, true); }
        }
        // A d-pad some pads report as axes; triggers pressed far enough.
        for (b, on) in [(B::Up, ax(Axis::DPadY) > 0.5), (B::Down, ax(Axis::DPadY) < -0.5), (B::Left, ax(Axis::DPadX) < -0.5), (B::Right, ax(Axis::DPadX) > 0.5),
            (B::L2, l.l2 > TRIGGER), (B::R2, l.r2 > TRIGGER)] {
            if on { l.put(b, true); }
        }
        l
    }

    /// What a pad says of its battery, as (percent, plugged in); None for wired or unknown.
    pub(super) fn battery(info: gilrs::PowerInfo) -> Option<(u8, bool)> {
        use gilrs::PowerInfo::*;
        match info {
            Discharging(p) => Some((p.min(100), false)),
            Charging(p) => Some((p.min(100), true)),
            Charged => Some((100, true)),
            Wired | Unknown => None,
        }
    }

    /// The same presses as the Linux reader: buttons when pressed, PS and Share told apart as a tap,
    /// a hold or two taps, directions from the d-pad or the left stick with auto-repeat.
    pub fn run(emit: impl Fn(Pad, bool), tell: impl Fn()) {
        let mut gilrs = match Gilrs::new() {
            Ok(g) => g,
            Err(gilrs::Error::NotImplemented(g)) => g,
            Err(e) => { crate::log!("controllers can't be read: {e}"); return; }
        };
        let mut guide = Guide::load();
        if guide.is_none() { crate::log!("xinput1_4.dll not found: the Guide button of Xbox controllers isn't read"); }
        remember_pads(&gilrs);
        tell_kinds(&gilrs, None);
        let mut moving: HashMap<gilrs::GamepadId, bool> = HashMap::new();
        let started = Instant::now();
        // Batteries drain slowly: looked at again every half minute.
        let mut batteries_read = Instant::now();
        let mut repeats = Repeats::default();
        let mut special = Special::default();
        let (mut ps_was, mut share_was) = (false, false);
        let mut touched = String::new();
        loop {
            // Wait for input, or until the next key-repeat (or a look at the Guide button) is due.
            let timeout = wait(&repeats, &special, Instant::now(), Duration::from_millis(30));
            let mut next = gilrs.next_event_blocking(Some(timeout));
            while let Some(event) = next {
                match event.event {
                    EventType::Connected => {
                        remember_pads(&gilrs);
                        tell_kinds(&gilrs, (started.elapsed() > Duration::from_secs(2)).then_some(event.id));
                        crate::log!("controller connected: {}", gilrs.gamepad(event.id).name());
                        // The ones there at start are found quietly; one turned on later is heard.
                        if started.elapsed() > Duration::from_secs(2) { crate::audio::play(crate::audio::Sound::PadOn); }
                    }
                    EventType::Disconnected => {
                        remember_pads(&gilrs);
                        tell_kinds(&gilrs, None);
                        moving.remove(&event.id);
                        crate::log!("controller disconnected: {}", gilrs.gamepad(event.id).name());
                        crate::audio::play(crate::audio::Sound::PadOff);
                    }
                    EventType::ButtonPressed(b, _) => {
                        touched = format!("{:?}", event.id);
                        crate::pad_kind::in_hand(kind_of(&gilrs.gamepad(event.id)));
                        if let Some(p) = map_button(b) { emit(p, false) }
                    }
                    _ => {}
                }
                next = gilrs.next_event();
            }
            if batteries_read.elapsed() > Duration::from_secs(30) {
                batteries_read = Instant::now();
                remember_pads(&gilrs);
            }
            let guided = guide.as_mut().is_some_and(Guide::down);
            if guided && !ps_was { crate::pad_kind::in_hand(Some(crate::pad_kind::Kind::Xbox)); }
            let stand: Vec<Live> = gilrs.gamepads().map(|(id, p)| {
                let l = stands(format!("{id:?}"), &p);
                let any = holding(std::slice::from_ref(&l)).iter().any(|(_, down)| *down);
                if any && moving.insert(id, any) != Some(true) { crate::pad_kind::in_hand(kind_of(&p)); }
                if !any { moving.remove(&id); }
                l
            }).collect();
            let now = Instant::now();
            special.due(now).into_iter().flatten().for_each(|p| emit(p, false));

            // PS / Guide: a tap is told apart from a hold when it's let go; held long enough, Home at
            // once. Share / Create (Select, View): a tap is the Create menu, a hold a screenshot.
            let ps = guided || stand.iter().any(|l| l.is(super::Button::Ps));
            let share = stand.iter().any(|l| l.is(super::Button::Create));
            for (which, is, was) in [(Pad::Ps, ps, &mut ps_was), (Pad::Share, share, &mut share_was)] {
                if is != *was {
                    *was = is;
                    if let Some(p) = special.set(which, is, now) { emit(p, false); }
                }
            }
            for (p, down) in holding(&stand) {
                if let Some(again) = repeats.set(p, down, now) { emit(p, again); }
            }
            if WATCH.load(Ordering::Relaxed) {
                let mut shown = stand.iter().find(|l| l.id == touched).or(stand.first()).cloned();
                // XInput says a Guide button is down, not whose: the one in hand's.
                if let Some(l) = shown.as_mut().filter(|_| guided) { l.put(super::Button::Ps, true); }
                show_live(shown, &tell);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn face_buttons_are_the_consoles_and_the_rest_are_read_apart() {
            assert_eq!(map_button(Button::South), Some(Pad::Confirm));
            assert_eq!(map_button(Button::East), Some(Pad::Back));
            assert_eq!(map_button(Button::Start), Some(Pad::Options));
            // PS, Share, the d-pad and the triggers are tap/hold or repeat, read from the state instead.
            for b in [Button::Mode, Button::Select, Button::DPadUp, Button::DPadLeft, Button::LeftTrigger2] { assert_eq!(map_button(b), None); }
        }

        #[test]
        fn a_wireless_pads_battery_is_read_and_a_wired_one_says_nothing() {
            use gilrs::PowerInfo;
            assert_eq!(battery(PowerInfo::Discharging(35)), Some((35, false)));
            assert_eq!(battery(PowerInfo::Charging(80)), Some((80, true)));
            assert_eq!(battery(PowerInfo::Charged), Some((100, true)));
            assert_eq!(battery(PowerInfo::Wired), None);
            assert_eq!(battery(PowerInfo::Unknown), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DS: &str = "I: Bus=0005 Vendor=054C Product=0ce6 Version=8100\nN: Name=\"DualSense Wireless Controller\"\nU: Uniq=aa:bb:cc:dd:ee:01\nH: Handlers=event20 js0\nB: KEY=7fdb000000000000 0 0 0 0\n";

    fn at(t0: Instant, ms: u64) -> Instant { t0 + Duration::from_millis(ms) }

    #[test]
    fn controllers_are_told_from_the_rest_and_each_is_listed_once() {
        let mouse = "I: Bus=0003 Vendor=046d Product=1 Version=1\nN: Name=\"Mouse\"\nH: Handlers=event5 mouse0\nB: KEY=1f0000 0 0 0 0\n";
        let motion = DS.replace("DualSense Wireless Controller", "DualSense Wireless Controller Motion Sensors").replace("event20 js0", "event21 js1").replace("KEY=7fdb000000000000 0 0 0 0", "PROP=40");
        let second = DS.replace(":01", ":02").replace("event20 js0", "event30 js2");
        let twice = DS.replace("event20 js0", "event31 js3");
        let list = listed(&[mouse, DS, &motion, &second, &twice].join("\n"), "/dev/input");
        assert_eq!(list.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["/dev/input/event20", "/dev/input/event30"]);
        assert_eq!((list[0].name.as_str(), list[0].vendor.as_str()), ("DualSense Wireless Controller", "054c"));
    }

    /// Where both were once evened out, X and Y were swapped twice: here through both.
    #[cfg(unix)]
    #[test]
    fn the_left_face_button_is_the_left_one_on_every_controller() {
        // BTN_X is what an Xbox controller's X (on the left) sends, and a DualSense's triangle.
        let pad = |vendor: &str, name: &str| crate::pad_kind::Who::of_listed(&Connected { name: name.into(), vendor: vendor.into(), id: String::new() });
        let press = |who: &crate::pad_kind::Who, code| button_of(who.code(code)).and_then(plain);
        let (xbox, sony) = (pad("045e", "Xbox Wireless Controller"), pad("054c", "DualSense Wireless Controller"));
        assert_eq!([press(&xbox, 0x133), press(&xbox, 0x134)], [Some(Pad::Square), Some(Pad::Triangle)]);
        assert_eq!([press(&sony, 0x133), press(&sony, 0x134)], [Some(Pad::Triangle), Some(Pad::Square)]);
        for who in [&xbox, &sony] { assert_eq!(press(who, 0x130), Some(Pad::Confirm)); }
    }

    #[test]
    fn triggers_and_the_right_stick_are_found_on_either_layout() {
        let axes = |codes: &[u16], set: &[(u16, i32)]| {
            let mut a = Axes::new(codes.iter().map(|c| (*c, (0, 255))).collect());
            for (c, v) in set { a.set(*c, *v); }
            stands("x", 0, &a)
        };
        // An Xbox pad on a cable or a DualSense: the triggers on Z and RZ (no key for them on the first).
        let l = axes(&[0, 1, 2, 3, 4, 5], &[(2, 255), (5, 0), (3, 255)]);
        assert!(l.is(Button::L2) && !l.is(Button::R2) && l.right.0 > 0.99);
        // Z and RZ are the right stick on one without RX: resting in the middle is no trigger.
        let l = axes(&[0, 1, 2, 5, 9, 10], &[(2, 128), (5, 128), (9, 255)]);
        assert!(!l.is(Button::L2) && l.is(Button::R2) && l.right.0.abs() < 0.01);
        assert!(!axes(&[0, 1, 2, 3, 4, 5], &[]).in_use(), "nothing said yet is nothing pressed");
        // A finger resting on one: pressed past a third, let go only under a fifth.
        let all = [0, 1, 2, 3, 4, 5];
        assert!(!axes(&all, &[(2, 70)]).is(Button::L2) && axes(&all, &[(2, 100), (2, 70)]).is(Button::L2) && !axes(&all, &[(2, 100), (2, 40)]).is(Button::L2));
    }

    #[test]
    fn a_tap_a_hold_and_two_taps_are_told_apart() {
        let t0 = Instant::now();
        let hold = Duration::from_millis(600);
        // On its own, a tap is said as it's let go.
        let mut b = Tapped::default();
        assert_eq!(b.press(t0), None);
        assert_eq!(b.release(at(t0, 100), false), Some(Told::Tap));
        // Held: said at once, and nothing more when it's let go.
        b.press(at(t0, 1000));
        assert_eq!(b.due(at(t0, 1500), hold), None);
        assert_eq!(b.next(hold), Some(at(t0, 1600)));
        assert_eq!(b.due(at(t0, 1600), hold), Some(Told::Hold));
        assert_eq!((b.due(at(t0, 1700), hold), b.release(at(t0, 1800), true)), (None, None));
        // Where two mean something: the first waits, and the second is said as it goes down.
        b.press(at(t0, 3000));
        assert_eq!(b.release(at(t0, 3080), true), None);
        assert_eq!(b.press(at(t0, 3200)), Some(Told::Double));
        assert_eq!((b.release(at(t0, 3300), true), b.due(at(t0, 9000), hold)), (None, None), "and only once");
        // No second one came: a tap after all.
        b.press(at(t0, 10_000));
        b.release(at(t0, 10_080), true);
        assert_eq!(b.due(at(t0, 10_200), hold), None);
        assert_eq!(b.due(at(t0, 10_380), hold), Some(Told::Tap));
    }

    #[test]
    fn a_held_direction_gathers_speed_but_not_along_homes_row() {
        let ms = |p, n, e| pace(p, n, e).as_millis();
        assert_eq!([1, 7, 17, 400].map(|n| ms(Pad::Down, n, false)), [85, 55, 35, 35]);
        assert_eq!([1, 7, 17, 400].map(|n| ms(Pad::Down, n, true)), [85, 85, 85, 85]);
        assert!(!even(Pad::Down, PACE_LISTS) && even(Pad::Right, PACE_LISTS), "a value steps evenly, a list runs");
        assert!(even(Pad::Right, PACE_ROW) && !even(Pad::Right, PACE_GRID));
        assert_eq!(ms(Pad::R2, 400, false), 190, "a page at a time stays readable");
    }

    #[test]
    fn a_held_button_steps_waits_and_steps_on_until_let_go() {
        let t0 = Instant::now();
        let mut r = Repeats::default();
        assert_eq!(r.set(Pad::Down, true, t0), Some(false));
        assert_eq!(r.set(Pad::Down, true, at(t0, 200)), None);
        assert_eq!(r.next(), Some(at(t0, 380)));
        assert_eq!(r.set(Pad::Down, true, at(t0, 380)), Some(true));
        assert_eq!(r.set(Pad::Down, true, at(t0, 400)), None);
        assert_eq!(r.set(Pad::Down, false, at(t0, 410)), None);
        assert_eq!(r.next(), None);
        assert_eq!(r.set(Pad::Down, true, at(t0, 420)), Some(false), "a press again");
    }
}

#[cfg(all(test, unix))]
mod linux_tests {
    use super::*;

    /// A stand-in controller (/dev/uinput), gone when dropped.
    struct FakePad(RawFd);

    impl FakePad {
        fn new(vendor: u16, product: u16, name: &str, keys: &[u16], axes: &[(u16, i32, i32)]) -> Option<FakePad> {
            let fd = unsafe { libc::open(c"/dev/uinput".as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            if fd < 0 { return None; }
            let pad = FakePad(fd);
            let set = |req: u64, v: u16| unsafe { libc::ioctl(fd, req as _, v as libc::c_int) };
            for typ in [EV_KEY, EV_ABS] { set(0x4004_5564, typ); }
            for k in keys { set(0x4004_5565, *k); }
            for (a, ..) in axes { set(0x4004_5567, *a); }
            // struct uinput_user_dev: the name, the ids, then each axis's highest and lowest values.
            let mut dev = vec![0u8; 80 + 8 + 4 + 4 * 64 * 4];
            dev[..name.len()].copy_from_slice(name.as_bytes());
            for (i, v) in [3u16, vendor, product, 0x0110].into_iter().enumerate() { dev[80 + i * 2..82 + i * 2].copy_from_slice(&v.to_ne_bytes()); }
            for (a, lo, hi) in axes {
                let at = |table: usize| 92 + table * 256 + *a as usize * 4;
                dev[at(0)..at(0) + 4].copy_from_slice(&hi.to_ne_bytes());
                dev[at(1)..at(1) + 4].copy_from_slice(&lo.to_ne_bytes());
            }
            let wrote = unsafe { libc::write(fd, dev.as_ptr() as *const _, dev.len()) };
            (wrote == dev.len() as isize && unsafe { libc::ioctl(fd, 0x5501 as _) } == 0).then_some(pad)
        }

        fn send(&self, typ: u16, code: u16, value: i32) {
            for (t, c, v) in [(typ, code, value), (0, 0, 0)] {
                let mut ev = [0u8; 24];
                ev[16..18].copy_from_slice(&t.to_ne_bytes());
                ev[18..20].copy_from_slice(&c.to_ne_bytes());
                ev[20..24].copy_from_slice(&v.to_ne_bytes());
                unsafe { libc::write(self.0, ev.as_ptr() as *const _, 24) };
            }
            std::thread::sleep(Duration::from_millis(40));
        }

        fn tap(&self, code: u16) { self.send(EV_KEY, code, 1); self.send(EV_KEY, code, 0); }
    }

    impl Drop for FakePad {
        fn drop(&mut self) { unsafe { libc::ioctl(self.0, 0x5502 as _); libc::close(self.0); } }
    }

    /// By hand (`--ignored`): it plugs a stand-in Xbox pad into this PC. Grabbed before anything is
    /// pressed, so nothing else running here hears it.
    #[test]
    #[ignore = "adds a controller to this PC for a few seconds (/dev/uinput)"]
    fn an_xbox_pad_is_read_whole() {
        // As xpad reports a Series pad.
        let keys = [0x130, 0x131, 0x133, 0x134, 0x136, 0x137, 0x13a, 0x13b, 0x13c, 0x13d, 0x13e, 0xa7];
        let stick = |a| (a, -32768, 32767);
        let axes = [stick(0), stick(1), (2, 0, 1023), stick(3), stick(4), (5, 0, 1023), (16, -1, 1), (17, -1, 1)];
        let pad = FakePad::new(0x045e, 0x0b12, "SwarmPlay test pad (Xbox)", &keys, &axes).expect("/dev/uinput can't be written");
        std::thread::sleep(Duration::from_millis(1500));
        GRAB.store(true, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || run(move |p, _| { let _ = tx.send(p); }, || {}));
        std::thread::sleep(Duration::from_millis(700));
        let heard = || { std::thread::sleep(Duration::from_millis(60)); rx.try_iter().collect::<Vec<_>>() };
        for (code, what) in [(0x130, Pad::Confirm), (0x131, Pad::Back), (0x133, Pad::Square), (0x134, Pad::Triangle), (0x136, Pad::L1),
            (0x137, Pad::R1), (0x13a, Pad::Share), (0xa7, Pad::Share), (0x13b, Pad::Options), (0x13c, Pad::Ps)] {
            pad.tap(code);
            assert_eq!(heard(), [what], "{code:#x}");
        }
        for (axis, what) in [(2, Pad::L2), (5, Pad::R2)] {
            for v in [100, 500, 1023, 600, 0] { pad.send(EV_ABS, axis, v); }
            assert_eq!(heard(), [what], "one pull, one press");
        }
        for (axis, value, what) in [(17, -1, Pad::Up), (17, 1, Pad::Down), (16, -1, Pad::Left), (16, 1, Pad::Right), (1, -32768, Pad::Up), (0, 32767, Pad::Right)] {
            pad.send(EV_ABS, axis, value);
            pad.send(EV_ABS, axis, 0);
            assert_eq!(heard(), [what], "axis {axis} at {value}");
        }
        pad.send(EV_KEY, 0x13c, 1);
        std::thread::sleep(HOLD + Duration::from_millis(250));
        pad.send(EV_KEY, 0x13c, 0);
        assert_eq!(heard(), [Pad::PsHold], "the Xbox button held");
    }
}

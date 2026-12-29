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
    /// The PS / Guide button, let go before `HOLD`: the Control Center (or, in a game, the overlay).
    Ps,
    /// The PS / Guide button held for `HOLD`: Home.
    PsHold,
    /// Share / Create (Select on other pads), let go before `HOLD`: in a game, the Create menu.
    Share,
    /// Share / Create held for `HOLD`: a screenshot at once, as a console's.
    ShareHold,
}

/// How long the PS button is held to mean Home rather than the Control Center, as on a console.
const HOLD: Duration = Duration::from_millis(600);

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

fn map_button(code: u16) -> Option<Pad> {
    Some(match code {
        0x130 => Pad::Confirm,
        0x131 => Pad::Back,
        0x133 => Pad::Triangle,
        0x134 => Pad::Square,
        0x136 => Pad::L1,
        0x137 => Pad::R1,
        0x138 => Pad::L2,
        0x139 => Pad::R2,
        0x13a => Pad::Share,
        0x13b => Pad::Options,
        0x13c => Pad::Ps,
        0x220 => Pad::Up,
        0x221 => Pad::Down,
        0x222 => Pad::Left,
        0x223 => Pad::Right,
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

#[cfg(unix)]
struct Device {
    fd: RawFd,
    path: String,
    ranges: HashMap<u16, (i32, i32)>,
    axes: HashMap<u16, f32>,
    buttons: [bool; 4], // dpad buttons up/down/left/right
    /// Its family, and what its driver does its own way.
    who: crate::pad_kind::Who,
    grabbed: bool,
}

/// evdev nodes of gamepads (devices with a joystick handler and a south face button).
pub fn gamepad_paths() -> Vec<String> {
    let Ok(text) = std::fs::read_to_string("/proc/bus/input/devices") else { return Vec::new() };
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let (mut handlers, mut keys) = ("", "");
        for line in block.lines() {
            if let Some(h) = line.strip_prefix("H: Handlers=") {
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
        if bit(BTN_SOUTH) || bit(BTN_MODE) {
            if let Some(ev) = handlers.split_whitespace().find(|h| h.starts_with("event")) {
                out.push(format!("/dev/input/{ev}"));
            }
        }
    }
    out
}

/// Names of the connected controllers, for showing whether games will get one. Reads the same
/// device list as `gamepad_paths`, so it works even without permission to open the devices.
pub fn connected() -> Vec<String> {
    pads().into_iter().map(|(name, _)| name).collect()
}

/// Whether the first connected controller is a Sony one (DualShock, DualSense): PC games that
/// can tell show PlayStation buttons for it (src/pc_pads.rs).
pub fn sony_first() -> Option<bool> {
    pads().first().map(|(_, vendor)| vendor == "054c")
}

/// The connected controllers: name and USB vendor id (4 hex digits), one per name.
#[cfg(unix)]
fn pads() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string("/proc/bus/input/devices") else { return Vec::new() };
    let mut names: Vec<(String, String)> = Vec::new();
    for block in text.split("\n\n") {
        let (mut name, mut handlers, mut keys, mut vendor) = ("", "", "", "");
        for line in block.lines() {
            if let Some(i) = line.strip_prefix("I: ") {
                vendor = i.split_whitespace().find_map(|w| w.strip_prefix("Vendor=")).unwrap_or("");
            } else if let Some(n) = line.strip_prefix("N: Name=") {
                name = n.trim_matches('"');
            } else if let Some(h) = line.strip_prefix("H: Handlers=") {
                handlers = h;
            } else if let Some(k) = line.strip_prefix("B: KEY=") {
                keys = k;
            }
        }
        if keys.is_empty() || !handlers.split_whitespace().any(|h| h.starts_with("js")) {
            continue;
        }
        let words: Vec<u64> = keys.split_whitespace().filter_map(|w| u64::from_str_radix(w, 16).ok()).collect();
        let bit = |n: u16| {
            let (w, b) = ((n / 64) as usize, n % 64);
            words.len() > w && words[words.len() - 1 - w] >> b & 1 == 1
        };
        if (bit(BTN_SOUTH) || bit(BTN_MODE)) && !name.is_empty() && !names.iter().any(|(n, _)| n == name) {
            names.push((name.to_string(), vendor.to_ascii_lowercase()));
        }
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
fn open_device(path: &str) -> Option<Device> {
    let c = std::ffi::CString::new(path).ok()?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let mut ranges = HashMap::new();
    for axis in [0u16, 1, 2, 3, 4, 5, 9, 10, 16, 17] {
        if let Some(i) = abs_info(fd, axis) {
            ranges.insert(axis, (i.minimum, i.maximum));
        }
    }
    let mut who = crate::pad_kind::Who::of_node(path);
    who.find_triggers(&ranges);
    crate::log!("controller connected: {path} · {:?}", who.kind);
    Some(Device { who, fd, path: path.to_string(), ranges, axes: HashMap::new(), buttons: [false; 4], grabbed: false })
}

/// Spawns the input thread. `emit` receives presses (directions auto-repeat while held).
pub fn spawn(emit: impl Fn(Pad) + Send + 'static) {
    // Screenshot runs and tests: never the real controller (they'd read it, and the overlay would
    // grab it away from a game being played).
    if std::env::var_os("SWARMPLAY_NO_PAD").is_some() { return; }
    std::thread::Builder::new()
        .name("gamepad".into())
        .spawn(move || run(emit))
        .ok();
}

#[cfg(unix)]
fn run(emit: impl Fn(Pad)) {
    let mut devices: Vec<Device> = Vec::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    let mut held: HashMap<Pad, Instant> = HashMap::new(); // direction -> next repeat time
    let mut buf = [0u8; 24 * 64];
    // The PS button: when it went down, and whether holding it already meant Home.
    let mut ps_down: Option<Instant> = None;
    let mut ps_held = false;
    let mut share_down: Option<Instant> = None;
    let mut share_held = false;
    let mut scanned = false;
    loop {
        // The overlay opened or closed: grab or let go of every controller.
        let grab = GRAB.load(std::sync::atomic::Ordering::Relaxed);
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
            for p in gamepad_paths() {
                if !devices.iter().any(|d| d.path == p) {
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
        // Wait for input, or until the next key-repeat is due.
        let now = Instant::now();
        let timeout = held.values().map(|t| t.saturating_duration_since(now)).min().unwrap_or(Duration::from_millis(3000))
            // Soon enough to notice a PS (or Share) button held, and the overlay asking for the controller.
            .min(Duration::from_millis(150));
        let mut fds: Vec<libc::pollfd> = devices.iter().map(|d| libc::pollfd { fd: d.fd, events: libc::POLLIN, revents: 0 }).collect();
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout.as_millis().min(3000) as i32) };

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
                let code = if typ == EV_KEY { dev.who.code(code) } else { code };
                if typ == EV_KEY && value == 1 && map_button(code).is_some() { crate::pad_kind::in_hand(dev.who.kind); }
                match typ {
                    EV_KEY => match map_button(code) {
                        Some(p @ (Pad::Up | Pad::Down | Pad::Left | Pad::Right)) => {
                            dev.buttons[p as usize] = value != 0;
                        }
                        // PS: a tap is told apart from a hold when it's let go.
                        Some(Pad::Ps) if value == 1 => { ps_down = Some(Instant::now()); ps_held = false; }
                        Some(Pad::Ps) if value == 0 => {
                            if ps_down.take().is_some() && !ps_held { emit(Pad::Ps); }
                        }
                        // Share too: a tap is the Create menu, a hold a screenshot.
                        Some(Pad::Share) if value == 1 => { share_down = Some(Instant::now()); share_held = false; }
                        Some(Pad::Share) if value == 0 => {
                            if share_down.take().is_some() && !share_held { emit(Pad::Share); }
                        }
                        // The triggers: buttons on some, axes on others (Xbox ones), both on many.
                        Some(p @ (Pad::L2 | Pad::R2)) => if dev.who.trigger_button((p == Pad::R2) as usize, value != 0) { emit(p) },
                        Some(p) if value == 1 => emit(p),
                        _ => {}
                    },
                    EV_ABS if [2, 5, 9, 10].contains(&code) => if let Some(side) = dev.who.trigger_axis(code, value) {
                        crate::pad_kind::in_hand(dev.who.kind);
                        emit([Pad::L2, Pad::R2][side]);
                    },
                    EV_ABS if [0, 1, 16, 17].contains(&code) => {
                        let v = match dev.ranges.get(&code) {
                            Some(&(lo, hi)) if code < 16 => (value - lo) as f32 / (hi - lo) as f32 * 2.0 - 1.0,
                            _ => value.signum() as f32,
                        };
                        dev.axes.insert(code, v);
                    }
                    _ => {}
                }
            }
        }
        // Held long enough: Home, at once (without waiting for it to be let go).
        if ps_down.is_some_and(|t| t.elapsed() >= HOLD) && !ps_held {
            ps_held = true;
            emit(Pad::PsHold);
        }
        if share_down.is_some_and(|t| t.elapsed() >= HOLD) && !share_held {
            share_held = true;
            emit(Pad::ShareHold);
        }
        if !gone.is_empty() { crate::audio::play(crate::audio::Sound::PadOff); }
        for i in gone.into_iter().rev() {
            crate::log!("controller disconnected: {}", devices[i].path);
            unsafe { libc::close(devices[i].fd) };
            devices.remove(i);
            crate::pad_kind::connected(&devices.iter().map(|d| d.who.kind).collect::<Vec<_>>(), None);
        }

        // Combine d-pad (hat or buttons) and left stick into directions with auto-repeat.
        let mut dirs = [false; 4];
        for d in &mut devices {
            let ax = |c: u16| d.axes.get(&c).copied().unwrap_or(0.0);
            let own = [
                d.buttons[0] || ax(17) < -0.5 || ax(1) < -0.55,
                d.buttons[1] || ax(17) > 0.5 || ax(1) > 0.55,
                d.buttons[2] || ax(16) < -0.5 || ax(0) < -0.55,
                d.buttons[3] || ax(16) > 0.5 || ax(0) > 0.55,
            ];
            d.who.moved(own.contains(&true));
            for (all, own) in dirs.iter_mut().zip(own) { *all |= own; }
        }
        let now = Instant::now();
        for (i, p) in [Pad::Up, Pad::Down, Pad::Left, Pad::Right].into_iter().enumerate() {
            if !dirs[i] {
                held.remove(&p);
            } else if let Some(next) = held.get_mut(&p) {
                if now >= *next {
                    *next = now + Duration::from_millis(85);
                    emit(p);
                }
            } else {
                held.insert(p, now + Duration::from_millis(380));
                emit(p);
            }
        }
    }
}

/// The controllers gilrs sees (name, vendor id), kept by the input thread for `connected`.
#[cfg(windows)]
static PADS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

#[cfg(windows)]
fn pads() -> Vec<(String, String)> {
    PADS.lock().map(|p| p.clone()).unwrap_or_default()
}

/// Each wireless controller's battery (percent, plugged in), as gilrs last reported it.
#[cfg(windows)]
static BATTERIES: std::sync::Mutex<Vec<(u8, bool)>> = std::sync::Mutex::new(Vec::new());

/// For src/battery.rs: the controllers' batteries (wired ones and unknown levels left out).
#[cfg(windows)]
pub fn batteries() -> Vec<(u8, bool)> {
    BATTERIES.lock().map(|b| b.clone()).unwrap_or_default()
}

#[cfg(windows)]
use win::run;

#[cfg(windows)]
mod win {
    use super::{Pad, BATTERIES, HOLD, PADS};
    use gilrs::{Axis, Button, EventType, Gilrs};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    fn map_button(b: Button) -> Option<Pad> {
        Some(match b {
            Button::South => Pad::Confirm,
            Button::East => Pad::Back,
            Button::West => Pad::Square,
            Button::North => Pad::Triangle,
            Button::LeftTrigger => Pad::L1,
            Button::RightTrigger => Pad::R1,
            Button::LeftTrigger2 => Pad::L2,
            Button::RightTrigger2 => Pad::R2,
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
        let mut list: Vec<(String, String)> = Vec::new();
        for (_, pad) in gilrs.gamepads() {
            let vendor = pad.vendor_id().map(|v| format!("{v:04x}")).unwrap_or_default();
            if !list.iter().any(|(n, _)| n == pad.name()) { list.push((pad.name().to_string(), vendor)); }
        }
        if let Ok(mut pads) = PADS.lock() { *pads = list; }
        remember_batteries(gilrs);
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

    fn remember_batteries(gilrs: &Gilrs) {
        let list: Vec<(u8, bool)> = gilrs.gamepads().filter_map(|(_, pad)| battery(pad.power_info())).collect();
        if let Ok(mut b) = BATTERIES.lock() { *b = list; }
    }

    /// The same presses as the Linux reader: buttons when pressed, PS and Share told apart as a tap
    /// or a hold, directions from the d-pad or the left stick with auto-repeat.
    pub fn run(emit: impl Fn(Pad)) {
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
        let mut held: HashMap<Pad, Instant> = HashMap::new();
        let (mut ps_was, mut ps_down, mut ps_held) = (false, None::<Instant>, false);
        let (mut share_was, mut share_down, mut share_held) = (false, None::<Instant>, false);
        loop {
            // Wait for input, or until the next key-repeat (or a look at the Guide button) is due.
            let now = Instant::now();
            let timeout = held.values().map(|t| t.saturating_duration_since(now)).min().unwrap_or(Duration::from_millis(30)).min(Duration::from_millis(30));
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
                        crate::pad_kind::in_hand(kind_of(&gilrs.gamepad(event.id)));
                        if let Some(p) = map_button(b) { emit(p) }
                    }
                    _ => {}
                }
                next = gilrs.next_event();
            }
            if batteries_read.elapsed() > Duration::from_secs(30) {
                batteries_read = Instant::now();
                remember_batteries(&gilrs);
            }
            let pads: Vec<_> = gilrs.gamepads().map(|(_, p)| p).collect();
            let pressed = |b: Button| pads.iter().any(|p| p.is_pressed(b));

            // PS / Guide: a tap is told apart from a hold when it's let go; held long enough, Home at once.
            let xbox_guide = guide.as_mut().is_some_and(Guide::down);
            if xbox_guide && !ps_was { crate::pad_kind::in_hand(Some(crate::pad_kind::Kind::Xbox)); }
            let ps = pressed(Button::Mode) || xbox_guide;
            if ps && !ps_was { ps_down = Some(Instant::now()); ps_held = false; }
            if !ps && ps_was && ps_down.take().is_some() && !ps_held { emit(Pad::Ps); }
            ps_was = ps;
            if ps_down.is_some_and(|t| t.elapsed() >= HOLD) && !ps_held { ps_held = true; emit(Pad::PsHold); }
            // Share / Create (Select, View): a tap is the Create menu, a hold a screenshot.
            let share = pressed(Button::Select);
            if share && !share_was { share_down = Some(Instant::now()); share_held = false; }
            if !share && share_was && share_down.take().is_some() && !share_held { emit(Pad::Share); }
            share_was = share;
            if share_down.is_some_and(|t| t.elapsed() >= HOLD) && !share_held { share_held = true; emit(Pad::ShareHold); }

            // The d-pad (buttons, or a hat some pads report as axes) and the left stick (gilrs: up is +).
            let mut dirs = [false; 4];
            for p in &pads {
                let ax = |a: Axis| p.value(a);
                let own = [
                    p.is_pressed(Button::DPadUp) || ax(Axis::DPadY) > 0.5 || ax(Axis::LeftStickY) > 0.55,
                    p.is_pressed(Button::DPadDown) || ax(Axis::DPadY) < -0.5 || ax(Axis::LeftStickY) < -0.55,
                    p.is_pressed(Button::DPadLeft) || ax(Axis::DPadX) < -0.5 || ax(Axis::LeftStickX) < -0.55,
                    p.is_pressed(Button::DPadRight) || ax(Axis::DPadX) > 0.5 || ax(Axis::LeftStickX) > 0.55,
                ];
                let any = own.contains(&true);
                if moving.insert(p.id(), any) != Some(any) && any { crate::pad_kind::in_hand(kind_of(p)); }
                for (all, own) in dirs.iter_mut().zip(own) { *all |= own; }
            }
            let now = Instant::now();
            for (i, p) in [Pad::Up, Pad::Down, Pad::Left, Pad::Right].into_iter().enumerate() {
                if !dirs[i] {
                    held.remove(&p);
                } else if let Some(next) = held.get_mut(&p) {
                    if now >= *next { *next = now + Duration::from_millis(85); emit(p); }
                } else {
                    held.insert(p, now + Duration::from_millis(380));
                    emit(p);
                }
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
            // PS, Share and the d-pad are tap/hold or repeat, read from the state instead.
            for b in [Button::Mode, Button::Select, Button::DPadUp, Button::DPadLeft] { assert_eq!(map_button(b), None); }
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
        std::thread::spawn(move || run(move |p| { let _ = tx.send(p); }));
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

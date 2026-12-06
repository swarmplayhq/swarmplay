//! Controller input straight from evdev (/dev/input/event*). No udev/SDL dependency.
//! Works for DualSense, DualShock 4, Xbox and most pads with the standard Linux mapping,
//! and keeps working while a game has focus (needed for the PS button toggle).
//! Windows reads no controller yet (docs/WINDOWS.md, phase 2): `spawn` starts nothing there.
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
    grabbed: bool,
}

/// evdev nodes of gamepads (devices with a joystick handler and a south face button).
fn gamepad_paths() -> Vec<String> {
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
    for axis in [0u16, 1, 16, 17] {
        if let Some(i) = abs_info(fd, axis) {
            ranges.insert(axis, (i.minimum, i.maximum));
        }
    }
    crate::log!("controller connected: {path}");
    Some(Device { fd, path: path.to_string(), ranges, axes: HashMap::new(), buttons: [false; 4], grabbed: false })
}

/// Spawns the input thread. `emit` receives presses (directions auto-repeat while held).
pub fn spawn(emit: impl Fn(Pad) + Send + 'static) {
    // Screenshot runs and tests: never the real controller (they'd read it, and the overlay would
    // grab it away from a game being played).
    if std::env::var_os("SWARMPLAY_NO_PAD").is_some() { return; }
    #[cfg(not(unix))]
    { let _ = emit; }
    #[cfg(unix)]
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
                        Some(p) if value == 1 => emit(p),
                        _ => {}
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
        }

        // Combine d-pad (hat or buttons) and left stick into directions with auto-repeat.
        let mut dirs = [false; 4];
        for d in &devices {
            let ax = |c: u16| d.axes.get(&c).copied().unwrap_or(0.0);
            dirs[0] |= d.buttons[0] || ax(17) < -0.5 || ax(1) < -0.55;
            dirs[1] |= d.buttons[1] || ax(17) > 0.5 || ax(1) > 0.55;
            dirs[2] |= d.buttons[2] || ax(16) < -0.5 || ax(0) < -0.55;
            dirs[3] |= d.buttons[3] || ax(16) > 0.5 || ax(0) > 0.55;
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

//! Vibration: a slight touch in the hand as the highlight moves, when something's chosen, at the end
//! of a list and when something can't be done (Settings → Controllers; off unless turned on), and
//! the test of a controller's motors.
//!
//! What's felt goes by what's heard: src/audio.rs tells `feel` each sound asked for, and it's only
//! felt inside `during`, which wraps a press from the controller on SwarmPlay's own screens. So
//! music, notifications, the keyboard and anything over a game never shake it.
//!
//! The motors are driven by a thread of their own (evdev's force feedback, by hand as
//! src/gamepad.rs reads): a Bluetooth controller can take its time to answer. Each touch is handed
//! to the controller once and taken back when nothing has been felt for a while, so a game finds
//! all its slots free. Linux only: on Windows `available` says no, and its rows aren't shown.

use crate::audio::Sound;
use std::cell::Cell;
use std::sync::mpsc::Sender;
use std::sync::Mutex;

/// What's felt, the slightest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Touch {
    /// The highlight moved.
    Tick,
    /// Something chosen, or a switch turned.
    Press,
    /// The end of a list.
    End,
    /// Can't be done: two knocks.
    Refused,
    /// Settings' test: both motors, long enough to tell.
    Test,
}

/// A touch as the motors get it: how strong (the heavy motor, the light one), for how long and
/// after how long, in milliseconds, and how many times.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Shape { heavy: u16, light: u16, ms: u16, wait: u16, times: i32 }

impl Touch {
    #[cfg_attr(not(unix), allow(dead_code))]
    fn shape(self) -> Shape {
        match self {
            Touch::Tick => Shape { heavy: 0, light: 0x4000, ms: 18, wait: 0, times: 1 },
            Touch::Press => Shape { heavy: 0x4800, light: 0x5800, ms: 32, wait: 0, times: 1 },
            Touch::End => Shape { heavy: 0x5800, light: 0, ms: 45, wait: 0, times: 1 },
            Touch::Refused => Shape { heavy: 0x6800, light: 0x3000, ms: 50, wait: 50, times: 2 },
            Touch::Test => Shape { heavy: 0xc000, light: 0xc000, ms: 700, wait: 0, times: 1 },
        }
    }
}

/// What a sound is in the hand (None: only heard).
fn touch_of(s: Sound) -> Option<Touch> {
    Some(match s {
        Sound::Move | Sound::Tile | Sound::Tab | Sound::Slider | Sound::Key | Sound::Erase | Sound::Back | Sound::Close => Touch::Tick,
        Sound::Select | Sound::Open | Sound::Menu | Sound::ToggleOn | Sound::ToggleOff | Sound::Profile | Sound::Launch => Touch::Press,
        Sound::Boundary => Touch::End,
        Sound::Error | Sound::Warning => Touch::Refused,
        _ => return None,
    })
}

thread_local! {
    /// Inside `during`: the strongest touch asked for so far.
    static PRESS: Cell<Option<Option<Touch>>> = const { Cell::new(None) };
}

/// A press from the controller (`on`: vibration is on and SwarmPlay's own screen has it): what it
/// sets off is felt as one touch, the one that says the most.
pub fn during<R>(on: bool, f: impl FnOnce() -> R) -> R {
    let (r, touch) = gather(on, f);
    if let Some(t) = touch {
        if crate::audio::recording() { crate::log!("felt: {t:?}"); }
        send(Msg::Play(t, None));
    }
    r
}

fn gather<R>(on: bool, f: impl FnOnce() -> R) -> (R, Option<Touch>) {
    PRESS.set(on.then_some(None));
    let r = f();
    (r, PRESS.take().flatten())
}

/// A sound was asked for (src/audio.rs), whether the sounds are on or off.
pub fn feel(s: Sound) {
    if let (Some(so_far), Some(t)) = (PRESS.get(), touch_of(s)) { PRESS.set(Some(so_far.max(Some(t)))); }
}

/// Settings' test, whether vibration is on or not: this controller (its event node), or every one.
pub fn try_out(which: Option<&str>) {
    send(Msg::Play(Touch::Test, which.map(String::from)));
}

/// Vibration just turned on: how a choice feels.
pub fn show() {
    send(Msg::Play(Touch::Press, None));
}

/// The controllers that can vibrate (their event nodes), as src/gamepad.rs opens and closes them.
static ABLE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether this controller can vibrate, or any of them.
pub fn available(which: Option<&str>) -> bool {
    ABLE.lock().is_ok_and(|a| which.map_or(!a.is_empty(), |w| a.iter().any(|p| p == w)))
}

#[cfg_attr(not(unix), allow(dead_code))]
enum Msg {
    Play(Touch, Option<String>),
    #[cfg(unix)]
    Add(String, motors::Motors),
    Gone(String),
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);

fn send(m: Msg) {
    #[cfg(unix)]
    if let Ok(mut tx) = TX.lock() {
        // The thread is there from the first controller on.
        if tx.is_none() && matches!(m, Msg::Add(..)) {
            let (to, from) = std::sync::mpsc::channel();
            if std::thread::Builder::new().name("haptics".into()).spawn(move || motors::run(from)).is_ok() { *tx = Some(to); }
        }
        if let Some(tx) = tx.as_ref() { let _ = tx.send(m); }
    }
    #[cfg(not(unix))]
    let _ = (m, &TX);
}

/// A controller was opened for reading and writing: its motors, if it has any. (The descriptor is
/// copied: closing it stays the caller's.)
#[cfg(unix)]
pub fn add(path: &str, fd: std::os::fd::RawFd) {
    if let Some(m) = motors::Motors::of(fd) { added(path, m); }
}

/// A stand-in controller's (src/gamepad.rs `stand_in`): what it would feel is written to `file`.
#[cfg(unix)]
pub fn add_stand_in(path: &str, file: std::path::PathBuf) {
    if file.exists() { added(path, motors::Motors::Written(file)); }
}

#[cfg(unix)]
fn added(path: &str, m: motors::Motors) {
    if let Ok(mut a) = ABLE.lock() { a.push(path.to_string()); }
    send(Msg::Add(path.to_string(), m));
}

/// It's gone.
#[cfg(unix)]
pub fn gone(path: &str) {
    if let Ok(mut a) = ABLE.lock() { a.retain(|p| p != path); }
    send(Msg::Gone(path.to_string()));
}

#[cfg(unix)]
mod motors {
    use super::{Msg, Shape, Touch};
    use crate::sys::libc;
    use std::collections::HashMap;
    use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd};
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    /// Nothing felt for this long: the touches are taken back from the controller.
    const IDLE: Duration = Duration::from_secs(4);
    /// Two ticks closer than this would run into one buzz (a direction held).
    const TICK_GAP: Duration = Duration::from_millis(70);

    const EV_FF: u16 = 0x15;
    const FF_RUMBLE: u16 = 0x50;

    /// struct ff_effect (linux/input.h), with the rumble in its union (which holds a pointer: 32
    /// bytes, aligned as one, on the 64-bit systems SwarmPlay is built for).
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Effect {
        kind: u16,
        id: i16,
        direction: u16,
        trigger: [u16; 2],
        /// How long it lasts, and the wait before it.
        replay: [u16; 2],
        rumble: Union,
    }

    #[repr(C, align(8))]
    #[derive(Clone, Copy, Default)]
    struct Union { strong: u16, weak: u16, rest: [u16; 14] }

    const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
        dir << 30 | (size as u64) << 16 | (b'E' as u64) << 8 | nr
    }

    pub enum Motors {
        Real(OwnedFd),
        /// A stand-in's: written down.
        Written(std::path::PathBuf),
    }

    impl Motors {
        /// The motors behind an open event node, if it can rumble.
        pub fn of(fd: RawFd) -> Option<Motors> {
            let mut bits = [0u8; 16];
            // EVIOCGBIT(EV_FF, 16)
            let r = unsafe { libc::ioctl(fd, ioc(2, 0x20 + EV_FF as u64, bits.len()) as _, bits.as_mut_ptr()) };
            if r <= 0 || bits[FF_RUMBLE as usize / 8] >> (FF_RUMBLE % 8) & 1 == 0 { return None; }
            // The same open file: a grab (src/gamepad.rs) holds for both.
            unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned().ok().map(Motors::Real)
        }

        /// Hand it a touch, to be played by the number that comes back.
        fn upload(&self, s: Shape) -> Option<i16> {
            let Motors::Real(fd) = self else { return Some(0) };
            let mut e = Effect { kind: FF_RUMBLE, id: -1, replay: [s.ms, s.wait], ..Default::default() };
            (e.rumble.strong, e.rumble.weak) = (s.heavy, s.light);
            // EVIOCSFF
            let r = unsafe { libc::ioctl(fd.as_raw_fd(), ioc(1, 0x80, std::mem::size_of::<Effect>()) as _, &mut e as *mut Effect) };
            (r >= 0).then_some(e.id)
        }

        fn play(&self, t: Touch, id: i16) {
            let fd = match self {
                Motors::Real(fd) => fd,
                Motors::Written(file) => {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(file) { let _ = writeln!(f, "{t:?}"); }
                    return;
                }
            };
            // struct input_event: the time (left to the kernel), then type, code, value.
            let mut ev = [0u8; 24];
            ev[16..18].copy_from_slice(&EV_FF.to_ne_bytes());
            ev[18..20].copy_from_slice(&(id as u16).to_ne_bytes());
            ev[20..24].copy_from_slice(&t.shape().times.to_ne_bytes());
            unsafe { libc::write(fd.as_raw_fd(), ev.as_ptr() as *const _, ev.len()) };
        }

        fn erase(&self, id: i16) {
            // EVIOCRMFF (it stops first, if it's playing).
            if let Motors::Real(fd) = self { unsafe { libc::ioctl(fd.as_raw_fd(), ioc(1, 0x81, 4) as _, id as libc::c_int) }; }
        }
    }

    struct Pad { path: String, motors: Motors, held: HashMap<Touch, i16> }

    impl Pad {
        fn play(&mut self, t: Touch) {
            let id = match self.held.get(&t) {
                Some(id) => *id,
                None => {
                    let Some(id) = self.motors.upload(t.shape()) else { return };
                    self.held.insert(t, id);
                    id
                }
            };
            self.motors.play(t, id);
        }

        fn let_go(&mut self) {
            for (_, id) in self.held.drain() { self.motors.erase(id); }
        }
    }

    pub fn run(from: Receiver<Msg>) {
        let mut pads: Vec<Pad> = Vec::new();
        let mut ticked: Option<Instant> = None;
        loop {
            // Waits without waking up while there's nothing to take back.
            let next = if pads.iter().any(|p| !p.held.is_empty()) { from.recv_timeout(IDLE) } else { from.recv().map_err(|_| RecvTimeoutError::Disconnected) };
            match next {
                Ok(Msg::Add(path, motors)) => pads.push(Pad { path, motors, held: HashMap::new() }),
                Ok(Msg::Gone(path)) => pads.retain(|p| p.path != path),
                Ok(Msg::Play(t, which)) => {
                    if t == Touch::Tick {
                        if ticked.is_some_and(|at| at.elapsed() < TICK_GAP) { continue; }
                        ticked = Some(Instant::now());
                    }
                    for p in pads.iter_mut().filter(|p| which.as_ref().is_none_or(|w| *w == p.path)) { p.play(t); }
                }
                Err(RecvTimeoutError::Timeout) => pads.iter_mut().for_each(Pad::let_go),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn an_effect_is_laid_out_as_the_kernel_reads_it() {
            assert_eq!(std::mem::size_of::<Effect>(), 48);
            assert_eq!(std::mem::offset_of!(Effect, replay), 10);
            assert_eq!(std::mem::offset_of!(Effect, rumble), 16);
            assert_eq!(ioc(1, 0x80, 48), 0x4030_4580, "EVIOCSFF");
            assert_eq!(ioc(1, 0x81, 4), 0x4004_4581, "EVIOCRMFF");
        }

        /// The real kernel, through a virtual device (`/dev/uinput`): `cargo test … -- --ignored
        /// a_real_device`. It says it's a plain joystick, without a controller's buttons, so nothing
        /// on the PC (a SwarmPlay open there too) takes it for one.
        #[test]
        #[ignore = "needs /dev/uinput"]
        fn a_real_device_gets_each_touch_once_plays_it_and_gives_it_back() {
            use std::os::fd::FromRawFd;
            let open = |p: &str| {
                let c = std::ffi::CString::new(p).unwrap();
                let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
                assert!(fd >= 0, "{p}: {}", std::io::Error::last_os_error());
                unsafe { OwnedFd::from_raw_fd(fd) }
            };
            let ui = open("/dev/uinput");
            let u = ui.as_raw_fd();
            let ctl = |nr: u64, dir: u64, size: usize, arg: libc::c_ulong| {
                let r = unsafe { libc::ioctl(u, (dir << 30 | (size as u64) << 16 | (b'U' as u64) << 8 | nr) as _, arg) };
                assert!(r >= 0, "uinput ioctl {nr}: {}", std::io::Error::last_os_error());
            };
            for ev in [1, 3, EV_FF as libc::c_ulong] { ctl(100, 1, 4, ev); }   // UI_SET_EVBIT: keys, axes, force feedback
            for k in 0x120..0x12c { ctl(101, 1, 4, k); }                       // UI_SET_KEYBIT: a joystick's twelve
            for a in [0, 1, 2, 5] { ctl(103, 1, 4, a); }                       // UI_SET_ABSBIT: two sticks
            ctl(107, 1, 4, FF_RUMBLE as libc::c_ulong);                        // UI_SET_FFBIT
            // struct uinput_user_dev, written whole.
            let mut dev = vec![0u8; 80 + 8 + 4 + 64 * 4 * 4];
            dev[..25].copy_from_slice(b"SwarmPlay vibration test\0");
            dev[80] = 0x06;                                                    // BUS_VIRTUAL
            dev[88] = 16;                                                      // ff_effects_max
            for a in [0, 1, 2, 5] { dev[92 + a * 4..96 + a * 4].copy_from_slice(&255i32.to_ne_bytes()); }
            assert_eq!(unsafe { libc::write(u, dev.as_ptr() as *const _, dev.len()) }, dev.len() as isize);
            ctl(1, 0, 0, 0);                                                   // UI_DEV_CREATE
            // Its event node, once udev let this user open it.
            let node = (0..50).find_map(|_| {
                std::thread::sleep(Duration::from_millis(100));
                let list = std::fs::read_to_string("/proc/bus/input/devices").ok()?;
                let block = list.split("\n\n").find(|b| b.contains("SwarmPlay vibration test"))?.to_string();
                let ev = block.split_whitespace().find(|w| w.trim_start_matches("Handlers=").starts_with("event"))?.trim_start_matches("Handlers=").to_string();
                let c = std::ffi::CString::new(format!("/dev/input/{ev}")).unwrap();
                (unsafe { libc::access(c.as_ptr(), libc::R_OK | libc::W_OK) } == 0).then(|| format!("/dev/input/{ev}"))
            }).expect("its event node opens");
            // The device's side: uploads and erasures answered, everything written down.
            let (tx, seen) = std::sync::mpsc::channel::<(u16, u16, i32, Option<Effect>)>();
            std::thread::spawn(move || {
                let _keep = ui;
                #[repr(C)]
                struct Upload { request: u32, result: i32, effect: Effect, old: Effect }
                let mut ev = [0u8; 24];
                while unsafe { libc::read(u, ev.as_mut_ptr() as *mut _, 24) } == 24 {
                    let (kind, code) = (u16::from_ne_bytes([ev[16], ev[17]]), u16::from_ne_bytes([ev[18], ev[19]]));
                    let value = i32::from_ne_bytes(ev[20..24].try_into().unwrap());
                    let mut told = None;
                    if kind == 0x0101 && code == 1 {
                        let mut up = Upload { request: value as u32, result: 0, effect: Effect::default(), old: Effect::default() };
                        let size = std::mem::size_of::<Upload>() as u64;
                        unsafe {
                            libc::ioctl(u, (3u64 << 30 | size << 16 | (b'U' as u64) << 8 | 200) as _, &mut up);
                            told = Some(up.effect);
                            libc::ioctl(u, (1u64 << 30 | size << 16 | (b'U' as u64) << 8 | 201) as _, &mut up);
                        }
                    } else if kind == 0x0101 && code == 2 {
                        let mut er = [value as u32, 0, 0];
                        unsafe {
                            libc::ioctl(u, (3u64 << 30 | 12 << 16 | (b'U' as u64) << 8 | 202) as _, er.as_mut_ptr());
                            libc::ioctl(u, (1u64 << 30 | 12 << 16 | (b'U' as u64) << 8 | 203) as _, er.as_mut_ptr());
                        }
                    }
                    if tx.send((kind, code, value, told)).is_err() { return; }
                }
            });
            let pad = open(&node);
            let motors = Motors::of(pad.as_raw_fd()).expect("it can rumble");
            let mut pad = Pad { path: node, motors, held: HashMap::new() };
            pad.play(Touch::Press);
            pad.play(Touch::Press);
            pad.play(Touch::Refused);
            pad.let_go();
            std::thread::sleep(Duration::from_millis(300));
            let seen: Vec<_> = seen.try_iter().collect();
            let uploads: Vec<&Effect> = seen.iter().filter_map(|s| s.3.as_ref()).collect();
            assert_eq!(uploads.len(), 2, "each touch is handed over once");
            let s = Touch::Press.shape();
            assert_eq!((uploads[0].kind, uploads[0].rumble.strong, uploads[0].rumble.weak, uploads[0].replay), (FF_RUMBLE, s.heavy, s.light, [s.ms, s.wait]));
            let plays: Vec<i32> = seen.iter().filter(|s| s.0 == EV_FF && s.2 > 0).map(|s| s.2).collect();
            assert_eq!(plays, [1, 1, 2], "twice pressed, then two knocks");
            assert_eq!(seen.iter().filter(|s| s.0 == 0x0101 && s.1 == 2).count(), 2, "and both are taken back");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_is_felt_once_as_the_most_it_says() {
        let felt = |on: bool, sounds: &[Sound]| gather(on, || sounds.iter().for_each(|s| feel(*s))).1;
        assert_eq!(felt(true, &[Sound::Move]), Some(Touch::Tick));
        assert_eq!(felt(true, &[Sound::Select, Sound::Move, Sound::Open]), Some(Touch::Press));
        assert_eq!(felt(true, &[Sound::Select, Sound::Error]), Some(Touch::Refused));
        assert_eq!(felt(true, &[Sound::Notify, Sound::Complete]), None, "news isn't a touch");
        assert_eq!(felt(false, &[Sound::Select, Sound::Error]), None, "off, or a game has the controller");
    }

    #[test]
    fn what_no_press_from_the_controller_set_off_is_never_felt() {
        feel(Sound::Error);
        assert_eq!(gather(true, || ()).1, None, "a sound from before isn't kept for the next press");
        assert_eq!(PRESS.get(), None);
    }

    #[test]
    fn navigation_is_a_short_slight_touch() {
        for t in [Touch::Tick, Touch::Press, Touch::End, Touch::Refused] {
            let s = t.shape();
            assert!(s.ms <= 50 && s.heavy.max(s.light) < 0x7000, "{t:?}");
        }
    }
}

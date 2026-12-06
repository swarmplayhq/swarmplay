//! The system's sounds, synthesized and played through ALSA (PipeWire/PulseAudio via their ALSA
//! plugin). libasound is loaded at runtime, so there is no build dependency; without it the
//! launcher is simply silent. The device is opened only while something plays.
//!
//! Made in the spirit of a console's: every move, press, panel and message has its own short,
//! soft, glassy sound with a little room around it, in stereo (a key or a card on the left is
//! heard a little to the left); quick repeats come in slightly different takes, so a held d-pad
//! doesn't sound like a machine; and calm music plays under Home and the setup (src/music.rs).
//! Everything is synthesized here: no recordings.

use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub use crate::music::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// Up and down a list, along buttons: a soft glassy tick.
    Move,
    /// Along Home's row of games: rounder and lower than a list's tick.
    Tile,
    /// L1 / R1: another tab.
    Tab,
    Select,
    Back,
    /// A panel coming up (the Control Center, a menu, the overlay over a game).
    Open,
    /// One going away.
    Close,
    /// A move that can't go further (the end of a list or a row): a muted bump.
    Boundary,
    /// A switch turned on / off.
    ToggleOn,
    ToggleOff,
    /// A volume or a level changed: its pitch follows the value (`play_step`, 0–10).
    Slider,
    /// The on-screen keyboard: a key, and the one that rubs out.
    Key,
    Erase,
    Error,
    /// A card asking first (delete, restart): attentive, not alarming.
    Warning,
    /// A notification showing.
    Notify,
    /// Something finished (a download, an installation).
    Complete,
    /// A screenshot taken.
    Shutter,
    /// A game starting.
    Launch,
    /// SwarmPlay's start screen: a warm swell.
    Start,
    /// The first-run setup done ("All set"): longer and more open than Start.
    Welcome,
    /// The start-up logo coming together (src/intro.rs): air rising into a low chord, then
    /// bells as the last dot lands.
    Boot,
    /// Shutting down or restarting: the start's chord going down.
    PowerOff,
    /// A controller connected / disconnected.
    PadOn,
    PadOff,
    /// Someone picked on the start screen ("who's playing?").
    Profile,
}

impl Sound {
    /// Every sound, in the enum's order (the cache is indexed by `as usize`).
    pub const ALL: [Sound; 26] = [
        Sound::Move, Sound::Tile, Sound::Tab, Sound::Select, Sound::Back, Sound::Open, Sound::Close,
        Sound::Boundary, Sound::ToggleOn, Sound::ToggleOff, Sound::Slider, Sound::Key, Sound::Erase,
        Sound::Error, Sound::Warning, Sound::Notify, Sound::Complete, Sound::Shutter, Sound::Launch,
        Sound::Start, Sound::Welcome, Sound::Boot, Sound::PowerOff, Sound::PadOn, Sound::PadOff,
        Sound::Profile,
    ];

    /// How many takes it has: the quick ones a few (taken in turn), Slider one per step.
    pub fn takes(self) -> usize {
        match self {
            Sound::Move | Sound::Tile | Sound::Key => 3,
            Sound::Slider => STEPS,
            _ => 1,
        }
    }
}

/// Slider's steps: 0–10, as the volume bars.
pub const STEPS: usize = 11;

/// What the audio thread is asked for.
enum Msg {
    /// A sound, its take (None: the next in turn), its level and where (-1 left … 1 right).
    Play(Sound, Option<usize>, f32, f32),
    /// The music changed (MUSIC): look again.
    Wake,
}

static TX: OnceLock<Sender<Msg>> = OnceLock::new();
/// The system sounds' level (an f32's bits); 0 is off.
static LEVEL: AtomicU32 = AtomicU32::new(0x3f4c_cccd); // 0.8
/// The overlay is up over a game: a little quieter, not to fight the game's own sound.
static OVER_GAME: AtomicBool = AtomicBool::new(false);
const OVER_GAME_GAIN: f32 = 0.7;
/// The window is hidden (SwarmPlay in the background, src/background.rs): no system sounds, unless
/// the in-game overlay is up over a game (OVER_GAME), which still sounds as it does in a game.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// The music wanted: 0 none, else a Theme's number.
static MUSIC: AtomicU8 = AtomicU8::new(0);
/// Every sound asked for, heard or not (App::act tells a move that did nothing by it).
static ASKED: AtomicU32 = AtomicU32::new(0);

/// The volume Settings shows, 0 (off) to 10.
pub const MAX_VOLUME: u8 = 10;

/// A volume (0–10) as a level: 7 is about the old Medium, 10 a little over the old High.
pub fn volume_gain(v: u8) -> f32 {
    if v == 0 { 0.0 } else { (v.min(MAX_VOLUME) as f32 / MAX_VOLUME as f32).powf(0.9) * 1.1 }
}

pub fn set_volume(v: u8) {
    LEVEL.store(volume_gain(v).to_bits(), Ordering::Relaxed);
}

pub fn set_over_game(on: bool) {
    OVER_GAME.store(on, Ordering::Relaxed);
}

pub fn set_hidden(on: bool) {
    HIDDEN.store(on, Ordering::Relaxed);
}

/// Whether a system sound is heard now: never while hidden in the background, except over a game.
fn audible(hidden: bool, over_game: bool) -> bool {
    !hidden || over_game
}

/// The music to play now (None: let it fade out). Asking again for the one playing does nothing.
pub fn set_music(theme: Option<Theme>) {
    let n = theme.map_or(0, |t| t as u8 + 1);
    if MUSIC.swap(n, Ordering::Relaxed) != n {
        if let Some(tx) = TX.get() { let _ = tx.send(Msg::Wake); }
    }
}

/// How many sounds have been asked for so far.
pub fn asked() -> u32 {
    ASKED.load(Ordering::Relaxed)
}

fn send(s: Sound, take: Option<usize>, pan: f32) {
    ASKED.fetch_add(1, Ordering::Relaxed);
    let mut gain = f32::from_bits(LEVEL.load(Ordering::Relaxed));
    if gain <= 0.0 { return; }
    let over_game = OVER_GAME.load(Ordering::Relaxed);
    if !audible(HIDDEN.load(Ordering::Relaxed), over_game) { return; }
    if over_game { gain *= OVER_GAME_GAIN; }
    if let Some(tx) = TX.get() {
        let _ = tx.send(Msg::Play(s, take, gain, pan.clamp(-1.0, 1.0)));
    }
}

pub fn play(s: Sound) {
    send(s, None, 0.0);
}

/// Heard from where it is on screen: -1 the left edge, 1 the right.
pub fn play_at(s: Sound, pan: f32) {
    send(s, None, pan);
}

/// Slider at a step (0–10): the higher the value, the higher the note.
pub fn play_step(s: Sound, step: usize) {
    send(s, Some(step.min(s.takes() - 1)), 0.0);
}

/// Where the `i`th of `n` things across the screen is heard: never quite at an edge.
pub fn pan_of(i: usize, n: usize) -> f32 {
    if n < 2 { return 0.0; }
    (i.min(n - 1) as f32 / (n - 1) as f32 * 2.0 - 1.0) * 0.6
}

pub(crate) const RATE: u32 = 48_000;
pub(crate) const SR: f32 = RATE as f32;

type Open = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type SetParams = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type WriteI = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long;
type Recover = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type Drain = unsafe extern "C" fn(*mut c_void) -> c_int;
type Close = unsafe extern "C" fn(*mut c_void) -> c_int;

/// Where the sound goes: ALSA on Linux, the default device through WASAPI on Windows. Both open
/// the device only while something plays, and `write` blocks until it has room (that paces the
/// audio thread).
#[cfg(unix)]
type Output = Alsa;
#[cfg(windows)]
type Output = wasapi::Wasapi;

#[cfg_attr(windows, allow(dead_code))]
struct Alsa {
    _lib: libloading::Library,
    open: Open,
    set_params: SetParams,
    writei: WriteI,
    recover: Recover,
    drain: Drain,
    close: Close,
}

#[cfg_attr(windows, allow(dead_code))]
impl Alsa {
    const MISSING: &str = "libasound not available";

    fn load() -> Option<Alsa> {
        unsafe {
            let lib = libloading::Library::new("libasound.so.2").ok()?;
            Some(Alsa {
                open: *lib.get(b"snd_pcm_open\0").ok()?,
                set_params: *lib.get(b"snd_pcm_set_params\0").ok()?,
                writei: *lib.get(b"snd_pcm_writei\0").ok()?,
                recover: *lib.get(b"snd_pcm_recover\0").ok()?,
                drain: *lib.get(b"snd_pcm_drain\0").ok()?,
                close: *lib.get(b"snd_pcm_close\0").ok()?,
                _lib: lib,
            })
        }
    }

    fn open_pcm(&self) -> Option<*mut c_void> {
        let mut pcm: *mut c_void = std::ptr::null_mut();
        unsafe {
            if (self.open)(&mut pcm, c"default".as_ptr(), 0, 0) < 0 {
                return None;
            }
            // S16_LE = 2, RW_INTERLEAVED = 3, stereo, 48 kHz, 25 ms latency.
            if (self.set_params)(pcm, 2, 3, 2, RATE, 1, 25_000) < 0 {
                (self.close)(pcm);
                return None;
            }
        }
        Some(pcm)
    }

    /// Interleaved stereo frames.
    fn write(&self, pcm: *mut c_void, samples: &[i16]) {
        let mut off = 0usize;
        while off < samples.len() {
            let frames = (samples.len() - off) / 2;
            let n = unsafe { (self.writei)(pcm, samples[off..].as_ptr() as *const c_void, frames as c_ulong) };
            if n < 0 {
                if unsafe { (self.recover)(pcm, n as c_int, 1) } < 0 {
                    return;
                }
            } else {
                off += n as usize * 2;
            }
        }
    }

    /// Let what's queued play out, then let go of the device.
    fn close_pcm(&self, pcm: *mut c_void) {
        unsafe { (self.drain)(pcm); (self.close)(pcm); }
    }
}

/// The default output device through WASAPI (cpal), fed the same 48 kHz stereo blocks ALSA gets.
/// The device's own format (often 44.1 or 48 kHz, more channels, floats) is met here: resampled
/// linearly, the two channels on its first two, the others silent.
#[cfg(windows)]
mod wasapi {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    pub struct Wasapi {
        /// The stream playing and the queue it plays from; one at a time, on the audio thread.
        open: RefCell<Option<(cpal::Stream, Arc<Queue>)>>,
    }

    /// What `open_pcm` hands back: the stream lives in `Wasapi`, so this only says it's open.
    const OPEN: *mut c_void = 1 as *mut c_void;

    /// Blocks queued for the device at most: 5 × 5 ms, ALSA's 25 ms.
    const QUEUED: usize = 5;

    /// How long `write` waits for room before deciding the device is gone (it takes a block
    /// every 5 ms while it plays).
    const GIVE_UP: Duration = Duration::from_millis(200);

    impl Wasapi {
        pub const MISSING: &str = "no sound device";

        pub fn load() -> Option<Wasapi> {
            cpal::default_host().default_output_device()?;
            Some(Wasapi { open: RefCell::new(None) })
        }

        pub fn open_pcm(&self) -> Option<*mut c_void> {
            let open = Self::start()?;
            *self.open.borrow_mut() = Some(open);
            Some(OPEN)
        }

        /// The current default device, as it is now (a headset plugged in since is used), playing.
        fn start() -> Option<(cpal::Stream, Arc<Queue>)> {
            let device = cpal::default_host().default_output_device()?;
            let supported = device.default_output_config().ok()?;
            let (format, config) = (supported.sample_format(), supported.config());
            let queue = Arc::new(Queue::new(QUEUED));
            let mut feed = Feed::new(queue.clone(), config.sample_rate, config.channels as usize);
            // The device unplugged or switched: the stream stops for good; `write` notices.
            let failing = queue.clone();
            let error = move |e| { crate::log!("audio: {e}"); failing.fail(); };
            let stream = match format {
                cpal::SampleFormat::F32 => device.build_output_stream(config, move |out: &mut [f32], _: &_| feed.fill(out, |s| s as f32 / 32768.0), error, None),
                cpal::SampleFormat::I16 => device.build_output_stream(config, move |out: &mut [i16], _: &_| feed.fill(out, |s| s), error, None),
                other => { crate::log!("audio: the device wants {other:?} samples, sounds disabled"); return None; }
            }.map_err(|e| crate::log!("audio: {e}")).ok()?;
            stream.play().ok()?;
            Some((stream, queue))
        }

        /// Interleaved stereo frames at 48 kHz. Waits for room, as ALSA's does.
        pub fn write(&self, _pcm: *mut c_void, samples: &[i16]) {
            deliver(&mut self.open.borrow_mut(), samples, Self::start, GIVE_UP);
        }

        pub fn close_pcm(&self, _pcm: *mut c_void) {
            self.open.borrow_mut().take();
        }
    }

    /// One block to the device, the audio thread always paced by it: queued once there's room; a
    /// device that stopped taking blocks (unplugged, the default switched) let go and the default
    /// one opened again; and while there's none to open, a pause of `pause`, as the loop pauses when
    /// opening fails. Without the pauses the mixing loop spun at full speed, silent.
    fn deliver<S>(open: &mut Option<(S, Arc<Queue>)>, samples: &[i16], start: impl FnOnce() -> Option<(S, Arc<Queue>)>, pause: Duration) {
        if open.is_none() { *open = start(); }
        let Some((_, queue)) = open.as_ref() else { std::thread::sleep(pause); return };
        if !queue.push(samples.to_vec(), pause) {
            crate::log!("audio: the device stopped playing; it's opened again for the next sound");
            *open = None;
            std::thread::sleep(pause);
        }
    }

    /// The blocks between the audio thread and the device's callback.
    struct Queue {
        blocks: Mutex<VecDeque<Vec<i16>>>,
        room: Condvar,
        max: usize,
        failed: AtomicBool,
    }

    impl Queue {
        fn new(max: usize) -> Queue {
            Queue { blocks: Mutex::new(VecDeque::new()), room: Condvar::new(), max, failed: AtomicBool::new(false) }
        }

        /// Queue `block` once there's room. False: the device failed, or took nothing for `give_up`.
        fn push(&self, block: Vec<i16>, give_up: Duration) -> bool {
            let deadline = Instant::now() + give_up;
            let Ok(mut blocks) = self.blocks.lock() else { return false };
            while blocks.len() >= self.max {
                let now = Instant::now();
                if self.failed.load(Ordering::Relaxed) || now >= deadline { return false; }
                blocks = match self.room.wait_timeout(blocks, deadline - now) { Ok((b, _)) => b, Err(_) => return false };
            }
            if self.failed.load(Ordering::Relaxed) { return false; }
            blocks.push_back(block);
            true
        }

        /// The next block for the device, if one came; makes room for the audio thread.
        fn pop(&self) -> Option<Vec<i16>> {
            let block = self.blocks.lock().ok()?.pop_front();
            if block.is_some() { self.room.notify_one(); }
            block
        }

        fn fail(&self) {
            self.failed.store(true, Ordering::Relaxed);
            // Taken under the lock, so a `push` between its check and its wait still hears it.
            let _held = self.blocks.lock();
            self.room.notify_all();
        }
    }

    /// The device's side: blocks from the queue, played at the device's rate and channels.
    struct Feed {
        queue: Arc<Queue>,
        frames: VecDeque<[i16; 2]>,
        /// How far one device frame moves through ours (48 kHz / the device's rate), and where it is.
        step: f64,
        pos: f64,
        channels: usize,
    }

    impl Feed {
        fn new(queue: Arc<Queue>, rate: u32, channels: usize) -> Feed {
            Feed { queue, frames: VecDeque::new(), step: super::RATE as f64 / rate.max(1) as f64, pos: 0.0, channels: channels.max(1) }
        }

        fn fill<T: Copy + Default>(&mut self, out: &mut [T], convert: impl Fn(i16) -> T) {
            for frame in out.chunks_mut(self.channels) {
                // Enough of ours for this frame and the next one (to blend between); silence when
                // nothing came in time.
                while self.frames.len() < self.pos as usize + 2 {
                    let Some(block) = self.queue.pop() else { break };
                    self.frames.extend(block.chunks_exact(2).map(|s| [s[0], s[1]]));
                }
                let i = self.pos as usize;
                let (a, b) = (self.frames.get(i).copied(), self.frames.get(i + 1).copied());
                let t = self.pos.fract() as f32;
                let mix = |c: usize| match (a, b) {
                    (Some(a), Some(b)) => (a[c] as f32 + (b[c] as f32 - a[c] as f32) * t) as i16,
                    (Some(a), None) => a[c],
                    _ => 0,
                };
                for (c, sample) in frame.iter_mut().enumerate() {
                    // Ours on the first two; a single-channel device gets the left.
                    *sample = if c < 2 { convert(mix(if self.channels == 1 { 0 } else { c })) } else { T::default() };
                }
                if a.is_some() { self.pos += self.step; }
                let used = (self.pos as usize).min(self.frames.len());
                self.frames.drain(..used);
                self.pos -= used as f64;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn blocks_play_through_at_the_devices_rate_and_channels() {
            let queue = Arc::new(Queue::new(4));
            // 48 kHz in, 24 kHz out: every other frame; four channels: ours on the first two.
            let mut feed = Feed::new(queue.clone(), 24_000, 4);
            assert!(queue.push((0..8).flat_map(|i| [i * 100, -i * 100]).collect(), GIVE_UP));
            let mut out = vec![0i16; 4 * 3];
            feed.fill(&mut out, |s| s);
            assert_eq!(out, [0, 0, 0, 0, 200, -200, 0, 0, 400, -400, 0, 0]);
        }

        #[test]
        fn nothing_queued_is_silence() {
            let mut feed = Feed::new(Arc::new(Queue::new(1)), 48_000, 2);
            let mut out = vec![7f32; 6];
            feed.fill(&mut out, |s| s as f32);
            assert_eq!(out, [0.0; 6]);
        }

        #[test]
        fn after_a_device_fails_writes_stay_paced_and_the_default_device_is_opened_again() {
            let pause = Duration::from_millis(30);
            let failed = Arc::new(Queue::new(QUEUED));
            failed.fail();
            let mut open = Some(((), failed));
            // The stream failed: let go, and the write still takes its time (no spinning).
            let started = Instant::now();
            deliver(&mut open, &[1, 1], || panic!("not opened again in the same write"), pause);
            assert!(open.is_none() && started.elapsed() >= pause);
            // No device to open: every write pauses, and asks again next time.
            for _ in 0..3 {
                let started = Instant::now();
                deliver(&mut open, &[2, 2], || None, pause);
                assert!(open.is_none() && started.elapsed() >= pause, "paced while there's no device");
            }
            // A device again: opened, and the block goes to it.
            let fresh = Arc::new(Queue::new(QUEUED));
            deliver(&mut open, &[3, 3], || Some(((), fresh.clone())), pause);
            assert!(open.is_some());
            assert_eq!(fresh.pop(), Some(vec![3, 3]));
        }

        #[test]
        fn a_full_queue_waits_for_room_and_gives_up_on_a_device_that_stopped() {
            let queue = Arc::new(Queue::new(1));
            assert!(queue.push(vec![1, 1], GIVE_UP));
            // Nobody takes it: given up after the wait, not stuck.
            let started = Instant::now();
            assert!(!queue.push(vec![2, 2], Duration::from_millis(30)));
            assert!(started.elapsed() >= Duration::from_millis(30) && started.elapsed() < Duration::from_secs(2));
            // The device takes one a moment later: the wait ends with room.
            let device = { let q = queue.clone(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(20)); q.pop() }) };
            assert!(queue.push(vec![3, 3], Duration::from_secs(5)));
            assert_eq!(device.join().unwrap(), Some(vec![1, 1]));
            // The stream failed: a waiting write gives up at once, and so does the next.
            let failer = { let q = queue.clone(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(20)); q.fail() }) };
            let started = Instant::now();
            assert!(!queue.push(vec![4, 4], Duration::from_secs(5)));
            assert!(started.elapsed() < Duration::from_secs(2), "the failure ends the wait");
            failer.join().unwrap();
            assert!(!queue.push(vec![5, 5], Duration::from_secs(5)));
        }
    }
}

// ---------------------------------------------------------------- synthesis

/// A sine gliding from f1 to f2 (exponentially, over `glide` s), with a linear attack and an
/// exponential fade of time constant `tau`, starting at `t0` s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn partial(out: &mut Vec<f32>, t0: f32, f1: f32, f2: f32, glide: f32, attack: f32, tau: f32, amp: f32) {
    let start = (t0 * SR) as usize;
    let len = ((attack + tau * 9.0) * SR) as usize;
    if out.len() < start + len { out.resize(start + len, 0.0); }
    let glide = glide.max(0.002);
    let mut phase = 0.0f32;
    for i in 0..len {
        let t = i as f32 / SR;
        let f = if t < glide { f1 * (f2 / f1).powf(t / glide) } else { f2 };
        phase = (phase + f / SR).fract();
        let env = if t < attack { t / attack } else { (-(t - attack) / tau).exp() };
        out[start + i] += (phase * std::f32::consts::TAU).sin() * env * amp;
    }
}

/// Two-operator FM: a note `f` whose brightness (the modulator at `ratio`×f, `index` deep)
/// fades faster (`bright` s) than the note itself (`tau`). Ratio 4 sounds like a marimba's bar,
/// 2 like a soft plastic key, odd ratios (3.5, 2.76) like glass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fm(out: &mut Vec<f32>, t0: f32, f: f32, ratio: f32, index: f32, bright: f32, attack: f32, tau: f32, amp: f32) {
    let start = (t0 * SR) as usize;
    let len = ((attack + tau * 9.0) * SR) as usize;
    if out.len() < start + len { out.resize(start + len, 0.0); }
    let (mut pc, mut pm) = (0.0f32, 0.0f32);
    let tau_inv = 1.0 / tau;
    let bright_inv = 1.0 / bright.max(1e-4);
    for i in 0..len {
        let t = i as f32 / SR;
        pm = (pm + f * ratio / SR).fract();
        pc = (pc + f / SR).fract();
        let depth = index * (-t * bright_inv).exp();
        let m = (pm * std::f32::consts::TAU).sin() * depth;
        let env = if t < attack { t / attack } else { (-(t - attack) * tau_inv).exp() };
        out[start + i] += (pc * std::f32::consts::TAU + m).sin() * env * amp;
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Filter { High, Band, Low }

/// A breath of filtered noise (the tick in a click, the air in a swell): the filter's cutoff
/// glides f1 → f2 over `len` s; a linear attack, then an exponential fade to silence.
#[allow(clippy::too_many_arguments)]
pub(crate) fn noise(out: &mut Vec<f32>, t0: f32, len: f32, amp: f32, kind: Filter, f1: f32, f2: f32, attack: f32, seed: u32) {
    let start = (t0 * SR) as usize;
    let n = (len * SR) as usize;
    if out.len() < start + n { out.resize(start + n, 0.0); }
    let mut x = seed | 1;
    let (mut x1, mut x2, mut y1, mut y2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut c = [0.0f32; 5];
    for i in 0..n {
        let t = i as f32 / SR;
        if i % 32 == 0 {
            // RBJ biquad, recomputed as the cutoff moves.
            let f = f1 * (f2 / f1).powf(t / len);
            let q = if matches!(kind, Filter::Band) { 1.4 } else { 0.707 };
            let w = std::f32::consts::TAU * f.min(SR * 0.45) / SR;
            let (sn, cs) = w.sin_cos();
            let alpha = sn / (2.0 * q);
            let (b0, b1, b2) = match kind {
                Filter::High => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0),
                Filter::Low => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0),
                Filter::Band => (alpha, 0.0, -alpha),
            };
            let a0 = 1.0 + alpha;
            c = [b0 / a0, b1 / a0, b2 / a0, -2.0 * cs / a0, (1.0 - alpha) / a0];
        }
        x ^= x << 13; x ^= x >> 17; x ^= x << 5;
        let w = (x as f32 / u32::MAX as f32) * 2.0 - 1.0;
        let y = c[0] * w + c[1] * x1 + c[2] * x2 - c[3] * y1 - c[4] * y2;
        (x2, x1, y2, y1) = (x1, w, y1, y);
        let env = if t < attack { t / attack } else { 0.0001f32.powf((t - attack) / (len - attack).max(1e-4)) };
        out[start + i] += y * env * amp;
    }
}

/// A small bell: its note and two overtones fading faster.
pub(crate) fn bell(out: &mut Vec<f32>, t: f32, f: f32, amp: f32, tau: f32) {
    partial(out, t, f, f, 0.0, 0.0015, tau, amp);
    partial(out, t, f * 2.0, f * 2.0, 0.0, 0.0015, tau * 0.45, amp * 0.28);
    partial(out, t, f * 3.01, f * 3.01, 0.0, 0.0015, tau * 0.22, amp * 0.1);
}

/// A marimba-like bar: warm, wooden at the strike.
fn bar(out: &mut Vec<f32>, t: f32, f: f32, amp: f32, tau: f32) {
    fm(out, t, f, 4.0, 1.6, 0.012, 0.001, tau, amp);
    partial(out, t, f * 2.0, f * 2.0, 0.0, 0.001, tau * 0.3, amp * 0.12);
}

/// A slow, soft note: two detuned voices swelling in (for the start's and the end's chords).
fn swell(out: &mut Vec<f32>, t: f32, f: f32, attack: f32, tau: f32, amp: f32) {
    partial(out, t, f * 0.9985, f * 0.9985, 0.0, attack, tau, amp);
    partial(out, t, f * 1.0015, f * 1.0015, 0.0, attack, tau, amp);
}

/// The room around a sound, in stereo: Freeverb's combs and all-passes, the right side's a little
/// longer than the left's (so it opens out), mixed in at `wet`, ringing out over about `secs`.
pub(crate) fn room(dry: &[f32], wet: f32, secs: f32) -> Vec<[f32; 2]> {
    let n = dry.len() + (secs * SR) as usize;
    let mut out: Vec<[f32; 2]> = (0..n).map(|i| { let x = dry.get(i).copied().unwrap_or(0.0); [x, x] }).collect();
    for (ch, spread) in [(0usize, 0usize), (1, 23)] {
        let acc = reverb(dry, n, secs, spread);
        for (o, r) in out.iter_mut().zip(&acc) { o[ch] += r * wet * 0.35; }
    }
    out
}

/// One side of the room: four damped combs, then two all-passes.
pub(crate) fn reverb(dry: &[f32], n: usize, secs: f32, spread: usize) -> Vec<f32> {
    let scale = SR / 44_100.0;
    let mut acc = vec![0.0f32; n];
    for d in [1116usize, 1188, 1277, 1356] {
        let d = ((d + spread) as f32 * scale) as usize;
        // Down 60 dB over `secs`.
        let g = 10f32.powf(-3.0 * d as f32 / SR / secs.max(0.05));
        let mut line = vec![0.0f32; d];
        let (mut k, mut lp) = (0usize, 0.0f32);
        for (i, a) in acc.iter_mut().enumerate() {
            let x = dry.get(i).copied().unwrap_or(0.0);
            let y = line[k];
            lp = y * 0.7 + lp * 0.3;
            line[k] = x + lp * g;
            *a += y;
            k += 1;
            if k == d { k = 0; }
        }
    }
    for d in [556usize, 441] {
        let d = ((d + spread) as f32 * scale) as usize;
        let mut line = vec![0.0f32; d];
        let mut k = 0usize;
        for v in acc.iter_mut() {
            let b = line[k];
            line[k] = *v + b * 0.5;
            *v = b - *v * 0.5;
            k += 1;
            if k == d { k = 0; }
        }
    }
    acc
}

/// What's left once it's inaudible goes; the very end fades, so nothing clicks.
fn finish(mut v: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    // Inaudible: 50 dB under its loudest.
    let floor = v.iter().fold(0.0f32, |m, x| m.max(x[0].abs()).max(x[1].abs())) * 0.003;
    let end = v.iter().rposition(|x| x[0].abs() > floor || x[1].abs() > floor).map_or(0, |i| i + 1);
    v.truncate(end);
    let fade = (0.006 * SR) as usize;
    let n = v.len();
    for i in 0..fade.min(n) {
        let k = i as f32 / fade as f32;
        v[n - 1 - i][0] *= k;
        v[n - 1 - i][1] *= k;
    }
    v
}

/// One take of a sound, at full level (the mixer turns it down to the system sounds' level).
pub fn render(s: Sound, take: usize) -> Vec<[f32; 2]> {
    let mut b = Vec::new();
    // Takes of a quick sound differ by a hair of pitch, as a real key never sounds twice alike.
    let p = [1.0f32, 1.028, 0.974][take % 3];
    let (wet, secs) = match s {
        Sound::Move => {
            fm(&mut b, 0.0, 2050.0 * p, 2.0, 1.1, 0.004, 0.0006, 0.011, 0.12);
            partial(&mut b, 0.0, 4300.0 * p, 4100.0 * p, 0.01, 0.0006, 0.004, 0.025);
            noise(&mut b, 0.0, 0.006, 0.02, Filter::High, 3800.0, 3800.0, 0.0005, 7 + take as u32);
            (0.15, 0.45)
        }
        Sound::Tile => {
            fm(&mut b, 0.0, 1175.0 * p, 3.0, 1.8, 0.006, 0.001, 0.026, 0.14);
            partial(&mut b, 0.0, 2350.0 * p, 2350.0 * p, 0.0, 0.001, 0.009, 0.03);
            noise(&mut b, 0.0, 0.008, 0.018, Filter::Band, 2400.0, 2400.0, 0.0005, 13 + take as u32);
            (0.2, 0.6)
        }
        Sound::Tab => {
            fm(&mut b, 0.0, 1480.0, 2.0, 1.0, 0.005, 0.0008, 0.016, 0.12);
            fm(&mut b, 0.035, 1975.0, 2.0, 1.0, 0.005, 0.0008, 0.014, 0.08);
            noise(&mut b, 0.0, 0.008, 0.018, Filter::Band, 2600.0, 2600.0, 0.0005, 11);
            (0.18, 0.5)
        }
        Sound::Select => {
            bar(&mut b, 0.0, 1568.0, 0.11, 0.07);
            partial(&mut b, 0.0, 1046.0, 1568.0, 0.028, 0.002, 0.06, 0.08);
            partial(&mut b, 0.012, 3136.0, 3136.0, 0.0, 0.002, 0.03, 0.03);
            partial(&mut b, 0.0, 523.0, 784.0, 0.028, 0.002, 0.035, 0.04);
            (0.26, 0.9)
        }
        Sound::Back => {
            partial(&mut b, 0.0, 1318.0, 880.0, 0.04, 0.002, 0.05, 0.12);
            fm(&mut b, 0.0, 880.0, 2.0, 0.7, 0.01, 0.002, 0.04, 0.05);
            partial(&mut b, 0.0, 2637.0, 1760.0, 0.04, 0.002, 0.02, 0.025);
            (0.2, 0.7)
        }
        Sound::Open => {
            noise(&mut b, 0.0, 0.28, 0.045, Filter::Band, 600.0, 3200.0, 0.14, 23);
            partial(&mut b, 0.04, 784.0, 1175.0, 0.18, 0.06, 0.12, 0.08);
            partial(&mut b, 0.1, 1175.0, 1760.0, 0.16, 0.05, 0.08, 0.035);
            bar(&mut b, 0.17, 2349.0, 0.03, 0.12);
            (0.34, 1.0)
        }
        Sound::Close => {
            noise(&mut b, 0.0, 0.22, 0.04, Filter::Band, 2800.0, 700.0, 0.02, 29);
            partial(&mut b, 0.0, 1175.0, 784.0, 0.15, 0.01, 0.07, 0.07);
            partial(&mut b, 0.02, 2349.0, 1568.0, 0.12, 0.01, 0.03, 0.02);
            (0.28, 0.8)
        }
        Sound::Boundary => {
            fm(&mut b, 0.0, 196.0, 1.0, 1.4, 0.012, 0.001, 0.032, 0.13);
            partial(&mut b, 0.0, 392.0, 330.0, 0.02, 0.001, 0.012, 0.035);
            noise(&mut b, 0.0, 0.016, 0.035, Filter::Low, 500.0, 300.0, 0.0008, 17);
            (0.1, 0.3)
        }
        Sound::ToggleOn | Sound::ToggleOff => {
            let (a, z) = if s == Sound::ToggleOn { (1760.0, 2349.0) } else { (2349.0, 1760.0) };
            fm(&mut b, 0.0, a, 2.0, 1.0, 0.005, 0.0008, 0.018, 0.1);
            fm(&mut b, 0.05, z, 2.0, 1.0, 0.005, 0.0008, 0.022, 0.1);
            (0.16, 0.5)
        }
        Sound::Slider => {
            // An octave from 0 to 10.
            let f = 880.0 * 2f32.powf(take as f32 / (STEPS - 1) as f32);
            fm(&mut b, 0.0, f, 2.0, 0.9, 0.004, 0.0008, 0.014, 0.11);
            partial(&mut b, 0.0, f * 2.0, f * 2.0, 0.0, 0.0008, 0.005, 0.02);
            (0.12, 0.4)
        }
        Sound::Key => {
            fm(&mut b, 0.0, 1400.0 * p, 1.5, 2.2, 0.003, 0.0006, 0.009, 0.1);
            noise(&mut b, 0.0, 0.007, 0.03, Filter::Band, 3200.0, 3200.0, 0.0004, 19 + take as u32);
            (0.1, 0.3)
        }
        Sound::Erase => {
            partial(&mut b, 0.0, 1200.0, 760.0, 0.025, 0.0008, 0.016, 0.09);
            noise(&mut b, 0.0, 0.03, 0.025, Filter::Band, 2600.0, 1200.0, 0.002, 21);
            (0.1, 0.3)
        }
        Sound::Error => {
            fm(&mut b, 0.0, 294.0, 2.0, 1.2, 0.03, 0.002, 0.07, 0.14);
            partial(&mut b, 0.0, 588.0, 560.0, 0.05, 0.002, 0.02, 0.04);
            fm(&mut b, 0.13, 262.0, 2.0, 1.2, 0.03, 0.002, 0.08, 0.13);
            partial(&mut b, 0.13, 524.0, 500.0, 0.05, 0.002, 0.02, 0.035);
            (0.2, 0.7)
        }
        Sound::Warning => {
            bar(&mut b, 0.0, 698.5, 0.11, 0.18);
            bar(&mut b, 0.12, 523.3, 0.1, 0.26);
            partial(&mut b, 0.12, 1046.5, 1046.5, 0.0, 0.01, 0.15, 0.02);
            (0.3, 1.0)
        }
        Sound::Notify => {
            fm(&mut b, 0.0, 1046.5, 4.0, 1.5, 0.02, 0.0015, 0.2, 0.09);
            fm(&mut b, 0.09, 1568.0, 4.0, 1.5, 0.02, 0.0015, 0.3, 0.085);
            bell(&mut b, 0.09, 3136.0, 0.014, 0.3);
            (0.3, 1.2)
        }
        Sound::Complete => {
            for (i, f) in [1046.5f32, 1318.5, 1568.0].into_iter().enumerate() {
                bar(&mut b, i as f32 * 0.075, f, 0.075, 0.2);
            }
            bell(&mut b, 0.225, 2093.0, 0.035, 0.45);
            (0.32, 1.4)
        }
        Sound::Shutter => {
            noise(&mut b, 0.0, 0.03, 0.16, Filter::Band, 3200.0, 3200.0, 0.0005, 31);
            noise(&mut b, 0.07, 0.045, 0.12, Filter::Band, 2400.0, 2400.0, 0.0005, 37);
            partial(&mut b, 0.07, 1200.0, 900.0, 0.03, 0.001, 0.012, 0.05);
            (0.14, 0.4)
        }
        Sound::Launch => {
            noise(&mut b, 0.0, 0.55, 0.05, Filter::Low, 400.0, 5000.0, 0.38, 41);
            partial(&mut b, 0.2, 110.0, 110.0, 0.0, 0.2, 0.5, 0.06);
            for (i, f) in [440.0f32, 554.4, 659.3].into_iter().enumerate() {
                partial(&mut b, 0.25 + i as f32 * 0.05, f, f * 2.0, 0.3, 0.12, 0.35, 0.055);
            }
            bell(&mut b, 0.55, 1760.0, 0.045, 0.5);
            bell(&mut b, 0.62, 2637.0, 0.02, 0.5);
            (0.38, 1.7)
        }
        Sound::Start => {
            for (i, f) in [220.0f32, 329.6, 440.0, 554.4, 659.3].into_iter().enumerate() {
                swell(&mut b, i as f32 * 0.06, f, 0.5, 0.5, 0.045);
            }
            bell(&mut b, 0.35, 1760.0, 0.03, 0.6);
            bell(&mut b, 0.5, 2637.0, 0.022, 0.6);
            (0.4, 2.2)
        }
        Sound::Welcome => {
            // An open chord (D, A, D, F#, A, E) rising one voice after another, then three high
            // bells: the end of the setup, wider than Start.
            for (i, f) in [146.8f32, 220.0, 293.7, 370.0, 440.0, 659.3].into_iter().enumerate() {
                swell(&mut b, i as f32 * 0.08, f, 0.5, 0.43, 0.04);
            }
            bell(&mut b, 0.55, 1760.0, 0.028, 0.6);
            bell(&mut b, 0.75, 2349.3, 0.022, 0.6);
            bell(&mut b, 0.95, 2960.0, 0.016, 0.6);
            (0.45, 2.1)
        }
        Sound::Boot => {
            // Air swelling as the small dots swarm in, an A chord (A, E, A, C#, E) opening voice
            // by voice under the arrow's columns, three bells as the last dot lands (~0.85 s).
            noise(&mut b, 0.0, 1.1, 0.025, Filter::Low, 250.0, 3500.0, 0.75, 53);
            for (i, f) in [110.0f32, 164.8, 220.0, 277.2, 329.6].into_iter().enumerate() {
                swell(&mut b, 0.15 + i as f32 * 0.11, f, 0.35, 0.3, 0.04);
            }
            bell(&mut b, 0.85, 1318.5, 0.026, 0.55);
            bell(&mut b, 1.0, 1975.5, 0.02, 0.55);
            bell(&mut b, 1.15, 2637.0, 0.014, 0.6);
            (0.45, 1.8)
        }
        Sound::PowerOff => {
            // Start's chord, top voice first, going down to rest.
            bell(&mut b, 0.0, 1318.5, 0.02, 0.5);
            for (i, f) in [659.3f32, 554.4, 440.0, 329.6, 220.0].into_iter().enumerate() {
                swell(&mut b, 0.08 + i as f32 * 0.09, f, 0.08, 0.32, 0.042);
            }
            noise(&mut b, 0.0, 0.8, 0.018, Filter::Low, 3000.0, 250.0, 0.05, 59);
            (0.45, 2.0)
        }
        Sound::PadOn | Sound::PadOff => {
            let (a, z) = if s == Sound::PadOn { (880.0, 1318.5) } else { (1318.5, 880.0) };
            bar(&mut b, 0.0, a, 0.09, 0.12);
            bar(&mut b, 0.08, z, 0.09, 0.18);
            (0.28, 1.0)
        }
        Sound::Profile => {
            // D, F#, A, D going up, over the D chord swelling in: someone arrived.
            for (i, f) in [146.8f32, 220.0, 293.7, 370.0].into_iter().enumerate() {
                swell(&mut b, i as f32 * 0.05, f, 0.25, 0.45, 0.035);
            }
            for (i, f) in [1174.7f32, 1480.0, 1760.0, 2349.3].into_iter().enumerate() {
                bar(&mut b, 0.05 + i as f32 * 0.07, f, 0.05, 0.25);
            }
            (0.42, 1.9)
        }
    };
    // A console's menus stay quiet next to its games.
    finish(room(&b, wet, secs)).into_iter().map(|[l, r]| [l * HEADROOM, r * HEADROOM]).collect()
}

/// All sounds turned down together.
const HEADROOM: f32 = 0.5;

// ---------------------------------------------------------------- mixing

/// A sound playing: which take, how far in, how loud on each side.
#[derive(Clone, Copy, Debug)]
struct Voice {
    s: usize,
    take: usize,
    pos: usize,
    gain: [f32; 2],
}

const MAX_VOICES: usize = 10;
/// 5 ms at a time: a new sound starts within a block (plus the device's 25 ms).
const BLOCK: usize = 240;

/// Each side's level for a place across (equal power: as loud wherever it is).
fn pan_gains(pan: f32) -> [f32; 2] {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    [a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2]
}

/// Loud moments rounded off instead of clipped: untouched up to 0.6, then a soft knee to 1.
fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.6 { x } else { x.signum() * (0.6 + 0.4 * ((a - 0.6) / 0.4).tanh()) }
}

type Cache = Vec<Vec<Vec<[f32; 2]>>>;

/// Every voice's next block added into `out` (cleared first); finished voices go.
fn mix(voices: &mut Vec<Voice>, cache: &Cache, out: &mut [[f32; 2]]) {
    out.iter_mut().for_each(|x| *x = [0.0, 0.0]);
    for v in voices.iter_mut() {
        let src = &cache[v.s][v.take];
        let n = out.len().min(src.len().saturating_sub(v.pos));
        for (o, x) in out[..n].iter_mut().zip(&src[v.pos..v.pos + n]) {
            o[0] += x[0] * v.gain[0];
            o[1] += x[1] * v.gain[1];
        }
        v.pos += n;
    }
    voices.retain(|v| v.pos < cache[v.s][v.take].len());
}

/// Ticks closer together than this are one (a held d-pad repeating faster than a sound).
const TICK_GAP: Duration = Duration::from_millis(30);
/// A bump at an edge held against repeats every so often, not on every repeat.
const BUMP_GAP: Duration = Duration::from_millis(160);

/// The audio thread's own record of what's playing.
struct Player {
    voices: Vec<Voice>,
    last: [Option<Instant>; Sound::ALL.len()],
    turn: [usize; Sound::ALL.len()],
}

impl Player {
    fn new() -> Player {
        Player { voices: Vec::new(), last: [None; Sound::ALL.len()], turn: [0; Sound::ALL.len()] }
    }

    /// A sound asked for: a voice, unless it's a tick right on another's heels.
    fn start(&mut self, s: Sound, take: Option<usize>, gain: f32, pan: f32) {
        let gap = match s {
            Sound::Move | Sound::Tile | Sound::Key | Sound::Slider => Some(TICK_GAP),
            Sound::Boundary => Some(BUMP_GAP),
            _ => None,
        };
        let i = s as usize;
        if let (Some(gap), Some(last)) = (gap, self.last[i]) {
            if last.elapsed() < gap { return; }
        }
        self.last[i] = Some(Instant::now());
        let take = take.unwrap_or_else(|| { self.turn[i] = (self.turn[i] + 1) % s.takes(); self.turn[i] });
        if self.voices.len() >= MAX_VOICES { self.voices.remove(0); }
        let g = pan_gains(pan);
        self.voices.push(Voice { s: i, take, pos: 0, gain: [g[0] * gain, g[1] * gain] });
    }
}

/// Music fading in 2 s, out in 1.
const MUSIC_IN: f32 = BLOCK as f32 / (2.0 * SR);
const MUSIC_OUT: f32 = BLOCK as f32 / (1.0 * SR);
/// Under the system sounds: a console's home music is barely there.
const MUSIC_GAIN: f32 = 0.2;

/// The music playing (or fading out), and the one coming.
struct Jukebox {
    playing: Option<(Theme, Arc<Vec<[i16; 2]>>)>,
    pos: usize,
    fade: f32,
    /// A theme being made in the background, and where it comes back.
    making: Option<Theme>,
    made: (Sender<(Theme, Vec<[i16; 2]>)>, Receiver<(Theme, Vec<[i16; 2]>)>),
}

impl Jukebox {
    fn new() -> Jukebox {
        Jukebox { playing: None, pos: 0, fade: 0.0, making: None, made: channel() }
    }

    fn wanted() -> Option<Theme> {
        Theme::from_u8(MUSIC.load(Ordering::Relaxed))
    }

    /// Still something to hear or to wait for.
    fn busy(&self) -> bool {
        Self::wanted().is_some() || (self.playing.is_some() && self.fade > 0.0)
    }

    /// The next block of music added into `out`.
    fn mix(&mut self, out: &mut [[f32; 2]]) {
        let want = Self::wanted();
        if let Ok((theme, buf)) = self.made.1.try_recv() {
            self.making = None;
            if want == Some(theme) && self.playing.as_ref().is_none_or(|(t, _)| *t != theme) && self.fade <= 0.0 {
                self.playing = Some((theme, Arc::new(buf)));
                self.pos = 0;
            }
        }
        let same = matches!((&self.playing, want), (Some((t, _)), Some(w)) if *t == w);
        if same {
            self.fade = (self.fade + MUSIC_IN).min(1.0);
        } else {
            self.fade = (self.fade - MUSIC_OUT).max(0.0);
            // Gone quiet: let the old one go, and start making the one wanted.
            if self.fade <= 0.0 {
                self.playing = None;
                if let Some(w) = want.filter(|w| self.making != Some(*w)) {
                    self.making = Some(w);
                    let tx = self.made.0.clone();
                    std::thread::Builder::new().name("music".into()).spawn(move || {
                        let _ = tx.send((w, crate::music::render_i16(w)));
                    }).ok();
                }
            }
        }
        let Some((_, buf)) = &self.playing else { return };
        if buf.is_empty() || self.fade <= 0.0 { return; }
        let level = f32::from_bits(LEVEL.load(Ordering::Relaxed)) * MUSIC_GAIN;
        // A gentle curve, so the fade sounds even.
        let g = self.fade * self.fade * level / i16::MAX as f32;
        for o in out.iter_mut() {
            let [l, r] = buf[self.pos];
            o[0] += l as f32 * g;
            o[1] += r as f32 * g;
            self.pos += 1;
            if self.pos == buf.len() { self.pos = 0; }
        }
    }
}

/// `swarmplay --sounds`: every sound in turn, then the music, to hear them on this machine.
pub fn demo() {
    init();
    set_volume(7);
    for s in Sound::ALL {
        println!("{s:?}");
        for take in 0..s.takes().min(3) {
            if s == Sound::Slider { play_step(s, take * 5) } else { play_at(s, if s.takes() > 1 { take as f32 - 1.0 } else { 0.0 }) }
            std::thread::sleep(Duration::from_millis(if s.takes() > 1 { 260 } else { 0 }));
        }
        std::thread::sleep(Duration::from_secs_f32(render(s, 0).len() as f32 / SR + 0.4));
    }
    for t in [Theme::Home, Theme::Setup] {
        println!("music: {t:?}");
        set_music(Some(t));
        std::thread::sleep(Duration::from_secs(16));
    }
    set_music(None);
    std::thread::sleep(Duration::from_millis(1500));
}

pub fn init() {
    let (tx, rx) = channel::<Msg>();
    if TX.set(tx).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            let Some(alsa) = Output::load() else {
                crate::log!("audio: {}, sounds disabled", Output::MISSING);
                return;
            };
            let cache: Cache = Sound::ALL.into_iter().map(|s| (0..s.takes()).map(|t| render(s, t)).collect()).collect();
            let mut player = Player::new();
            let mut juke = Jukebox::new();
            let mut pcm: Option<*mut c_void> = None;
            let mut quiet_since = Instant::now();
            let mut block = vec![[0.0f32; 2]; BLOCK];
            let mut pcm16 = vec![0i16; BLOCK * 2];
            let take = |m: Msg, player: &mut Player| if let Msg::Play(s, t, g, p) = m { player.start(s, t, g, p) };
            loop {
                // Nothing playing and the device let go: wait for the next sound (or, while music
                // is being made, look again now and then).
                if pcm.is_none() {
                    let next = if juke.busy() { rx.recv_timeout(Duration::from_millis(50)) } else { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
                    match next {
                        Ok(m) => take(m, &mut player),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                loop {
                    match rx.try_recv() {
                        Ok(m) => take(m, &mut player),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                let music = juke.playing.is_some() && (juke.fade > 0.0 || Jukebox::wanted().is_some());
                if player.voices.is_empty() && !music {
                    // Music still being made: wait for it without the device.
                    if juke.busy() && pcm.is_none() { juke.mix(&mut block); continue; }
                    // Kept open a little (no start-up delay for the next one), then let go.
                    if quiet_since.elapsed() > Duration::from_secs(3) {
                        if let Some(p) = pcm.take() { alsa.close_pcm(p); }
                        continue;
                    }
                } else {
                    quiet_since = Instant::now();
                }
                if pcm.is_none() {
                    pcm = alsa.open_pcm();
                    if pcm.is_none() { player.voices.clear(); std::thread::sleep(Duration::from_millis(200)); continue; }
                }
                mix(&mut player.voices, &cache, &mut block);
                juke.mix(&mut block);
                for (o, x) in pcm16.chunks_exact_mut(2).zip(&block) {
                    o[0] = (limit(x[0]) * i16::MAX as f32) as i16;
                    o[1] = (limit(x[1]) * i16::MAX as f32) as i16;
                }
                // Blocks until the device has room: this paces the loop.
                if let Some(p) = pcm { alsa.write(p, &pcm16); }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(v: &[[f32; 2]]) -> f32 {
        v.iter().fold(0.0f32, |m, x| m.max(x[0].abs()).max(x[1].abs()))
    }

    #[test]
    fn every_take_of_every_sound_is_clean() {
        for s in Sound::ALL {
            for take in 0..s.takes() {
                let v = render(s, take);
                assert!(!v.is_empty(), "{s:?} is empty");
                assert!(v.iter().all(|x| x[0].is_finite() && x[1].is_finite()), "{s:?} has NaN");
                let p = peak(&v);
                assert!(p > 0.02 && p < 0.3, "{s:?} {take} peaks at {p}");
                // Ends in silence: no click when it stops.
                let last = v.last().unwrap();
                assert!(last[0].abs() < 1e-3 && last[1].abs() < 1e-3, "{s:?} ends at {last:?}");
                let secs = v.len() as f32 / SR;
                assert!(secs < 5.0, "{s:?} lasts {secs}");
            }
        }
    }

    #[test]
    fn ticks_are_short_and_moments_long() {
        let len = |s| render(s, 0).len();
        for tick in [Sound::Move, Sound::Tile, Sound::Key, Sound::Boundary, Sound::Slider] {
            assert!(len(tick) < len(Sound::Select), "{tick:?}");
        }
        assert!(len(Sound::Select) < len(Sound::Start));
        assert!(len(Sound::Notify) < len(Sound::Complete));
    }

    #[test]
    fn takes_differ_and_the_room_is_wide() {
        assert_ne!(render(Sound::Move, 0), render(Sound::Move, 1));
        // The two sides ring out differently: stereo, not mono twice.
        let v = render(Sound::Select, 0);
        assert!(v.iter().any(|x| (x[0] - x[1]).abs() > 1e-3));
    }

    /// Where it crosses zero going up, counted: a rough pitch.
    fn crossings(v: &[[f32; 2]]) -> usize {
        let n = (0.01 * SR) as usize;
        v[..n].windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count()
    }

    #[test]
    fn the_slider_goes_up_with_its_value() {
        let low = crossings(&render(Sound::Slider, 0));
        let high = crossings(&render(Sound::Slider, STEPS - 1));
        assert!(high > low * 3 / 2, "{low} → {high}");
    }

    #[test]
    fn the_volume_steps_rise_and_zero_is_off() {
        assert_eq!(volume_gain(0), 0.0);
        for v in 1..MAX_VOLUME { assert!(volume_gain(v) < volume_gain(v + 1)); }
        assert!((volume_gain(7) - 0.8).abs() < 0.05, "7 is about the old Medium");
        assert_eq!(volume_gain(200), volume_gain(MAX_VOLUME));
    }

    /// `SWARMPLAY_WAV=<dir> cargo test export_wavs -- --ignored`: every take and both themes as
    /// WAV files, to listen to them outside the launcher; prints each one's loudness.
    #[test]
    #[ignore]
    fn export_wavs() {
        let dir = std::path::PathBuf::from(std::env::var("SWARMPLAY_WAV").expect("SWARMPLAY_WAV"));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, v: &[[f32; 2]]| {
            let mut b = Vec::new();
            let data = (v.len() * 4) as u32;
            b.extend(b"RIFF"); b.extend((36 + data).to_le_bytes()); b.extend(b"WAVEfmt ");
            b.extend(16u32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(2u16.to_le_bytes());
            b.extend(RATE.to_le_bytes()); b.extend((RATE * 4).to_le_bytes()); b.extend(4u16.to_le_bytes()); b.extend(16u16.to_le_bytes());
            b.extend(b"data"); b.extend(data.to_le_bytes());
            for [l, r] in v { b.extend(((l * 32767.0) as i16).to_le_bytes()); b.extend(((r * 32767.0) as i16).to_le_bytes()); }
            std::fs::write(dir.join(name), b).unwrap();
            let rms = (v.iter().map(|x| x[0] * x[0]).sum::<f32>() / v.len() as f32).sqrt();
            println!("{name:24} {:.2}s peak {:.3} rms {:.4}", v.len() as f32 / SR, peak(v), rms);
        };
        for s in Sound::ALL {
            for t in 0..s.takes() {
                // At Medium's level (7), as heard.
                let g = volume_gain(7);
                let v: Vec<[f32; 2]> = render(s, t).into_iter().map(|[l, r]| [l * g, r * g]).collect();
                write(&format!("{s:?}-{t}.wav"), &v);
            }
        }
        for t in [Theme::Home, Theme::Setup] {
            let g = volume_gain(7) * MUSIC_GAIN;
            let v: Vec<[f32; 2]> = crate::music::render(t).into_iter().map(|[l, r]| [l * g, r * g]).collect();
            write(&format!("music-{t:?}.wav"), &v);
        }
    }

    #[test]
    fn the_cache_has_every_sound_in_order() {
        for (i, s) in Sound::ALL.iter().enumerate() { assert_eq!(*s as usize, i); }
    }

    #[test]
    fn panning_keeps_the_loudness() {
        for pan in [-1.0f32, -0.3, 0.0, 0.5, 1.0] {
            let [l, r] = pan_gains(pan);
            assert!((l * l + r * r - 2.0).abs() < 1e-4, "{pan}");
        }
        let [l, r] = pan_gains(-0.6);
        assert!(l > r);
        assert_eq!(pan_of(0, 1), 0.0);
        assert!(pan_of(0, 10) < 0.0 && pan_of(9, 10) > 0.0 && pan_of(9, 10) < 1.0);
    }

    #[test]
    fn voices_overlap_and_end() {
        let cache: Cache = vec![vec![vec![[0.1f32; 2]; 300]], vec![vec![[0.2f32; 2]; 100]]];
        let mut voices = vec![Voice { s: 0, take: 0, pos: 0, gain: [1.0, 1.0] }, Voice { s: 1, take: 0, pos: 0, gain: [0.5, 0.0] }];
        let mut out = vec![[0.0f32; 2]; BLOCK];
        mix(&mut voices, &cache, &mut out);
        assert!((out[0][0] - 0.2).abs() < 1e-6 && (out[0][1] - 0.1).abs() < 1e-6);
        assert!((out[150][0] - 0.1).abs() < 1e-6);
        // The short one is done; the long one carries on.
        assert_eq!(voices.len(), 1);
        mix(&mut voices, &cache, &mut out);
        assert!((out[0][0] - 0.1).abs() < 1e-6 && out[100][0] == 0.0);
        assert!(voices.is_empty());
    }

    #[test]
    fn loud_moments_are_rounded_off() {
        assert_eq!(limit(0.3), 0.3);
        assert!(limit(3.0) < 1.0 && limit(3.0) > 0.95);
        assert!(limit(-3.0) > -1.0);
        assert!(limit(0.8) < 0.8 && limit(0.8) > 0.6);
    }

    #[test]
    fn a_held_dpad_doesnt_rattle_takes_go_round_and_voices_are_capped() {
        let mut p = Player::new();
        p.start(Sound::Move, None, 1.0, 0.0);
        p.start(Sound::Move, None, 1.0, 0.0);
        assert_eq!(p.voices.len(), 1);
        p.last[Sound::Move as usize] = Some(Instant::now() - Duration::from_secs(1));
        p.start(Sound::Move, None, 1.0, 0.0);
        assert_ne!(p.voices[0].take, p.voices[1].take, "the next take");
        p.start(Sound::Slider, Some(7), 1.0, 0.0);
        assert_eq!(p.voices.last().unwrap().take, 7);
        for _ in 0..20 { p.start(Sound::Select, None, 1.0, 0.0); }
        assert_eq!(p.voices.len(), MAX_VOICES);
    }

    #[test]
    fn hidden_in_the_background_it_is_silent_except_over_a_game() {
        assert!(audible(false, false));
        assert!(!audible(true, false), "hidden: no moves, no notifications, no controller chimes");
        assert!(audible(true, true), "the overlay over a game sounds as it does in a game");
    }
}

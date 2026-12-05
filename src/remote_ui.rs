//! Settings → Remote play (src/remote.rs, src/tailnet.rs, src/remote_wake.rs), its card (the PIN a
//! device shows when it pairs, or the code to scan to sign in to Tailscale), and remote play as
//! it happens: the Control Center's card and a notification while a device streams SwarmPlay.
//!
//! The section reads like a console's: how remote play stands at the top (with the one thing to
//! do when it needs you), the paired devices, playing outside home, turning the PC on from a
//! device, and the rest folded under Advanced.
//!
//! Every step that talks to Sunshine, Tailscale or NetworkManager runs off the UI thread. While
//! remote play is on, a look every few seconds (more often with Settings open) keeps it right:
//! Sunshine's away-from-home address follows Tailscale's, SwarmPlay's entry in its apps stays
//! current, a Sunshine that stopped is started again (waiting longer each time), and its log
//! says when a device starts or stops streaming.

use crate::app::*;
use crate::SettingData;
use crate::audio::{self, Sound};
use crate::remote::{self, Client, Pending, Sunshine};
use crate::remote_wake::{self, Wake};
use crate::settings::SId;
use crate::tailnet::{self, Tailscale};
use crate::toast::{Action, Cat};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tr::tr;

/// The section's key (settings.rs matches on it).
pub const SECTION: &str = "REMOTE PLAY";

/// How long to wait before starting a stopped Sunshine again, try after try; then it's left off
/// and the player told.
const REVIVE: [f64; 4] = [10.0, 30.0, 120.0, 600.0];

/// A device's name from Sunshine (SUNSHINE_CLIENT_NAME), made safe to show and to pass on.
pub fn device_from_env() -> String {
    clean_name(&std::env::var("SUNSHINE_CLIENT_NAME").unwrap_or_default())
}

fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(64).collect::<String>().trim().to_string()
}

/// SwarmPlay was started by Sunshine for a device (`--remote` with none running): the stream is
/// on from the first tick.
static STARTED_FOR: Mutex<Option<String>> = Mutex::new(None);

pub fn started_for_stream(device: String) {
    if let Ok(mut s) = STARTED_FOR.lock() { *s = Some(device); }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CardMode {
    /// Waiting for a device to ask (Pair a device pressed before any did).
    #[default]
    Waiting,
    /// The PIN `pending` shows.
    Pin,
    /// Tailscale's sign-in page, as a code to scan.
    Login,
    /// Paired: a moment's tick before the card closes.
    Paired,
}

#[derive(Default)]
pub struct Card {
    pub mode: CardMode,
    pub pending: Pending,
    /// The PIN's digits (None: not typed yet) and the one selected.
    pub digits: [Option<u8>; 4],
    pub pos: usize,
    pub busy: bool,
    pub error: String,
    pub url: String,
}

/// What a look found.
#[derive(Clone, Default, PartialEq)]
pub struct Seen {
    pub host: Option<Sunshine>,
    pub running: bool,
    pub clients: Vec<Client>,
    pub pending: Vec<Pending>,
    pub cant_capture: bool,
    pub login_ok: bool,
    pub ts: Option<Tailscale>,
    pub ts_status: tailnet::Status,
    /// Sunshine's log: a device streaming now (None: it says nothing either way).
    pub streaming: Option<bool>,
    /// The away-from-home address Sunshine gives devices.
    pub external: Option<String>,
    /// The wired connection's Wake-on-LAN (outer None: not read in this look; inner None: no
    /// cable, or no NetworkManager).
    pub wake: Option<Option<Wake>>,
}

/// A device streaming SwarmPlay now.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stream {
    /// Its name ("" when Sunshine didn't say).
    pub device: String,
    pub since: f64,
}

/// Starting a stopped Sunshine again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Revive {
    /// When it was first seen stopped.
    pub since: Option<f64>,
    pub tries: usize,
    pub next: f64,
    pub busy: bool,
    /// Told once that it's being started again, and once that it gave up.
    pub told: bool,
    pub gave_up: bool,
    pub error: String,
}

/// What to do about a stopped Sunshine now.
#[derive(Debug, PartialEq, Eq)]
enum ReviveStep { Wait, Try, GiveUp }

fn revive_step(r: &Revive, now: f64) -> ReviveStep {
    if r.busy || r.gave_up || now < r.next { return ReviveStep::Wait; }
    if r.tries >= REVIVE.len() { ReviveStep::GiveUp } else { ReviveStep::Try }
}

/// What a look's reading of Sunshine's log means: Some(true) a device began streaming, Some(false)
/// it stopped, None nothing new. `before`: the last look's reading (None: no look yet). Only a
/// change counts, so a device that SwarmPlay heard of from Sunshine's command (before Sunshine
/// logs it) isn't ended by an older "disconnected" line.
fn stream_step(before: Option<Option<bool>>, now: Option<bool>, running: bool, streaming: bool) -> Option<bool> {
    if !running { return streaming.then_some(false); }
    let Some(before) = before else { return (now == Some(true) && !streaming).then_some(true) };
    if now == before { return None; }
    match now {
        Some(true) if !streaming => Some(true),
        Some(false) if streaming => Some(false),
        _ => None,
    }
}

/// How remote play stands, for the section's top card.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Health {
    Off,
    /// Turning on or off, or a fix under way.
    Busy,
    /// Not looked yet.
    Checking,
    Ready,
    Streaming,
    /// Sunshine isn't running.
    Stopped,
    /// Sunshine doesn't take SwarmPlay's login.
    Login,
    /// Sunshine can't see the screen.
    Screen,
}

fn health(on: bool, busy: bool, looked: bool, running: bool, login_ok: bool, cant_capture: bool, streaming: bool) -> Health {
    match () {
        _ if busy => Health::Busy,
        _ if !on => Health::Off,
        _ if !looked => Health::Checking,
        _ if !running => Health::Stopped,
        _ if !login_ok => Health::Login,
        _ if streaming => Health::Streaming,
        _ if cant_capture => Health::Screen,
        _ => Health::Ready,
    }
}

/// When each device last played (by its name), kept between starts.
fn played_path() -> std::path::PathBuf { crate::util::config_dir().join("remote_devices.json") }

fn load_played() -> HashMap<String, f64> {
    std::fs::read(played_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[derive(Default)]
pub struct Remote {
    pub seen: Seen,
    /// A look has come back at least once.
    pub looked: bool,
    looking: bool,
    ticks: u32,
    /// Turning remote play on or off, a pairing, a fix… ("Starting Sunshine…").
    pub busy: String,
    pub error: String,
    pub ts_busy: String,
    pub ts_error: String,
    pub wake_busy: bool,
    /// A device pressed once: pressed again, it's removed.
    pub remove_armed: Option<String>,
    /// Devices whose pairing card was closed: it doesn't open again by itself for them.
    dismissed: HashSet<String>,
    /// Devices waiting to pair that a notification told about.
    told_pending: HashSet<String>,
    pub card: Card,
    /// The sign-in in progress (`tailscale login`), and the flag that stops watching it.
    login: Option<std::process::Child>,
    login_stop: Option<Arc<AtomicBool>>,
    /// Advanced's rows shown.
    pub advanced: bool,
    /// A device streaming now, the last one's name, and the last look's reading of the log.
    pub stream: Option<Stream>,
    last_device: String,
    log_seen: Option<Option<bool>>,
    /// When each device last played (None: not read yet).
    played: Option<HashMap<String, f64>>,
    pub revive: Revive,
}

fn login_of(cfg: &crate::config::Config) -> Option<(String, String)> {
    (!cfg.remote_user.is_empty() && !cfg.remote_pass.is_empty()).then(|| (cfg.remote_user.clone(), cfg.remote_pass.clone()))
}

/// A stand-in for screenshots (scripts/ui_matrix.py): remote play on, two devices paired and
/// another waiting with its PIN, Tailscale connected, a cable that wakes the PC. Nothing on the
/// PC is read or changed.
fn demo() -> bool { std::env::var_os("SWARMPLAY_REMOTE_DEMO").is_some() }

fn demo_seen() -> Seen {
    Seen {
        running: true,
        login_ok: true,
        clients: vec![Client { name: "iPhone".into(), uuid: "demo-1".into() }, Client { name: "Living room TV".into(), uuid: "demo-2".into() }],
        pending: vec![Pending { id: "0123456789abcdef0123456789abcdef".into(), name: "Pixel 8".into() }],
        ts_status: tailnet::Status { state: "Running".into(), name: "living-room.tail1234.ts.net".into(), ip: "100.78.148.55".into(), online: 2, ..Default::default() },
        external: Some("100.78.148.55".into()),
        wake: Some(Some(Wake { connection: "Wired connection 1".into(), device: "enp9s0".into(), on: true })),
        ..Default::default()
    }
}

/// What a look is told about the launcher.
struct Ask {
    login: Option<(String, String)>,
    on: bool,
    away: bool,
    /// A device is streaming: Sunshine isn't restarted under it.
    streaming: bool,
    /// Settings is open: read the cable's Wake-on-LAN too.
    full: bool,
}

/// Look at Sunshine and Tailscale, and keep Sunshine's settings right (slow: programs and web
/// requests; off the UI thread).
fn look(ask: Ask) -> Seen {
    if demo() {
        let mut s = demo_seen();
        if !ask.full { s.wake = None; }
        return s;
    }
    let host = remote::find();
    let mut seen = Seen { running: host.as_ref().is_some_and(|h| h.active()), ..Default::default() };
    if let (Some(h), true) = (&host, seen.running) {
        seen.cant_capture = h.cant_capture();
        seen.streaming = h.streaming();
        if let (Some((u, p)), true) = (&ask.login, ask.on) {
            let l = (u.as_str(), p.as_str());
            if let Ok(mut c) = h.clients(l) {
                // A device saved twice can't connect at all: its older copies go.
                let extra = h.duplicates();
                if !extra.is_empty() {
                    for uuid in &extra { let _ = h.unpair(l, uuid); }
                    c = h.clients(l).unwrap_or_default();
                }
                seen.login_ok = true;
                seen.clients = c;
                seen.pending = h.pending(l).unwrap_or_default();
            }
        }
    }
    seen.ts = tailnet::find();
    seen.ts_status = seen.ts.as_ref().map(|t| t.status()).unwrap_or_default();
    if let (Some(h), true) = (&host, ask.on) {
        // Not under a stream: the restart that applies them would end it.
        if !ask.streaming && seen.streaming != Some(true) {
            let ts = &seen.ts_status;
            let away = (ask.away && ts.running() && !ts.ip.is_empty()).then_some(ts.ip.as_str());
            let app = h.register_app(&remote::swarmplay_exe()).unwrap_or_else(|e| { crate::log!("remote play: apps: {e}"); false });
            // Tailscale not answering for a moment isn't Tailscale off: the address stays (each
            // change restarts Sunshine).
            let unsure = ask.away && seen.ts.is_some() && ts.down;
            let ext = !unsure && h.set_external_ip(away).unwrap_or_else(|e| { crate::log!("remote play: external_ip: {e}"); false });
            if (app || ext) && seen.running {
                crate::log!("remote play: Sunshine restarted for its new settings (away address {away:?})");
                let _ = h.restart();
            }
        }
        seen.external = h.external_ip();
    }
    // Without NetworkManager the row stays hidden (None: nothing read).
    if ask.full { seen.wake = remote_wake::state(&remote_wake::RealNm).ok(); }
    seen.host = host;
    seen
}

/// A download's progress, as a row says it.
fn percent(what: &str, done: u64, total: u64) -> String {
    let pct = if total > 0 { (done * 100 / total).min(100) } else { 0 };
    tr!("Downloading {what}… {pct}%", what, pct)
}

/// The short name of the PC on Tailscale ("living-room" of living-room.tail1234.ts.net).
fn short_name(dns: &str) -> &str { dns.split('.').next().unwrap_or(dns) }

/// Run `job` off the UI thread, then `done` with its result on it. `job` gets a way to say
/// how it's going (shown on the row as `busy` or `ts_busy`).
fn task<T: Send + 'static>(ts: bool, job: impl FnOnce(&dyn Fn(String)) -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
    std::thread::spawn(move || {
        let say = move |text: String| {
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                if ts { app.remote.ts_busy = text } else { app.remote.busy = text }
                app.remote_rows_changed();
            }));
        };
        let out = job(&say);
        let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
            if ts { app.remote.ts_busy.clear() } else { app.remote.busy.clear() }
            done(app, out);
            app.remote_look();
        }));
    });
}

/// Run `job` off the UI thread and `done` on it, saying nothing on the rows meanwhile.
fn quietly<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
    std::thread::spawn(move || {
        let out = job();
        let _ = slint::invoke_from_event_loop(move || with_app(move |app| done(app, out)));
    });
}

/// Turn remote play on: find Sunshine (or download SwarmPlay's), let it make controllers, give
/// it SwarmPlay's login, put SwarmPlay in its apps, start it and wait for it to answer.
fn turn_on(saved: Option<(String, String)>, say: &dyn Fn(String)) -> Result<(String, String, Option<String>), String> {
    say(tr!("Looking for Sunshine…"));
    let host = match remote::find() {
        Some(h) => h,
        None if remote::own_supported() => {
            remote::install_own(&|d, t| say(percent("Sunshine", d, t)))?;
            remote::find().ok_or_else(|| tr!("Sunshine's download couldn't be unpacked · check the free space and try again"))?
        }
        None => return Err(tr!("Install Sunshine from your system's app store, then try again")),
    };
    // Without it the device's controller does nothing: worth saying, not worth stopping for.
    let mut warning = None;
    if !remote::input_ok() {
        say(tr!("Asking for your password, so the device's controller works…"));
        if let Err(e) = remote::allow_input() { warning = Some(tr!("The device's controller won't work until you allow it: {e}", e)); }
    }
    say(tr!("Starting Sunshine…"));
    let login = match saved {
        Some((u, p)) if host.active() && host.clients((&u, &p)).is_ok() => (u, p),
        _ => {
            let (u, p) = remote::new_login();
            host.set_login(&u, &p)?;
            (u, p)
        }
    };
    host.register_app(&remote::swarmplay_exe())?;
    host.start()?;
    // Running already: it reads the login and the apps when it starts again.
    host.restart()?;
    host.wait_up((&login.0, &login.1), 40).map_err(|e| match e {
        remote::ApiError::Down => tr!("Sunshine didn't start · restart this PC and try again"),
        e => e.words(),
    })?;
    Ok((login.0, login.1, warning))
}

/// Turn playing away from home on: Tailscale found (or downloaded) and running. Ok(true): signed
/// in already; Ok(false): it needs signing in (the card shows the page).
fn away_on(say: &dyn Fn(String)) -> Result<bool, String> {
    let ts = match tailnet::find() {
        Some(t) => t,
        None if tailnet::own_supported() => {
            tailnet::install_own(&|d, t| say(percent("Tailscale", d, t)))?;
            tailnet::find().ok_or_else(|| tr!("Tailscale's download couldn't be unpacked"))?
        }
        None => return Err(tr!("Install Tailscale from your system's app store, then try again")),
    };
    if ts.status().down {
        say(if ts.kind == tailnet::Kind::System { tr!("Asking for your password to start Tailscale…") } else { tr!("Starting Tailscale…") });
        ts.start()?;
        for _ in 0..20 {
            if !ts.status().down { break; }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    let status = ts.status();
    if status.down { return Err(tr!("Tailscale didn't start · restart this PC and try again")); }
    Ok(status.running())
}

/// The sign-in page as a code to scan: dark squares on white, with the margin scanners need.
pub fn qr_image(text: &str) -> slint::Image {
    use qrcodegen::{QrCode, QrCodeEcc};
    let Ok(qr) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return slint::Image::default() };
    let (n, quiet, scale) = (qr.size(), 4, 8);
    let side = ((n + quiet * 2) * scale) as u32;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % side) as i32 / scale - quiet, (i as u32 / side) as i32 / scale - quiet);
        let dark = x >= 0 && y >= 0 && x < n && y < n && qr.get_module(x, y);
        let v = if dark { 0x0a } else { 0xff };
        *px = slint::Rgba8Pixel { r: v, g: v, b: v, a: 0xff };
    }
    slint::Image::from_rgba8(buf)
}

impl App {
    fn remote_login(&self) -> Option<(String, String)> { login_of(&self.cfg.lock().unwrap()) }

    fn remote_on(&self) -> bool { self.cfg.lock().unwrap().remote_play || demo() }

    fn remote_host_name(&self) -> String {
        let h = remote::host_name();
        if h.is_empty() { tr!("this PC") } else { h }
    }

    fn remote_health(&self, on: bool) -> Health {
        let (r, s) = (&self.remote, &self.remote.seen);
        health(on, !r.busy.is_empty(), r.looked, s.running, s.login_ok, s.cant_capture, r.stream.is_some())
    }

    /// When a device last played, as its row says it.
    fn remote_played(&self, name: &str) -> String {
        match self.remote.played.as_ref().and_then(|p| p.get(name)) {
            Some(t) => tr!("Last played {age}", age = crate::toast::age(crate::util::now_secs(), *t)),
            None => tr!("Paired · hasn't played yet"),
        }
    }

    /// Settings → Remote play.
    pub fn remote_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let r = &self.remote;
        let s = &r.seen;
        let host = self.remote_host_name();
        let (on, away) = (cfg.remote_play || demo(), cfg.remote_away || demo());
        let ts = &s.ts_status;
        let away_ready = away && ts.running();
        let mut rows = Vec::new();
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };

        // How it stands, as a card: its title, what to know, a switch.
        let h = self.remote_health(on);
        let device = r.stream.as_ref().map(|st| st.device.clone()).unwrap_or_default();
        let (title, hint, state) = match h {
            Health::Off if !r.error.is_empty() => (tr!("Remote play is off"), r.error.clone(), 2),
            Health::Off => (tr!("Remote play is off"), tr!("Play your games on your phone, tablet, TV or another PC · turn it on and SwarmPlay sets everything up"), 0),
            Health::Busy => (tr!("Setting up remote play…"), r.busy.clone(), 0),
            Health::Checking => (tr!("Remote play is on"), tr!("Checking…"), 0),
            Health::Ready => (tr!("Ready for remote play"), if away_ready {
                tr!("In SwarmPlay Link or Moonlight, choose {host} · at home and away", host)
            } else {
                tr!("In SwarmPlay Link or Moonlight, choose {host} · at home", host)
            }, 1),
            Health::Streaming if device.is_empty() => (tr!("Playing remotely"), tr!("End it from the Control Center"), 1),
            Health::Streaming => (tr!("Playing remotely on {device}", device), tr!("End it from the Control Center"), 1),
            Health::Stopped if r.revive.gave_up => (tr!("Remote play needs you"), if r.revive.error.is_empty() {
                tr!("Sunshine, the streaming part, keeps stopping · restart this PC")
            } else {
                tr!("Sunshine, the streaming part, keeps stopping: {e}", e = r.revive.error)
            }, 2),
            Health::Stopped if r.revive.since.is_some() => (tr!("Remote play needs you"), tr!("Sunshine, the streaming part, stopped · starting it again…"), 2),
            Health::Stopped => (tr!("Remote play needs you"), tr!("Sunshine, the streaming part, isn't running"), 2),
            Health::Login => (tr!("Remote play needs you"), tr!("Sunshine doesn't take SwarmPlay's login any more"), 2),
            Health::Screen => (tr!("Remote play needs you"), tr!("This PC hasn't let Sunshine share the screen, so devices see nothing"), 2),
        };
        let mut t = row(7, &title);
        t.on = on;
        t.icon = "cast".into();
        t.value_kind = state;
        t.busy = matches!(h, Health::Busy | Health::Checking) || (h == Health::Stopped && r.revive.busy);
        (t.hint, t.hint_kind) = (hint.into(), if state == 2 { 2 } else { 0 });
        rows.push((SId::RemotePlay, t));

        // The one thing to do when it needs you.
        let fix = match h {
            Health::Stopped => Some((tr!("Start Sunshine again"), tr!("Start"), tr!("If it keeps stopping, restart this PC"))),
            Health::Login => Some((tr!("Set up the login again"), tr!("Fix"), tr!("SwarmPlay gives Sunshine a new login of its own · your paired devices stay"))),
            Health::Screen => Some((tr!("Let Sunshine share the screen"), tr!("Allow"), tr!("Pressing asks again: say yes on this PC's screen"))),
            _ => None,
        };
        if let Some((label, value, hint)) = fix {
            let mut t = row(4, &label);
            (t.value, t.value_kind) = (value.into(), 3);
            t.hint = hint.into();
            rows.push((SId::RemoteFix, t));
        }
        if !on { return rows; }

        // Devices.
        if r.looked && s.running && s.login_ok {
            let mut t = row(4, &tr!("Pair a device"));
            t.group = tr!("Devices").into();
            (t.value, t.value_kind) = match s.pending.first() {
                Some(p) => (tr!("{name} is waiting", name = p.name).into(), 3),
                None => (tr!("Pair").into(), 0),
            };
            t.hint = tr!("Open SwarmPlay Link or Moonlight on the device and choose {host}: type the PIN it shows here", host).into();
            rows.push((SId::RemotePair, t));
            for (n, c) in s.clients.iter().enumerate() {
                let mut t = row(4, &c.name);
                let armed = r.remove_armed.as_deref() == Some(c.uuid.as_str());
                let playing = r.stream.as_ref().is_some_and(|st| st.device == c.name);
                (t.value, t.value_kind) = if armed { (tr!("Press again to remove").into(), 2) }
                    else if playing { (tr!("Playing now").into(), 1) } else { (tr!("Remove").into(), 0) };
                t.hint = self.remote_played(&c.name).into();
                t.danger = armed;
                t.removable = true;
                rows.push((SId::RemoteDevice(n as u16), t));
            }
        }

        // Outside home.
        let mut t = row(2, &tr!("Play outside home"));
        t.group = tr!("Outside home").into();
        t.on = away;
        (t.hint, t.hint_kind) = if !r.ts_busy.is_empty() {
            (r.ts_busy.clone().into(), 0)
        } else if !r.ts_error.is_empty() {
            (r.ts_error.clone().into(), 2)
        } else if !away {
            (tr!("Through Tailscale, a free private network between your devices · works even when your internet provider blocks connections from outside").into(), 0)
        } else if !r.looked {
            ("".into(), 0)
        } else if ts.running() {
            (tr!("On · your devices find {host} by themselves, at home or away", host).into(), 1)
        } else {
            (tr!("Tailscale isn't signed in on this PC").into(), 2)
        };
        rows.push((SId::RemoteAway, t));
        if away && r.looked && r.ts_busy.is_empty() {
            if ts.running() {
                let mut t = row(4, &tr!("This PC on Tailscale"));
                t.value = short_name(&ts.name).into();
                t.hint = tr!("{ip} · {n} of your devices online · on the device, sign in to the Tailscale app with the same account", ip = ts.ip, n = ts.online).into();
                rows.push((SId::RemoteTailnet, t));
            } else {
                let mut t = row(4, &tr!("Sign in to Tailscale"));
                (t.value, t.value_kind) = (tr!("Sign in").into(), 3);
                t.hint = tr!("Shows a code to scan with your phone · it's free").into();
                rows.push((SId::RemoteTailnet, t));
            }
        }

        // Turning the PC on from a device (read with Settings open).
        if let Some(wake) = &s.wake {
            let mut t = match wake {
                Some(w) => {
                    let mut t = row(2, &tr!("Turn on from your devices"));
                    t.on = w.on;
                    t.busy = r.wake_busy;
                    (t.hint, t.hint_kind) = if w.on {
                        (tr!("On · SwarmPlay Link and Moonlight can wake {host} at home · Wake on LAN has to be allowed in its BIOS too", host).into(), 1)
                    } else {
                        (tr!("Lets SwarmPlay Link and Moonlight wake {host} at home when it's asleep or off · Wake on LAN has to be allowed in its BIOS too", host).into(), 0)
                    };
                    t
                }
                None => {
                    let mut t = row(4, &tr!("Turn on from your devices"));
                    t.value = tr!("Needs a cable").into();
                    t.hint = tr!("Only a PC connected to the router with a network cable can be woken from your devices").into();
                    t
                }
            };
            t.group = tr!("Power").into();
            rows.push((SId::RemoteWake, t));
        }

        // The rest, folded.
        let mut t = row(4, &tr!("Advanced"));
        t.value = if r.advanced { tr!("Hide") } else { tr!("Show") }.into();
        t.hint = tr!("The PC's addresses, Sunshine's own page, restarting Sunshine").into();
        // A heading of its own: not part of Power above it.
        t.group = tr!("More").into();
        rows.push((SId::RemoteAdvanced, t));
        if r.advanced {
            let mut t = row(4, &tr!("Address for Moonlight"));
            let lan = remote::lan_address();
            let away_ip = (away_ready && !ts.ip.is_empty()).then(|| tr!("{ip} away from home", ip = ts.ip));
            t.value = [lan, away_ip].into_iter().flatten().collect::<Vec<_>>().join(" · ").into();
            t.hint = tr!("Only if a device doesn't find {host} by itself: add it in Moonlight with the + button", host).into();
            rows.push((SId::RemoteAddress, t));
            if let Some((u, p)) = login_of(cfg) {
                let mut t = row(4, &tr!("Sunshine's web page"));
                t.value = tr!("Open").into();
                t.hint = tr!("User {u} · password {p} · for options SwarmPlay doesn't show", u, p).into();
                rows.push((SId::RemoteWeb, t));
            }
            let kind = s.host.as_ref().map(|hs| match hs.kind {
                remote::Kind::Flatpak => tr!("Sunshine from Flathub"),
                remote::Kind::Native(_) => tr!("Sunshine installed on this PC"),
                remote::Kind::Own => tr!("SwarmPlay's own Sunshine {v}", v = remote::OWN_VERSION),
            });
            if let Some(kind) = kind.or_else(|| demo().then(|| tr!("SwarmPlay's own Sunshine {v}", v = remote::OWN_VERSION))) {
                let mut t = row(4, &tr!("Restart Sunshine"));
                t.hint = tr!("{kind} · a device playing now is disconnected", kind).into();
                rows.push((SId::RemoteRestart, t));
            }
        }
        rows
    }

    /// The section's line on Settings' first page.
    pub fn remote_section_note(&self) -> (String, i32) {
        let on = self.remote_on();
        if let Some(p) = self.remote.seen.pending.first().filter(|_| on) { return (tr!("{name} is waiting", name = p.name), 2); }
        match self.remote_health(on) {
            Health::Streaming => (tr!("Playing remotely"), 1),
            Health::Ready => (tr!("On"), 1),
            Health::Stopped | Health::Login | Health::Screen => (tr!("Needs you"), 2),
            _ => (String::new(), 0),
        }
    }

    /// A switch of this section moved.
    pub fn remote_change(&mut self, id: SId, dir: i32) -> bool {
        match id {
            SId::RemotePlay => self.remote_switch(dir > 0),
            SId::RemoteAway => self.away_switch(dir > 0),
            SId::RemoteWake => self.wake_switch(dir > 0),
            _ => return false,
        }
        true
    }

    /// A row of this section pressed.
    pub fn remote_activate(&mut self, id: SId, i: usize) -> bool {
        match id {
            SId::RemotePlay | SId::RemoteAway => {
                let on = self.settings_rows.get(i).is_some_and(|r| r.on);
                self.settings_change(i, if on { -1 } else { 1 });
            }
            SId::RemoteWake => match self.remote.seen.wake.clone().flatten() {
                Some(w) => self.wake_switch(!w.on),
                None => { audio::play(Sound::Error); self.note_setting(id, &tr!("Connect this PC to the router with a network cable first"), 2); }
            },
            SId::RemoteFix => self.remote_fix(),
            SId::RemotePair => self.remote_open_card(),
            SId::RemoteDevice(n) => self.remote_remove(n as usize),
            SId::RemoteTailnet if self.remote.seen.ts_status.running() => {
                audio::play(Sound::Select);
                self.note_setting(id, &tr!("On the device: install Tailscale, sign in with the same account, and SwarmPlay Link finds this PC"), 0);
            }
            SId::RemoteTailnet => { audio::play(Sound::Select); self.away_sign_in(false); }
            SId::RemoteAdvanced => {
                audio::play(if self.remote.advanced { Sound::Back } else { Sound::Select });
                self.remote.advanced = !self.remote.advanced;
                self.refresh_settings();
            }
            SId::RemoteAddress => {
                audio::play(Sound::Select);
                self.note_setting(id, &tr!("In Moonlight: the + at the top, then this address"), 0);
            }
            SId::RemoteWeb => {
                audio::play(Sound::Select);
                let port = self.remote.seen.host.as_ref().map_or(47990, |h| h.web_port());
                open_url(&format!("https://localhost:{port}"));
                self.note_setting(id, &tr!("Opened in your browser · it warns about the certificate: Sunshine makes its own"), 0);
            }
            SId::RemoteRestart => self.remote_restart(),
            _ => return false,
        }
        true
    }

    fn remote_switch(&mut self, on: bool) {
        if !self.remote.busy.is_empty() { return; }
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        self.remote.error.clear();
        self.remote.revive = Revive::default();
        if !on {
            self.save_cfg(|c| c.remote_play = false);
            let host = self.remote.seen.host.clone();
            self.stream_end(false);
            if demo() { return self.refresh_settings(); }
            self.remote.busy = tr!("Stopping Sunshine…");
            self.refresh_settings();
            return task(false, move |_| host.map_or(Ok(()), |h| h.stop()), |app, r: Result<(), String>| {
                if let Err(e) = r { app.remote.error = tr!("Sunshine didn't stop: {e}", e); }
            });
        }
        self.save_cfg(|c| c.remote_play = true);
        if demo() { return self.refresh_settings(); }
        self.remote.busy = tr!("Looking for Sunshine…");
        self.refresh_settings();
        let saved = self.remote_login();
        task(false, move |say| turn_on(saved, say), |app, r| match r {
            Ok((u, p, warning)) => {
                // Tailscale already signed in on this PC: away from home works from the start.
                let away = app.remote.seen.ts_status.running();
                app.save_cfg(|c| { (c.remote_user, c.remote_pass) = (u, p); if away { c.remote_away = true; } });
                audio::play(Sound::Select);
                if let Some(w) = warning { app.note_setting(SId::RemotePlay, &w, 2); }
            }
            Err(e) => {
                app.save_cfg(|c| c.remote_play = false);
                app.remote.error = tr!("Didn't turn on: {e}", e);
                audio::play(Sound::Error);
            }
        });
    }

    fn away_switch(&mut self, on: bool) {
        if !self.remote.ts_busy.is_empty() { return; }
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        self.remote.ts_error.clear();
        if demo() { self.save_cfg(|c| c.remote_away = on); return self.refresh_settings(); }
        if !on {
            self.save_cfg(|c| c.remote_away = false);
            let ts = self.remote.seen.ts.clone();
            self.refresh_settings();
            return task(true, move |_| ts.map_or(Ok(()), |t| t.stop()), |app, r: Result<(), String>| {
                if let Err(e) = r { app.remote.ts_error = e; }
            });
        }
        self.remote.ts_busy = tr!("Looking for Tailscale…");
        self.refresh_settings();
        task(true, away_on, |app, r| match r {
            Ok(true) => { app.save_cfg(|c| c.remote_away = true); audio::play(Sound::Select); }
            Ok(false) => { app.save_cfg(|c| c.remote_away = true); app.away_sign_in(false) }
            Err(e) => { app.remote.ts_error = tr!("Didn't turn on: {e}", e); audio::play(Sound::Error); }
        });
    }

    /// Wake-on-LAN on the cable, through NetworkManager (asks for the password if it wants it).
    fn wake_switch(&mut self, on: bool) {
        let Some(w) = self.remote.seen.wake.clone().flatten() else { return };
        if self.remote.wake_busy { return; }
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        if demo() {
            self.remote.seen.wake = Some(Some(Wake { on, ..w }));
            return self.refresh_settings();
        }
        self.remote.wake_busy = true;
        self.refresh_settings();
        quietly(move || remote_wake::set(&remote_wake::RealNm, &w, on).map(|_| remote_wake::state(&remote_wake::RealNm)), move |app, r| {
            app.remote.wake_busy = false;
            match r {
                Ok(state) => {
                    if let Ok(state) = state { app.remote.seen.wake = Some(state); }
                    if on { app.note_setting(SId::RemoteWake, &tr!("On · if it doesn't wake, turn on Wake on LAN in the BIOS"), 1); }
                    app.refresh_settings();
                }
                Err(e) => { audio::play(Sound::Error); app.note_setting(SId::RemoteWake, &tr!("Didn't change: {e}", e), 2); }
            }
        });
    }

    /// Sign in to Tailscale: the card shows its page as a code once Tailscale has one, and closes
    /// when the sign-in is done. `retried`: after being allowed to run it.
    fn away_sign_in(&mut self, retried: bool) {
        let Some(ts) = tailnet::find() else { return };
        self.remote.ts_busy = tr!("Opening Tailscale's sign-in…");
        self.refresh_settings();
        task(true, move |_| ts.login(), move |app, r| match r {
            Ok(child) => {
                app.remote.login = Some(child);
                let stop = Arc::new(AtomicBool::new(false));
                app.remote.login_stop = Some(stop.clone());
                app.remote.card = Card { mode: CardMode::Login, ..Default::default() };
                app.remote_card_show();
                app.away_watch(stop);
            }
            // Not allowed yet: the PC's Tailscale lets this user run it after one password.
            Err(true) if !retried => {
                let Some(ts) = tailnet::find() else { return };
                app.remote.ts_busy = tr!("Asking for your password to start Tailscale…");
                task(true, move |_| ts.start(), |app, r| match r {
                    Ok(()) => app.away_sign_in(true),
                    Err(e) => { app.remote.ts_error = tr!("Didn't turn on: {e}", e); audio::play(Sound::Error); }
                });
            }
            Err(_) => { app.remote.ts_error = tr!("Tailscale's sign-in didn't open · check the internet connection and try again"); audio::play(Sound::Error); }
        });
    }

    /// Watch the sign-in: the page's address as it appears, then the end.
    fn away_watch(&mut self, stop: Arc<AtomicBool>) {
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let status = tailnet::find().map(|t| t.status()).unwrap_or_default();
                let _ = slint::invoke_from_event_loop({
                    let status = status.clone();
                    move || with_app(move |app| app.away_seen(status))
                });
                if status.running() { break; }
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
        });
    }

    fn away_seen(&mut self, status: tailnet::Status) {
        if self.overlay != Overlay::Remote || self.remote.card.mode != CardMode::Login { return; }
        if status.running() {
            self.save_cfg(|c| c.remote_away = true);
            self.remote_stop_login(false);
            self.remote.seen.ts_status = status.clone();
            self.back();
            audio::play(Sound::Select);
            self.note_setting(SId::RemoteAway, &tr!("Signed in · now sign in on the device's Tailscale app with the same account"), 1);
            return self.remote_look();
        }
        if !status.auth_url.is_empty() && status.auth_url != self.remote.card.url {
            self.remote.card.url = status.auth_url;
            self.remote_card_push();
        }
    }

    /// Stop signing in (the card closed): the sign-in's program ends.
    fn remote_stop_login(&mut self, kill: bool) {
        if let Some(stop) = self.remote.login_stop.take() { stop.store(true, Ordering::Relaxed); }
        if let Some(mut child) = self.remote.login.take() {
            if kill { let _ = child.kill(); }
            std::thread::spawn(move || { let _ = child.wait(); });
        }
    }

    /// The top card's one thing to do.
    fn remote_fix(&mut self) {
        match self.remote_health(true) {
            Health::Stopped => self.remote_restart(),
            // A new login: what turning on does when the saved one doesn't work.
            Health::Login => self.remote_switch(true),
            Health::Screen => self.remote_fix_screen(),
            _ => {}
        }
    }

    fn remote_restart(&mut self) {
        if !self.remote.busy.is_empty() { return; }
        audio::play(Sound::Select);
        self.remote.revive = Revive::default();
        let Some(host) = self.remote.seen.host.clone().filter(|_| !demo()) else { return };
        self.remote.busy = tr!("Starting Sunshine…");
        self.refresh_settings();
        task(false, move |_| host.restart(), |app, r| match r {
            Ok(()) => app.note_setting(SId::RemotePlay, &tr!("Sunshine started again"), 1),
            Err(e) => { app.note_setting(SId::RemotePlay, &tr!("Sunshine didn't start: {e} · restart this PC", e), 2); audio::play(Sound::Error); }
        });
    }

    fn remote_fix_screen(&mut self) {
        let (Some(host), Some((u, p))) = (self.remote.seen.host.clone(), self.remote_login()) else { return };
        if !self.remote.busy.is_empty() { return; }
        audio::play(Sound::Select);
        self.remote.busy = tr!("Asking again…");
        self.refresh_settings();
        task(false, move |_| -> Result<(), String> {
            host.reset_screen_permission((&u, &p)).map_err(|e| e.words())?;
            host.restart()
        }, |app, r| match r {
            Ok(()) => app.note_setting(SId::RemotePlay, &tr!("Look at this PC's screen in a few seconds and allow sharing it"), 1),
            Err(e) => { app.note_setting(SId::RemotePlay, &tr!("Didn't work: {e}", e), 2); audio::play(Sound::Error); }
        });
    }

    /// □, or pressed twice: the device is unpaired.
    pub fn remote_remove(&mut self, n: usize) {
        let Some(client) = self.remote.seen.clients.get(n).cloned() else { return };
        if self.remote.remove_armed.as_deref() != Some(client.uuid.as_str()) {
            audio::play(Sound::Move);
            self.remote.remove_armed = Some(client.uuid);
            return self.refresh_settings();
        }
        self.remote.remove_armed = None;
        audio::play(Sound::Select);
        if demo() {
            self.remote.seen.clients.retain(|c| c.uuid != client.uuid);
            return self.refresh_settings();
        }
        let (Some(host), Some((u, p))) = (self.remote.seen.host.clone(), self.remote_login()) else { return };
        task(false, move |_| host.unpair((&u, &p), &client.uuid).map_err(|e| e.words()), move |app, r| match r {
            Ok(()) => app.note_setting(SId::RemotePair, &tr!("{name} was removed · it has to pair again to play", name = client.name), 0),
            Err(e) => { app.note_setting(SId::RemotePair, &tr!("Didn't remove it: {e}", e), 2); audio::play(Sound::Error); }
        });
    }

    /// Rows that show `busy` changed: rebuild Settings if it's open.
    fn remote_rows_changed(&mut self) {
        if self.overlay == Overlay::Settings { self.refresh_settings(); }
    }

    /// Every second (App::tick): while remote play is on, a look every few seconds (every three
    /// with Settings or the card open, when it's also how the rows stay current).
    pub fn remote_tick(&mut self) {
        let started = STARTED_FOR.lock().ok().and_then(|mut s| s.take());
        if let Some(device) = started { self.stream_begin(&device); }
        let open = matches!(self.overlay, Overlay::Settings | Overlay::Remote);
        if !open && !self.remote_on() {
            self.remote.ticks = 0;
            return;
        }
        if self.remote.ticks % if open { 3 } else { 5 } == 0 { self.remote_look(); }
        self.remote.ticks += 1;
    }

    /// Look at Sunshine and Tailscale again, then show what changed.
    pub fn remote_look(&mut self) {
        if self.remote.looking { return; }
        self.remote.looking = true;
        let (login, on, away) = { let c = self.cfg.lock().unwrap(); (login_of(&c), c.remote_play, c.remote_away) };
        let ask = Ask { login, on, away, streaming: self.remote.stream.is_some(), full: self.overlay == Overlay::Settings };
        std::thread::spawn(move || {
            let seen = look(ask);
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.remote_seen(seen)));
        });
    }

    fn remote_seen(&mut self, mut seen: Seen) {
        self.remote.looking = false;
        // Wake-on-LAN is only read with Settings open: what was read before stays.
        if seen.wake.is_none() { seen.wake = self.remote.seen.wake.clone(); }
        // The demo's list as it was changed on screen (a device removed).
        if demo() && self.remote.looked {
            (seen.clients, seen.pending) = (self.remote.seen.clients.clone(), self.remote.seen.pending.clone());
            seen.wake = self.remote.seen.wake.clone().or(seen.wake);
        }
        let changed = !self.remote.looked || seen != self.remote.seen;
        self.remote.looked = true;
        // A device that stopped waiting can't be dismissed any more.
        self.remote.dismissed.retain(|id| seen.pending.iter().any(|p| &p.id == id));
        self.remote.told_pending.retain(|id| seen.pending.iter().any(|p| &p.id == id));
        let on = self.remote_on();
        // A device starting or stopping, by Sunshine's log (the Sunshine SwarmPlay runs: with
        // remote play off, one started some other way doesn't show as running).
        let step = if on { stream_step(self.remote.log_seen, seen.streaming, seen.running, self.remote.stream.is_some()) } else { None };
        match step {
            Some(true) => { let d = self.remote.last_device.clone(); self.stream_begin(&d); }
            Some(false) => self.stream_end(true),
            None => {}
        }
        self.remote.log_seen = Some(seen.streaming);
        self.remote.seen = seen;
        if on && !demo() { self.remote_revive(); }
        let in_section = self.overlay == Overlay::Settings && self.settings_headers.get(self.settings_section).map(String::as_str) == Some(SECTION);
        let ask = self.remote.seen.pending.iter().find(|p| !self.remote.dismissed.contains(&p.id)).cloned();
        if let Some(p) = ask {
            let on_card = self.overlay == Overlay::Remote && self.remote.card.mode == CardMode::Waiting;
            if on_card || in_section {
                self.remote_card_pin(p);
            } else if on && !self.remote.told_pending.contains(&p.id) && !demo() {
                // Elsewhere in SwarmPlay: a notification leads to its PIN.
                self.remote.told_pending.insert(p.id.clone());
                self.notify(Cat::System, crate::toast::INFO, "cast", &tr!("{name} wants to pair", name = p.name),
                    &tr!("Open to type the PIN it shows"), Action::Settings(SECTION.into()), &format!("remote-pair:{}", p.id), false);
            }
        }
        if self.overlay == Overlay::Remote && self.remote.card.mode == CardMode::Pin && !self.remote.card.busy
            && !self.remote.seen.pending.iter().any(|p| p.id == self.remote.card.pending.id) {
            // It stopped waiting (cancelled on the device, or it timed out).
            self.back();
            self.note_setting(SId::RemotePair, &tr!("{name} stopped waiting · choose this PC on it again", name = self.remote.card.pending.name), 0);
        }
        if changed { self.remote_rows_changed(); }
    }

    /// Remote play is on but Sunshine isn't running: start it again, waiting longer each time,
    /// saying so once; after the last try, say it gave up.
    fn remote_revive(&mut self) {
        let now = crate::util::now_secs();
        let s = &self.remote.seen;
        if s.running || s.host.is_none() || !self.remote.busy.is_empty() {
            if s.running && self.remote.revive.since.is_some() {
                crate::log!("remote play: Sunshine is running again");
                self.remote.revive = Revive::default();
            }
            return;
        }
        let r = &mut self.remote.revive;
        if r.since.is_none() { *r = Revive { since: Some(now), next: now + REVIVE[0], ..Default::default() }; }
        match revive_step(r, now) {
            ReviveStep::Wait => {}
            ReviveStep::GiveUp => {
                r.gave_up = true;
                let e = r.error.clone();
                crate::log!("remote play: Sunshine won't start, left off ({e})");
                self.notify(Cat::System, crate::toast::FAILED, "cast", &tr!("Remote play stopped"),
                    &if e.is_empty() { tr!("Sunshine won't start · restart this PC") } else { tr!("Sunshine won't start: {e}", e) },
                    Action::Settings(SECTION.into()), "remote-revive", true);
                self.remote_rows_changed();
            }
            ReviveStep::Try => {
                r.tries += 1;
                r.next = now + REVIVE[r.tries.min(REVIVE.len() - 1)];
                r.busy = true;
                let tell = !r.told;
                r.told = true;
                crate::log!("remote play: Sunshine isn't running, starting it again (try {})", r.tries);
                if tell {
                    self.notify(Cat::System, crate::toast::WARN, "cast", &tr!("Remote play stopped"),
                        &tr!("SwarmPlay is starting Sunshine again"), Action::Settings(SECTION.into()), "remote-revive", false);
                }
                let host = self.remote.seen.host.clone();
                quietly(move || host.map_or(Ok(()), |h| h.restart()), |app, r: Result<(), String>| {
                    app.remote.revive.busy = false;
                    if let Err(e) = r { app.remote.revive.error = e; }
                    app.remote_rows_changed();
                });
                self.remote_rows_changed();
            }
        }
    }

    // ------------------------------------------------------------ a device streaming

    /// When a device last played, kept for its row.
    fn remote_mark_played(&mut self, device: &str) {
        if device.is_empty() { return; }
        let played = self.remote.played.get_or_insert_with(load_played);
        played.insert(device.to_string(), crate::util::now_secs());
        if let Ok(j) = serde_json::to_vec(played) { let _ = crate::util::atomic_write(&played_path(), &j); }
    }

    /// A device began streaming SwarmPlay ("" its name when Sunshine didn't say): a notification,
    /// and its card in the Control Center.
    pub fn stream_begin(&mut self, device: &str) {
        let device = clean_name(device);
        if self.remote.played.is_none() { self.remote.played = Some(load_played()); }
        if let Some(st) = &mut self.remote.stream {
            // Already on: only a name learned late changes.
            if device.is_empty() || st.device == device { return; }
            st.device = device.clone();
        } else {
            let device = if device.is_empty() { self.remote.last_device.clone() } else { device.clone() };
            self.remote.stream = Some(Stream { device, since: crate::util::now_secs() });
        }
        let device = self.remote.stream.as_ref().map(|s| s.device.clone()).unwrap_or_default();
        if !device.is_empty() { self.remote.last_device = device.clone(); }
        crate::log!("remote play: streaming to {device:?}");
        self.remote_mark_played(&device);
        let title = if device.is_empty() { tr!("Playing remotely") } else { tr!("Playing remotely on {device}", device) };
        self.notify(Cat::System, crate::toast::INFO, "cast", &title, &tr!("End it from the Control Center"), Action::None, "remote-stream", false);
        self.stream_changed();
    }

    /// The device stopped streaming (`from_sunshine`: Sunshine said so; else it was ended here).
    pub fn stream_end(&mut self, from_sunshine: bool) {
        let Some(st) = self.remote.stream.take() else { return };
        crate::log!("remote play: stream to {:?} ended ({})", st.device, if from_sunshine { "by the device" } else { "here" });
        self.remote_mark_played(&st.device);
        self.toast(&tr!("Remote play ended"), &st.device, "cast", crate::toast::INFO);
        self.stream_changed();
    }

    /// "End remote play" (the Control Center's card): Sunshine closes what the device plays, so
    /// the device goes back to its list.
    pub fn stream_stop(&mut self) {
        let host = self.remote.seen.host.clone();
        let login = self.remote_login();
        self.stream_end(false);
        if demo() { return; }
        quietly(move || {
            let (Some(h), Some((u, p))) = (host, login) else { return Ok(()) };
            // An older Sunshine without the call: a restart ends the stream as surely.
            h.close_app((&u, &p)).or_else(|_| h.restart().map_err(remote::ApiError::Other))
        }, |app, r| if let Err(e) = r {
            audio::play(Sound::Error);
            app.toast(&tr!("Remote play didn't end"), &e.words(), "cast", crate::toast::FAILED);
        });
    }

    fn stream_changed(&mut self) {
        let st = self.remote.stream.clone();
        let ui = self.ui();
        // The Control Center open: its card comes or goes before the others, so the focus moves
        // along with the card it was on.
        let (was, now) = (ui.st().get_cc_remote_on(), st.is_some());
        if self.overlay == Overlay::ControlCenter && self.zone == Z_CONTROL_CENTER && was != now {
            let o = if self.live.is_empty() { 0 } else { 2 };
            if now && self.idx >= o { self.set_focus(Z_CONTROL_CENTER, self.idx + 1); }
            if !now && self.idx > o { self.set_focus(Z_CONTROL_CENTER, self.idx - 1); }
        }
        ui.st().set_cc_remote_on(now);
        ui.st().set_cc_remote_title(st.map(|s| if s.device.is_empty() { tr!("Another device") } else { s.device }).unwrap_or_default().into());
        if self.overlay == Overlay::ControlCenter { self.cc_push(); }
        self.remote_rows_changed();
    }

    // ------------------------------------------------------------ the card

    fn remote_open_card(&mut self) {
        if let Some(p) = self.remote.seen.pending.first().cloned() {
            return self.remote_card_pin(p);
        }
        audio::play(Sound::Select);
        self.remote.card = Card::default();
        self.remote_card_show();
    }

    fn remote_card_pin(&mut self, p: Pending) {
        audio::play(Sound::Select);
        self.remote.card = Card { mode: CardMode::Pin, pending: p, ..Default::default() };
        self.remote_card_show();
    }

    fn remote_card_show(&mut self) {
        if self.overlay != Overlay::Remote {
            // Paired from Settings, Settings stays behind the card (from Home, Home does).
            self.ui().st().set_remote_over_settings(self.overlay == Overlay::Settings);
            self.push_overlay(Overlay::Remote, Z_REMOTE, 0);
            self.ui().invoke_focus_root();
        }
        self.remote_card_push();
    }

    /// The card closed (Back, or done).
    pub fn remote_card_closed(&mut self) {
        match self.remote.card.mode {
            CardMode::Pin => { let id = self.remote.card.pending.id.clone(); self.remote.dismissed.insert(id); }
            CardMode::Login => {
                self.remote_stop_login(true);
                if !self.cfg.lock().unwrap().remote_away { self.remote.ts_busy.clear(); }
            }
            CardMode::Waiting | CardMode::Paired => {}
        }
    }

    pub fn act_remote(&mut self, a: Act) {
        let c = &mut self.remote.card;
        if c.busy { return; }
        if c.mode != CardMode::Pin {
            if matches!(a, Act::Back | Act::Confirm) { self.back(); }
            return;
        }
        match a {
            Act::Left if c.pos > 0 => c.pos -= 1,
            Act::Right if c.pos < 3 => c.pos += 1,
            Act::Up => c.digits[c.pos] = Some(c.digits[c.pos].map_or(0, |d| (d + 1) % 10)),
            Act::Down => c.digits[c.pos] = Some(c.digits[c.pos].map_or(9, |d| (d + 9) % 10)),
            Act::Confirm if c.digits.iter().all(Option::is_some) => return self.remote_pair(),
            // Not all typed: on to the next digit (✕ moves along, as on a console's PIN pad).
            Act::Confirm => { c.digits[c.pos].get_or_insert(0); c.pos = (c.pos + 1).min(3); }
            Act::Back => return self.back(),
            _ => return,
        }
        c.error.clear();
        audio::play(Sound::Move);
        self.remote_card_push();
    }

    /// Keys on the card: digits type the PIN, Backspace takes one back. Others: false.
    pub fn remote_key(&mut self, text: &str) -> bool {
        let c = &mut self.remote.card;
        if c.mode != CardMode::Pin || c.busy { return false; }
        if let Some(d) = text.chars().next().filter(|ch| text.chars().count() == 1 && ch.is_ascii_digit()) {
            c.digits[c.pos] = Some(d as u8 - b'0');
            c.error.clear();
            let last = c.pos == 3;
            c.pos = (c.pos + 1).min(3);
            audio::play(Sound::Key);
            if last && c.digits.iter().all(Option::is_some) { self.remote_pair(); } else { self.remote_card_push(); }
            return true;
        }
        if text == "\u{8}" {
            if c.digits[c.pos].is_none() && c.pos > 0 { c.pos -= 1; }
            c.digits[c.pos] = None;
            audio::play(Sound::Erase);
            self.remote_card_push();
            return true;
        }
        false
    }

    /// Mouse: a digit's box (0–3) selects it, 10 pairs, negative closes.
    pub fn click_remote(&mut self, idx: i32) {
        if idx < 0 { return self.back(); }
        if self.remote.card.mode != CardMode::Pin { return self.back(); }
        match idx {
            0..=3 => { self.remote.card.pos = idx as usize; audio::play(Sound::Move); self.remote_card_push(); }
            10 => self.act_remote(Act::Confirm),
            _ => {}
        }
    }

    fn remote_pair(&mut self) {
        let c = &mut self.remote.card;
        let pin: String = c.digits.iter().map(|d| char::from(b'0' + d.unwrap_or(0))).collect();
        let pending = c.pending.clone();
        c.busy = true;
        audio::play(Sound::Select);
        self.remote_card_push();
        if demo() { return self.remote_paired(Ok(true)); }
        let (Some(host), Some((u, p))) = (self.remote.seen.host.clone(), self.remote_login()) else { return };
        task(false, move |_| host.pair((&u, &p), &pending, &pin), move |app, r| app.remote_paired(r));
    }

    fn remote_paired(&mut self, r: Result<bool, remote::ApiError>) {
        self.remote.card.busy = false;
        match r {
            Ok(true) => {
                self.remote.dismissed.remove(&self.remote.card.pending.id);
                if demo() {
                    let p = self.remote.card.pending.clone();
                    self.remote.seen.pending.retain(|q| q.id != p.id);
                    self.remote.seen.clients.push(Client { name: p.name, uuid: p.id });
                }
                audio::play(Sound::Complete);
                let name = self.remote.card.pending.name.clone();
                self.note_setting(SId::RemotePair, &tr!("{name} is paired · choose SwarmPlay on it to play", name), 1);
                // A moment's tick on the card, then it goes.
                self.remote.card.mode = CardMode::Paired;
                self.remote_card_push();
                let id = self.remote.card.pending.id.clone();
                slint::Timer::single_shot(std::time::Duration::from_millis(1400), move || with_app(move |app| {
                    if app.overlay == Overlay::Remote && app.remote.card.mode == CardMode::Paired && app.remote.card.pending.id == id { app.back(); }
                }));
            }
            other => {
                let c = &mut self.remote.card;
                c.error = match other { Ok(_) => tr!("That isn't the PIN {name} shows · try again", name = c.pending.name), Err(e) => e.words() };
                c.digits = [None; 4];
                c.pos = 0;
                audio::play(Sound::Error);
                self.remote_card_push();
            }
        }
    }

    fn remote_card_push(&self) {
        let ui = self.ui();
        let c = &self.remote.card;
        let (title, text) = match c.mode {
            CardMode::Waiting => (tr!("Pair a device"), tr!("On your phone, tablet, TV or other PC, open SwarmPlay Link or Moonlight and choose this PC. The PIN it shows goes here.")),
            CardMode::Pin => (tr!("Pair {name}?", name = c.pending.name), tr!("Type the 4-digit PIN that {name} shows.", name = c.pending.name)),
            CardMode::Login => (tr!("Sign in to Tailscale"), tr!("Scan this with your phone, or open the address on any device, and sign in. It's free; use the same account on every device.")),
            CardMode::Paired => (tr!("{name} is paired", name = c.pending.name), tr!("Choose SwarmPlay on it to play.")),
        };
        ui.st().set_remote_mode(c.mode as i32);
        ui.st().set_remote_title(title.into());
        ui.st().set_remote_text(text.into());
        ui.st().set_remote_host(self.remote_host_name().into());
        let digits: Vec<i32> = c.digits.iter().map(|d| d.map_or(-1, i32::from)).collect();
        ui.st().set_remote_digits(std::rc::Rc::new(slint::VecModel::from(digits)).into());
        ui.st().set_remote_pos(c.pos as i32);
        ui.st().set_remote_busy(c.busy);
        ui.st().set_remote_error(c.error.clone().into());
        ui.st().set_remote_url(c.url.clone().into());
        ui.st().set_remote_qr(if c.url.is_empty() { slint::Image::default() } else { qr_image(&c.url) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_says_what_and_how_far() {
        assert_eq!(percent("Sunshine", 50, 200), "Downloading Sunshine… 25%");
        assert_eq!(percent("Tailscale", 5, 0), "Downloading Tailscale… 0%");
    }

    #[test]
    fn a_login_needs_both_halves() {
        let mut c = crate::config::Config::default();
        assert!(login_of(&c).is_none());
        c.remote_user = "swarmplay".into();
        assert!(login_of(&c).is_none());
        c.remote_pass = "x".into();
        assert_eq!(login_of(&c), Some(("swarmplay".into(), "x".into())));
    }

    #[test]
    fn device_names_are_made_safe() {
        assert_eq!(clean_name("  iPhone de Ana \n"), "iPhone de Ana");
        assert_eq!(clean_name("a\u{7}b"), "ab");
        assert_eq!(clean_name(&"x".repeat(200)).len(), 64);
    }

    #[test]
    fn the_top_card_says_the_first_thing_that_needs_you() {
        assert_eq!(health(false, false, true, false, false, false, false), Health::Off);
        assert_eq!(health(true, true, true, false, false, false, false), Health::Busy, "turning on says so first");
        assert_eq!(health(true, false, false, false, false, false, false), Health::Checking);
        assert_eq!(health(true, false, true, false, true, false, false), Health::Stopped);
        assert_eq!(health(true, false, true, true, false, false, false), Health::Login);
        assert_eq!(health(true, false, true, true, true, true, false), Health::Screen);
        assert_eq!(health(true, false, true, true, true, false, false), Health::Ready);
        assert_eq!(health(true, false, true, true, true, true, true), Health::Streaming, "a device that streams sees the screen");
    }

    #[test]
    fn the_log_starts_and_ends_streams_only_when_it_changes() {
        // First look: a stream going on is picked up; an old "disconnected" ends nothing.
        assert_eq!(stream_step(None, Some(true), true, false), Some(true));
        assert_eq!(stream_step(None, Some(false), true, true), None, "heard from Sunshine's command before the log says so");
        // Unchanged: nothing, even when SwarmPlay knows better.
        assert_eq!(stream_step(Some(Some(false)), Some(false), true, true), None);
        // The device connected, then left.
        assert_eq!(stream_step(Some(Some(false)), Some(true), true, false), Some(true));
        assert_eq!(stream_step(Some(Some(false)), Some(true), true, true), None, "already on");
        assert_eq!(stream_step(Some(Some(true)), Some(false), true, true), Some(false));
        // Sunshine stopped: no stream can go on.
        assert_eq!(stream_step(Some(Some(true)), None, false, true), Some(false));
        assert_eq!(stream_step(Some(Some(true)), None, false, false), None);
        // Restarted: its new log says nothing yet.
        assert_eq!(stream_step(Some(Some(true)), None, true, true), None);
    }

    #[test]
    fn a_stopped_sunshine_is_started_again_less_and_less_often_then_left() {
        let mut r = Revive { since: Some(0.0), next: REVIVE[0], ..Default::default() };
        assert_eq!(revive_step(&r, 5.0), ReviveStep::Wait, "systemd may bring it back by itself first");
        assert_eq!(revive_step(&r, 10.0), ReviveStep::Try);
        r.busy = true;
        assert_eq!(revive_step(&r, 11.0), ReviveStep::Wait, "one try at a time");
        r.busy = false;
        r.tries = REVIVE.len();
        r.next = 0.0;
        assert_eq!(revive_step(&r, 1000.0), ReviveStep::GiveUp);
        r.gave_up = true;
        assert_eq!(revive_step(&r, 5000.0), ReviveStep::Wait, "told once");
        assert!(REVIVE.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn the_tailscale_name_is_shortened() {
        assert_eq!(short_name("living-room.tail1234.ts.net"), "living-room");
        assert_eq!(short_name("pc"), "pc");
    }
}

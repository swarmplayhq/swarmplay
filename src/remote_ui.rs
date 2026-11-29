//! Settings → Remote play (src/remote.rs, src/tailnet.rs), and its card: the PIN a device shows
//! when it pairs, or the code to scan to sign in to Tailscale.
//!
//! Every step that talks to Sunshine or Tailscale runs off the UI thread; the rows show what's
//! going on ("Downloading Sunshine… 45%") and what went wrong. While Settings or the card is
//! open, a look every few seconds keeps the rows current, and a device asking to pair opens the
//! card with its name.

use crate::app::*;
use crate::SettingData;
use crate::audio::{self, Sound};
use crate::remote::{self, Client, Pending, Sunshine};
use crate::settings::SId;
use crate::tailnet::{self, Tailscale};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tr::tr;

/// The section's key (settings.rs matches on it).
pub const SECTION: &str = "REMOTE PLAY";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CardMode {
    /// Waiting for a device to ask (Pair a device pressed before any did).
    #[default]
    Waiting,
    /// The PIN `pending` shows.
    Pin,
    /// Tailscale's sign-in page, as a code to scan.
    Login,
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
    /// A device pressed once: pressed again, it's removed.
    pub remove_armed: Option<String>,
    /// Devices whose pairing card was closed: it doesn't open again by itself for them.
    dismissed: HashSet<String>,
    pub card: Card,
    /// The sign-in in progress (`tailscale login`), and the flag that stops watching it.
    login: Option<std::process::Child>,
    login_stop: Option<Arc<AtomicBool>>,
}

fn login_of(cfg: &crate::config::Config) -> Option<(String, String)> {
    (!cfg.remote_user.is_empty() && !cfg.remote_pass.is_empty()).then(|| (cfg.remote_user.clone(), cfg.remote_pass.clone()))
}

/// A stand-in for screenshots (scripts/ui_matrix.py): remote play on, one device paired and
/// another waiting with its PIN, Tailscale connected.
fn demo() -> bool { std::env::var_os("SWARMPLAY_REMOTE_DEMO").is_some() }

fn demo_seen() -> Seen {
    Seen {
        running: true,
        login_ok: true,
        clients: vec![Client { name: "iPhone".into(), uuid: "demo-1".into() }],
        pending: vec![Pending { id: "0123456789abcdef0123456789abcdef".into(), name: "Pixel 8".into() }],
        ts_status: tailnet::Status { state: "Running".into(), name: "living-room.tail1234.ts.net".into(), ip: "100.78.148.55".into(), online: 2, ..Default::default() },
        ..Default::default()
    }
}

/// Look at Sunshine and Tailscale (slow: programs and a web request; off the UI thread).
fn look(login: Option<(String, String)>, on: bool) -> Seen {
    if demo() { return demo_seen(); }
    let host = remote::find();
    let mut seen = Seen { running: host.as_ref().is_some_and(|h| h.active()), ..Default::default() };
    if let (Some(h), true) = (&host, seen.running) {
        seen.cant_capture = h.cant_capture();
        if let (Some((u, p)), true) = (&login, on) {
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
    seen.host = host;
    seen.ts = tailnet::find();
    seen.ts_status = seen.ts.as_ref().map(|t| t.status()).unwrap_or_default();
    seen
}

/// A download's progress, as a row says it.
fn percent(what: &str, done: u64, total: u64) -> String {
    let pct = if total > 0 { (done * 100 / total).min(100) } else { 0 };
    tr!("Downloading {what}… {pct}%", what, pct)
}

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

/// Turn remote play on: find Sunshine (or download SwarmPlay's), let it make controllers, give
/// it SwarmPlay's login, put SwarmPlay in its apps, start it and wait for it to answer.
fn turn_on(saved: Option<(String, String)>, say: &dyn Fn(String)) -> Result<(String, String, Option<String>), String> {
    say(tr!("Looking for Sunshine…"));
    let host = match remote::find() {
        Some(h) => h,
        None if remote::own_supported() => {
            remote::install_own(&|d, t| say(percent("Sunshine", d, t)))?;
            remote::find().ok_or_else(|| tr!("Sunshine's download couldn't be unpacked"))?
        }
        None => return Err(tr!("Install Sunshine from your system's app store first")),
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
    host.wait_up((&login.0, &login.1), 40).map_err(|e| e.words())?;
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
        None => return Err(tr!("Install Tailscale from your system's app store first")),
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
    if status.down { return Err(tr!("Tailscale didn't start")); }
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

    /// Settings → Remote play.
    pub fn remote_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let r = &self.remote;
        let s = &r.seen;
        let host = self.remote_host_name();
        let (on, away) = (cfg.remote_play || demo(), cfg.remote_away || demo());
        let mut rows = Vec::new();
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };

        let mut t = row(2, &tr!("Remote play"));
        t.on = on;
        (t.hint, t.hint_kind) = if !r.busy.is_empty() {
            (r.busy.clone().into(), 0)
        } else if !r.error.is_empty() {
            (r.error.clone().into(), 2)
        } else if !on {
            (tr!("Play on your phone, tablet, TV or another PC with the free Moonlight app · SwarmPlay sets up Sunshine, the streaming part, for you").into(), 0)
        } else if !r.looked {
            ("".into(), 0)
        } else if !s.running {
            (tr!("Sunshine isn't running · turn this off and on to start it again").into(), 2)
        } else if !s.login_ok {
            (tr!("Sunshine doesn't take SwarmPlay's login any more · turn this off and on to fix it").into(), 2)
        } else {
            (tr!("On · in Moonlight, choose {host}", host).into(), 1)
        };
        rows.push((SId::RemotePlay, t));

        let ready = on && r.looked && s.running && s.login_ok;
        if ready && s.cant_capture {
            let mut t = row(4, &tr!("Sunshine can't see the screen"));
            (t.value, t.value_kind) = (tr!("Fix").into(), 3);
            (t.hint, t.hint_kind) = (tr!("This PC hasn't let it share the screen · pressing asks again: say yes on this PC").into(), 2);
            rows.push((SId::RemoteScreen, t));
        }
        if ready {
            let mut t = row(4, &tr!("Pair a device"));
            (t.value, t.value_kind) = match s.pending.first() {
                Some(p) => (tr!("{name} is waiting", name = p.name).into(), 3),
                None => (tr!("Pair").into(), 0),
            };
            t.hint = tr!("Open Moonlight on the device and choose {host}: the PIN it shows goes here", host).into();
            rows.push((SId::RemotePair, t));
            for (n, c) in s.clients.iter().enumerate() {
                let mut t = row(4, &c.name);
                let armed = r.remove_armed.as_deref() == Some(c.uuid.as_str());
                (t.value, t.value_kind) = if armed { (tr!("Press again to remove").into(), 2) } else { (tr!("Remove").into(), 0) };
                t.hint = tr!("Paired · it can play on this PC").into();
                t.danger = armed;
                rows.push((SId::RemoteDevice(n as u16), t));
            }
        }

        let ts = &s.ts_status;
        let mut t = row(2, &tr!("Play away from home"));
        t.on = away;
        (t.hint, t.hint_kind) = if !r.ts_busy.is_empty() {
            (r.ts_busy.clone().into(), 0)
        } else if !r.ts_error.is_empty() {
            (r.ts_error.clone().into(), 2)
        } else if !away {
            (tr!("Through Tailscale, a free private network between your devices · works even when your internet provider blocks connections from outside · the device needs the Tailscale app too").into(), 0)
        } else if !r.looked {
            ("".into(), 0)
        } else if ts.running() {
            (tr!("Connected as {name} · {n} of your devices online", name = ts.name, n = ts.online).into(), 1)
        } else {
            (tr!("Tailscale isn't connected · turn this off and on to sign in").into(), 2)
        };
        rows.push((SId::RemoteAway, t));

        if on {
            let mut t = row(4, &tr!("Address for Moonlight"));
            let lan = remote::lan_address();
            let away = (away && ts.running() && !ts.ip.is_empty()).then(|| tr!("{ip} away from home", ip = ts.ip));
            t.value = [lan, away].into_iter().flatten().collect::<Vec<_>>().join(" · ").into();
            t.hint = tr!("Only if the device doesn't find {host} by itself: add it in Moonlight with the + button", host).into();
            rows.push((SId::RemoteAddress, t));
            if let Some((u, p)) = login_of(cfg) {
                let mut t = row(4, &tr!("Sunshine's web page"));
                t.value = tr!("Open").into();
                t.hint = tr!("User {u} · password {p} · for options SwarmPlay doesn't show", u, p).into();
                rows.push((SId::RemoteWeb, t));
            }
        }
        rows
    }

    /// The section's line on Settings' first page.
    pub fn remote_section_note(&self) -> (String, i32) {
        let s = &self.remote.seen;
        if !self.remote_on() { return (String::new(), 0); }
        match s.pending.first() {
            Some(p) => (tr!("{name} is waiting", name = p.name), 2),
            None if s.running && s.login_ok => (tr!("On"), 1),
            None => (String::new(), 0),
        }
    }

    /// A switch of this section moved.
    pub fn remote_change(&mut self, id: SId, dir: i32) -> bool {
        match id {
            SId::RemotePlay => self.remote_switch(dir > 0),
            SId::RemoteAway => self.away_switch(dir > 0),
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
            SId::RemotePair => self.remote_open_card(),
            SId::RemoteScreen => self.remote_fix_screen(),
            SId::RemoteDevice(n) => self.remote_remove(n as usize),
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
            _ => return false,
        }
        true
    }

    fn remote_switch(&mut self, on: bool) {
        if !self.remote.busy.is_empty() { return; }
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        self.remote.error.clear();
        if !on {
            self.save_cfg(|c| c.remote_play = false);
            let host = self.remote.seen.host.clone();
            self.remote.busy = tr!("Stopping Sunshine…");
            self.refresh_settings();
            return task(false, move |_| host.map_or(Ok(()), |h| h.stop()), |app, r: Result<(), String>| {
                if let Err(e) = r { app.remote.error = tr!("Sunshine didn't stop: {e}", e); }
            });
        }
        self.save_cfg(|c| c.remote_play = true);
        self.remote.busy = tr!("Looking for Sunshine…");
        self.refresh_settings();
        let saved = self.remote_login();
        task(false, move |say| turn_on(saved, say), |app, r| match r {
            Ok((u, p, warning)) => {
                app.save_cfg(|c| (c.remote_user, c.remote_pass) = (u, p));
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
            Ok(false) => app.away_sign_in(false),
            Err(e) => { app.remote.ts_error = tr!("Didn't turn on: {e}", e); audio::play(Sound::Error); }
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
            Err(_) => { app.remote.ts_error = tr!("Tailscale's sign-in didn't open"); audio::play(Sound::Error); }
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
            Ok(()) => app.note_setting(SId::RemoteScreen, &tr!("Look at this PC's screen in a few seconds and allow sharing it"), 1),
            Err(e) => { app.note_setting(SId::RemoteScreen, &tr!("Didn't work: {e}", e), 2); audio::play(Sound::Error); }
        });
    }

    fn remote_remove(&mut self, n: usize) {
        let Some(client) = self.remote.seen.clients.get(n).cloned() else { return };
        if self.remote.remove_armed.as_deref() != Some(client.uuid.as_str()) {
            audio::play(Sound::Move);
            self.remote.remove_armed = Some(client.uuid);
            return self.refresh_settings();
        }
        let (Some(host), Some((u, p))) = (self.remote.seen.host.clone(), self.remote_login()) else { return };
        self.remote.remove_armed = None;
        audio::play(Sound::Select);
        task(false, move |_| host.unpair((&u, &p), &client.uuid).map_err(|e| e.words()), move |app, r| match r {
            Ok(()) => app.note_setting(SId::RemotePair, &tr!("{name} was removed · it has to pair again to play", name = client.name), 0),
            Err(e) => { app.note_setting(SId::RemotePair, &tr!("Didn't remove it: {e}", e), 2); audio::play(Sound::Error); }
        });
    }

    /// Rows that show `busy` changed: rebuild Settings if it's open.
    fn remote_rows_changed(&mut self) {
        if self.overlay == Overlay::Settings { self.refresh_settings(); }
    }

    /// Every second (App::tick): a look every few seconds while Settings or the card is open.
    pub fn remote_tick(&mut self) {
        if !matches!(self.overlay, Overlay::Settings | Overlay::Remote) {
            self.remote.ticks = 0;
            return;
        }
        if self.remote.ticks % 3 == 0 { self.remote_look(); }
        self.remote.ticks += 1;
    }

    /// Look at Sunshine and Tailscale again, then show what changed.
    pub fn remote_look(&mut self) {
        if self.remote.looking { return; }
        self.remote.looking = true;
        let (login, on) = { let c = self.cfg.lock().unwrap(); (login_of(&c), c.remote_play) };
        std::thread::spawn(move || {
            let seen = look(login, on);
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.remote_seen(seen)));
        });
    }

    fn remote_seen(&mut self, seen: Seen) {
        self.remote.looking = false;
        let changed = !self.remote.looked || seen != self.remote.seen;
        self.remote.looked = true;
        // A device that stopped waiting can't be dismissed any more.
        self.remote.dismissed.retain(|id| seen.pending.iter().any(|p| &p.id == id));
        self.remote.seen = seen;
        let ask = self.remote.seen.pending.iter().find(|p| !self.remote.dismissed.contains(&p.id)).cloned();
        if let Some(p) = ask {
            let on_card = self.overlay == Overlay::Remote && self.remote.card.mode == CardMode::Waiting;
            let in_section = self.overlay == Overlay::Settings && self.settings_headers.get(self.settings_section).map(String::as_str) == Some(SECTION);
            if on_card || in_section {
                self.remote_card_pin(p);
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
            CardMode::Waiting => {}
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
        let (Some(host), Some((u, p))) = (self.remote.seen.host.clone(), self.remote_login()) else { return };
        let c = &mut self.remote.card;
        let pin: String = c.digits.iter().map(|d| char::from(b'0' + d.unwrap_or(0))).collect();
        let pending = c.pending.clone();
        c.busy = true;
        audio::play(Sound::Select);
        self.remote_card_push();
        task(false, move |_| host.pair((&u, &p), &pending, &pin), move |app, r| {
            app.remote.card.busy = false;
            match r {
                Ok(true) => {
                    if app.overlay == Overlay::Remote { app.back(); }
                    app.remote.dismissed.remove(&app.remote.card.pending.id);
                    audio::play(Sound::Select);
                    let name = app.remote.card.pending.name.clone();
                    app.note_setting(SId::RemotePair, &tr!("{name} is paired · choose SwarmPlay on it to play", name), 1);
                }
                other => {
                    let c = &mut app.remote.card;
                    c.error = match other { Ok(_) => tr!("That isn't the PIN {name} shows · try again", name = c.pending.name), Err(e) => e.words() };
                    c.digits = [None; 4];
                    c.pos = 0;
                    audio::play(Sound::Error);
                    app.remote_card_push();
                }
            }
        });
    }

    fn remote_card_push(&self) {
        let ui = self.ui();
        let c = &self.remote.card;
        let host = self.remote_host_name();
        let (title, text) = match c.mode {
            CardMode::Waiting => (tr!("Pair a device"), tr!("On your phone, tablet, TV or other PC, open Moonlight and choose {host}. Its PIN goes here.", host)),
            CardMode::Pin => (tr!("Pair {name}?", name = c.pending.name), tr!("Type the 4-digit PIN that {name} shows.", name = c.pending.name)),
            CardMode::Login => (tr!("Sign in to Tailscale"), tr!("Scan this with your phone, or open the address on any device, and sign in. It's free; use the same account on every device.")),
        };
        ui.set_remote_mode(c.mode as i32);
        ui.set_remote_title(title.into());
        ui.set_remote_text(text.into());
        let digits: Vec<i32> = c.digits.iter().map(|d| d.map_or(-1, i32::from)).collect();
        ui.set_remote_digits(std::rc::Rc::new(slint::VecModel::from(digits)).into());
        ui.set_remote_pos(c.pos as i32);
        ui.set_remote_busy(c.busy);
        ui.set_remote_error(c.error.clone().into());
        ui.set_remote_url(c.url.clone().into());
        ui.set_remote_qr(if c.url.is_empty() { slint::Image::default() } else { qr_image(&c.url) });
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
}

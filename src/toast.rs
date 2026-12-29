//! Notifications, as a console's. Every notice goes through `App::notify`: it's kept in a list
//! (7 days, 100 at most, saved between starts), and, by the rules in Settings → Notifications,
//! also shown: in the launcher as a stack of small cards at the top right (up to three, the newest
//! on top), over a game through the overlay, or as a desktop notification when SwarmPlay is in
//! the background. Each one can lead somewhere (play, the download, the log, restart to update);
//! the list opens from the Control Center, or with PS while one shows.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::{NoteRow, ToastData};
use serde::{Deserialize, Serialize};
use tr::tr;

/// How a notification is coloured (ui: 0 info, 1 done, 2 needs a look, 3 failed).
pub const INFO: i32 = 0;
pub const DONE: i32 = 1;
pub const WARN: i32 = 2;
pub const FAILED: i32 = 3;

/// What a notification sounds like: something done rings up, something failed is a low knock,
/// anything else the usual chime.
pub fn note_sound(kind: i32) -> Sound {
    match kind {
        DONE => Sound::Complete,
        FAILED => Sound::Error,
        _ => Sound::Notify,
    }
}

const KEEP_SECS: f64 = 7.0 * 86400.0;
const KEEP_MAX: usize = 100;
const STACK: usize = 3;
/// How long a card in the stack takes to slide away (ui/app.slint), before it's gone.
const LEAVE_MS: u64 = 320;
/// The list's group heading and row heights, in design px (ui/screens/control-center.slint).
const NOTE_HEAD: f32 = 52.0;
const NOTE_ROW: f32 = 82.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cat { Downloads, Installs, Games, Updates, Catalog, System }

/// The kinds, as Settings → Notifications names them. The names are also what the config keeps
/// (notify_off), so they stay English; `cat_label` is what's shown.
pub const CATS: [(Cat, &str); 6] = [
    (Cat::Downloads, "Downloads"), (Cat::Installs, "Installs"), (Cat::Games, "Games"),
    (Cat::Updates, "Updates"), (Cat::Catalog, "New in the catalog"), (Cat::System, "Controller & system"),
];

/// Where a notification leads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Action {
    #[default]
    None,
    /// That download, on the Downloads page.
    Downloads(String),
    /// The game installed at this folder: play it.
    Play(String),
    /// A file to open (a log, a screenshot).
    File(String),
    /// Restart SwarmPlay (an update is waiting).
    Restart,
    /// A Settings section, by its header ("UPDATES", "STORAGE").
    Settings(String),
    /// The Library, newest first.
    Library,
    /// A screenshot or recording, in the Media gallery.
    Media(String),
    /// Rest mode is a minute away (the sleep timer, src/os/power_ui.rs): stay on instead.
    StayOn,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub cat: Cat,
    pub kind: i32,
    pub icon: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub action: Action,
    /// Same key: replaces the earlier one (the same download, the same battery).
    #[serde(default)]
    pub key: String,
    pub time: f64,
    #[serde(default)]
    pub read: bool,
    /// Shown even in Do not disturb and during games (when "Important only").
    #[serde(default)]
    pub important: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Store {
    pub notes: Vec<Note>,
    next: u64,
}

impl Store {
    fn path() -> std::path::PathBuf {
        crate::util::config_dir().join("notifications.json")
    }

    pub fn load() -> Store {
        let mut s: Store = std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        s.prune(crate::util::now_secs());
        s
    }

    pub fn save(&self) {
        if let Ok(j) = serde_json::to_vec(self) { let _ = crate::util::atomic_write(&Self::path(), &j); }
    }

    /// Keep `n` (newest first); one with its key goes. Returns its id.
    pub fn add(&mut self, mut n: Note, now: f64) -> u64 {
        if !n.key.is_empty() { self.notes.retain(|o| o.key != n.key); }
        self.next += 1;
        n.id = self.next;
        n.time = now;
        self.notes.insert(0, n);
        self.prune(now);
        self.next
    }

    fn prune(&mut self, now: f64) {
        self.notes.retain(|n| now - n.time < KEEP_SECS);
        self.notes.truncate(KEEP_MAX);
    }

    pub fn unread(&self) -> usize {
        self.notes.iter().filter(|n| !n.read).count()
    }

    pub fn get(&self, id: u64) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }
}

/// Where a notification shows, besides the list.
#[derive(Debug, PartialEq, Eq)]
pub enum Show { Popup, Overlay, Desktop, ListOnly }

/// The rules in Settings → Notifications, as a pure choice (tested below).
pub struct Rules {
    pub popups: bool,
    /// 0 all, 1 important only, 2 none.
    pub games: u8,
    pub desktop: bool,
    pub dnd_until: f64,
    pub off: Vec<Cat>,
}

pub fn route(r: &Rules, n: &Note, now: f64, in_game: bool, background: bool) -> Show {
    if !r.popups || r.off.contains(&n.cat) { return Show::ListOnly; }
    if now < r.dnd_until && !n.important { return Show::ListOnly; }
    if in_game {
        return match r.games { 0 => Show::Overlay, 1 if n.important => Show::Overlay, _ => Show::ListOnly };
    }
    if background { if r.desktop { Show::Desktop } else { Show::ListOnly } } else { Show::Popup }
}

/// A pop-up would cover the start-up logo or the start screen: it's held until Home.
fn waits_for_home(intro: bool, start_screen: bool) -> bool { intro || start_screen }

/// Of the pop-ups held (oldest first), the ones to show: as many as fit, newest first.
fn newest_held(held: &[u64]) -> Vec<u64> { held.iter().rev().take(STACK).copied().collect() }

/// "now", "5 min", "2 h", "yesterday", "3 days".
pub fn age(now: f64, t: f64) -> String {
    let s = (now - t).max(0.0);
    if s < 60.0 { tr!("now") } else if s < 3600.0 { tr!("{} min", (s / 60.0) as u64) }
    else if s < 86400.0 { tr!("{} h", (s / 3600.0) as u64) } else if s < 2.0 * 86400.0 { tr!("yesterday") }
    else { let d = (s / 86400.0) as u64; tr!("{n} day" | "{n} days" % d) }
}

/// Games' names → the setting's words for "during games". These, DND's and the kinds' names are
/// the config's values (English keys); the `*_label` functions are what Settings shows.
pub const DURING_GAMES: [&str; 3] = ["All", "Important only", "None"];
pub const DURATIONS: [u32; 3] = [4, 6, 10];
pub const DND: [&str; 4] = ["Off", "For 1 hour", "Until tomorrow", "Until turned off"];

/// A kind of notification (CATS' name), as shown.
pub fn cat_label(name: &str) -> String {
    cat_text(name).unwrap_or_else(|| name.to_string())
}

fn cat_text(name: &str) -> Option<String> {
    Some(match name {
        "Downloads" => tr!("Downloads"),
        "Installs" => tr!("Installs"),
        "Games" => tr!("Games"),
        "Updates" => tr!("Updates"),
        "New in the catalog" => tr!("New in the catalog"),
        "Controller & system" => tr!("Controller & system"),
        _ => return None,
    })
}

/// "During games" (DURING_GAMES' value), as shown.
pub fn during_games_label(key: &str) -> String {
    during_games_text(key).unwrap_or_else(|| key.to_string())
}

fn during_games_text(key: &str) -> Option<String> {
    Some(match key {
        "All" => tr!("Notifications" => "All"),
        "Important only" => tr!("Important only"),
        "None" => tr!("Notifications" => "None"),
        _ => return None,
    })
}

/// Do not disturb (DND's value), as shown.
pub fn dnd_label(key: &str) -> String {
    dnd_text(key).unwrap_or_else(|| key.to_string())
}

fn dnd_text(key: &str) -> Option<String> {
    Some(match key {
        "Off" => tr!("Off"),
        "For 1 hour" => tr!("For 1 hour"),
        "Until tomorrow" => tr!("Until tomorrow"),
        "Until turned off" => tr!("Until turned off"),
        _ => return None,
    })
}

/// How long a pop-up stays (DURATIONS' value).
pub fn duration_label(secs: u32) -> String {
    tr!("{n} second" | "{n} seconds" % secs)
}

impl App {
    fn rules(&self) -> Rules {
        let c = self.cfg.lock().unwrap();
        Rules {
            popups: c.notify_popups,
            games: DURING_GAMES.iter().position(|g| *g == c.notify_games).unwrap_or(1) as u8,
            desktop: c.notify_desktop,
            dnd_until: c.notify_dnd_until,
            off: CATS.iter().filter(|(_, n)| c.notify_off.iter().any(|o| o == n)).map(|(k, _)| *k).collect(),
        }
    }

    /// A simple notice about SwarmPlay itself (no place to lead to).
    pub fn toast(&mut self, title: &str, sub: &str, icon: &str, kind: i32) {
        // The same message again takes the old one's place, in the list as in the stack.
        self.notify(Cat::System, kind, icon, title, sub, Action::None, &format!("sys:{title}"), false);
    }

    /// Keep a notification and show it where the rules say.
    #[allow(clippy::too_many_arguments)]
    pub fn notify(&mut self, cat: Cat, kind: i32, icon: &str, title: &str, body: &str, action: Action, key: &str, important: bool) {
        let now = crate::util::now_secs();
        let note = Note { id: 0, cat, kind, icon: icon.into(), title: title.into(), body: body.into(), action, key: key.into(), time: now, read: false, important };
        let id = self.notes.add(note.clone(), now);
        self.notes.save();
        self.toast_seq += 1;
        let in_game = self.in_game();
        let background = !in_game && !self.window_focused();
        // Nothing talks over someone's first questions, nor their welcome: it waits in the list.
        let show = match route(&self.rules(), &note, now, in_game, background) {
            Show::Popup if self.first_start() => Show::ListOnly,
            show => show,
        };
        crate::log!("notification: {title} · {:?}", show);
        // A controller coming or going chimed as it did (src/gamepad.rs), up to 10 s ago.
        // Under the logo's chime and on the start screen, news shows without a sound: they have theirs.
        let sound = self.cfg.lock().unwrap().notify_sound && !key.starts_with("pad:") && !self.intro.on && !self.boot.active;
        match show {
            // The start screen asks one thing ("Press the button", who's playing): news waits for Home.
            Show::Popup if waits_for_home(self.intro.on, self.boot.active) => {
                self.popups_held.retain(|i| *i != id);
                self.popups_held.push(id);
            }
            Show::Popup => {
                self.popups.retain(|(i, _)| *i != id);
                self.popups.insert(0, (id, now));
                // A fourth one: the oldest slides away rather than vanishing.
                let over: Vec<u64> = self.popups.iter().map(|(i, _)| *i).filter(|i| !self.popups_leaving.contains(i)).skip(STACK).collect();
                self.retire_popups(&over);
                if sound { audio::play(note_sound(kind)); }
            }
            Show::Overlay => {
                let data = ToastData { title: title.into(), sub: body.into(), icon: icon.into(), kind, id: id as i32, time: tr!("now").into(), leaving: false };
                let seq = self.toast_seq;
                self.ov_toast(&data, seq);
                if sound { audio::play_in_game(note_sound(kind)); }
            }
            Show::Desktop => self.desktop_notice(id),
            Show::ListOnly => {}
        }
        self.push_notes();
    }

    /// Home is in: what came during the start screen shows now, the newest on top, with one sound
    /// for them all. (What a held note was about may have gone from the list meanwhile.)
    pub fn show_held_popups(&mut self) {
        let held = std::mem::take(&mut self.popups_held);
        let known: Vec<u64> = held.into_iter().filter(|i| self.notes.get(*i).is_some_and(|n| !n.read)).collect();
        let show = newest_held(&known);
        let Some(first) = show.first().copied() else { return };
        // A game started meanwhile, or nobody is looking: they're in the list.
        if self.in_game() || !self.window_focused() { return; }
        let now = crate::util::now_secs();
        self.popups.retain(|(i, _)| !show.contains(i));
        for id in show.iter().rev() { self.popups.insert(0, (*id, now)); }
        self.popups.truncate(STACK);
        let kind = self.notes.get(first).map_or(INFO, |n| n.kind);
        if self.cfg.lock().unwrap().notify_sound { audio::play(note_sound(kind)); }
        self.push_notes();
    }

    /// The stack, the Control Center's card and the list, as they are now.
    pub fn push_notes(&mut self) {
        let now = crate::util::now_secs();
        let secs = self.cfg.lock().unwrap().notify_secs.max(2) as f64;
        // Time's up: the card slides away, then goes.
        let due: Vec<u64> = self.popups.iter().filter(|(i, t)| now - t >= secs && !self.popups_leaving.contains(i)).map(|(i, _)| *i).collect();
        self.retire_popups(&due);
        let toasts: Vec<ToastData> = self.popups.iter().filter_map(|(id, _)| self.notes.get(*id)).map(|n| ToastData {
            title: n.title.clone().into(), sub: n.body.clone().into(), icon: n.icon.clone().into(), kind: n.kind, id: n.id as i32, time: age(now, n.time).into(),
            leaving: self.popups_leaving.contains(&n.id),
        }).collect();
        sync_rows(&self.toast_model, toasts, |t| t.id);
        let ui = self.ui();
        ui.st().set_notif_count(self.notes.unread() as i32);
        ui.st().set_notif_last(self.notes.notes.first().map(|n| n.title.clone()).unwrap_or_else(|| tr!("Nothing new")).into());
        if self.overlay == Overlay::Notifications { self.push_note_rows(); }
    }

    /// These cards slide away (ui/app.slint), then leave the stack.
    fn retire_popups(&mut self, ids: &[u64]) {
        if ids.is_empty() { return; }
        self.popups_leaving.extend_from_slice(ids);
        let ids = ids.to_vec();
        slint::Timer::single_shot(std::time::Duration::from_millis(LEAVE_MS), move || with_app(move |app| {
            app.popups.retain(|(i, _)| !ids.contains(i));
            app.popups_leaving.retain(|i| !ids.contains(i));
            app.push_notes();
        }));
    }

    fn push_note_rows(&mut self) {
        let now = crate::util::now_secs();
        // Since midnight here, not UTC's: in the evening in Brazil it's already tomorrow there.
        let tm = crate::util::local_time();
        let today = now - (tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec) as f64;
        let mut last_group = 0;
        let mut y = 0.0;
        let rows: Vec<NoteRow> = self.notes.notes.iter().map(|n| {
            let group = if n.time >= today { 1 } else { 2 };
            let header = if group != last_group { last_group = group; if group == 1 { tr!("Today") } else { tr!("Earlier") } } else { String::new() };
            // The list's heights (ui/screens/control-center.slint): a heading, then the row.
            if !header.is_empty() { y += NOTE_HEAD; }
            let row = NoteRow { group: header.into(), title: n.title.clone().into(), body: n.body.clone().into(), age: age(now, n.time).into(),
                kind: n.kind, icon: n.icon.clone().into(), unread: !n.read, has_action: n.action != Action::None, y };
            y += NOTE_ROW;
            row
        }).collect();
        self.ui().st().set_notes(model(rows));
    }

    /// The list of notifications, `focus` (a notification's id) chosen.
    pub fn open_notifications(&mut self, focus: Option<u64>) {
        let i = focus.and_then(|id| self.notes.notes.iter().position(|n| n.id == id)).unwrap_or(0);
        audio::play(Sound::Open);
        self.popups.clear();
        self.push_overlay(Overlay::Notifications, Z_NOTES, i as i32);
        self.push_note_rows();
        // Seen: no longer counted as new.
        for n in &mut self.notes.notes { n.read = true; }
        self.notes.save();
        self.push_notes();
    }

    pub fn act_notifications(&mut self, a: Act) {
        let n = self.notes.notes.len();
        // The rows, then "Clear all" when there's any.
        let last = if n > 0 { n } else { 0 };
        let i = self.idx.max(0) as usize;
        match a {
            Act::Up if i > 0 => self.move_focus(Z_NOTES, i as i32 - 1),
            Act::Down if i < last => self.move_focus(Z_NOTES, i as i32 + 1),
            Act::Back => self.back_soft(),
            // □: this one goes.
            Act::Trailer if i < n => {
                self.notes.notes.remove(i);
                self.notes.save();
                audio::play(Sound::Erase);
                let to = i.min(self.notes.notes.len()) as i32;
                self.set_focus(Z_NOTES, to);
                self.push_notes();
                self.push_note_rows();
            }
            Act::Confirm if i == n && n > 0 => {
                self.notes.notes.clear();
                self.notes.save();
                audio::play(Sound::Back);
                self.set_focus(Z_NOTES, 0);
                self.push_notes();
                self.push_note_rows();
            }
            Act::Confirm if i < n => {
                let action = self.notes.notes[i].action.clone();
                if action != Action::None { self.leave_for(move |app| app.run_note_action(&action)); }
            }
            _ => {}
        }
    }

    /// A card in the stack clicked: where it leads.
    pub fn popup_clicked(&mut self, id: u64) {
        self.popups.retain(|(i, _)| *i != id);
        if let Some(action) = self.notes.get(id).map(|n| n.action.clone()) {
            if action == Action::None { self.open_notifications(Some(id)); } else { self.run_note_action(&action); }
        }
        self.push_notes();
    }

    /// The newest card in the stack, for PS ("press PS to see it").
    pub fn popup_showing(&self) -> Option<u64> {
        self.popups.first().map(|(id, _)| *id)
    }

    pub fn run_note_action(&mut self, action: &Action) {
        match action {
            Action::None => {}
            Action::Downloads(key) => self.open_downloads(Some(key)),
            Action::Play(folder) => {
                let found = self.locals.iter().position(|l| l.l.path.to_string_lossy() == folder.as_str()
                    || l.l.path.starts_with(folder) || std::path::Path::new(folder).starts_with(&l.l.path));
                match found {
                    Some(l) if self.session_for_local(l).is_some() => self.resume_game(None),
                    Some(l) => self.launch(l),
                    None => self.switch_view(0, true),
                }
            }
            Action::File(path) => {
                #[cfg(unix)]
                let _ = std::process::Command::new("xdg-open").arg(path).spawn();
                #[cfg(windows)]
                crate::util::shell_open(std::ffi::OsStr::new(&path));
            }
            Action::Media(path) => { self.open_gallery_at(Some(path)); }
            Action::Restart => self.power_ask(crate::os::power::Power::App),
            Action::Settings(key) => self.open_settings_at(key),
            Action::Library => self.switch_view(1, true),
            Action::StayOn => self.sleep_timer_stay(),
        }
    }

    /// SwarmPlay in the background: the desktop's own notification, with Open leading back.
    fn desktop_notice(&mut self, id: u64) {
        let Some(n) = self.notes.get(id).cloned() else { return };
        let has_action = n.action != Action::None;
        // Windows: the tray icon's notification; clicking it is Open.
        #[cfg(windows)]
        {
            let (title, body) = (n.title.clone(), n.body.clone());
            let open = move || {
                let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                    app.show_window(false);
                    if has_action { app.run_note_action(&n.action); }
                }));
            };
            return crate::tray::notify(&title, &body, Some(Box::new(open)));
        }
        #[cfg(unix)]
        std::thread::spawn(move || {
            let mut cmd = std::process::Command::new("notify-send");
            cmd.args(["-a", "SwarmPlay", "-i", crate::update::ICON_NAME, &n.title, &n.body]);
            if has_action { cmd.arg(format!("--action=open={}", tr!("Open"))); }
            let Ok(out) = cmd.output() else { return };
            if String::from_utf8_lossy(&out.stdout).trim() == "open" {
                let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                    app.to_front();
                    app.run_note_action(&n.action);
                }));
            }
        });
    }

    /// Every 10 s, from the tick: what's worth a notification on its own (the controller, room
    /// left, a download that stopped moving, the VPN).
    pub fn notify_watch(&mut self) {
        let now = crate::util::now_secs();
        if now - self.watch_at < 10.0 { return; }
        let first = self.watch_at == 0.0;
        self.watch_at = now;
        // Controllers that came and went (not the ones there at the start).
        let pads = crate::gamepad::connected();
        if !first {
            let came: Vec<String> = pads.iter().filter(|p| !self.pads_seen.contains(p)).cloned().collect();
            for p in &came {
                self.notify(Cat::System, DONE, "gamepad", &tr!("Controller connected"), &crate::pad_kind::with_battery(p, pads.len(), &crate::battery::controllers()), Action::None, &format!("pad:{p}"), false);
            }
            for p in self.pads_seen.clone().iter().filter(|p| !pads.contains(p)) {
                self.notify(Cat::System, INFO, "gamepad", &tr!("Controller disconnected"), p, Action::None, &format!("pad:{p}"), false);
            }
        }
        self.pads_seen = pads;
        // A controller's battery low: once a charge.
        if let Some(b) = crate::battery::controllers().first().copied() {
            if b.percent <= 15 && !b.plugged && !self.pad_low_told {
                self.pad_low_told = true;
                self.notify(Cat::System, WARN, "gamepad", &tr!("Controller battery {}%", b.percent), &tr!("Charge it soon"), Action::None, "pad-battery", true);
            } else if b.plugged || b.percent > 20 {
                self.pad_low_told = false;
            }
        }
        // Little room where new games go: once a day.
        let day = (now / 86400.0) as i64;
        if day != self.low_space_day {
            if let Some(p) = self.storage_places().into_iter().find(|p| p.default && p.total > 0 && p.free < 20 << 30) {
                self.low_space_day = day;
                let gb = crate::i18n::num(p.free as f64 / (1u64 << 30) as f64, 0);
                self.notify(Cat::System, WARN, "disk", &tr!("Little room left for games"), &tr!("{name} · {gb} GB free", name = p.name, gb),
                    Action::Settings("STORAGE".into()), "low-space", false);
            }
        }
        // Downloads that stopped moving for 10 minutes, or wait for the VPN.
        let jobs = self.downloads.snapshot();
        self.wifi_watch(now, &jobs);
        crate::util::close_idle_http();
        for j in jobs {
            if j.state == crate::downloads::State::Downloading {
                let e = self.dl_moved.entry(j.key.clone()).or_insert((j.done, now, false));
                if e.0 != j.done { *e = (j.done, now, false); }
                else if now - e.1 > 600.0 && !e.2 {
                    e.2 = true;
                    self.notify(Cat::Downloads, WARN, "download", &tr!("Download stuck"), &tr!("{} · no one is sharing it right now", j.name),
                        Action::Downloads(j.key.clone()), &format!("stuck:{}", j.key), false);
                }
            } else {
                self.dl_moved.remove(&j.key);
            }
            if j.waiting_vpn && self.vpn_told.insert(j.key.clone()) {
                self.notify(Cat::Downloads, WARN, "lock", &tr!("Downloads paused"), &tr!("The VPN disconnected · they go on when it's back"),
                    Action::Downloads(j.key.clone()), "vpn", true);
            } else if !j.waiting_vpn {
                self.vpn_told.remove(&j.key);
            }
        }
    }

    /// Once a day, at the start: what's new in the catalog.
    pub fn notify_digest(&mut self) {
        let day = (crate::util::now_secs() / 86400.0) as i64;
        if self.cfg.lock().unwrap().last_digest_day == day { return; }
        let mut names: Vec<&str> = self.games.iter().filter(|g| g.is_new).map(|g| g.name.as_str()).collect();
        names.sort();
        names.dedup();
        if names.is_empty() { return; }
        let body = names.iter().take(3).copied().collect::<Vec<_>>().join(" · ");
        let n = names.len();
        { let mut c = self.cfg.lock().unwrap(); c.last_digest_day = day; c.save(); }
        self.notify(Cat::Catalog, INFO, "sparkle", &tr!("{n} new game in the Store" | "{n} new games in the Store" % n), &body, Action::Library, "digest", false);
    }

    /// The stack's cards go when their time is up (from the tick).
    pub fn notes_tick(&mut self) {
        if !self.popups.is_empty() { self.push_notes(); }
    }
}

/// Bring `model` to `rows` with as few changes as it takes: rows that went are removed, new ones
/// inserted where they belong, the rest updated in place. The UI then moves only what changed (a
/// card arriving slides in alone; the others glide to their new places).
pub fn sync_rows<T: Clone + PartialEq + 'static>(model: &slint::VecModel<T>, rows: Vec<T>, key: impl Fn(&T) -> i32) {
    use slint::Model;
    let want: Vec<i32> = rows.iter().map(&key).collect();
    // Gone, or out of order: removed. What's left is in `want`'s order.
    let (mut r, mut next) = (0, 0);
    while let Some(row) = model.row_data(r) {
        match want[next..].iter().position(|w| *w == key(&row)) {
            Some(p) => { next += p + 1; r += 1; }
            None => { model.remove(r); }
        }
    }
    for (i, row) in rows.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if key(&old) == key(&row) => if old != row { model.set_row_data(i, row) },
            _ => model.insert(i, row),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_ups_wait_for_home_and_only_the_newest_that_fit_show() {
        assert!(waits_for_home(true, false) && waits_for_home(false, true) && !waits_for_home(false, false));
        assert_eq!(newest_held(&[1, 2, 3, 4]), vec![4, 3, 2]);
        assert_eq!(newest_held(&[7]), vec![7]);
        assert!(newest_held(&[]).is_empty());
    }

    #[test]
    fn the_stack_changes_only_the_cards_that_came_or_went() {
        use slint::Model;
        let m = slint::VecModel::from(vec![(2, 'b'), (1, 'a')]);
        let keys = |m: &slint::VecModel<(i32, char)>| m.iter().collect::<Vec<_>>();
        sync_rows(&m, vec![(3, 'c'), (2, 'b'), (1, 'a')], |r| r.0);
        assert_eq!(keys(&m), [(3, 'c'), (2, 'b'), (1, 'a')], "a new one on top");
        sync_rows(&m, vec![(3, 'c'), (2, 'B')], |r| r.0);
        assert_eq!(keys(&m), [(3, 'c'), (2, 'B')], "the oldest gone, another changed in place");
        sync_rows(&m, vec![(2, 'B'), (3, 'c')], |r| r.0);
        assert_eq!(keys(&m), [(2, 'B'), (3, 'c')], "out of order: put right");
        sync_rows(&m, vec![], |r| r.0);
        assert_eq!(m.row_count(), 0);
    }

    fn note(cat: Cat, key: &str, important: bool) -> Note {
        Note { id: 0, cat, kind: INFO, icon: String::new(), title: "t".into(), body: String::new(), action: Action::None, key: key.into(), time: 0.0, read: false, important }
    }

    #[test]
    fn keeps_newest_first_replaces_by_key_and_forgets_old_ones() {
        let mut s = Store::default();
        let a = s.add(note(Cat::Downloads, "dl:1", false), 1000.0);
        s.add(note(Cat::Downloads, "dl:2", false), 1001.0);
        let c = s.add(note(Cat::Downloads, "dl:1", false), 1002.0);
        assert_eq!(s.notes.len(), 2, "the same download replaces its notification");
        assert_eq!(s.notes[0].id, c);
        assert!(s.get(a).is_none());
        assert_eq!(s.unread(), 2);
        s.add(note(Cat::System, "", false), 1002.0 + KEEP_SECS + 1.0);
        assert_eq!(s.notes.len(), 1, "a week later only the new one is left");
        for i in 0..150 { s.add(note(Cat::System, "", false), 2e6 + i as f64); }
        assert_eq!(s.notes.len(), KEEP_MAX);
    }

    #[test]
    fn the_rules_decide_where_it_shows() {
        let r = Rules { popups: true, games: 1, desktop: true, dnd_until: 0.0, off: vec![Cat::Catalog] };
        assert_eq!(route(&r, &note(Cat::Downloads, "", false), 10.0, false, false), Show::Popup);
        assert_eq!(route(&r, &note(Cat::Downloads, "", false), 10.0, false, true), Show::Desktop, "in the background");
        assert_eq!(route(&r, &note(Cat::Downloads, "", false), 10.0, true, false), Show::ListOnly, "a game: important only");
        assert_eq!(route(&r, &note(Cat::Installs, "", true), 10.0, true, false), Show::Overlay);
        assert_eq!(route(&r, &note(Cat::Catalog, "", false), 10.0, false, false), Show::ListOnly, "kind turned off");
        let dnd = Rules { dnd_until: 100.0, ..r };
        assert_eq!(route(&dnd, &note(Cat::Downloads, "", false), 10.0, false, false), Show::ListOnly, "do not disturb");
        assert_eq!(route(&dnd, &note(Cat::Installs, "", true), 10.0, false, false), Show::Popup, "important gets through");
    }

    #[test]
    fn ages_read_like_a_console() {
        assert_eq!(age(100.0, 90.0), "now");
        assert_eq!(age(1000.0, 400.0), "10 min");
        assert_eq!(age(10000.0, 2000.0), "2 h");
        assert_eq!(age(200000.0, 100000.0), "yesterday");
        assert_eq!(age(400000.0, 100000.0), "3 days");
    }

    #[test]
    fn every_choice_has_a_label() {
        // Every key has its own label (none falls through to the raw key, which would stay
        // English when translated); in English a label is its key.
        for (_, name) in CATS { assert_eq!(cat_text(name).as_deref(), Some(name)); }
        for k in DURING_GAMES { assert_eq!(during_games_text(k).as_deref(), Some(k)); }
        for k in DND { assert_eq!(dnd_text(k).as_deref(), Some(k)); }
        for s in DURATIONS { assert_eq!(duration_label(s), format!("{s} seconds")); }
    }
}

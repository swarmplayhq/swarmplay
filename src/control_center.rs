//! Control Center: what rises from the bottom over whatever is on screen, opened with a tap of the
//! controller's Guide button (or F1); held, either goes straight Home. As a console's, a row of
//! round icons at the foot of the screen, the chosen one's name and how it stands under it, and
//! above them a card for each thing going on (the game that's running, a device playing remotely,
//! what's downloading): with nothing going on, just the icons.
//!
//! Sound and Accessories open a small card over their icon; Options on any icon moves it, hides it
//! or brings a hidden one back, kept in the settings file (`cc_order`, `cc_hidden`).
//!
//! `items()` is the focus order, which ui/screens/control-center.slint mirrors from
//! `running.active`, `cc-remote-on`, `cc-dl-on` and each icon's place (`CcIcon.at`).

use crate::app::*;
use crate::audio::{self, Sound};
use crate::battery::Battery;
use crate::settings::SId;
use crate::{CcIcon, CcRow};
use tr::tr;

/// Overlays the Control Center doesn't open over: something is starting, or a question is waiting.
const BUSY: [Overlay; 7] = [Overlay::Launch, Overlay::OsInstall, Overlay::WifiJoin, Overlay::Power, Overlay::Setup, Overlay::SearchKeys, Overlay::Remote];

/// The screens it opens over, as they are: Back returns to them. Anything else closes first.
const SCREENS: [Overlay; 9] = [Overlay::GameSettings, Overlay::Hub, Overlay::Settings, Overlay::Games, Overlay::GameLibrary, Overlay::Media, Overlay::Profile, Overlay::Downloads, Overlay::Notifications];

/// The icons, in the order they come in.
pub(crate) const ICONS: [&str; 12] = ["home", "store", "notifications", "downloads", "media", "sound", "mic", "pad", "network", "settings", "profile", "power"];

/// What's open over an icon.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Card { Sound, Pads, Icon(&'static str) }

/// A line of the open card.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row { Volume, Output, Pad(usize), Settings(&'static str), Move, Hide, Show(&'static str), Restore }

#[derive(Default)]
pub struct Cc {
    /// The icons in their order, the hidden ones too.
    order: Vec<&'static str>,
    hidden: Vec<&'static str>,
    /// What was there when last shown: something coming or going keeps the highlight on its item.
    shown: Vec<&'static str>,
    card: Option<Card>,
    row: usize,
    /// The chosen icon is being moved: the order it had before.
    moving: Option<Vec<&'static str>>,
    /// The controllers connected, with their battery where it says.
    pads: Vec<(String, Option<Battery>)>,
    icons: std::rc::Rc<slint::VecModel<CcIcon>>,
    rows: std::rc::Rc<slint::VecModel<CcRow>>,
}

/// The icons as saved: names that no longer exist dropped, new ones after the icon they come after
/// by default.
fn arranged(saved: &[String]) -> Vec<&'static str> {
    let mut order: Vec<&'static str> = Vec::new();
    for s in saved {
        if let Some(id) = ICONS.iter().find(|i| *i == s).filter(|i| !order.contains(i)) { order.push(id); }
    }
    for (i, id) in ICONS.iter().enumerate() {
        if order.contains(id) { continue; }
        let at = if i == 0 { 0 } else { order.iter().position(|o| *o == ICONS[i - 1]).map_or(order.len(), |p| p + 1) };
        order.insert(at, id);
    }
    order
}

/// The icons on the row: not the hidden ones, nor the microphone's without a microphone.
fn icons(order: &[&'static str], hidden: &[&'static str], mic: bool) -> Vec<&'static str> {
    order.iter().copied().filter(|i| !hidden.contains(i) && (mic || *i != "mic")).collect()
}

/// `id` one place along the row (`dir` -1 or 1), past any icon that isn't on it. None: at the end.
fn moved(order: &[&'static str], row: &[&'static str], id: &'static str, dir: i32) -> Option<Vec<&'static str>> {
    let at = row.iter().position(|i| *i == id)? as i32 + dir;
    let past = *row.get(usize::try_from(at).ok()?)?;
    let mut order: Vec<_> = order.iter().copied().filter(|i| *i != id).collect();
    let to = order.iter().position(|i| *i == past)? + (dir > 0) as usize;
    order.insert(to, id);
    Some(order)
}

/// Whether an icon may go: never the last one, nor the way to turn the PC off.
fn can_hide(id: &str, row: &[&'static str]) -> bool { id != "power" && row.len() > 1 }

/// The controllers and their batteries. The system lists the two apart, and a name once for two
/// controllers alike: whose battery it is, is only certain with one kind, or as many of each.
fn pads_with_battery(names: Vec<String>, batteries: Vec<Battery>) -> Vec<(String, Option<Battery>)> {
    if let ([name], [_, _, ..]) = (&names[..], &batteries[..]) { return batteries.iter().map(|b| (name.clone(), Some(*b))).collect(); }
    let sure = names.len() == batteries.len();
    names.into_iter().enumerate().map(|(i, n)| (n, batteries.get(i).copied().filter(|_| sure))).collect()
}

/// The cards, then the round icons; the count returned is how many are cards.
pub(crate) fn items(running: bool, remote: bool, downloading: bool, icons: &[&'static str]) -> (Vec<&'static str>, usize) {
    let mut items = Vec::new();
    if running { items.extend(["resume", "stop"]); }
    if remote { items.push("remote"); }
    if downloading { items.push("downloading"); }
    let top = items.len();
    items.extend(icons);
    (items, top)
}

fn icon_label(id: &str) -> String {
    match id {
        "home" => tr!("Home"), "store" => tr!("Store"), "notifications" => tr!("Notifications"), "downloads" => tr!("Downloads"),
        "media" => tr!("Media"), "sound" => tr!("Sound"), "mic" => tr!("Microphone"), "pad" => tr!("Accessories"),
        "network" => tr!("Network"), "settings" => tr!("Settings"), "profile" => tr!("Profile"), _ => tr!("Power"),
    }
}

fn battery_words(b: Battery) -> String {
    if b.plugged { tr!("{} · Charging", format!("{}%", b.percent)) } else { format!("{}%", b.percent) }
}

/// The screen an icon opens: already under the Control Center, it only has to be uncovered.
fn screen_of(item: &str) -> Option<Overlay> {
    Some(match item {
        "downloads" | "downloading" => Overlay::Downloads,
        "notifications" => Overlay::Notifications,
        "media" => Overlay::Media,
        "profile" => Overlay::Profile,
        _ => return None,
    })
}

impl App {
    fn cc_icons(&self) -> Vec<&'static str> { icons(&self.cc.order, &self.cc.hidden, self.sound.mic_muted.is_some()) }

    fn cc_items(&self) -> (Vec<&'static str>, usize) {
        items(!self.live.is_empty(), self.remote.stream.is_some(), self.cc_downloading, &self.cc_icons())
    }

    /// Guide (or F1): the Control Center opens over whatever is on screen, or goes away.
    pub fn toggle_control_center(&mut self) {
        if self.leaving() { return self.press_later(crate::flow::Press::Guide); }
        if self.overlay == Overlay::ControlCenter {
            return self.back_soft();
        }
        // Guide answers the start screen's "Press the button".
        if self.boot.active && !self.boot.first && !self.boot.pressed && !self.in_setup() {
            return self.boot_press(true);
        }
        // And the setup's: the button a console asks for is this one.
        if self.onboard_waits_for_press() {
            return self.onboard_go(1);
        }
        let asking = BUSY.contains(&self.overlay) || self.overlay == Overlay::Downloads && self.ui().st().get_download_consent();
        if self.boot.active || asking || self.in_setup() {
            return;
        }
        // It opens over the screens, not over another panel: that one goes first, the way it came.
        if self.overlay != Overlay::None && !SCREENS.contains(&self.overlay) {
            return self.leave(false, |app| app.toggle_control_center());
        }
        self.uncover();
        // What was being typed into a setting is dropped, as when Settings closes.
        if self.overlay == Overlay::Settings && self.edit_index >= 0 { self.finish_edit(None); }
        {
            let c = self.cfg.lock().unwrap();
            self.cc.order = arranged(&c.cc_order);
            self.cc.hidden = ICONS.iter().copied().filter(|i| *i != "power" && c.cc_hidden.iter().any(|h| h == i)).collect();
        }
        (self.cc.card, self.cc.row, self.cc.moving) = (None, 0, None);
        // The cards as they are now; the slower ones (sound, network) follow when read.
        self.cc_read_pads();
        // Whether it has a downloads card is settled as it opens: one that finished under your
        // thumb would move every item along.
        self.cc_downloading = self.downloads.snapshot().iter().any(|j| j.state.active());
        // A running game's "Back to game" comes first: Guide, then Enter, returns to it.
        self.push_overlay(Overlay::ControlCenter, Z_CONTROL_CENTER, 0);
        self.cc.shown = self.cc_items().0;
        self.cc_push();
        self.cc_read();
        audio::play(Sound::Open);
    }

    /// Every panel closes, down to Home or one of `keep` (not a question, nor something starting).
    pub(crate) fn close_panels(&mut self, keep: &[Overlay]) {
        for _ in 0..8 {
            if self.overlay == Overlay::None || BUSY.contains(&self.overlay) || keep.contains(&self.overlay) { break; }
            self.back();
        }
    }

    /// Guide (or F1) held: Home, from wherever, the game going on behind it.
    pub fn hold_home(&mut self) {
        if self.boot.active || self.in_setup() { return; }
        // From a game or the background (or with a question up): the window comes first.
        if self.hidden || self.ov_open || self.in_game() || BUSY.contains(&self.overlay) { return self.ov_home(); }
        if self.leaving() { return; }
        audio::play(Sound::Select);
        self.leave_all(false, |app| app.go_home());
    }

    /// F1 went down: a tap opens the Control Center as it's let go; held, it's Home.
    pub fn f1_down(&mut self) {
        if self.f1_held.is_some() { return; }
        self.f1_seq += 1;
        let seq = self.f1_seq;
        self.f1_held = Some(seq);
        slint::Timer::single_shot(crate::gamepad::ps_hold(), move || with_app(move |app| {
            if app.f1_held == Some(seq) {
                app.f1_held = None;
                app.hold_home();
            }
        }));
    }

    /// F1 let go before the hold time: the Control Center.
    pub fn f1_up(&mut self) {
        if self.f1_held.take().is_some() { self.toggle_control_center(); }
    }

    /// The network and the volume, read in the background (nmcli and pactl can be slow).
    fn cc_read(&mut self) {
        self.sound_poll();
        std::thread::spawn(|| {
            let net = crate::os::net::network();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.cc_net = Some(net);
                if app.overlay == Overlay::ControlCenter { app.cc_push(); }
            }));
        });
    }

    fn cc_read_pads(&mut self) {
        self.cc.pads = pads_with_battery(crate::gamepad::connected(), crate::battery::controllers());
    }

    /// Every second while it's open: a controller that came or went, its battery.
    pub(crate) fn cc_tick(&mut self) {
        if self.overlay != Overlay::ControlCenter || self.leaving() { return; }
        let before = self.cc.pads.clone();
        self.cc_read_pads();
        self.sound_poll();
        if before != self.cc.pads { self.cc_push(); }
    }

    /// The cards' and the icons' words, as they are now.
    pub fn cc_push(&mut self) {
        let (items, top) = self.cc_items();
        // Something came or went (the game ended, a microphone was found): the highlight stays on
        // its item, or by it.
        if self.overlay == Overlay::ControlCenter && items != self.cc.shown {
            let on = self.cc.shown.get(self.idx.max(0) as usize).copied();
            let to = on.and_then(|on| items.iter().position(|i| *i == on)).unwrap_or((self.idx.max(0) as usize).min(items.len() - 1));
            self.set_focus(Z_CONTROL_CENTER, to as i32);
        }
        self.cc.shown = items.clone();
        let row = &items[top..];
        let icon = |id: &'static str| {
            let s = &self.sound;
            let (name, sub, warn) = match id {
                "home" => ("home", String::new(), false),
                "store" => ("bag", String::new(), false),
                "notifications" => ("bell", String::new(), false),
                "downloads" => ("download", String::new(), false),
                "media" => ("gallery", String::new(), false),
                "sound" => ("sound", match s.volume { Some(_) if s.muted => tr!("Muted"), Some(v) => format!("{v}%"), None => tr!("Not available") }, false),
                "mic" => if s.mic_muted == Some(true) { ("mic-off", tr!("Mic muted"), true) } else { ("mic", tr!("Mic on"), false) },
                "pad" => ("gamepad", match &self.cc.pads[..] {
                    [] => tr!("No controller connected"),
                    [(_, Some(b))] => battery_words(*b),
                    [(name, None)] => name.clone(),
                    all => tr!("{n} controller connected" | "{n} controllers connected" % all.len()),
                }, false),
                "network" => match &self.cc_net {
                    None => ("wifi", tr!("Checking…"), false),
                    Some(n) if n.kind.is_empty() => ("wifi", tr!("Not connected"), true),
                    Some(n) => ("wifi", n.name.clone(), false),
                },
                "settings" => ("gear", String::new(), false),
                "profile" => ("user", String::new(), false),
                _ => ("power", String::new(), false),
            };
            CcIcon { id: ICONS.iter().position(|i| *i == id).unwrap_or(0) as i32, at: row.iter().position(|i| *i == id).unwrap_or(0) as i32,
                label: icon_label(id).into(), icon: name.into(), sub: sub.into(), warn }
        };
        // In the order they come by default, each with its place: an icon that moves glides there.
        let icons: Vec<_> = ICONS.iter().copied().filter(|i| row.contains(i)).map(icon).collect();
        crate::toast::sync_rows(&self.cc.icons, icons, |i| i.id);
        let ui = self.ui();
        let st = ui.st();
        st.set_cc_icons(self.cc.icons.clone().into());
        st.set_cc_icon_count(row.len() as i32);
        st.set_cc_dl_on(self.cc_downloading);
        st.set_cc_moving(self.cc.moving.is_some());
        st.set_cc_card_on(self.cc.card.is_some());
        // (Going, the card keeps its lines while it fades.)
        let Some(card) = self.cc.card else { return };
        let over = match card { Card::Sound => "sound", Card::Pads => "pad", Card::Icon(id) => id };
        let lines = self.cc_rows();
        let rows: Vec<_> = lines.iter().enumerate().map(|(i, r)| self.cc_row(i, *r)).collect();
        crate::toast::sync_rows(&self.cc.rows, rows, |r| r.id);
        self.cc.row = self.cc.row.min(lines.len().saturating_sub(1));
        st.set_cc_rows(self.cc.rows.clone().into());
        st.set_cc_row(self.cc.row as i32);
        st.set_cc_card_title(icon_label(over).into());
        st.set_cc_card_at(row.iter().position(|i| *i == over).unwrap_or(0) as i32);
    }

    /// The open card's lines.
    fn cc_rows(&self) -> Vec<Row> {
        match self.cc.card {
            Some(Card::Sound) => {
                let mut rows = Vec::new();
                if self.sound.volume.is_some() { rows.push(Row::Volume); }
                if !self.sound.outputs.is_empty() { rows.push(Row::Output); }
                rows.push(Row::Settings("SOUND"));
                rows
            }
            Some(Card::Pads) => {
                let mut rows: Vec<_> = (0..self.cc.pads.len()).map(Row::Pad).collect();
                rows.push(Row::Settings("CONTROLLERS"));
                #[cfg(unix)]
                if crate::os::bluetooth::adapter() { rows.push(Row::Settings("BLUETOOTH")); }
                rows
            }
            Some(Card::Icon(id)) => {
                let row = self.cc_icons();
                let mut rows = Vec::new();
                if row.len() > 1 { rows.push(Row::Move); }
                if can_hide(id, &row) { rows.push(Row::Hide); }
                rows.extend(self.cc.order.iter().copied().filter(|i| self.cc.hidden.contains(i)).map(Row::Show));
                if self.cc.order != ICONS || !self.cc.hidden.is_empty() { rows.push(Row::Restore); }
                rows
            }
            None => Vec::new(),
        }
    }

    fn cc_row(&self, i: usize, r: Row) -> CcRow {
        let s = &self.sound;
        // Kinds: 0 pressed, 1 a bar, 2 a choice (◂ ▸), 3 only told.
        let (kind, icon, label, value, bar) = match r {
            Row::Volume => (1, "sound", tr!("Volume"), if s.muted { tr!("Muted") } else { format!("{}%", s.volume.unwrap_or(0)) },
                if s.muted { 0.0 } else { (s.volume.unwrap_or(0) as f32 / 100.0).min(1.0) }),
            Row::Output => (if s.outputs.len() > 1 { 2 } else { 3 }, "", tr!("Sound output"), s.output.and_then(|o| s.outputs.get(o)).map(|o| o.label.clone()).unwrap_or_else(|| tr!("Choose")), 0.0),
            Row::Pad(p) => { let (name, b) = &self.cc.pads[p]; (3, "gamepad", name.clone(), b.map(battery_words).unwrap_or_default(), b.map_or(-1.0, |b| b.percent as f32 / 100.0)) }
            Row::Settings("SOUND") => (0, "gear", tr!("Sound settings"), String::new(), 0.0),
            Row::Settings("BLUETOOTH") => (0, "gear", tr!("Bluetooth"), String::new(), 0.0),
            Row::Settings(_) => (0, "gear", tr!("Controller settings"), String::new(), 0.0),
            Row::Move => (0, "", tr!("Move"), String::new(), 0.0),
            Row::Hide => (0, "", tr!("Hide"), String::new(), 0.0),
            Row::Show(id) => (0, "", tr!("Show {}", icon_label(id)), String::new(), 0.0),
            Row::Restore => (0, "", tr!("Restore the default order"), String::new(), 0.0),
        };
        CcRow { id: i as i32, kind, icon: icon.into(), label: label.into(), value: value.into(), bar }
    }

    fn cc_open_card(&mut self, card: Card) {
        self.cc.card = Some(card);
        // On the first line there's something to do on (the controllers are only told).
        self.cc.row = self.cc_rows().iter().position(|r| !matches!(r, Row::Pad(_))).unwrap_or(0);
        audio::play(if matches!(card, Card::Icon(_)) { Sound::Menu } else { Sound::Select });
        self.cc_push();
    }

    fn cc_close_card(&mut self) {
        self.cc.card = None;
        audio::play(Sound::Close);
        self.cc_push();
    }

    pub fn act_control_center(&mut self, a: Act) {
        if self.cc.moving.is_some() { return self.act_cc_moving(a); }
        if self.cc.card.is_some() { return self.act_cc_card(a); }
        let (items, top) = self.cc_items();
        let i = (self.idx.max(0) as usize).min(items.len() - 1);
        if let Some(to) = step(items.len(), top, i, a) {
            return self.move_focus(Z_CONTROL_CENTER, to as i32);
        }
        match a {
            Act::Back => self.back_soft(),
            Act::Options if i >= top => self.cc_open_card(Card::Icon(items[i])),
            Act::Confirm => self.cc_choose(items[i]),
            _ => {}
        }
    }

    /// An icon being moved: ◂ ▸ take it along the row; ✕ leaves it there, ○ back where it was.
    fn act_cc_moving(&mut self, a: Act) {
        let (items, top) = self.cc_items();
        let id = items[(self.idx.max(0) as usize).min(items.len() - 1)];
        match a {
            Act::Left | Act::Right => {
                let Some(order) = moved(&self.cc.order, &items[top..], id, if a == Act::Left { -1 } else { 1 }) else { return };
                self.cc.order = order;
                audio::play(Sound::Move);
            }
            Act::Confirm => {
                self.cc.moving = None;
                self.cc_save();
                audio::play(Sound::Select);
            }
            Act::Back => {
                self.cc.order = self.cc.moving.take().unwrap_or_default();
                audio::play(Sound::Back);
            }
            _ => return,
        }
        // (It keeps the highlight: `cc_push` follows it.)
        self.cc_push();
    }

    fn cc_save(&mut self) {
        let own = |v: &[&'static str]| v.iter().map(|i| i.to_string()).collect::<Vec<_>>();
        let (order, hidden) = (if self.cc.order == ICONS { Vec::new() } else { own(&self.cc.order) }, own(&self.cc.hidden));
        self.save_cfg(|c| (c.cc_order, c.cc_hidden) = (order, hidden));
    }

    fn act_cc_card(&mut self, a: Act) {
        let rows = self.cc_rows();
        let row = rows[self.cc.row.min(rows.len() - 1)];
        let focusable = |r: &Row| !matches!(r, Row::Pad(_));
        match a {
            Act::Up | Act::Down => {
                let next = if a == Act::Up { rows[..self.cc.row].iter().rposition(focusable) }
                    else { rows.iter().skip(self.cc.row + 1).position(focusable).map(|p| self.cc.row + 1 + p) };
                let Some(next) = next else { return };
                self.cc.row = next;
                audio::play(Sound::Move);
                self.cc_push();
            }
            Act::Back | Act::Options => self.cc_close_card(),
            Act::Left | Act::Right => {
                let dir = if a == Act::Left { -1 } else { 1 };
                match row {
                    Row::Volume => { self.sound_change(SId::SoundVolume, dir); }
                    Row::Output if self.sound.outputs.len() > 1 => { self.sound_change(SId::SoundOut, dir); }
                    _ => return,
                }
                self.cc_push();
            }
            Act::Confirm => self.cc_row_chosen(row),
            _ => {}
        }
    }

    fn cc_row_chosen(&mut self, row: Row) {
        match row {
            Row::Volume => { self.sound_change(SId::SoundMute, if self.sound.muted { -1 } else { 1 }); }
            Row::Output if self.sound.outputs.len() > 1 => { self.sound_change(SId::SoundOut, 1); }
            Row::Output | Row::Pad(_) => return audio::play(Sound::Boundary),
            Row::Settings(key) => return self.cc_go(true, move |app| app.run_note_action(&crate::toast::Action::Settings(key.into()))),
            Row::Move => {
                self.cc.moving = Some(self.cc.order.clone());
                self.cc.card = None;
                audio::play(Sound::Select);
            }
            Row::Hide => {
                let Some(Card::Icon(id)) = self.cc.card else { return };
                self.cc.hidden.push(id);
                self.cc.card = None;
                self.cc_save();
                audio::play(Sound::Close);
            }
            Row::Show(id) => {
                self.cc.hidden.retain(|h| *h != id);
                self.cc.card = None;
                self.cc_save();
                audio::play(Sound::Select);
                self.cc_push();
                // On the icon that came back.
                if let Some(to) = self.cc.shown.iter().position(|i| *i == id) { self.set_focus(Z_CONTROL_CENTER, to as i32); }
            }
            Row::Restore => {
                (self.cc.order, self.cc.hidden, self.cc.card) = (ICONS.to_vec(), Vec::new(), None);
                self.cc_save();
                audio::play(Sound::Select);
            }
        }
        self.cc_push();
    }

    /// The panel goes away first, then `then`: over the screen beneath it, or (`all`) in place of
    /// everything open.
    fn cc_go(&mut self, all: bool, then: impl FnOnce(&mut App) + 'static) {
        if !all { return self.leave_for(then); }
        audio::play(Sound::Select);
        // (The press was heard as the panel left.)
        self.leave_all(true, move |app| audio::after_press(|| then(app)));
    }

    fn cc_choose(&mut self, item: &'static str) {
        // What it opens is right under it.
        if screen_of(item).is_some_and(|s| self.stack.last().is_some_and(|b| b.0 == s)) { return self.leave_for(|_| {}); }
        match item {
            "sound" => self.cc_open_card(Card::Sound),
            "pad" => self.cc_open_card(Card::Pads),
            "mic" => {
                let Some(muted) = self.sound.mic_muted else { return };
                // On the next words it shows; pactl on its own time.
                self.sound.mic_muted = Some(!muted);
                self.sound_polled = crate::util::now_secs();
                audio::play(if muted { Sound::ToggleOn } else { Sound::ToggleOff });
                std::thread::spawn(move || if let Err(e) = crate::sound::set_mic_muted(!muted) { crate::log!("microphone: {e}"); });
                self.cc_push();
            }
            // Over the screen beneath: a menu or a question.
            "stop" => self.cc_go(false, |app| app.stop_ask(None)),
            "remote" => self.cc_go(false, |app| app.open_remote_menu()),
            "power" => self.cc_go(false, |app| app.open_power_menu()),
            _ => self.cc_go(true, move |app| match item {
                "resume" => app.resume_game(None),
                "downloads" | "downloading" => { let key = app.ring_key.clone(); app.open_downloads(key.as_deref()) }
                "notifications" => app.open_notifications(None),
                "network" => app.run_note_action(&crate::toast::Action::Settings("NETWORK".into())),
                "home" => app.go_home(),
                "store" => app.switch_view(1, true),
                "media" => app.open_media(),
                "settings" => app.open_settings(),
                _ => app.open_profile_page(),
            }),
        }
    }

    /// The mouse: an item, a line of the open card (100 on; its ◂ 200 on, its ▸ 300 on), or beside
    /// it all (negative), which closes what's on top.
    pub fn click_control_center(&mut self, idx: i32) {
        if self.cc.moving.is_some() { return self.act_cc_moving(if idx < 0 { Act::Back } else { Act::Confirm }); }
        if idx < 0 { return if self.cc.card.is_some() { self.cc_close_card() } else { self.back_soft() }; }
        if idx >= 100 {
            let rows = self.cc_rows();
            let Some(row) = rows.get((idx % 100) as usize).filter(|r| !matches!(r, Row::Pad(_))) else { return };
            self.cc.row = (idx % 100) as usize;
            return match idx / 100 { 1 => self.cc_row_chosen(*row), 2 => self.act_cc_card(Act::Left), _ => self.act_cc_card(Act::Right) };
        }
        self.cc.card = None;
        let items = self.cc_items().0;
        let Some(item) = items.get(idx as usize) else { return };
        self.set_focus(Z_CONTROL_CENTER, idx);
        self.cc_push();
        self.cc_choose(item);
    }
}

impl App {
    /// Power, as a console's: a small card of choices by the corner, not straight off.
    pub fn open_power_menu(&mut self) {
        let mk = |(id, label): (&'static str, String)| ActionDef { id, label: label.into(), icon: "power", primary: false, danger: false, round: false };
        self.menu_actions = power_menu(crate::os::system::on_os()).into_iter().map(mk).collect();
        self.menu_target = None;
        audio::play(Sound::Menu);
        self.ui().st().set_menu_anchor(2);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        self.push_menu(&tr!("Power"));
    }

    /// A device playing remotely (its card): end it, or Remote play's settings.
    pub fn open_remote_menu(&mut self) {
        let mk = |id: &'static str, label: &str, danger: bool| ActionDef { id, label: label.into(), icon: "cast", primary: false, danger, round: false };
        self.menu_actions = vec![mk("remote_end", &tr!("End remote play"), true), mk("remote_settings", &tr!("Remote play settings"), false)];
        self.menu_target = None;
        audio::play(Sound::Menu);
        self.ui().st().set_menu_anchor(0);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        let device = self.remote.stream.as_ref().map(|s| s.device.clone()).unwrap_or_default();
        self.push_menu(&if device.is_empty() { tr!("Remote play") } else { tr!("Remote play · {device}", device) });
    }

    /// A choice on the Power card (or the remote play card's).
    pub fn power_choice(&mut self, id: &str) {
        match id {
            "remote_end" => { audio::play(Sound::Select); self.stream_stop() }
            "remote_settings" => self.run_note_action(&crate::toast::Action::Settings(crate::remote_ui::SECTION.into())),
            "power_rest" => self.power_ask(crate::os::power::Power::Rest),
            "sleep_timer" => self.open_sleep_timer_menu(),
            t if t.starts_with("timer_") => self.sleep_timer_choice(t),
            "power_off" => self.power_ask(crate::os::power::Power::ShutDown),
            "power_restart" => self.power_ask(crate::os::power::Power::Restart),
            "app_restart" => self.power_ask(crate::os::power::Power::App),
            // For real, even while Keep running when closed is on (closing the window only hides it).
            _ => { crate::app::quit("Power → Quit SwarmPlay"); }
        }
    }
}

/// The Power menu's choices, as a PS5's: rest mode, the PC off or restarted, then SwarmPlay's own.
/// SwarmPlayOS keeps its list (the launcher is the whole screen: nothing to quit to).
pub(crate) fn power_menu(on_os: bool) -> Vec<(&'static str, String)> {
    if on_os {
        vec![("power_rest", tr!("Enter rest mode")), ("sleep_timer", tr!("Sleep timer")), ("power_off", tr!("Turn off")), ("power_restart", tr!("Restart")),
            ("app_restart", tr!("Restart SwarmPlay"))]
    } else {
        vec![("power_rest", tr!("Enter rest mode")), ("sleep_timer", tr!("Sleep timer")), ("power_off", tr!("Turn off the PC")), ("power_restart", tr!("Restart the PC")),
            ("app_restart", tr!("Restart SwarmPlay")), ("quit", tr!("Quit SwarmPlay"))]
    }
}

/// Where focus goes among `len` items whose first `top` are the top row: across a row, and up
/// and down between the rows. None: it stays.
pub(crate) fn step(len: usize, top: usize, i: usize, a: Act) -> Option<usize> {
    let upper = i < top;
    match a {
        Act::Left if i > 0 && (upper || i > top) => Some(i - 1),
        Act::Right if i + 1 < len && (!upper || i + 1 < top) => Some(i + 1),
        Act::Down if upper => Some(top),
        Act::Up if !upper && top > 0 => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_stays_in_its_row_and_moves_between_rows() {
        // A game running: Back to game, Close game, Downloads | Library, Settings, Controls, Power.
        let (n, top) = (7, 3);
        assert_eq!(step(n, top, 0, Act::Right), Some(1));
        assert_eq!(step(n, top, 2, Act::Right), None, "the top row ends at Downloads");
        assert_eq!(step(n, top, 3, Act::Left), None, "the bottom row starts at Library");
        assert_eq!(step(n, top, 1, Act::Down), Some(3));
        assert_eq!(step(n, top, 5, Act::Up), Some(0), "up lands on Back to game");
        assert_eq!(step(n, top, 6, Act::Right), None);
        assert_eq!(step(n, top, 4, Act::Confirm), None);
        // No game: Downloads | Library, Settings, Controls, Power.
        let (n, top) = (5, 1);
        assert_eq!(step(n, top, 0, Act::Down), Some(1));
        assert_eq!(step(n, top, 4, Act::Up), Some(0));
        assert_eq!(step(n, top, 0, Act::Right), None);
        assert_eq!(step(n, top, 0, Act::Up), None);
        // Nothing going on: the icons alone, nothing above them.
        assert_eq!(step(11, 0, 4, Act::Up), None, "no cards to go up to");
        assert_eq!(step(11, 0, 4, Act::Left), Some(3));
    }

    #[test]
    fn there_is_a_card_only_for_what_is_going_on() {
        let (all, top) = items(true, true, true, &ICONS);
        assert_eq!(&all[..top], ["resume", "stop", "remote", "downloading"], "the game first: Guide, then Enter, goes back to it");
        assert_eq!(&all[top..], ICONS);
        let (none, top) = items(false, false, false, &ICONS);
        assert_eq!((none.as_slice(), top), (&ICONS[..], 0), "nothing going on: just the icons, Home first");
        assert_eq!(items(false, false, true, &ICONS).0[0], "downloading");
    }

    #[test]
    fn the_icons_keep_the_players_order_and_a_new_one_finds_its_place() {
        let saved = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(arranged(&[]), ICONS);
        // From a version without the microphone, Power moved first; "gone" isn't an icon any more.
        let order = arranged(&saved(&["power", "home", "gone", "store", "notifications", "downloads", "media", "sound", "pad", "network", "settings", "profile", "home"]));
        assert_eq!(order[..2], ["power", "home"]);
        assert_eq!(order.iter().position(|i| *i == "mic"), order.iter().position(|i| *i == "sound").map(|p| p + 1), "after Sound, as by default");
        assert_eq!(order.len(), ICONS.len());
    }

    #[test]
    fn an_icon_moves_past_the_ones_on_the_row_and_stops_at_its_ends() {
        // No microphone here: Sound moves right past Accessories in one press.
        let row = icons(&ICONS, &["media"], false);
        assert!(!row.contains(&"mic") && !row.contains(&"media"));
        let order = moved(&ICONS, &row, "sound", 1).unwrap();
        assert_eq!(icons(&order, &["media"], false)[4..6], ["pad", "sound"]);
        let order = moved(&ICONS, &row, "sound", -1).unwrap();
        assert_eq!(icons(&order, &["media"], false)[3..5], ["sound", "downloads"]);
        assert_eq!(moved(&ICONS, &row, "home", -1), None);
        assert_eq!(moved(&ICONS, &row, "power", 1), None);
    }

    #[test]
    fn power_and_the_last_icon_cannot_be_hidden() {
        assert!(can_hide("store", &["home", "store"]) && !can_hide("power", &["home", "power"]) && !can_hide("home", &["home"]));
    }

    #[test]
    fn a_battery_is_shown_only_where_it_is_certain_whose_it_is() {
        let b = |percent| Battery { percent, plugged: false };
        let names = || vec!["DualSense".to_string(), "Xbox".to_string()];
        assert_eq!(pads_with_battery(names(), vec![b(80), b(20)])[1], ("Xbox".into(), Some(b(20))));
        assert!(pads_with_battery(names(), vec![b(80)]).iter().all(|p| p.1.is_none()));
        assert!(pads_with_battery(Vec::new(), vec![b(50)]).is_empty());
        assert_eq!(pads_with_battery(vec!["DualSense".into()], vec![b(80), b(20)]).len(), 2, "two alike");
    }

    #[test]
    fn the_power_menu_turns_a_desktop_pc_off_as_a_console_does() {
        let ids = |os| power_menu(os).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(false), ["power_rest", "sleep_timer", "power_off", "power_restart", "app_restart", "quit"]);
        assert_eq!(power_menu(false).iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(),
            ["Enter rest mode", "Sleep timer", "Turn off the PC", "Restart the PC", "Restart SwarmPlay", "Quit SwarmPlay"]);
        assert_eq!(ids(true), ["power_rest", "sleep_timer", "power_off", "power_restart", "app_restart"], "SwarmPlayOS: nothing to quit to");
    }
}

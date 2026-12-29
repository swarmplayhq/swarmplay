//! Joining a secured Wi-Fi network (Settings → Network, or the setup): a card with the network, its password
//! and an on-screen keyboard, so a controller is all it takes; a keyboard types straight in.
//! Controller: ✕ presses the key, □ deletes, △ adds a space, L1 shift, R1 the next layer (symbols,
//! then accented letters), R2 or Options
//! joins, ○ cancels. Keyboard: typing leaves the highlight where it is; Enter right after typing
//! joins, Enter after moving with the arrows presses the highlighted key. Esc cancels, Tab shows
//! the password.
//! The same card types a Settings row's text (a picture's path, KytyPS5's arguments): `field`.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::net::{self, Refused, Wifi};
use tr::tr;

/// Character rows, ten keys each; the fifth row is ACTIONS, whose widths (in keys) add up to ten.
const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm,.-"];
const SYMBOLS: [&str; 4] = ["!@#$%^&*()", "-_=+[]{}\\|", ";:\"<>/?~`€", "£¥§°•«»¿¡ "];
/// The accented letters (Shift makes them capitals too), for passwords in Portuguese.
const ACCENTED: [&str; 4] = ["1234567890", "áàâãäéèêëí", "ìîïóòôõöúù", "ûüçñ,.-'_@"];
const COLS: usize = 10;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Shift,
    Layer,
    Space,
    Delete,
    Show,
    Join,
}
const ACTIONS: [(Action, f32); 6] = [
    (Action::Shift, 1.5), (Action::Layer, 1.5), (Action::Space, 2.5), (Action::Delete, 1.5), (Action::Show, 1.5), (Action::Join, 1.5),
];

#[derive(Default)]
pub struct WifiJoin {
    pub ssid: String,
    /// The line under its name.
    pub sub: String,
    /// It doesn't show its name in the list: it may have no password either (joined with none typed).
    pub hidden: bool,
    /// It's saved already, as this connection, with a password that no longer works.
    pub saved: Option<String>,
    pub text: String,
    pub show: bool,
    pub shift: bool,
    /// Which characters are on the keys: 0 letters, 1 symbols, 2 accented letters.
    pub layer: u8,
    pub row: usize,
    pub col: usize,
    pub busy: bool,
    /// A wrong password (red).
    pub error: String,
    /// Not tried yet: nothing typed, or too short to be a Wi-Fi password.
    pub note: String,
    /// WEP takes passwords from 5 characters; everything newer from 8.
    pub wep: bool,
    /// The last input was typed on a keyboard (a character or Backspace), so Enter means "done".
    /// After moving with the arrows it presses the highlighted key instead.
    pub typed: bool,
    /// Typing the text of Settings row `field` (not a password): shown as typed, Done keeps it.
    /// The row by what it is, not where: Settings' rows can be rebuilt while the card is open.
    pub field: Option<crate::settings::SId>,
}

impl WifiJoin {
    fn char_at(&self, row: usize, col: usize) -> Option<char> {
        let rows = match self.layer { 1 => SYMBOLS, 2 => ACCENTED, _ => LETTERS };
        let c = rows.get(row)?.chars().nth(col)?;
        Some(if self.shift && self.layer != 1 { c.to_uppercase().next().unwrap_or(c) } else { c })
    }

    fn type_char(&mut self, c: char) {
        // A Wi-Fi password has at most 63 characters; a path or a command line, many more.
        if self.text.chars().count() < if self.field.is_some() { 400 } else { 63 } {
            self.text.push(c);
        }
        self.error.clear();
        self.note.clear();
    }

    fn delete(&mut self) {
        self.text.pop();
        self.error.clear();
        self.note.clear();
    }

    /// A character typed on a keyboard: the highlight stays, so a typo is never "joined".
    fn key_typed(&mut self, c: char) {
        self.type_char(c);
        self.typed = true;
    }

    fn key_backspace(&mut self) {
        self.delete();
        self.typed = true;
    }

    /// Move the highlight. False at the keyboard's edge.
    fn step(&mut self, a: Act) -> bool {
        self.typed = false;
        match a {
            Act::Up if self.row > 0 => {
                if self.row == 4 {
                    self.col = action_to_col(self.col);
                }
                self.row -= 1;
            }
            Act::Down if self.row < 4 => {
                self.row += 1;
                if self.row == 4 {
                    self.col = col_to_action(self.col);
                }
            }
            Act::Left if self.col > 0 => self.col -= 1,
            Act::Right if self.col + 1 < if self.row == 4 { ACTIONS.len() } else { COLS } => self.col += 1,
            _ => return false,
        }
        true
    }

    /// Press the highlighted key. True when it's Join.
    fn press(&mut self) -> bool {
        self.typed = false;
        if self.row < 4 {
            if let Some(c) = self.char_at(self.row, self.col) {
                self.type_char(c);
                // Shift is for one letter, as on a phone.
                if c.is_alphabetic() {
                    self.shift = false;
                }
            }
            return false;
        }
        match ACTIONS[self.col].0 {
            Action::Shift => self.shift = !self.shift,
            Action::Layer => self.next_layer(),
            Action::Space => self.type_char(' '),
            Action::Delete => self.delete(),
            // Typing a row's text, where nothing is hidden: it clears the line instead.
            Action::Show if self.field.is_some() => self.text.clear(),
            Action::Show => self.show = !self.show,
            Action::Join => return true,
        }
        false
    }

    fn next_layer(&mut self) {
        self.layer = (self.layer + 1) % 3;
    }

    /// Enter on a keyboard: right after typing it joins; otherwise it presses the highlighted
    /// key. True when it joins.
    fn enter(&mut self) -> bool {
        self.typed || self.press()
    }

    /// Enter on a keyboard would join (for its hint).
    fn enter_joins(&self) -> bool {
        self.typed || (self.row == 4 && ACTIONS[self.col].0 == Action::Join)
    }

    /// Why the password isn't worth trying yet: nothing typed, or shorter than any Wi-Fi password
    /// (a sure "wrong password" after a long wait).
    fn not_ready(&self) -> Option<String> {
        let (n, min) = (self.text.chars().count(), if self.wep { 5 } else { 8 });
        if self.field.is_some() {
            None
        } else if n == 0 && self.hidden {
            None
        } else if n == 0 {
            Some(tr!("Type the password first"))
        } else if n < min {
            Some(tr!("Wi-Fi passwords have at least {min} characters", min))
        } else {
            None
        }
    }
}

impl App {
    /// A secured network that isn't saved yet asks for its password here; `saved`: one that is, whose
    /// password was turned down.
    pub fn wifi_join_open(&mut self, w: &Wifi, saved: Option<String>) {
        audio::play(if saved.is_some() { Sound::Error } else { Sound::Select });
        let sub = if saved.is_some() { tr!("The saved password doesn't work: type it again") } else { tr!("Secured · {}", w.strength()) };
        self.wj_open(WifiJoin { ssid: w.ssid.clone(), sub, wep: w.wep, saved, row: 1, ..Default::default() });
    }

    /// A hidden network, its name typed: now its password.
    pub fn wifi_join_hidden(&mut self, ssid: &str) {
        self.wj_open(WifiJoin { ssid: ssid.into(), sub: tr!("Hidden · leave the password empty if it has none"), hidden: true, row: 1, ..Default::default() });
    }

    fn wj_open(&mut self, card: WifiJoin) {
        self.wj = card;
        self.push_overlay(Overlay::WifiJoin, Z_WIFI_JOIN, 0);
        self.wj_push();
    }

    /// Settings: a row whose value is typed (a picture's path, KytyPS5's arguments) opens this
    /// card with its text, so a controller is all it takes; Done saves it as the row would.
    pub fn text_card_open(&mut self, id: crate::settings::SId, title: &str, sub: &str, text: String) {
        audio::play(Sound::Select);
        self.wj_open(WifiJoin { ssid: title.into(), sub: sub.into(), text, show: true, field: Some(id), row: 1, ..Default::default() });
    }

    fn wj_close(&mut self) {
        if !self.wj.busy {
            self.back_soft();
        }
    }

    /// Keys while the card is open; true when used (everything is, so nothing reaches the screen
    /// behind it).
    pub fn wifi_join_key(&mut self, text: &str, ctrl: bool, alt: bool) -> bool {
        use slint::platform::Key;
        let k = |key: Key| slint::SharedString::from(key) == text;
        if self.wj.busy {
            return true;
        }
        if k(Key::Escape) {
            self.wj_close();
        } else if k(Key::Return) {
            if self.wj.enter() {
                self.wj_join();
            } else {
                audio::play(Sound::Move);
                self.wj_push();
            }
        } else if k(Key::Backspace) {
            self.wj.key_backspace();
            self.wj_push();
        } else if k(Key::Tab) && self.wj.field.is_none() {
            self.wj.show = !self.wj.show;
            self.wj_push();
        } else if k(Key::UpArrow) {
            self.act_wifi_join(Act::Up);
        } else if k(Key::DownArrow) {
            self.act_wifi_join(Act::Down);
        } else if k(Key::LeftArrow) {
            self.act_wifi_join(Act::Left);
        } else if k(Key::RightArrow) {
            self.act_wifi_join(Act::Right);
        } else if !ctrl && !alt {
            let mut chars = text.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if !c.is_control() {
                    self.wj.key_typed(c);
                    self.wj_push();
                }
            }
        }
        true
    }

    /// A key clicked with the mouse: row * 100 + column (negative: the backdrop, which cancels).
    pub fn click_wifi_join(&mut self, idx: i32) {
        if idx < 0 {
            return self.wj_close();
        }
        let (row, col) = ((idx / 100) as usize, (idx % 100) as usize);
        if row <= 4 && col < if row == 4 { ACTIONS.len() } else { COLS } && !self.wj.busy {
            (self.wj.row, self.wj.col) = (row, col);
            self.wj_press();
        }
    }

    pub fn act_wifi_join(&mut self, a: Act) {
        if self.wj.busy {
            return;
        }
        let w = &mut self.wj;
        match a {
            Act::Up | Act::Down | Act::Left | Act::Right => {
                if !w.step(a) {
                    return;
                }
            }
            Act::Confirm => return self.wj_press(),
            Act::Back => return self.wj_close(),
            Act::Trailer => w.delete(),
            Act::Search => w.type_char(' '),
            Act::TabPrev => w.shift = !w.shift,
            Act::TabNext => w.next_layer(),
            Act::PageDown | Act::Options => return self.wj_join(),
            _ => return,
        }
        audio::play(Sound::Move);
        self.wj_push();
    }

    fn wj_press(&mut self) {
        if self.wj.press() {
            return self.wj_join();
        }
        audio::play(Sound::Move);
        self.wj_push();
    }

    fn wj_join(&mut self) {
        if let Some(note) = self.wj.not_ready() {
            self.wj.note = note;
            audio::play(Sound::Back);
            return self.wj_push();
        }
        audio::play(Sound::Select);
        if let Some(id) = self.wj.field {
            let text = std::mem::take(&mut self.wj.text);
            return self.leave(true, move |app| {
                if let Some(i) = app.settings_ids.iter().position(|s| *s == id) { app.settings_commit_text(i, text); }
                app.refresh_settings();
            });
        }
        self.wj.busy = true;
        self.wj.error.clear();
        self.wj_push();
        let (ssid, password, hidden, saved) = (self.wj.ssid.clone(), self.wj.text.clone(), self.wj.hidden, self.wj.saved.clone());
        std::thread::spawn(move || {
            let result = net::join(&ssid, &password, hidden, saved.as_deref());
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.wj.busy = false;
                match result {
                    Ok(()) => {
                        // Not kept in memory once it's served.
                        app.wj.text.clear();
                        audio::play(Sound::Complete);
                        if app.overlay == Overlay::WifiJoin { app.leave(true, move |app| app.wifi_joined(&ssid)); } else { app.wifi_joined(&ssid); }
                    }
                    Err(why) => {
                        audio::play(Sound::Error);
                        app.wj.error = match why {
                            Refused::Password if app.wj.text.is_empty() => tr!("It has a password: type it"),
                            Refused::Password => tr!("Wrong password. Check it and try again."),
                            Refused::Other(e) => tr!("Couldn't connect: {e}", e),
                        };
                        app.wj_push();
                    }
                }
                app.sys_changed();
            }));
        });
    }

    pub fn wj_push(&self) {
        let ui = self.ui();
        let w = &self.wj;
        ui.st().set_wj_ssid(w.ssid.clone().into());
        ui.st().set_wj_text(w.field.is_some());
        ui.st().set_wj_network(w.field == Some(crate::settings::SId::WifiHidden));
        ui.st().set_wj_sub(w.sub.clone().into());
        ui.st().set_wj_field(if w.show { w.text.clone() } else { "●".repeat(w.text.chars().count()) }.into());
        ui.st().set_wj_show(w.show);
        ui.st().set_wj_error(w.error.clone().into());
        ui.st().set_wj_note(w.note.clone().into());
        ui.st().set_wj_enter_joins(w.enter_joins());
        ui.st().set_wj_busy(w.busy);
        let key = |label: &str, width: f32, focused: bool, accent: bool, on: bool, icon: &str|
            crate::WjKey { label: label.into(), w: width, focused, accent, on, icon: icon.into() };
        let rows: Vec<Vec<crate::WjKey>> = (0..4).map(|r| (0..COLS).map(|c| {
            let label = w.char_at(r, c).map(|ch| if ch == ' ' { "␣".to_string() } else { ch.to_string() }).unwrap_or_default();
            key(&label, 1.0, w.row == r && w.col == c, false, false, "")
        }).collect()).collect();
        // Shift and Show are switches: when on they're filled and lit, which the white
        // highlight never is, so only one key ever looks selected.
        let actions: Vec<crate::WjKey> = ACTIONS.iter().enumerate().map(|(i, (a, width))| {
            let (label, on, icon) = match a {
                Action::Shift => (tr!("Shift"), w.shift, "shift"),
                // It names the layer it goes to next.
                Action::Layer => (match w.layer { 0 => "@#:".into(), 1 => "áç".into(), _ => "ABC".into() }, false, ""),
                Action::Space => (tr!("Space"), false, ""),
                Action::Delete => (tr!("Delete"), false, ""),
                Action::Show if w.field.is_some() => (tr!("Clear"), false, ""),
                Action::Show => (if w.show { tr!("Hide") } else { tr!("Show") }, w.show, if w.show { "eye-off" } else { "eye" }),
                Action::Join if w.field.is_some() => (tr!("Done"), false, ""),
                Action::Join => (tr!("Join"), false, ""),
            };
            key(&label, *width, w.row == 4 && w.col == i, *a == Action::Join, on, icon)
        }).collect();
        let m = |v: Vec<crate::WjKey>| -> slint::ModelRc<crate::WjKey> { std::rc::Rc::new(slint::VecModel::from(v)).into() };
        let lines: Vec<&[crate::WjKey]> = rows.iter().map(|r| r.as_slice()).chain(std::iter::once(actions.as_slice())).collect();
        ui.st().set_wj_focus(crate::keypad::focus(&[], &lines));
        let mut rows = rows.into_iter();
        ui.st().set_wj_row0(m(rows.next().unwrap_or_default()));
        ui.st().set_wj_row1(m(rows.next().unwrap_or_default()));
        ui.st().set_wj_row2(m(rows.next().unwrap_or_default()));
        ui.st().set_wj_row3(m(rows.next().unwrap_or_default()));
        ui.st().set_wj_row4(m(actions));
    }
}

/// From a character row to the action row and back, keeping roughly the same place.
fn col_to_action(col: usize) -> usize {
    let mut x = 0.0;
    let target = col as f32 + 0.5;
    for (i, (_, w)) in ACTIONS.iter().enumerate() {
        x += w;
        if target <= x {
            return i;
        }
    }
    ACTIONS.len() - 1
}

fn action_to_col(action: usize) -> usize {
    let start: f32 = ACTIONS[..action].iter().map(|(_, w)| w).sum();
    ((start + ACTIONS[action].1 / 2.0) as usize).min(COLS - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_rows() {
        assert!(LETTERS.iter().chain(SYMBOLS.iter()).chain(ACCENTED.iter()).all(|r| r.chars().count() == COLS));
        let total: f32 = ACTIONS.iter().map(|(_, w)| w).sum();
        assert_eq!(total, COLS as f32);
        // Down from the first character goes to Shift, from the last to Join, and back up.
        assert_eq!((col_to_action(0), col_to_action(9)), (0, 5));
        // Up from any action key and down again comes back to the same key.
        assert!((0..ACTIONS.len()).all(|a| col_to_action(action_to_col(a)) == a));
        let w = WifiJoin { shift: true, ..Default::default() };
        assert_eq!((w.char_at(1, 0), w.char_at(0, 0)), (Some('Q'), Some('1')));
        // The accents layer: capitals with Shift, as the letters; the layer key cycles back.
        let mut w = WifiJoin { shift: true, layer: 2, ..Default::default() };
        assert_eq!((w.char_at(1, 0), w.char_at(3, 2)), (Some('Á'), Some('Ç')));
        w.next_layer();
        assert_eq!(w.layer, 0);
    }

    #[test]
    fn enter_after_typing_joins_after_arrows_presses() {
        let mut w = WifiJoin { row: 1, ..Default::default() };
        // Typing leaves the highlight on q; Enter right after it means "done".
        w.key_typed('a');
        assert_eq!((w.row, w.col, w.text.as_str()), (1, 0, "a"));
        assert!(w.enter_joins() && w.enter());
        // After the arrows, Enter presses the highlighted key (w), and again (w).
        assert!(w.step(Act::Right));
        assert!(!w.enter_joins());
        assert!(!w.enter() && !w.enter());
        assert_eq!(w.text, "aww");
        // Backspace counts as typing.
        w.key_backspace();
        assert!(w.enter());
        assert_eq!(w.text, "aw");
        // On Join, Enter joins whatever came last.
        assert!(w.step(Act::Down) && w.step(Act::Down) && w.step(Act::Down));
        while w.step(Act::Right) {}
        assert!(w.enter_joins() && w.enter());
    }

    #[test]
    fn too_short_to_try() {
        let mut w = WifiJoin::default();
        assert_eq!(w.not_ready().as_deref(), Some("Type the password first"));
        w.text = "letmein".into();
        assert_eq!(w.not_ready().as_deref(), Some("Wi-Fi passwords have at least 8 characters"));
        w.text.push('1');
        assert_eq!(w.not_ready(), None);
        // A hidden network may have none, but half a password is still too short.
        assert_eq!(WifiJoin { hidden: true, ..Default::default() }.not_ready(), None);
        assert!(WifiJoin { hidden: true, text: "abc".into(), ..Default::default() }.not_ready().is_some());
        // WEP keys can be 5 characters.
        let w = WifiJoin { wep: true, text: "abcde".into(), ..Default::default() };
        assert_eq!(w.not_ready(), None);
        // Typing again clears the note.
        let mut w = WifiJoin { note: "Type the password first".into(), ..Default::default() };
        w.key_typed('x');
        assert!(w.note.is_empty());
    }
}

//! The Library's search with a controller: an on-screen keyboard docked under the results, so a
//! controller is all it takes (searching from a keyboard, the search field takes typing as before).
//! Results update with every letter, and the row above the keys holds the best matches to
//! open straight away, or recent searches before anything is typed.
//! Controller: ✕ presses the key, □ deletes, △ adds a space, R2 or Options shows the results,
//! ○ closes. A keyboard types straight in, as on the Wi-Fi card. The "áç" key swaps the letters
//! for accented ones (and punctuation), and back.

use tr::tr;
use crate::app::*;
use crate::audio::{self, Sound};

/// Character rows, centered under each other like a keyboard's.
const ROWS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"];
/// The same rows with the accents key on: as many keys a row (so the highlight stays put when
/// it's pressed), for names and passwords in Portuguese and the like.
const ACCENTED: [&str; 4] = ["1234567890", "áàâãéêíóôõ", "úüçñèìòäö", "-'._@&!"];
/// As wide as the widest row, in keys.
const WIDTH: f32 = 10.0;
/// Rows: the suggestions, the characters, then the actions.
const SUGGESTIONS: usize = 0;
const ACTION_ROW: usize = ROWS.len() + 1;
const MAX_SUGGESTIONS: usize = 3;
const MAX_RECENT: usize = 8;
/// Z_SEARCH's items from here on: the recent searches under Browse's field (typing on a keyboard).
pub const RECENT_IDX: i32 = 10;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Space,
    Accents,
    Delete,
    Clear,
    Done,
}
const ACTIONS: [(Action, f32); 5] =
    [(Action::Space, 3.0), (Action::Accents, 1.5), (Action::Delete, 1.5), (Action::Clear, 1.5), (Action::Done, 2.5)];

/// The character rows as they are now.
fn rows(accents: bool) -> [&'static str; 4] {
    if accents { ACCENTED } else { ROWS }
}

/// What a key of the row above the letters does.
#[derive(Clone, PartialEq, Debug)]
pub enum Suggestion {
    Recent(String),
    /// A catalog game, by topic ID (indices change when the catalog reloads).
    Game(i64),
}

#[derive(Default)]
pub struct SearchKeys {
    pub row: usize,
    pub col: usize,
    /// The last input was typed on a keyboard, so Enter means "show the results" (as on the
    /// Wi-Fi card).
    pub typed: bool,
    /// The suggestions on screen, so a press picks the one shown even if the results changed
    /// behind it.
    pub shown: Vec<Suggestion>,
    /// The accented letters are on the keys (the "áç" key).
    pub accents: bool,
    /// Typing a name (the setup's Who's playing?, Settings → Your name), not a search: what's
    /// typed so far.
    pub name: Option<String>,
}

/// The longest name kept (it shows on the start screen and under the avatar).
const NAME_MAX: usize = 20;

/// The next letter of a name is a capital: its first, and each word's. The keys show it, so a name
/// typed with a controller doesn't come out as "ana" (a real keyboard types what it's told).
fn capital_next(name: Option<&str>) -> bool {
    name.is_some_and(|n| n.is_empty() || n.ends_with(' '))
}

/// A key's character as it is now.
fn cased(c: char, capital: bool) -> char {
    if capital { c.to_uppercase().next().unwrap_or(c) } else { c }
}

/// Whether a key's character is one to type. Page Up, Home, F5 and the like arrive as characters
/// from Unicode's private area, which would go into a name as little boxes.
fn types(c: char) -> bool {
    !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c)
}

/// How many keys `row` has, with `suggestions` in the first.
fn row_len(row: usize, suggestions: usize) -> usize {
    match row {
        SUGGESTIONS => suggestions,
        ACTION_ROW => ACTIONS.len(),
        r => ROWS[r - 1].len(),
    }
}

/// The middle of a key, in keys from the keyboard's left edge.
fn center(row: usize, col: usize, suggestions: usize) -> f32 {
    match row {
        SUGGESTIONS => (col as f32 + 0.5) * WIDTH / suggestions.max(1) as f32,
        ACTION_ROW => ACTIONS[..col].iter().map(|(_, w)| w).sum::<f32>() + ACTIONS[col].1 / 2.0,
        r => (WIDTH - ROWS[r - 1].len() as f32) / 2.0 + col as f32 + 0.5,
    }
}

/// The key of `row` nearest `x`, so moving up and down keeps to the same place.
fn nearest(row: usize, x: f32, suggestions: usize) -> usize {
    (0..row_len(row, suggestions))
        .min_by(|a, b| (center(row, *a, suggestions) - x).abs().total_cmp(&(center(row, *b, suggestions) - x).abs()))
        .unwrap_or(0)
}

impl SearchKeys {
    /// Move the highlight. False at the keyboard's edge.
    fn step(&mut self, a: Act, suggestions: usize) -> bool {
        self.typed = false;
        let x = center(self.row, self.col, suggestions);
        let to = match a {
            Act::Up if self.row == 1 && suggestions == 0 => return false,
            Act::Up if self.row > 0 => self.row - 1,
            Act::Down if self.row < ACTION_ROW => self.row + 1,
            Act::Left if self.col > 0 => {
                self.col -= 1;
                return true;
            }
            Act::Right if self.col + 1 < row_len(self.row, suggestions) => {
                self.col += 1;
                return true;
            }
            _ => return false,
        };
        self.row = to;
        self.col = nearest(to, x, suggestions);
        true
    }

    /// The suggestions went from `before` to `now` (letters went in): keep the highlight on
    /// one, or on the key under it when they're gone.
    fn fit(&mut self, before: usize, now: usize) {
        if self.row == SUGGESTIONS {
            if now == 0 {
                (self.row, self.col) = (1, nearest(1, center(SUGGESTIONS, self.col, before), 0));
            } else {
                self.col = self.col.min(now - 1);
            }
        }
    }
}

impl App {
    /// Starting a search: the on-screen keyboard when it's started from a controller, else the
    /// field (a keyboard is at hand even with a controller plugged in).
    pub fn open_search(&mut self) {
        if !self.pad_hints {
            self.start_search_edit();
            // (After: Browse coming up has its own.)
            return audio::play(Sound::Select);
        }
        // Searching is Browse's (src/store.rs).
        self.show_store_tab(1);
        if self.view != 1 {
            self.switch_view(1, false);
        }
        // Closing it comes back to the search field, even when it opened from Home.
        self.set_focus(Z_SEARCH, 0);
        audio::play(Sound::Select);
        self.sk = SearchKeys { row: 2, ..Default::default() };
        self.push_overlay(Overlay::SearchKeys, Z_SEARCH_KEYS, 0);
        self.ui().invoke_focus_root();
        self.sk_push();
    }

    /// The keyboard for a name: the one used now, ready to change (nothing in the setup until a
    /// new player has said: a new profile's stand-in "Player 2" isn't theirs to rub out).
    pub fn open_name_keys(&mut self) {
        audio::play(Sound::Select);
        let name = if self.onboard_unnamed() { String::new() } else { self.player_name() };
        self.sk = SearchKeys { row: 2, name: Some(name), ..Default::default() };
        self.push_overlay(Overlay::SearchKeys, Z_SEARCH_KEYS, 0);
        self.ui().invoke_focus_root();
        self.sk_push();
    }

    /// What's on the keyboard's line: the name being typed, or the search.
    fn sk_text(&self) -> String {
        self.sk.name.clone().unwrap_or_else(|| self.query.clone())
    }

    /// What the row above the keys offers, with labels: recent searches before anything is
    /// typed, then the best matches. Nothing for a name.
    fn sk_suggestions(&self) -> Vec<(Suggestion, String)> {
        if self.sk.name.is_some() {
            Vec::new()
        } else if self.query.trim().is_empty() {
            self.cfg.lock().unwrap().recent_searches.iter().take(MAX_SUGGESTIONS).map(|q| (Suggestion::Recent(q.clone()), q.clone())).collect()
        } else {
            // Named as their cards are. Cards by one name are told apart by the first of their
            // year (Doom 2016, the classic Doom), platforms or size that differs for each.
            let games: Vec<(usize, String)> = self.filtered.iter().take(MAX_SUGGESTIONS).map(|&i| (i, self.game_title(i))).collect();
            let details = |i: usize| -> [Option<String>; 3] {
                let platforms: Vec<&str> = self.game_platforms(i).iter().map(|p| p.label()).collect();
                [self.game_year(i).map(|y| format!("({y})")), Some(format!("· {}", platforms.join(" · "))),
                    crate::present::size_label(&self.games[i].g).map(|s| format!("· {s}"))]
            };
            let names: Vec<String> = games.iter().map(|(_, name)| name.clone()).collect();
            let labels = tell_apart(&names, |k| details(games[k].0));
            games.iter().zip(labels).map(|((i, _), label)| (Suggestion::Game(self.games[*i].g.id), label)).collect()
        }
    }

    fn sk_set_query(&mut self, q: String) {
        if let Some(name) = self.sk.name.as_mut() {
            *name = q.chars().take(NAME_MAX).collect();
            return;
        }
        self.ui().st().set_query(q.clone().into());
        // The results (and with them the suggestions: see `push_grid`) follow.
        self.on_search(q);
    }

    pub(crate) fn sk_type(&mut self, c: char) {
        let q = format!("{}{}", self.sk_text(), c);
        self.sk_set_query(q);
    }

    fn sk_delete(&mut self) {
        let mut q = self.sk_text();
        q.pop();
        self.sk_set_query(q);
    }

    /// Remember a search that found something, newest first.
    pub(crate) fn remember_search(&mut self) {
        let q = self.query.trim().to_string();
        if q.is_empty() || self.filtered.is_empty() {
            return;
        }
        let mut cfg = self.cfg.lock().unwrap();
        cfg.recent_searches.retain(|r| !r.eq_ignore_ascii_case(&q));
        cfg.recent_searches.insert(0, q);
        cfg.recent_searches.truncate(MAX_RECENT);
        cfg.save();
    }

    /// The recent searches under Browse's field, on a keyboard: while it's being typed in and still
    /// empty, or while one of them is chosen. (With a controller they're on the on-screen keyboard.)
    pub(crate) fn push_recents(&mut self) {
        let typing = self.idx == 0 && self.search_editing && self.query.is_empty();
        let on = self.overlay == Overlay::None && self.view == 1 && self.zone == Z_SEARCH && (typing || self.idx >= RECENT_IDX);
        let rows: Vec<slint::SharedString> = if on { self.cfg.lock().unwrap().recent_searches.iter().map(|q| q.into()).collect() } else { Vec::new() };
        if rows.len() == self.recents_shown { return; }
        self.recents_shown = rows.len();
        self.ui().st().set_recent_searches(model(rows));
    }

    pub(crate) fn act_recents(&mut self, a: Act) {
        let i = (self.idx - RECENT_IDX) as usize;
        match a {
            // Up from the first: typing again.
            Act::Up if i == 0 => { self.start_search_edit(); audio::play(Sound::Move); }
            Act::Up => self.move_focus(Z_SEARCH, self.idx - 1),
            Act::Down if i + 1 < self.recents_shown => self.move_focus(Z_SEARCH, self.idx + 1),
            Act::Confirm => self.pick_recent(i),
            _ => {}
        }
    }

    /// A recent search, searched again: the highlight goes to what it finds.
    pub(crate) fn pick_recent(&mut self, i: usize) {
        let Some(q) = self.cfg.lock().unwrap().recent_searches.get(i).cloned() else { return };
        if self.search_editing { self.stop_search_edit(); }
        audio::play(Sound::Select);
        self.ui().st().set_query(q.as_str().into());
        self.on_search(q);
        self.remember_search();
        let zone = if self.filtered.is_empty() { Z_SEARCH } else { Z_GRID };
        self.set_focus(zone, 0);
        self.set_grid_scroll(0.0, 0);
        if zone == Z_GRID { self.focus_card_changed(); }
    }

    /// The button on Browse with nothing to show (src/present.rs `grid_nothing`): the filters go
    /// when they're what hides the games, else the search does, ready for another.
    pub(crate) fn grid_nothing_pressed(&mut self) {
        // An empty wishlist's: to where there are games to want.
        if self.store_tab == crate::wishlist::TAB { return self.store_switch(0); }
        let hidden = self.hits.scores.iter().any(Option::is_some);
        if self.searching() && !hidden {
            self.ui().st().set_query("".into());
            self.on_search(String::new());
            return self.open_search();
        }
        audio::play(Sound::Select);
        self.status_filter = "All".into();
        self.platform_filter = None;
        self.genre = "All".into();
        self.remember_library_view();
        self.apply_filter();
        self.set_grid_scroll(0.0, 0);
        self.push_library();
        let zone = if self.filtered.is_empty() { Z_SEARCH } else { Z_GRID };
        self.set_focus(zone, 0);
        if zone == Z_GRID { self.focus_card_changed(); }
    }

    /// Done typing: the keyboard goes and the highlight goes to the first result.
    fn sk_done(&mut self) {
        if let Some(name) = self.sk.name.take() {
            // Kept as typed, even when it's the system's; nothing typed keeps the one there was.
            let name = name.trim().to_string();
            let named = !name.is_empty();
            if named { self.save_cfg(|c| c.user_name = name); }
            audio::play(Sound::Select);
            self.push_user();
            return self.leave(true, move |app| {
                app.refresh_settings();
                if named { app.onboard_named(); }
            });
        }
        self.remember_search();
        audio::play(Sound::Close);
        self.leave(true, |app| if !app.filtered.is_empty() {
            app.set_focus(Z_GRID, 0);
            app.set_grid_scroll(0.0, 0);
            app.focus_card_changed();
        });
    }

    /// A suggestion: a recent search searches again; a match opens its Game Hub.
    fn sk_pick(&mut self, i: usize) {
        match self.sk.shown.get(i).cloned() {
            Some(Suggestion::Recent(q)) => {
                self.sk_set_query(q);
                self.sk_done();
            }
            Some(Suggestion::Game(id)) => {
                let Some(at) = self.filtered.iter().position(|&g| self.games[g].g.id == id) else { return };
                self.remember_search();
                self.leave_for(move |app| {
                    app.set_focus(Z_GRID, at as i32);
                    app.ensure_grid_visible();
                    app.act(Act::Confirm);
                });
            }
            None => {}
        }
    }

    /// Press the highlighted key.
    fn sk_press(&mut self) {
        self.sk.typed = false;
        let (row, col) = (self.sk.row, self.sk.col);
        let heard = match row {
            SUGGESTIONS => return self.sk_pick(col),
            ACTION_ROW => match ACTIONS[col].0 {
                Action::Space => { self.sk_type(' '); Sound::Key }
                Action::Accents => { self.sk.accents = !self.sk.accents; Sound::Tab }
                Action::Delete => { self.sk_delete(); Sound::Erase }
                Action::Clear => { self.sk_set_query(String::new()); Sound::Erase }
                Action::Done => return self.sk_done(),
            },
            r => {
                if let Some(c) = rows(self.sk.accents)[r - 1].chars().nth(col) {
                    self.sk_type(cased(c, capital_next(self.sk.name.as_deref())));
                }
                Sound::Key
            }
        };
        audio::play_at(heard, self.sk_pan());
        self.sk_push();
    }

    /// Where the highlighted key is across the keyboard, for its sound.
    fn sk_pan(&self) -> f32 {
        let width = match self.sk.row {
            SUGGESTIONS => self.sk.shown.len(),
            ACTION_ROW => ACTIONS.len(),
            r => rows(self.sk.accents)[r - 1].chars().count(),
        };
        audio::pan_of(self.sk.col, width)
    }

    pub fn act_search_keys(&mut self, a: Act) {
        match a {
            Act::Up | Act::Down | Act::Left | Act::Right => {
                let n = self.sk.shown.len();
                if !self.sk.step(a, n) {
                    return;
                }
            }
            Act::Confirm => return self.sk_press(),
            Act::Back => return self.back_soft(),
            Act::Trailer => { self.sk_delete(); audio::play(Sound::Erase); return self.sk_push(); }
            Act::Search => { self.sk_type(' '); audio::play(Sound::Key); return self.sk_push(); }
            Act::PageDown | Act::Options => return self.sk_done(),
            _ => return,
        }
        audio::play_at(Sound::Move, self.sk_pan());
        self.sk_push();
    }

    /// Keys while the keyboard is up; all of them are used, so nothing reaches the Library.
    pub fn search_keys_key(&mut self, text: &str, ctrl: bool, alt: bool) -> bool {
        use slint::platform::Key;
        let k = |key: Key| slint::SharedString::from(key) == text;
        if k(Key::Escape) {
            self.back_soft();
        } else if k(Key::Return) {
            if self.sk.typed {
                self.sk_done();
            } else {
                self.sk_press();
            }
        } else if k(Key::Backspace) {
            self.sk_delete();
            self.sk.typed = true;
            self.sk_push();
        } else if k(Key::UpArrow) {
            self.act_search_keys(Act::Up);
        } else if k(Key::DownArrow) {
            self.act_search_keys(Act::Down);
        } else if k(Key::LeftArrow) {
            self.act_search_keys(Act::Left);
        } else if k(Key::RightArrow) {
            self.act_search_keys(Act::Right);
        } else if k(Key::PageDown) {
            self.act_search_keys(Act::PageDown);
        } else if !ctrl && !alt {
            let mut chars = text.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if types(c) {
                    self.sk_type(c);
                    self.sk.typed = true;
                    self.sk_push();
                }
            }
        }
        true
    }

    /// A key clicked with the mouse: row * 100 + column (negative: above the keyboard, which
    /// closes it).
    pub fn click_search_keys(&mut self, idx: i32) {
        if idx < 0 {
            return self.back_soft();
        }
        let (row, col) = ((idx / 100) as usize, (idx % 100) as usize);
        if row <= ACTION_ROW && col < row_len(row, self.sk.shown.len()) {
            (self.sk.row, self.sk.col) = (row, col);
            self.sk_press();
        }
    }

    /// Show the keyboard as it is; also when the results changed behind it (see `push_grid`).
    pub fn sk_push(&mut self) {
        let suggestions = self.sk_suggestions();
        let before = self.sk.shown.len();
        self.sk.shown = suggestions.iter().map(|(s, _)| s.clone()).collect();
        self.sk.fit(before, suggestions.len());
        let ui = self.ui();
        let s = &self.sk;
        let key = |label: &str, width: f32, focused: bool, accent: bool|
            crate::WjKey { label: label.into(), w: width, focused, accent, on: false, icon: "".into() };
        let m = |v: Vec<crate::WjKey>| -> slint::ModelRc<crate::WjKey> { std::rc::Rc::new(slint::VecModel::from(v)).into() };
        let width = WIDTH / suggestions.len().max(1) as f32;
        let capital = capital_next(s.name.as_deref());
        let suggested: Vec<crate::WjKey> = suggestions.iter().enumerate()
            .map(|(c, (_, label))| key(label, width, s.row == SUGGESTIONS && s.col == c, false)).collect();
        ui.st().set_sk_suggestions_label(if suggestions.is_empty() { String::new() } else if self.query.trim().is_empty() { tr!("Recent searches") } else { tr!("Best matches") }.into());
        let mut rows: Vec<Vec<crate::WjKey>> = rows(s.accents).iter().enumerate().map(|(r, chars)| chars.chars().enumerate()
            .map(|(c, ch)| key(&cased(ch, capital).to_string(), 1.0, s.row == r + 1 && s.col == c, false)).collect()).collect();
        rows.push(ACTIONS.iter().enumerate().map(|(c, (a, width))| {
            let label = match a {
                Action::Space => tr!("Space"),
                // What pressing it brings: the accents, or the plain letters back.
                Action::Accents => if s.accents { "abc".to_string() } else { "áç".to_string() },
                Action::Delete => tr!("Delete"),
                Action::Clear => tr!("Clear"),
                Action::Done => if s.name.is_some() { tr!("Done") } else { tr!("Show results") },
            };
            crate::WjKey { on: *a == Action::Accents && s.accents, ..key(&label, *width, s.row == ACTION_ROW && s.col == c, *a == Action::Done) }
        }).collect());
        let lines: Vec<&[crate::WjKey]> = rows.iter().map(|r| r.as_slice()).collect();
        ui.st().set_sk_focus(crate::keypad::focus(&suggested, &lines));
        ui.st().set_sk_suggestions(m(suggested));
        let mut rows = rows.into_iter();
        ui.st().set_sk_row1(m(rows.next().unwrap_or_default()));
        ui.st().set_sk_row2(m(rows.next().unwrap_or_default()));
        ui.st().set_sk_row3(m(rows.next().unwrap_or_default()));
        ui.st().set_sk_row4(m(rows.next().unwrap_or_default()));
        ui.st().set_sk_actions(m(rows.next().unwrap_or_default()));
        ui.st().set_sk_name(s.name.is_some());
        ui.st().set_sk_text(self.sk_text().into());
        let n = self.filtered.len();
        ui.st().set_sk_count(if s.name.is_some() || self.query.trim().is_empty() {
            String::new()
        } else if !self.search_note.is_empty() {
            self.search_note.clone()
        } else if n == 0 {
            tr!("No matches")
        } else {
            tr!("{n} game" | "{n} games" % n)
        }.into());
        ui.st().set_sk_count_warn(s.name.is_none() && (!self.search_note.is_empty() || (n == 0 && !self.query.trim().is_empty())));
        ui.st().set_sk_enter_done(s.typed || (s.row == ACTION_ROW && ACTIONS[s.col].0 == Action::Done));
    }
}

/// Labels for names: a name shared with others gets the first of its details (in order of
/// preference, from `details`, asked only for shared names) that differs for all of them, else
/// a number.
fn tell_apart<const N: usize>(names: &[String], details: impl Fn(usize) -> [Option<String>; N]) -> Vec<String> {
    let mut asked: Vec<Option<[Option<String>; N]>> = vec![None; names.len()];
    (0..names.len()).map(|at| {
        let twins: Vec<usize> = (0..names.len()).filter(|&j| names[j] == names[at]).collect();
        if twins.len() < 2 {
            return names[at].clone();
        }
        for &j in &twins {
            if asked[j].is_none() {
                asked[j] = Some(details(j));
            }
        }
        let of = |j: usize, k: usize| asked[j].as_ref().and_then(|d| d[k].clone());
        let tells = (0..N).find(|&k| {
            let mut values: Vec<Option<String>> = twins.iter().map(|&j| of(j, k)).collect();
            values.iter().all(Option::is_some) && { values.sort(); values.dedup(); values.len() == twins.len() }
        });
        match tells {
            Some(k) => format!("{} {}", names[at], of(at, k).unwrap_or_default()),
            None => format!("{} · {}", names[at], twins.iter().position(|&j| j == at).unwrap_or(0) + 1),
        }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_typed_with_a_controller_starts_each_word_with_a_capital() {
        let mut name = String::new();
        for c in "ana lúcia".chars() { name.push(cased(c, capital_next(Some(&name)))); }
        assert_eq!(name, "Ana Lúcia");
        assert!(!capital_next(None), "a search is typed as it is");
    }

    #[test]
    fn keys_that_write_nothing_stay_out_of_what_is_typed() {
        use slint::platform::Key;
        for key in [Key::PageUp, Key::Home, Key::F5, Key::Delete] {
            let text = slint::SharedString::from(key);
            assert!(!text.chars().any(types), "{text:?}");
        }
        assert!("aÇ7 é-".chars().all(types));
    }

    #[test]
    fn suggestions_by_one_name_are_told_apart() {
        let e = |name: &str, d: [Option<&str>; 3]| (name.to_string(), d.map(|x| x.map(String::from)));
        let tell_apart = |entries: &[(String, [Option<String>; 3])]| {
            let names: Vec<String> = entries.iter().map(|(n, _)| n.clone()).collect();
            tell_apart(&names, |k| entries[k].1.clone())
        };
        // By year when the years differ.
        let labels = tell_apart(&[e("Doom", [Some("(2016)"), Some("· PS4 · PC"), None]), e("Doom", [Some("(2021)"), Some("· PS4"), None]), e("Hades", [None, None, None])]);
        assert_eq!(labels, ["Doom (2016)", "Doom (2021)", "Hades"]);
        // Same year or none: by platforms, then by size; nothing differs: numbered.
        assert_eq!(tell_apart(&[e("Prey", [None, Some("· PC"), None]), e("Prey", [None, Some("· PS4 · PC"), None])]), ["Prey · PC", "Prey · PS4 · PC"]);
        assert_eq!(tell_apart(&[e("Doom", [Some("(2016)"), Some("· PC"), Some("· 40 GB")]), e("Doom", [Some("(2016)"), Some("· PC"), Some("· 12 GB")])]), ["Doom · 40 GB", "Doom · 12 GB"]);
        assert_eq!(tell_apart(&[e("Doom", [None, Some("· PC"), None]), e("Doom", [None, Some("· PC"), None])]), ["Doom · 1", "Doom · 2"]);
    }

    #[test]
    fn layout() {
        let total: f32 = ACTIONS.iter().map(|(_, w)| w).sum();
        assert_eq!(total, WIDTH);
        assert!(ROWS.iter().all(|r| r.len() as f32 <= WIDTH));
        // The accented rows have as many keys, so the highlight stays on a key when they swap.
        for (plain, accented) in ROWS.iter().zip(ACCENTED) {
            assert_eq!(plain.chars().count(), accented.chars().count(), "{accented}");
        }
        for c in "áàâãéêíóôõúç".chars() {
            assert!(ACCENTED.iter().any(|r| r.contains(c)), "{c} is on the keys");
        }
    }

    #[test]
    fn up_and_down_keep_to_the_same_place() {
        let mut k = SearchKeys { row: 2, col: 0, ..Default::default() };
        // q, down to a, z; then Space; then back up to z.
        assert!(k.step(Act::Down, 4) && (k.row, k.col) == (3, 0));
        assert!(k.step(Act::Down, 4) && (k.row, k.col) == (4, 0));
        assert!(k.step(Act::Down, 4) && (k.row, k.col) == (ACTION_ROW, 0));
        assert!(!k.step(Act::Down, 4));
        assert!(k.step(Act::Up, 4) && k.row == 4);
        // The last letter of the top row, up to the last of four suggestions, and down again.
        let mut k = SearchKeys { row: 1, col: 9, ..Default::default() };
        assert!(k.step(Act::Up, 4) && (k.row, k.col) == (SUGGESTIONS, 3));
        assert!(k.step(Act::Down, 4) && k.row == 1 && k.col >= 8);
        // No suggestions: the top row is the top.
        let mut k = SearchKeys { row: 1, col: 3, ..Default::default() };
        assert!(!k.step(Act::Up, 0));
        // Show results is the last action, under the right of the keyboard.
        let mut k = SearchKeys { row: 4, col: 6, ..Default::default() };
        assert!(k.step(Act::Down, 0) && ACTIONS[k.col].0 == Action::Done);
    }

    #[test]
    fn suggestions_that_go_away_move_the_highlight_to_the_keys() {
        let mut k = SearchKeys { row: SUGGESTIONS, col: 2, ..Default::default() };
        k.fit(3, 2);
        assert_eq!((k.row, k.col), (SUGGESTIONS, 1));
        // One suggestion fills the row: gone, the highlight goes to the key under its middle.
        let mut k = SearchKeys { row: SUGGESTIONS, col: 0, ..Default::default() };
        k.fit(1, 0);
        assert_eq!((k.row, k.col), (1, 4));
    }
}

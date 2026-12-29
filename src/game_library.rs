//! Game Library, as a console's: your games, apart from the catalog. Two tabs (L1/R1):
//! Installed (played most recently first) and Your collection (also what's downloading or ready
//! to install). Each cover says where the game stands; ✕ plays it (or opens its download), the
//! Options button opens its menu (Information, Move, Delete…). Opened from the last tile of
//! Home's row and from the Options menu. Sort and filter (△, or the button over the covers)
//! slides in from the right, as Browse's does: the order, and one console's games only.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::downloads::State;
use crate::platform::Platform;
use crate::{util, LibTile};
use slint::Model;
use tr::tr;

/// Where a move in a grid of `n` covers, `cols` a row, lands from `i` (`page` rows a screenful);
/// None when it goes nowhere. (Up from the first row and the tabs aren't the grid's.)
fn grid_step(a: Act, i: i32, n: i32, cols: i32, page: i32) -> Option<i32> {
    if n == 0 { return None; }
    let to = match a {
        Act::Left if i % cols > 0 => i - 1,
        Act::Right if i % cols < cols - 1 => i + 1,
        Act::Up => i - cols,
        // The last row may be short: Down lands on its last cover.
        Act::Down if i / cols < (n - 1) / cols => (i + cols).min(n - 1),
        // As many rows as there are, in the same column.
        Act::PageUp => i - cols * page.min(i / cols),
        Act::PageDown => (i + cols * page.min((n - 1) / cols - i / cols)).min(n - 1),
        Act::First => 0,
        Act::Last => n - 1,
        _ => return None,
    };
    (to != i && (0..n).contains(&to)).then_some(to)
}

#[derive(Clone, Debug, PartialEq)]
pub enum LibItem {
    Local(usize),
    /// A download not installed yet (its key).
    Download(String),
}

/// The Game Library's orders, as Sort and filter steps through them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LibSort {
    #[default]
    LastPlayed,
    Name,
    PlayTime,
}

impl LibSort {
    const ALL: [LibSort; 3] = [LibSort::LastPlayed, LibSort::Name, LibSort::PlayTime];

    pub fn label(self) -> String {
        match self {
            LibSort::LastPlayed => tr!("Last played"),
            LibSort::Name => tr!("Name (A–Z)"),
            LibSort::PlayTime => tr!("Play time"),
        }
    }

    /// The next (or previous) order, round the list.
    pub fn step(self, d: i32) -> LibSort {
        let cur = Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as i32;
        Self::ALL[(cur + d).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// One installed game, as far as sorting it goes.
pub struct SortKey<'a> {
    pub name: &'a str,
    pub last: f64,
    pub total: f64,
}

/// The order of installed games: most recent (or most played) first, by name where that ties
/// (never played: by name, after the rest).
pub fn sort_order(keys: &[SortKey], sort: LibSort) -> Vec<usize> {
    let mut v: Vec<usize> = (0..keys.len()).collect();
    let name = |i: usize| keys[i].name.to_lowercase();
    v.sort_by(|&a, &b| {
        let by = match sort {
            LibSort::LastPlayed => keys[b].last.total_cmp(&keys[a].last),
            LibSort::PlayTime => keys[b].total.total_cmp(&keys[a].total),
            LibSort::Name => std::cmp::Ordering::Equal,
        };
        by.then_with(|| name(a).cmp(&name(b)))
    });
    v
}

#[derive(Default)]
pub struct LibView {
    /// 0 Installed, 1 Your collection.
    pub tab: i32,
    pub items: Vec<LibItem>,
    /// The tiles' image keys, to put art in as it arrives.
    pub keys: Vec<String>,
    pub sort: LibSort,
    /// One console's games only (None: every console).
    pub console: Option<Platform>,
    /// The items changed (a tab, a filter): the next push gives the grid a new model, so the
    /// covers come in again one after another; otherwise its rows are only updated in place
    /// (art, a download's %), with nothing coming in again.
    rebuild: bool,
}

/// What each line of the Game Library's Sort and filter changes.
#[derive(Clone, Copy, PartialEq)]
enum LibLine { Sort, Console }

impl App {
    pub fn open_game_library(&mut self) {
        audio::play(Sound::Select);
        self.lib_view.tab = 0;
        self.lib_items();
        // Nothing to pick: the empty page's button.
        let zone = if self.lib_view.items.is_empty() { Z_LIB_SORT } else { Z_LIBRARY };
        self.push_overlay(Overlay::GameLibrary, zone, 0);
        self.lib_push();
    }

    /// What each tab holds: installed games, in Sort and filter's order; the collection adds
    /// downloads not installed yet, newest first, before them. A console chosen leaves the rest out.
    fn lib_items(&mut self) {
        // A console whose games are all gone (or the only one left) can't be chosen any more:
        // its line is hidden, so the filter would be stuck showing nothing.
        let consoles = self.lib_consoles();
        if self.lib_view.console.is_some_and(|p| consoles.len() < 2 || !consoles.contains(&p)) { self.lib_view.console = None; }
        let console = self.lib_view.console;
        let shown = self.shown_locals();
        let stats: Vec<_> = self.locals.iter().map(|lv| self.playtime(&lv.l)).collect();
        let keys: Vec<SortKey> = self.locals.iter().zip(&stats).map(|(lv, pt)| SortKey { name: &lv.name, last: pt.last, total: pt.total }).collect();
        let locals: Vec<usize> = sort_order(&keys, self.lib_view.sort).into_iter()
            .filter(|l| shown.contains(l) && console.is_none_or(|p| self.locals[*l].l.platform == p)).collect();
        let mut items: Vec<LibItem> = Vec::new();
        if self.lib_view.tab == 1 {
            let installs = self.installer.snapshot();
            let mut jobs = self.downloads.snapshot();
            jobs.sort_by_key(|j| std::cmp::Reverse(j.added));
            for j in jobs {
                let installed = installs.iter().any(|r| r.key == j.key && r.state == crate::installer::State::Installed);
                let platform = self.games.iter().find(|g| g.g.id == j.topic).map(|g| g.g.platform);
                let shown = console.is_none_or(|p| platform == Some(p));
                if shown && !installed && !matches!(j.state, State::Cancelled) && j.total > 0 { items.push(LibItem::Download(j.key)); }
            }
        }
        items.extend(locals.into_iter().map(LibItem::Local));
        if items != self.lib_view.items { self.lib_view.rebuild = true; }
        self.lib_view.items = items;
    }

    /// The grid to the screen (again as art and downloads come in).
    pub fn lib_push(&mut self) {
        if !self.ui().st().get_lib_open() { return; }
        let installs = self.installer.snapshot();
        let mut tiles = Vec::new();
        let mut keys = Vec::new();
        for item in self.lib_view.items.clone() {
            let (req, label, sub, badge, kind, bar) = match &item {
                LibItem::Local(l) => {
                    let lv = &self.locals[*l];
                    let pt = self.playtime(&lv.l);
                    let moving = self.games_view.moving.as_ref().filter(|m| m.from == lv.l.path)
                        .map(|m| if m.total > 0 { m.done.load(std::sync::atomic::Ordering::Relaxed) as f32 / m.total as f32 } else { 0.0 });
                    let sub = if self.session_for_local(*l).is_some() { tr!("Playing now") }
                        else if let Some(f) = moving { tr!("Moving · {}%", (f * 100.0).floor() as u32) }
                        else if let Some(drive) = &lv.l.away { tr!("Connect {} to play", drive) }
                        else if pt.last > 0.0 { tr!("Last played {}", util::fmt_last_played(pt.last).to_lowercase()) }
                        else { tr!("Not played yet") };
                    (self.local_tile_req(*l), lv.name.clone(), sub, if lv.l.away.is_some() { tr!("Not connected") } else { lv.l.platform.label().to_string() }, 0, moving.unwrap_or(-1.0))
                }
                LibItem::Download(key) => {
                    let Some(j) = self.downloads.job(key) else { continue };
                    let g = self.games.iter().position(|g| g.g.id == j.topic);
                    let req = g.and_then(|g| self.square_req(g, self.card_w)).or_else(|| g.and_then(|g| self.cover_req(Target { game: Some(g), local: None })));
                    let name = g.map(|g| self.games[g].name.clone()).unwrap_or(j.name.clone());
                    let installing = installs.iter().find(|r| r.key == *key && r.state.active());
                    let pct = |f: f32| (f * 100.0).floor() as u32;
                    let (sub, badge, kind, bar) = match (installing, j.state) {
                        (Some(r), _) => (tr!("Installing · {}%", pct(r.progress())), tr!("Installing"), 2, r.progress()),
                        (None, State::Complete) => (tr!("Ready to install"), tr!("Install"), 1, -1.0),
                        (None, State::Downloading | State::Checking) => (tr!("Downloading · {}%", pct(j.progress())), format!("{}%", pct(j.progress())), 2, j.progress()),
                        (None, State::Paused) if j.waiting_drive => (tr!("Waiting for its drive · {}%", pct(j.progress())), tr!("Not connected"), 3, j.progress()),
                        (None, State::Paused) => (tr!("Paused · {}%", pct(j.progress())), tr!("Paused"), 3, j.progress()),
                        (None, State::Failed) => (tr!("Stopped"), tr!("Stopped"), 3, -1.0),
                        _ => (tr!("Getting ready"), String::new(), 3, -1.0),
                    };
                    (req, name, sub, badge, kind, bar)
                }
            };
            keys.push(req.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&req, crate::images::prio::TILE);
            tiles.push(LibTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), label: label.into(), sub: sub.into(), badge: badge.into(), kind, bar, away: matches!(&item, LibItem::Local(l) if self.locals[*l].l.away.is_some()),
                no_art: img.is_none() && req.as_ref().is_none_or(|r| self.images.has_failed(&r.key)) });
        }
        self.lib_view.keys = keys;
        let installed = self.shown_locals().len();
        let collection = self.lib_view.items.len().max(installed);
        let ui = self.ui();
        ui.st().set_lib_tab(self.lib_view.tab);
        ui.st().set_lib_tabs(model(vec![tr!("Installed · {}", installed).into(), tr!("Your collection · {}", if self.lib_view.tab == 1 { collection } else { self.lib_collection_count() }).into()]));
        let shown = ui.st().get_lib_tiles();
        if self.lib_view.rebuild || shown.row_count() != tiles.len() {
            ui.st().set_lib_tiles(model(tiles));
        } else {
            for (i, t) in tiles.into_iter().enumerate() {
                if shown.row_data(i).as_ref() != Some(&t) { shown.set_row_data(i, t); }
            }
        }
        self.lib_view.rebuild = false;
        ui.st().set_lib_filter_summary(self.lib_filter_summary().into());
        ui.st().set_lib_all_hidden(installed == 0 && !self.locals.is_empty());
        ui.st().set_lib_filtered(self.lib_view.items.is_empty() && self.lib_view.console.is_some());
    }

    /// An installed game's square: the Store's (one picture for both), else what Home's tile shows.
    fn local_tile_req(&self, l: usize) -> Option<crate::present::ImgReq> {
        self.locals[l].cat.and_then(|g| self.square_req(g, self.card_w)).or_else(|| self.tile_req(RowItem::Local(l)))
    }

    /// A game was hidden or shown (src/game_settings.rs): the grid without it, the selection on a cover.
    pub fn lib_games_changed(&mut self) {
        if !self.ui().st().get_lib_open() { return; }
        self.lib_items();
        self.lib_push();
        if self.overlay != Overlay::GameLibrary || self.zone != Z_LIBRARY { return; }
        let n = self.lib_view.items.len() as i32;
        if n == 0 { self.set_focus(Z_LIB_SORT, 0); } else if self.idx >= n { self.set_focus(Z_LIBRARY, n - 1); }
    }

    /// What Sort and filter has chosen, in a few words (on its button).
    fn lib_filter_summary(&self) -> String {
        let mut parts = vec![self.lib_view.sort.label()];
        if let Some(p) = self.lib_view.console { parts.push(p.label().to_string()); }
        parts.join(" · ")
    }

    /// How many the collection tab would hold (shown on its tab while the other is open).
    fn lib_collection_count(&self) -> usize {
        let installs = self.installer.snapshot();
        let downloads = self.downloads.snapshot().into_iter().filter(|j| j.total > 0 && !matches!(j.state, State::Cancelled)
            && !installs.iter().any(|r| r.key == j.key && r.state == crate::installer::State::Installed)).count();
        downloads + self.shown_locals().len()
    }

    /// Art for a tile came in.
    pub fn lib_image(&mut self, key: &str) {
        // One that couldn't be had: its tile says the name (asked for no more).
        if self.images.has_failed(key) {
            let shown = self.ui().st().get_lib_tiles();
            for (i, k) in self.lib_view.keys.iter().enumerate() {
                if k == key { if let Some(mut t) = shown.row_data(i) { t.no_art = true; shown.set_row_data(i, t); } }
            }
            return;
        }
        if self.images.get(key).is_some() && self.lib_view.keys.iter().any(|k| k == key) { self.lib_push(); }
    }

    /// Every second: downloads, installs and moves as they go.
    pub fn lib_tick(&mut self) {
        if self.overlay == Overlay::GameLibrary && (self.lib_view.tab == 1 || self.games_view.moving.is_some()) { self.lib_push(); }
    }

    fn lib_switch(&mut self, tab: i32) {
        if tab == self.lib_view.tab { return; }
        audio::play(Sound::Tab);
        self.lib_view.tab = tab;
        self.lib_items();
        // Another tab's covers come in afresh, even the same games.
        self.lib_view.rebuild = true;
        self.set_focus(if self.lib_view.items.is_empty() { Z_LIB_SORT } else { Z_LIBRARY }, 0);
        self.lib_push();
    }

    pub fn act_game_library(&mut self, a: Act) {
        let n = self.lib_view.items.len() as i32;
        let i = self.idx.max(0);
        if self.zone == Z_LIB_SORT { return self.act_lib_sort(a); }
        let cols = self.cols.max(1) as i32;
        let page = ((self.logical_size().1 - 280.0) / self.row_h).floor().max(1.0) as i32;
        match a {
            // The top row: up to Sort and filter, as on a console.
            Act::Up if i < cols => self.move_focus(Z_LIB_SORT, 0),
            Act::Search => self.open_lib_filters(),
            Act::TabPrev => self.lib_switch(0),
            Act::TabNext => self.lib_switch(1),
            Act::Confirm => self.lib_open(i as usize),
            Act::Options => self.lib_options(i as usize),
            Act::Back => self.back_soft(),
            _ => if let Some(to) = grid_step(a, i, n, cols, page) { self.move_focus(Z_LIBRARY, to) },
        }
    }

    /// The button over the covers (Sort and filter; on an empty page, its one way on).
    fn act_lib_sort(&mut self, a: Act) {
        match a {
            Act::Down if !self.lib_view.items.is_empty() => self.move_focus(Z_LIBRARY, 0),
            Act::Confirm => self.lib_sort_pressed(),
            Act::Search => self.open_lib_filters(),
            Act::TabPrev => self.lib_switch(0),
            Act::TabNext => self.lib_switch(1),
            Act::Back => self.back_soft(),
            _ => {}
        }
    }

    /// The button: Sort and filter, or (nothing in the library at all) the Store.
    fn lib_sort_pressed(&mut self) {
        if self.lib_empty_everywhere() {
            self.leave_for(|app| app.switch_view(1, true));
        } else {
            self.open_lib_filters();
        }
    }

    /// No games and nothing downloading: no filter would show any, the Store is the way on.
    fn lib_empty_everywhere(&self) -> bool {
        self.lib_view.items.is_empty() && self.lib_view.console.is_none() && (self.lib_view.tab == 1 || self.shown_locals().is_empty())
    }

    /// A cover clicked: selected, or (already selected) opened. A tab clicked: that tab.
    pub fn click_game_library(&mut self, zone: i32, idx: i32) {
        if zone == Z_LIB_SORT { return self.lib_sort_pressed(); }
        match idx {
            -1 => self.back_soft(),
            -3 | -2 => self.lib_switch(-idx - 2),
            _ if self.idx == idx && self.zone == Z_LIBRARY => self.lib_open(idx as usize),
            _ => self.move_focus(Z_LIBRARY, idx),
        }
    }

    /// The lines of Sort and filter (Console only when the installed games are on more than one).
    fn lib_lines(&self) -> Vec<LibLine> {
        let mut v = vec![LibLine::Sort];
        if self.lib_consoles().len() > 1 { v.push(LibLine::Console); }
        v
    }

    /// The consoles the installed games are on, in the console order.
    fn lib_consoles(&self) -> Vec<Platform> {
        [Platform::Ps5, Platform::Ps4, Platform::Pc].into_iter().filter(|p| self.shown_locals().iter().any(|l| self.locals[*l].l.platform == *p)).collect()
    }

    fn open_lib_filters(&mut self) {
        audio::play(Sound::Open);
        self.push_overlay(Overlay::LibFilters, Z_LIB_FILTERS, 0);
        self.push_lib_filters();
    }

    fn push_lib_filters(&mut self) {
        let rows: Vec<crate::FilterRow> = self.lib_lines().into_iter().map(|l| {
            let (label, value) = match l {
                LibLine::Sort => (tr!("Sort"), self.lib_view.sort.label()),
                LibLine::Console => (tr!("Console"), self.lib_view.console.map_or(tr!("Every console"), |p| p.label().to_string())),
            };
            crate::FilterRow { label: label.into(), value: value.into() }
        }).collect();
        let n = self.lib_view.items.len();
        let ui = self.ui();
        ui.st().set_lib_filter_rows(model(rows));
        ui.st().set_lib_filter_count(tr!("{n} game" | "{n} games" % n).into());
    }

    /// ◂ ▸ (or ✕, forwards) on a line: the next choice, the covers behind changing at once.
    fn lib_filter_step(&mut self, line: usize, d: i32) {
        let Some(l) = self.lib_lines().get(line).copied() else { return };
        match l {
            LibLine::Sort => self.lib_view.sort = self.lib_view.sort.step(d),
            LibLine::Console => {
                let all: Vec<Option<Platform>> = std::iter::once(None).chain(self.lib_consoles().into_iter().map(Some)).collect();
                let cur = all.iter().position(|p| *p == self.lib_view.console).unwrap_or(0) as i32;
                self.lib_view.console = all[(cur + d).rem_euclid(all.len() as i32) as usize];
            }
        }
        audio::play(Sound::Move);
        self.lib_items();
        // What's under the panel starts from its first cover again.
        if let Some(s) = self.stack.last_mut() { *s = (Overlay::GameLibrary, if self.lib_view.items.is_empty() { Z_LIB_SORT } else { Z_LIBRARY }, 0); }
        self.lib_push();
        self.push_lib_filters();
    }

    pub fn act_lib_filters(&mut self, a: Act) {
        let n = self.lib_lines().len() as i32;
        let i = self.idx.max(0);
        match a {
            Act::Up if i > 0 => self.move_focus(Z_LIB_FILTERS, i - 1),
            Act::Down if i + 1 < n => self.move_focus(Z_LIB_FILTERS, i + 1),
            Act::Left => self.lib_filter_step(i as usize, -1),
            Act::Right | Act::Confirm => self.lib_filter_step(i as usize, 1),
            Act::Back | Act::Options | Act::Search => self.back_soft(),
            _ => {}
        }
    }

    /// A line clicked: chosen, then (chosen already) its next choice; outside: closed.
    pub fn click_lib_filters(&mut self, idx: i32) {
        if idx < 0 { return self.back_soft(); }
        if self.idx == idx { self.lib_filter_step(idx as usize, 1); } else { self.move_focus(Z_LIB_FILTERS, idx); }
    }

    /// ✕: play it (Resume if it's running), or open its download.
    fn lib_open(&mut self, i: usize) {
        match self.lib_view.items.get(i).cloned() {
            Some(LibItem::Local(l)) => {
                let t = Target { game: self.locals[l].cat, local: Some(l) };
                if self.session_for_local(l).is_some() { self.run_action("resume", t); } else { self.run_action("play", t); }
            }
            Some(LibItem::Download(key)) => self.open_downloads(Some(&key)),
            None => {}
        }
    }

    /// The Options button: the game's menu (Game Hub, Information, Move, Delete…).
    fn lib_options(&mut self, i: usize) {
        match self.lib_view.items.get(i).cloned() {
            Some(LibItem::Local(l)) => self.open_menu(Target { game: self.locals[l].cat, local: Some(l) }),
            Some(LibItem::Download(key)) => self.open_downloads(Some(&key)),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str, last: f64, total: f64) -> SortKey<'_> { SortKey { name, last, total } }

    #[test]
    fn the_grid_moves_by_cover_by_row_and_by_screenful() {
        let go = |a, i| grid_step(a, i, 20, 6, 2);   // rows of 6, 6, 6 and 2
        assert_eq!((go(Act::Left, 6), go(Act::Right, 5), go(Act::Right, 19)), (None, None, None), "a row's ends");
        assert_eq!((go(Act::Down, 3), go(Act::Down, 16), go(Act::Down, 18)), (Some(9), Some(19), None), "a short last row: its last cover");
        assert_eq!((go(Act::PageDown, 1), go(Act::PageDown, 7), go(Act::PageDown, 11), go(Act::PageDown, 19)), (Some(13), Some(19), Some(19), None));
        assert_eq!((go(Act::PageUp, 19), go(Act::PageUp, 9), go(Act::PageUp, 3)), (Some(7), Some(3), None));
        assert_eq!((go(Act::First, 8), go(Act::Last, 8), go(Act::First, 0)), (Some(0), Some(19), None));
        assert_eq!(grid_step(Act::Last, 0, 0, 6, 2), None);
    }

    #[test]
    fn last_played_comes_first_and_never_played_go_last_by_name() {
        let keys = [key("zelda", 0.0, 0.0), key("Hades", 50.0, 10.0), key("astro", 0.0, 0.0), key("Bloodborne", 90.0, 1.0)];
        assert_eq!(sort_order(&keys, LibSort::LastPlayed), vec![3, 1, 2, 0]);
    }

    #[test]
    fn name_order_ignores_case() {
        let keys = [key("zelda", 9.0, 0.0), key("Hades", 1.0, 0.0), key("astro", 5.0, 0.0)];
        assert_eq!(sort_order(&keys, LibSort::Name), vec![2, 1, 0]);
    }

    #[test]
    fn play_time_puts_the_most_played_first() {
        let keys = [key("a", 9.0, 5.0), key("b", 1.0, 300.0), key("c", 5.0, 40.0)];
        assert_eq!(sort_order(&keys, LibSort::PlayTime), vec![1, 2, 0]);
    }

    #[test]
    fn sort_steps_round_both_ways() {
        assert_eq!(LibSort::LastPlayed.step(1), LibSort::Name);
        assert_eq!(LibSort::PlayTime.step(1), LibSort::LastPlayed);
        assert_eq!(LibSort::LastPlayed.step(-1), LibSort::PlayTime);
    }
}

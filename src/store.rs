//! The Store (the catalog, once the Library tab), as a console's: Discover, a carousel of
//! featured games (it moves on by itself every few seconds, crossfading, and holds still while
//! you move around) over rows by theme the catalog already has the facts for (new, most shared,
//! plays on this PC, the biggest genres, FitGirl's repacks, by console), and Browse, the grid with
//! its search, sort and filters. L1/R1 go Home ← Discover ↔ Browse ↔ the wishlist (src/wishlist.rs),
//! as a console's Store tabs do.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::platform::Platform;
use crate::wishlist;
use crate::{DiscoverHero, DiscoverRow, DiscoverTile};
use slint::Model;
use std::time::{Duration, Instant};
use tr::tr;

/// Covers per row on Discover.
const PER_ROW: usize = 12;
/// Featured games in the carousel, at most.
const SLIDES: usize = 5;
/// How long the carousel shows a game (and holds still after you last moved) before the next.
pub const SLIDE_TIME: Duration = Duration::from_secs(6);
/// Genres that get a row of their own: the catalog's biggest.
const GENRE_ROWS: usize = 3;
/// A shelf's tile, and from one tile to the next (design px; ui/screens/library.slint draws them so).
const TILE: f32 = 248.0;
const STEP: f32 = 272.0;
/// Clicks on the carousel's dots: Discover's idx from here on (row 0, past its button).
const DOT_CLICK: i32 = 50;

/// Discover's carousel: the featured games (the row each came from, for its kicker), the one
/// showing, and when it last changed and the user last moved (it waits for both).
pub struct Carousel {
    pub slides: Vec<(usize, usize)>,
    pub at: usize,
    pub shown: Instant,
    pub moved: Instant,
    /// How far each shelf is scrolled (design px), and the wheel's turn not yet spent on a shelf.
    pub shifts: Vec<f32>,
    wheel: f32,
    /// The catalog was loaded again: what's here pointed into the old one.
    pub stale: bool,
    /// Each featured game's own colour, from its art (by game).
    tints: std::collections::HashMap<usize, slint::Color>,
    /// Discover was worked out again: the next push gives the screen new models (the rows come
    /// in again); otherwise art arriving only updates their tiles in place.
    rebuild: bool,
}

impl Default for Carousel {
    fn default() -> Self {
        Carousel { slides: Vec::new(), at: 0, shown: Instant::now(), moved: Instant::now(), shifts: Vec::new(), wheel: 0.0, stale: false, tints: Default::default(), rebuild: true }
    }
}

impl Carousel {
    /// Time for the next game: shown long enough, and nobody moved for as long.
    pub fn due(&self, now: Instant) -> bool {
        self.slides.len() > 1 && now.duration_since(self.shown) >= SLIDE_TIME && now.duration_since(self.moved) >= SLIDE_TIME
    }
}

/// The carousel's games: the first with big art from each row in turn (the first rows first),
/// round again until there are `max`, each game once. Rows are (anything, games).
pub fn pick_featured<T>(rows: &[(T, Vec<usize>)], has_art: impl Fn(usize) -> bool, max: usize) -> Vec<(usize, usize)> {
    let mut picked: Vec<(usize, usize)> = Vec::new();
    let mut next = vec![0usize; rows.len()];
    loop {
        let before = picked.len();
        for (r, (_, games)) in rows.iter().enumerate() {
            if picked.len() >= max { return picked; }
            while let Some(&g) = games.get(next[r]) {
                next[r] += 1;
                if has_art(g) && !picked.iter().any(|(_, p)| *p == g) { picked.push((r, g)); break; }
            }
        }
        if picked.len() == before { return picked; }
    }
}

/// Where a shelf `view` wide scrolls to so that tile `col` of `len` shows whole, with half of the
/// next one beside it: only as far as needed, never past either end.
fn follow(shift: f32, col: usize, len: usize, view: f32) -> f32 {
    let x = col as f32 * STEP;
    let half = STEP / 2.0;
    let most = (len as f32 * STEP - (STEP - TILE) - view).max(0.0);
    // (Too narrow for that: the tile itself matters most.)
    let lo = (x + TILE + half - view).min(x);
    shift.clamp(lo, (x - half).max(lo)).clamp(0.0, most)
}

/// The tile of a shelf (scrolled by `shift`, `len` tiles) under the point `x` of the screen: what ▴ and ▾ land on.
fn under(x: f32, shift: f32, len: usize) -> usize {
    (((x + shift) / STEP).round().max(0.0) as usize).min(len.saturating_sub(1))
}

/// A picture's colour, for the shade its words sit on: the average of its more colourful points,
/// brought down to a deep tone so white text always reads. Grey art gives a neutral dark blue.
fn tint_of(points: impl Iterator<Item = [u8; 3]>) -> [u8; 3] {
    let (mut sum, mut weight) = ([0.0f32; 3], 0.0f32);
    for p in points {
        let (hi, lo) = (p.iter().copied().max().unwrap_or(0) as f32, p.iter().copied().min().unwrap_or(0) as f32);
        let w = (hi - lo) / 255.0;
        for (s, c) in sum.iter_mut().zip(p) { *s += c as f32 * w; }
        weight += w;
    }
    let base = [7.0f32, 10.0, 20.0];
    if weight < 1.0 { return base.map(|c| c as u8); }
    let avg = sum.map(|s| s / weight);
    let top = avg.iter().copied().fold(1.0f32, f32::max);
    // 62 at the brightest channel; half of the way from the page's own dark.
    std::array::from_fn(|i| (base[i] * 0.35 + avg[i] / top * 62.0 * 0.65) as u8)
}

impl App {
    /// One game per catalog card (its best release), only cards with a picture.
    fn store_cards(&self) -> Vec<usize> {
        let shown = self.browsable();
        self.groups.members.iter().zip(shown).filter(|(_, s)| *s)
            .filter_map(|(members, _)| members.iter().copied().max_by_key(|i| self.release_rank(*i))).collect()
    }

    /// Discover's rows: what's new, what's most shared (quickest to download), what plays on
    /// this PC, the biggest genres, FitGirl's repacks, then each console's most shared. A row
    /// with nothing in it isn't shown.
    fn discover_rows(&self) -> Vec<(String, Vec<usize>)> {
        let cards = self.store_cards();
        let gs = &self.games;
        let newest = |i: usize| self.groups.releases(i).iter().map(|x| gs[*x].g.id).max().unwrap_or(gs[i].g.id);
        let by_seeders = |mut v: Vec<usize>| { v.sort_by_key(|i| std::cmp::Reverse(gs[*i].g.seeders)); v.truncate(PER_ROW); v };
        let mut new = cards.clone();
        new.sort_by_key(|i| std::cmp::Reverse(newest(*i)));
        new.truncate(PER_ROW);
        let plays = cards.iter().copied().filter(|i| gs[*i].g.platform != Platform::Pc && self.game_compat(&gs[*i]).is_some_and(|e| e.in_game())).collect();
        let console = |p: Platform| cards.iter().copied().filter(|i| gs[*i].g.platform == p).collect();
        let mut rows = vec![
            (tr!("New in the catalog"), new),
            (tr!("Most shared"), by_seeders(cards.clone())),
            (tr!("Plays on this PC"), by_seeders(plays)),
        ];
        // The genres with the most games, a row each (a genre with only a few isn't a row).
        let mut genres: Vec<(&str, usize)> = crate::app::GENRES.iter()
            .map(|(g, _)| (*g, cards.iter().filter(|i| gs[**i].buckets.contains(g)).count()))
            .filter(|(_, n)| *n >= 4).collect();
        genres.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        for (g, _) in genres.into_iter().take(GENRE_ROWS) {
            rows.push((crate::app::filter_label(g), by_seeders(cards.iter().copied().filter(|i| gs[*i].buckets.contains(&g)).collect())));
        }
        rows.push((tr!("FitGirl repacks"), by_seeders(cards.iter().copied().filter(|i| gs[*i].g.maker == "FitGirl").collect())));
        rows.extend([
            (tr!("PS5 games"), by_seeders(console(Platform::Ps5))),
            (tr!("PS4 games"), by_seeders(console(Platform::Ps4))),
            (tr!("PC games"), by_seeders(console(Platform::Pc))),
        ]);
        rows.into_iter().filter(|(_, v)| !v.is_empty()).collect()
    }

    /// The Store on this tab, the focus left alone. Browse and the wishlist share the grid: what's
    /// in it changes between them, and each keeps where it was scrolled to.
    pub fn show_store_tab(&mut self, tab: i32) {
        if self.store_tab == tab { return; }
        let other_list = (self.store_tab == wishlist::TAB) != (tab == wishlist::TAB);
        self.store_tab = tab;
        self.ui().st().set_store_tab(tab);
        if other_list {
            std::mem::swap(&mut self.grid_scroll, &mut self.other_scroll);
            self.apply_filter();
            self.set_grid_scroll(self.grid_scroll, 0);
            self.push_grid();
        }
    }

    /// The wishlist's page shows its button: nothing in it (and the catalog is here).
    pub fn wish_button(&self) -> bool {
        self.filtered.is_empty() && !self.ui().st().get_grid_empty_button().is_empty()
    }

    /// Down from the top bar into the Store's page.
    pub fn store_enter(&mut self) {
        match self.store_tab {
            0 => self.move_focus(Z_DISCOVER, 0),
            wishlist::TAB if !self.filtered.is_empty() => {
                let first = self.first_visible_card();
                self.move_focus(Z_GRID, first as i32);
                self.focus_card_changed();
            }
            _ => self.move_focus(Z_SEARCH, 0),
        }
    }

    /// Discover, Browse or the wishlist (0, 1, 2), as L1/R1 or a click chose.
    pub fn store_switch(&mut self, tab: i32) {
        if self.store_tab != tab { audio::play(Sound::Tab); }
        self.show_store_tab(tab);
        if tab == 0 {
            self.refresh_discover();
            self.set_focus(Z_DISCOVER, 0);
        } else if self.filtered.is_empty() {
            self.set_focus(Z_SEARCH, 0);
        } else {
            let first = self.first_visible_card();
            self.set_focus(Z_GRID, first as i32);
            self.focus_card_changed();
        }
    }

    /// L1/R1: on Home, Games ↔ Media (as its top left); in the Store, Home ← Discover ↔ Browse ↔ wishlist.
    pub fn store_tab_key(&mut self, next: bool) {
        match (self.view, self.store_tab, next) {
            (0, _, _) => self.switch_home_tab(if next { 1 } else { 0 }, true),
            (1, 0, true) => self.store_switch(1),
            (1, 1, false) => self.store_switch(0),
            (1, 1, true) => self.store_switch(wishlist::TAB),
            (1, wishlist::TAB, false) => self.store_switch(1),
            (1, 0, false) => self.switch_view(0, true),
            _ => {}
        }
    }

    /// Work Discover's rows and featured games out again (going to it: the catalog, downloads
    /// may have changed), then show them. Art coming in only shows them again (push_discover):
    /// the rows go through every card of the catalog, too much to do for each picture.
    pub fn refresh_discover(&mut self) {
        let started = std::time::Instant::now();
        self.discover = self.discover_rows();
        let has_art = |g: usize| self.games[g].info.as_ref().is_some_and(|i| !i.hub.is_empty());
        let mut slides = pick_featured(&self.discover, has_art, SLIDES);
        // No big art anywhere: the newest game still leads, on its cover.
        if slides.is_empty() { slides.extend(self.discover.first().and_then(|(_, v)| v.first()).map(|g| (0, *g))); }
        let c = &mut self.carousel;
        let keep = c.slides.get(c.at).and_then(|cur| slides.iter().position(|s| s.1 == cur.1)).unwrap_or(0);
        c.slides = slides;
        c.at = keep;
        c.shown = Instant::now();
        c.rebuild = true;
        c.shifts = vec![0.0; self.discover.len()];
        c.stale = false;
        // Fewer shelves than there were: the focus stays on one there is.
        if self.zone == Z_DISCOVER && self.overlay == Overlay::None && self.discover_at((self.idx / 100) as usize, (self.idx % 100) as usize).is_none() { self.set_focus(Z_DISCOVER, 0); }
        crate::log!("discover: {} rows in {} ms", self.discover.len(), started.elapsed().as_millis());
        self.push_discover();
    }

    /// Discover to the screen: the featured games and the rows. Their models are made again only
    /// after refresh_discover; otherwise only the tiles that changed are set (art in, a %).
    pub fn push_discover(&mut self) {
        let mut keys = Vec::new();
        let mut rows: Vec<(String, Vec<DiscoverTile>)> = Vec::new();
        for (title, games) in self.discover.clone() {
            let mut tiles = Vec::new();
            for g in games {
                let r = self.square_req(g, TILE);
                keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
                let img = self.get_img(&r, crate::images::prio::TILE);
                let t = Target { game: Some(g), local: self.games[g].local };
                let (badge, kind) = if let Some(l) = t.local { (if self.is_hidden(l) { tr!("Hidden") } else if self.locals[l].l.away.is_some() { tr!("Not connected") } else { "Installed".into() }, 1) } else {
                    match self.download_for_target(t) {
                        Some(j) if j.state == crate::downloads::State::Complete => (tr!("Install"), 1),
                        Some(j) if j.total > 0 => (format!("{}%", (j.progress() * 100.0).floor() as u32), 2),
                        _ => (String::new(), 0),
                    }
                };
                tiles.push(DiscoverTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), label: self.game_title(g).into(), badge: badge.into(), kind, wished: self.card_wished(g),
                    no_art: img.is_none() && r.as_ref().is_none_or(|r| self.images.has_failed(&r.key)),
                    meta: [self.games[g].g.platform.label().to_string(), crate::present::size_label(&self.games[g].g).unwrap_or_default()]
                        .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into() });
            }
            rows.push((title, tiles));
        }
        let mut heroes = Vec::new();
        for (row, g) in self.carousel.slides.clone() {
            let t = Target { game: Some(g), local: self.games[g].local };
            let r = self.target_bg_url(t);
            keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, crate::images::prio::HERO);
            let gv = &self.games[g];
            let facts = [gv.g.platform.label().to_string(), gv.g.size.clone(), self.game_compat(gv).map(|e| e.chip_text()).unwrap_or_default()];
            let kicker = self.discover.get(row).map(|(t, _)| t.to_uppercase()).unwrap_or_default();
            // The store's own line about it, when it's a sentence (some are only a name in capitals).
            let text = gv.info.as_ref().map(|i| i.short.trim()).filter(|s| s.chars().count() > 30 && s.chars().any(char::is_lowercase)).unwrap_or_default().to_string();
            if let (Some(img), false) = (&img, self.carousel.tints.contains_key(&g)) {
                if let Some(px) = img.to_rgba8() {
                    let step = (px.as_slice().len() / 1500).max(1);
                    let [r, gr, b] = tint_of(px.as_slice().iter().step_by(step).map(|p| [p.r, p.g, p.b]));
                    self.carousel.tints.insert(g, slint::Color::from_rgb_u8(r, gr, b));
                }
            }
            let tint = self.carousel.tints.get(&g).copied().unwrap_or(slint::Color::from_rgb_u8(7, 10, 20));
            heroes.push(DiscoverHero { image: img.clone().unwrap_or_default(), loaded: img.is_some(), kicker: kicker.into(), title: gv.name.clone().into(), text: text.into(), tint,
                sub: facts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into() });
        }
        self.discover_hero = self.carousel.slides.get(self.carousel.at).map(|s| s.1);
        self.discover_keys = keys;
        let ui = self.ui();
        let shown = ui.st().get_discover_rows();
        let same_shape = shown.row_count() == rows.len() && rows.iter().enumerate().all(|(r, (_, t))| shown.row_data(r).is_some_and(|d| d.tiles.row_count() == t.len()));
        let shown_heroes = ui.st().get_discover_heroes();
        if self.carousel.rebuild || !same_shape || shown_heroes.row_count() != heroes.len() {
            ui.st().set_discover_heroes(model(heroes));
            self.push_shifts();
            ui.st().set_discover_rows(model(rows.into_iter().map(|(title, tiles)| DiscoverRow { title: title.into(), tiles: model(tiles) }).collect()));
        } else {
            for (i, h) in heroes.into_iter().enumerate() {
                if shown_heroes.row_data(i).as_ref() != Some(&h) { shown_heroes.set_row_data(i, h); }
            }
            for (r, (_, tiles)) in rows.into_iter().enumerate() {
                let Some(row) = shown.row_data(r) else { continue };
                for (c, t) in tiles.into_iter().enumerate() {
                    if row.tiles.row_data(c).as_ref() != Some(&t) { row.tiles.set_row_data(c, t); }
                }
            }
        }
        self.carousel.rebuild = false;
        ui.st().set_discover_slide(self.carousel.at as i32);
    }

    /// How far each shelf is scrolled, to the screen (only the ones that moved).
    pub fn push_shifts(&self) {
        let (ui, k) = (self.ui(), self.scale);
        let now: Vec<f32> = self.carousel.shifts.iter().map(|s| s * k).collect();
        let shown = ui.st().get_discover_shifts();
        if shown.row_count() != now.len() { return ui.st().set_discover_shifts(model(now)); }
        for (i, s) in now.into_iter().enumerate() {
            if shown.row_data(i) != Some(s) { shown.set_row_data(i, s); }
        }
    }

    /// Room for a shelf's tiles between the page's margins.
    fn shelf_view(&self) -> f32 { self.logical_size().0 - 192.0 }

    /// Tile `col` of shelf `row` (1 is the first; 0 the featured game's button) takes the focus,
    /// its shelf scrolling along as far as needed.
    fn discover_focus(&mut self, row: usize, col: usize) {
        let view = self.shelf_view();
        if let (Some((_, v)), Some(s)) = (row.checked_sub(1).and_then(|r| self.discover.get(r)), row.checked_sub(1).and_then(|r| self.carousel.shifts.get_mut(r))) {
            *s = follow(*s, col, v.len(), view);
        }
        self.push_shifts();
        self.move_focus(Z_DISCOVER, (row * 100 + col) as i32);
    }

    /// The mouse wheel or a touchpad over Discover: a shelf at a time.
    pub fn discover_wheel(&mut self, dy: f32) {
        if self.overlay != Overlay::None { return; }
        let c = &mut self.carousel;
        if c.wheel * dy < 0.0 { c.wheel = 0.0; }
        c.wheel += dy;
        if c.wheel.abs() < 59.0 { return; }
        c.wheel = 0.0;
        if self.zone != Z_DISCOVER { self.set_focus(Z_DISCOVER, 0); }
        // Not past the top: that's the tabs, which nobody scrolls to.
        if dy < 0.0 { self.act_discover(Act::Down); } else if self.idx >= 100 { self.act_discover(Act::Up); }
    }

    /// Art for Discover came in.
    pub fn discover_image(&mut self, key: &str) {
        // One that couldn't be had: its tile says the game's name instead (asked for no more).
        if self.view == 1 && self.store_tab == 0 && self.images.has_failed(key) {
            let shown = self.ui().st().get_discover_rows();
            let mut keys = self.discover_keys.iter();
            for row in shown.iter() {
                for (c, mut t) in row.tiles.iter().enumerate() {
                    if keys.next().is_some_and(|k| k == key) { t.no_art = true; row.tiles.set_row_data(c, t); }
                }
            }
            return;
        }
        // Only art that came (a failed one would ask again at once, and round it would go).
        if self.view == 1 && self.store_tab == 0 && self.images.get(key).is_some() && self.discover_keys.iter().any(|k| k == key) { self.push_discover(); }
    }

    /// Every second: the carousel moves on when it's time (only while Discover is in front).
    pub fn discover_tick(&mut self) {
        if self.view != 1 || self.store_tab != 0 || self.overlay != Overlay::None || !self.carousel.due(Instant::now()) { return; }
        let next = (self.carousel.at + 1) % self.carousel.slides.len();
        self.show_slide(next);
    }

    /// The carousel to this game (by itself, a dot clicked, or ◂ ▸ on its button).
    fn show_slide(&mut self, at: usize) {
        if at >= self.carousel.slides.len() || at == self.carousel.at { return; }
        self.carousel.at = at;
        self.carousel.shown = Instant::now();
        self.discover_hero = self.carousel.slides.get(at).map(|s| s.1);
        self.ui().st().set_discover_slide(at as i32);
    }

    /// Discover's focus: idx = row × 100 + column; row 0 is the featured game's button (◂ ▸
    /// there go through the featured games).
    pub fn act_discover(&mut self, a: Act) {
        // Moving around holds the carousel still.
        self.carousel.moved = Instant::now();
        let (row, col) = ((self.idx / 100) as usize, (self.idx % 100) as usize);
        let len = |r: usize| if r == 0 { 1 } else { self.discover.get(r - 1).map_or(0, |(_, v)| v.len()) };
        let rows = self.discover.len() + 1;
        // Up and down keep to the place on screen: the tile above or below, wherever its shelf is scrolled to.
        let shift = |r: usize| r.checked_sub(1).and_then(|r| self.carousel.shifts.get(r)).copied().unwrap_or(0.0);
        let beside = |r: usize| if r == 0 { 0 } else if row == 0 { under(0.0, shift(r), len(r)) } else { under(col as f32 * STEP - shift(row), shift(r), len(r)) };
        // L2 and R2: a screenful, two shelves.
        let page = |r: usize| (r, beside(r));
        let at = self.carousel.at;
        match a {
            Act::Left if row == 0 && at > 0 => { audio::play(Sound::Move); self.show_slide(at - 1); }
            Act::Right if row == 0 && at + 1 < self.carousel.slides.len() => { audio::play(Sound::Move); self.show_slide(at + 1); }
            Act::Left if row > 0 && col > 0 => self.discover_focus(row, col - 1),
            Act::Right if row > 0 && col + 1 < len(row) => self.discover_focus(row, col + 1),
            Act::Up if row == 0 => self.move_focus(Z_TABS, 0),
            Act::Up => { let c = beside(row - 1); self.discover_focus(row - 1, c) }
            Act::Down if row + 1 < rows => { let c = beside(row + 1); self.discover_focus(row + 1, c) }
            Act::PageUp if row > 0 => { let (r, c) = page(row.saturating_sub(2)); self.discover_focus(r, c) }
            Act::PageDown if row + 1 < rows => { let (r, c) = page((row + 2).min(rows - 1)); self.discover_focus(r, c) }
            Act::First if row > 0 && col > 0 => self.discover_focus(row, 0),
            Act::Last if row > 0 && col + 1 < len(row) => { let c = len(row) - 1; self.discover_focus(row, c) }
            Act::Confirm => self.discover_open(row, col),
            Act::Search => self.open_search(),
            _ => {}
        }
    }

    pub fn click_discover(&mut self, idx: i32) {
        self.carousel.moved = Instant::now();
        if (DOT_CLICK..100).contains(&idx) { return self.show_slide((idx - DOT_CLICK) as usize); }
        if self.zone == Z_DISCOVER && self.idx == idx { self.discover_open((idx / 100) as usize, (idx % 100) as usize); } else { self.discover_focus((idx / 100) as usize, (idx % 100) as usize); }
    }

    /// The game at a place on Discover: the featured one (row 0), or a shelf's.
    pub(crate) fn discover_at(&self, row: usize, col: usize) -> Option<usize> {
        if row == 0 { self.discover_hero } else { self.discover.get(row - 1).and_then(|(_, v)| v.get(col).copied()) }
    }

    /// The catalog was loaded again: every game Discover points to may be another one now.
    pub fn discover_forget(&mut self) {
        self.discover.clear();
        self.discover_keys.clear();
        self.discover_hero = None;
        self.carousel.slides.clear();
        self.carousel.tints.clear();
        self.carousel.stale = true;
    }

    /// The featured game or a cover: its Game Hub.
    fn discover_open(&mut self, row: usize, col: usize) {
        if let Some(g) = self.discover_at(row, col) {
            audio::play(Sound::Select);
            self.open_hub(Target { game: Some(g), local: self.games[g].local });
        }
    }
}

/// What each line of Sort and filter changes.
#[derive(Clone, Copy, PartialEq)]
enum FilterLine { Sort, Show, Console, Genre, Covers }

impl App {
    /// The lines of Sort and filter (Console only when the catalog has more than one).
    fn filter_lines(&self) -> Vec<FilterLine> {
        let mut v = vec![FilterLine::Sort, FilterLine::Show];
        if self.mixed_consoles { v.push(FilterLine::Console); }
        v.extend([FilterLine::Genre, FilterLine::Covers]);
        v
    }

    /// The genres to step through ("All" first), as the chips listed them.
    fn filter_genres(&self) -> Vec<String> {
        std::iter::once("All".to_string()).chain(self.genre_list.iter().skip(self.status_count + 1).map(|(g, _)| g.clone())).collect()
    }

    /// What's chosen, in a few words: under Browse's search, and on the panel.
    pub fn filter_summary(&self) -> String {
        let mut parts = vec![crate::app::sort_label(self.sort)];
        if self.status_filter != "All" { parts.push(crate::app::filter_label(&self.status_filter)); }
        if let Some(p) = self.platform_filter { parts.push(p.label().to_string()); }
        if self.genre != "All" { parts.push(crate::app::filter_label(&self.genre)); }
        parts.join(" · ")
    }

    pub fn open_filters(&mut self) {
        audio::play(Sound::Open);
        self.push_overlay(Overlay::Filters, Z_FILTERS, 0);
        self.push_filters();
    }

    fn push_filters(&mut self) {
        let rows: Vec<crate::FilterRow> = self.filter_lines().into_iter().map(|l| {
            let (label, value) = match l {
                FilterLine::Sort => (tr!("Sort"), crate::app::sort_label(self.sort)),
                FilterLine::Show => (tr!("Show"), if self.status_filter == "All" { tr!("All games") } else { crate::app::filter_label(&self.status_filter) }),
                FilterLine::Console => (tr!("Console"), self.platform_filter.map_or(tr!("Every console"), |p| p.label().to_string())),
                FilterLine::Genre => (tr!("Genre"), if self.genre == "All" { tr!("All genres") } else { crate::app::filter_label(&self.genre) }),
                FilterLine::Covers => (tr!("Covers"), if self.cfg.lock().unwrap().library_compact { tr!("Small") } else { tr!("Large") }),
            };
            crate::FilterRow { label: label.into(), value: value.into() }
        }).collect();
        let ui = self.ui();
        ui.st().set_filter_rows(model(rows));
        ui.st().set_filter_count(self.ui().st().get_count_label());
        ui.st().set_filter_summary(self.filter_summary().into());
    }

    /// ◂ ▸ (or ✕, forwards) on a line: the next choice, shown at once behind the panel.
    fn filter_step(&mut self, line: usize, d: i32) {
        let Some(l) = self.filter_lines().get(line).copied() else { return };
        let step = |len: usize, cur: usize| (cur as i32 + d).rem_euclid(len.max(1) as i32) as usize;
        match l {
            FilterLine::Sort => { self.cycle_sort(d); return self.push_filters(); }
            FilterLine::Covers => {
                let compact = self.cfg.lock().unwrap().library_compact;
                self.set_library_density(!compact);
                return self.push_filters();
            }
            FilterLine::Show => {
                const SHOW: [&str; 3] = ["All", "Installed", "Playable"];
                let cur = SHOW.iter().position(|s| *s == self.status_filter).unwrap_or(0);
                self.status_filter = SHOW[step(SHOW.len(), cur)].to_string();
            }
            FilterLine::Console => {
                let all: Vec<Option<Platform>> = std::iter::once(None).chain(self.consoles.iter().copied().map(Some)).collect();
                let cur = all.iter().position(|p| *p == self.platform_filter).unwrap_or(0);
                self.platform_filter = all[step(all.len(), cur)];
            }
            FilterLine::Genre => {
                let genres = self.filter_genres();
                let cur = genres.iter().position(|g| *g == self.genre).unwrap_or(0);
                self.genre = genres[step(genres.len(), cur)].clone();
            }
        }
        audio::play(Sound::Move);
        self.remember_library_view();
        self.apply_filter();
        self.set_grid_scroll(0.0, 0);
        self.push_library();
        self.push_filters();
    }

    pub fn act_filters(&mut self, a: Act) {
        let n = self.filter_lines().len() as i32;
        let i = self.idx.max(0);
        match a {
            Act::Up if i > 0 => self.move_focus(Z_FILTERS, i - 1),
            Act::Down if i + 1 < n => self.move_focus(Z_FILTERS, i + 1),
            Act::Left => self.filter_step(i as usize, -1),
            Act::Right | Act::Confirm => self.filter_step(i as usize, 1),
            Act::Back | Act::Options => self.back_soft(),
            _ => {}
        }
    }

    /// A line clicked: chosen, then (chosen already) its next choice; outside: closed.
    pub fn click_filters(&mut self, idx: i32) {
        if idx < 0 { return self.back_soft(); }
        if self.idx == idx { self.filter_step(idx as usize, 1); } else { self.move_focus(Z_FILTERS, idx); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn featured_games_take_turns_from_each_row_and_skip_repeats() {
        let rows = vec![((), vec![1, 2, 3]), ((), vec![1, 4]), ((), vec![5])];
        assert_eq!(pick_featured(&rows, |_| true, 5), vec![(0, 1), (1, 4), (2, 5), (0, 2), (0, 3)]);
    }

    #[test]
    fn featured_games_need_big_art_and_stop_when_rows_run_out() {
        let rows = vec![((), vec![1, 2]), ((), vec![3])];
        assert_eq!(pick_featured(&rows, |g| g != 1, 5), vec![(0, 2), (1, 3)]);
        assert!(pick_featured::<()>(&[], |_| true, 5).is_empty());
    }

    #[test]
    fn a_shelf_scrolls_only_as_far_as_the_chosen_tile_needs() {
        // 1728 px of room: six tiles and a bit; twelve tiles are 3240 px.
        assert_eq!(follow(0.0, 3, 12, 1728.0), 0.0, "already whole: it stays");
        let at6 = follow(0.0, 6, 12, 1728.0);
        assert_eq!(at6, 6.0 * STEP + TILE + STEP / 2.0 - 1728.0, "half of the next one shows");
        assert_eq!(follow(at6, 5, 12, 1728.0), at6, "back one: still in view");
        assert_eq!(follow(at6, 11, 12, 1728.0), 12.0 * STEP - 24.0 - 1728.0, "the end, not past it");
        assert_eq!(follow(900.0, 0, 12, 1728.0), 0.0);
        assert_eq!(follow(0.0, 2, 3, 1728.0), 0.0, "a short shelf never moves");
        assert!(follow(0.0, 1, 12, 200.0).is_finite(), "a window narrower than a tile");
    }

    #[test]
    fn up_and_down_land_on_the_tile_at_the_same_place_on_screen() {
        assert_eq!(under(2.0 * STEP, 0.0, 12), 2);
        assert_eq!(under(2.0 * STEP, 3.0 * STEP, 12), 5, "a shelf already scrolled");
        assert_eq!(under(6.0 * STEP, 0.0, 4), 3, "a shorter one: its last");
        assert_eq!(under(-40.0, 0.0, 4), 0);
    }

    #[test]
    fn the_featured_games_colour_is_its_arts_and_always_dark() {
        let red = tint_of(std::iter::repeat_n([220, 30, 20], 100));
        assert!(red[0] > red[1] * 2 && red.iter().all(|c| *c < 70), "{red:?}");
        assert_eq!(tint_of(std::iter::repeat_n([128, 128, 128], 100)), [7, 10, 20], "grey: the page's own");
        assert_eq!(tint_of(std::iter::empty()), [7, 10, 20]);
    }

    #[test]
    fn the_carousel_waits_for_its_time_and_for_the_user_to_stop_moving() {
        let t0 = Instant::now();
        let mut c = Carousel { slides: vec![(0, 1), (0, 2)], at: 0, shown: t0, moved: t0, rebuild: false, ..Default::default() };
        assert!(!c.due(t0 + Duration::from_secs(5)));
        assert!(c.due(t0 + SLIDE_TIME));
        c.moved = t0 + Duration::from_secs(4);
        assert!(!c.due(t0 + SLIDE_TIME), "moved 2 s ago: it holds still");
        c.slides.truncate(1);
        assert!(!c.due(t0 + Duration::from_secs(60)), "one game: nothing to move on to");
    }
}

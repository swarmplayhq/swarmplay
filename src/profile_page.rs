//! Your profile, as a console's: your avatar, name and what you're doing over your wallpaper, your
//! numbers (play time, games, captures, trophies: only what's really counted), then its sections as
//! tabs (L1 and R1): Overview (what you last played, earned and captured), Games (all you've played,
//! with your hours), Trophies (a game a row, shadPS4's: src/trophies.rs) and Captures. A game's row
//! opens its trophy list over the page; the Game Hub opens the same list by itself
//! (`open_game_trophies`). △ sorts both lists. Edit profile turns the lower half into the rows to
//! change who you are (avatar, name, colour, look, language); they are Settings' own rows
//! (settings_activate/settings_change), as the setup's are. Opened from the profile card
//! (src/profile_card.rs).

use crate::app::*;
use crate::audio::{self, Sound};
use crate::settings::SId;
use crate::trophies::{self, Trophy, TrophySet};
use crate::{util, LatestTrophy, LibTile, MediaTile, ProfStat, TrophyRow, TrophySetRow};
use slint::{Model, VecModel};
use std::collections::HashSet;
use std::rc::Rc;
use tr::tr;

/// The buttons beside your name; in the page's focus they are 0 and 1, the games from GAMES on,
/// the captures from CAPS, the trophy rows from SETS, the latest trophies from LATEST; a game's
/// trophy list from TROPHIES (the same numbers in ui/screens/profile.slint).
const BUTTONS: usize = 2;
const GAMES: i32 = 10_000;
const CAPS: i32 = 20_000;
const SETS: i32 = 30_000;
const LATEST: i32 = 40_000;
const TROPHIES: i32 = 50_000;
/// Clicked (below 0: not something to focus): the sort's name, a tab.
const CLICK_SORT: i32 = -50;
const CLICK_TAB: i32 = -100;

const TABS: i32 = 4;
const OVERVIEW: i32 = 0;
const TAB_GAMES: i32 = 1;
const TAB_TROPHIES: i32 = 2;
const TAB_CAPTURES: i32 = 3;

/// How many of each Overview shows (the same number in profile.slint), and how many captures the
/// page has in all (the Media gallery has every one).
const OVERVIEW_MOST: usize = 12;
const LATEST_MOST: usize = 8;
const CAPTURES: usize = 60;
/// L2 and R2: rows of a grid, lines of a list.
const PAGE_ROWS: usize = 2;
const PAGE_LINES: usize = 6;

/// What Edit profile changes, in order (a row Settings doesn't show right now is left out).
const EDIT: [SId; 7] = [SId::Avatar, SId::Name, SId::AvatarColor, SId::ThemeWallpaper, SId::ThemeAccent, SId::Language, SId::RemoveUser];

/// How the trophies of a game are sorted (how rare one is isn't known here, so it's not offered).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum TrophySort { #[default] Recent, Grade, Name }

/// How the games with trophies are.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum SetSort { #[default] Recent, Progress, Name }

/// The lists on screen, changed row by row: a picture that arrives redraws its own row, and the
/// others don't come in again.
#[derive(Default)]
struct Models {
    games: Rc<VecModel<LibTile>>,
    captures: Rc<VecModel<MediaTile>>,
    sets: Rc<VecModel<TrophySetRow>>,
    latest: Rc<VecModel<LatestTrophy>>,
    trophies: Rc<VecModel<TrophyRow>>,
}

fn sync<T: Clone + PartialEq + 'static>(m: &Rc<VecModel<T>>, rows: Vec<T>) {
    if m.row_count() != rows.len() { return m.set_vec(rows); }
    for (i, r) in rows.into_iter().enumerate() {
        if m.row_data(i).as_ref() != Some(&r) { m.set_row_data(i, r); }
    }
}

#[derive(Default)]
pub struct ProfileView {
    /// Edit profile is open (the rows instead of the sections).
    pub edit: bool,
    /// The section shown.
    tab: i32,
    /// Opened on one game's trophies (its Hub): Back leaves the page, not just the list.
    direct: bool,
    /// Your games on the page (locals), most recently played first.
    pub games: Vec<usize>,
    /// The pictures' keys, to put them in as they arrive.
    pub keys: HashSet<String>,
    /// The edit rows' settings, in order.
    pub rows: Vec<SId>,
    /// Your latest captures (paths), newest first; and how many there are in all.
    pub captures: Vec<String>,
    pub capture_count: usize,
    /// Your trophies, a game a set, as sorted; the installed game each is of.
    pub sets: Vec<TrophySet>,
    set_game: Vec<Option<usize>>,
    set_sort: SetSort,
    /// The latest trophies of all games: (set, trophy).
    latest: Vec<(usize, usize)>,
    /// The set whose trophy list is open, its trophies in the list's order, and the hidden ones
    /// asked to be shown (ids; forgotten when the list closes).
    trophy_open: Option<usize>,
    trophy_order: Vec<usize>,
    trophy_sort: TrophySort,
    revealed: HashSet<i32>,
    models: Models,
}

/// Not to be told apart yet: a hidden trophy that hasn't been earned.
fn secret(t: &Trophy) -> bool { t.hidden && !t.earned }

/// A set's trophies as the list shows them. Recent: earned first, the latest on top, then the rest
/// in the game's order. By name, the hidden ones come last (their place would give them away).
fn list_order(set: &TrophySet, sort: TrophySort) -> Vec<usize> {
    let mut order: Vec<usize> = (0..set.trophies.len()).collect();
    let grade = |t: &Trophy| match t.grade { 'P' => 0, 'G' => 1, 'S' => 2, _ => 3 };
    order.sort_by(|&a, &b| {
        let (a, b) = (&set.trophies[a], &set.trophies[b]);
        match sort {
            TrophySort::Recent => b.earned.cmp(&a.earned).then(if a.earned { b.when.cmp(&a.when) } else { std::cmp::Ordering::Equal }),
            TrophySort::Grade => grade(a).cmp(&grade(b)),
            TrophySort::Name => secret(a).cmp(&secret(b)).then_with(|| if secret(a) { std::cmp::Ordering::Equal } else { a.name.to_lowercase().cmp(&b.name.to_lowercase()) }),
        }.then(a.id.cmp(&b.id))
    });
    order
}

/// What the list calls it, by its number when the game's files don't say.
fn trophy_name(t: &Trophy) -> String { if t.name.is_empty() { tr!("Trophy {}", t.id) } else { t.name.clone() } }

/// The window's number for a grade: 0 bronze to 3 platinum.
fn grade_no(grade: char) -> i32 { match grade { 'P' => 3, 'G' => 2, 'S' => 1, _ => 0 } }

fn sort_sets(sets: &mut [TrophySet], sort: SetSort) {
    match sort {
        // As trophies.rs reads them: the latest earned first.
        SetSort::Recent => sets.sort_by_key(|s| std::cmp::Reverse(s.last())),
        SetSort::Progress => sets.sort_by(|a, b| b.progress().total_cmp(&a.progress())),
        SetSort::Name => sets.sort_by_key(|s| s.title.to_lowercase()),
    }
}

/// The latest trophies earned in any game, newest first: (set, trophy).
fn latest_of(sets: &[TrophySet], most: usize) -> Vec<(usize, usize)> {
    let mut all: Vec<(u64, usize, usize)> = sets.iter().enumerate()
        .flat_map(|(s, set)| set.trophies.iter().enumerate().filter(|(_, t)| t.earned).map(move |(i, t)| (t.when, s, i))).collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    all.into_iter().take(most).map(|(_, s, i)| (s, i)).collect()
}

/// Where a press leads in a grid of `n` things, `cols` to a row (a list has one); None: out of it,
/// or nowhere. Down onto a shorter last row lands on its last one, and a page stops at the ends.
pub fn grid_move(i: usize, n: usize, cols: usize, page: usize, a: Act) -> Option<usize> {
    if n == 0 { return None; }
    let (cols, last) = (cols.max(1), n - 1);
    let to = match a {
        Act::Left if i % cols > 0 => i - 1,
        Act::Right if (i + 1) % cols != 0 && i < last => i + 1,
        Act::Up if i >= cols => i - cols,
        Act::Down if i.saturating_add(cols) <= last => i + cols,
        Act::Down if i / cols < last / cols => last,
        Act::PageUp if i >= cols => i.saturating_sub(page.saturating_mul(cols)).max(i % cols),
        Act::PageDown if i / cols < last / cols => i.saturating_add(page.saturating_mul(cols)).min(last),
        Act::First => 0,
        Act::Last => last,
        _ => return None,
    };
    (to != i).then_some(to)
}

impl App {
    pub fn open_profile_page(&mut self) {
        audio::play(Sound::Select);
        let v = &mut self.profile_view;
        (v.edit, v.trophy_open, v.direct, v.tab) = (false, None, false, OVERVIEW);
        self.ui().st().set_prof_direct(false);
        self.push_overlay(Overlay::Profile, Z_PROFILE_PAGE, 0);
        self.profile_page_push();
    }

    /// One game's trophies alone, from its Hub; Back returns there.
    pub fn open_game_trophies(&mut self, np_comm_id: &str) {
        self.profile_read();
        let Some(i) = self.profile_view.sets.iter().position(|s| s.np_comm_id == np_comm_id) else { return };
        audio::play(Sound::Select);
        let v = &mut self.profile_view;
        (v.edit, v.trophy_open, v.direct, v.tab) = (false, Some(i), true, TAB_TROPHIES);
        v.trophy_sort = TrophySort::default();
        v.revealed.clear();
        self.ui().st().set_prof_direct(true);
        self.push_overlay(Overlay::Profile, Z_PROFILE_PAGE, TROPHIES);
        self.profile_render();
    }

    /// Your games: those you've played, most recently first (someone new has none yet).
    fn profile_games(&self) -> Vec<usize> {
        let mut games: Vec<(usize, f64)> = (0..self.locals.len())
            .map(|l| (l, self.playtime(&self.locals[l].l)))
            .filter(|(_, pt)| pt.count > 0 || pt.total > 0.0)
            .map(|(l, pt)| (l, pt.last))
            .collect();
        games.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| self.locals[a.0].name.cmp(&self.locals[b.0].name)));
        games.into_iter().map(|(l, _)| l).collect()
    }

    /// Captures and trophies read again from disk.
    fn profile_read(&mut self) {
        let all = crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()]);
        self.profile_view.capture_count = all.len();
        self.profile_view.captures = all.into_iter().take(CAPTURES).map(|p| p.to_string_lossy().into_owned()).collect();
        let open = self.profile_view.trophy_open.and_then(|i| self.profile_view.sets.get(i)).map(|s| s.np_comm_id.clone());
        self.profile_view.sets = trophies::load(&trophies::user_dir(), crate::i18n::current() == crate::i18n::Lang::PtBr);
        self.profile_sets_sorted(open);
    }

    /// The sets in their chosen order, and what goes by their places; `open`: the one whose list is.
    fn profile_sets_sorted(&mut self, open: Option<String>) {
        let sort = self.profile_view.set_sort;
        sort_sets(&mut self.profile_view.sets, sort);
        self.profile_view.set_game = self.profile_view.sets.iter().map(|s| self.trophy_game(s)).collect();
        let v = &mut self.profile_view;
        v.latest = latest_of(&v.sets, LATEST_MOST);
        v.trophy_open = open.and_then(|id| v.sets.iter().position(|s| s.np_comm_id == id));
    }

    /// The page read again and to the screen (on opening, back from what it opened, after an edit or
    /// a language change).
    pub fn profile_page_push(&mut self) {
        if self.overlay != Overlay::Profile && !self.stack.iter().any(|s| s.0 == Overlay::Profile) { return; }
        self.profile_read();
        self.profile_render();
        // What was selected may be gone (a capture deleted in the gallery): the last one there.
        if self.overlay == Overlay::Profile && !self.profile_view.edit && self.idx >= GAMES {
            let v = &self.profile_view;
            let (base, n) = match self.idx {
                i if i >= TROPHIES => (TROPHIES, v.trophy_order.len()),
                i if i >= LATEST => (LATEST, v.latest.len()),
                i if i >= SETS => (SETS, v.sets.len()),
                i if i >= CAPS => (CAPS, v.captures.len()),
                _ => (GAMES, v.games.len()),
            };
            if self.idx - base >= n as i32 { self.set_focus(Z_PROFILE_PAGE, if n == 0 { 0 } else { base + n as i32 - 1 }); }
        }
    }

    /// The installed game a trophy set is of: the one whose npbind.dat names it, else the one
    /// with its title.
    fn trophy_game(&self, set: &TrophySet) -> Option<usize> {
        (0..self.locals.len()).find(|&l| trophies::sets_of_game(&self.locals[l].l.path).contains(&set.np_comm_id))
            .or_else(|| (0..self.locals.len()).find(|&l| trophies::plain(&self.locals[l].name) == trophies::plain(&set.title)))
    }

    /// A set's art: its game's cover when it's installed, else the set's own icon.
    fn trophy_art(&self, i: usize) -> Option<crate::present::ImgReq> {
        match self.profile_view.set_game.get(i).copied().flatten() {
            Some(l) => self.tile_req(RowItem::Local(l)),
            None => self.profile_view.sets.get(i).map(|s| s.game_icon()).filter(|p| p.is_file()).map(|p| crate::present::req_file(&p, 320)),
        }
    }

    /// The game a set is of, as SwarmPlay names it.
    fn set_title(&self, i: usize) -> String {
        match self.profile_view.set_game.get(i).copied().flatten() { Some(l) => self.locals[l].name.clone(), None => self.profile_view.sets[i].title.clone() }
    }

    /// A picture for the page: here already, or put in when it arrives (`profile_image`).
    fn profile_img(&mut self, r: Option<crate::present::ImgReq>) -> Option<slint::Image> {
        if let Some(r) = &r { self.profile_view.keys.insert(r.key.clone()); }
        self.get_img(&r, crate::images::prio::TILE)
    }

    /// The page to the screen as it is (again as art comes in).
    fn profile_render(&mut self) {
        self.profile_view.keys.clear();
        if !self.profile_view.direct { self.profile_render_page(); }
        let list = self.trophy_list();
        let (v, ui) = (&self.profile_view, self.ui());
        ui.st().set_prof_trophy_open(v.trophy_open.is_some());
        ui.st().set_prof_sort(if v.trophy_open.is_some() {
            match v.trophy_sort { TrophySort::Recent => tr!("Most recent"), TrophySort::Grade => tr!("Grade"), TrophySort::Name => tr!("Name") }
        } else {
            match v.set_sort { SetSort::Recent => tr!("Most recent"), SetSort::Progress => tr!("Progress"), SetSort::Name => tr!("Name") }
        }.into());
        if let Some((head, rows)) = list {
            ui.st().set_prof_trophy_head(head);
            sync(&self.profile_view.models.trophies, rows);
            ui.st().set_prof_trophies(self.profile_view.models.trophies.clone().into());
        }
    }

    fn profile_render_page(&mut self) {
        self.push_user();
        let games = self.profile_games();
        let mut tiles = Vec::new();
        let mut hours = 0.0;
        for &l in &games {
            let (name, platform) = (self.locals[l].name.clone(), self.locals[l].l.platform.label().to_string());
            let pt = self.playtime(&self.locals[l].l);
            hours += pt.total / 3600.0;
            let played = if pt.total >= 3600.0 { tr!("{} h played", (pt.total / 3600.0).floor() as u64) } else { tr!("Under an hour played") };
            let sub = if self.session_for_local(l).is_some() { tr!("Playing now") }
                else if pt.last > 0.0 { format!("{} · {}", played, util::fmt_last_played(pt.last)) }
                else { played };
            let img = self.profile_img(self.tile_req(RowItem::Local(l)));
            tiles.push(LibTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), label: name.into(), sub: sub.into(), badge: platform.into(), kind: 0, bar: -1.0, no_art: false, away: self.locals[l].l.away.is_some() });
        }
        let time = if hours >= 1.0 { tr!("{} h", hours.floor() as u64) } else { tr!("{} min", (hours * 60.0).floor() as u64) };
        let mut stats = vec![(time, tr!("Play time"), 0), (games.len().to_string(), tr!("Game played" | "Games played" % games.len()), 1)];
        // Every game's trophies together.
        let mut total = TrophySetRow::default();
        let mut earned = 0;
        for s in &self.profile_view.sets {
            let [p, g, si, b] = s.grades();
            (total.platinum, total.gold, total.silver, total.bronze) = (total.platinum + p, total.gold + g, total.silver + si, total.bronze + b);
            earned += s.earned();
        }
        total.title = tr!("{n} trophy" | "{n} trophies" % earned).into();
        total.line = tr!("In {n} game" | "In {n} games" % self.profile_view.sets.len()).into();
        if !self.profile_view.sets.is_empty() { stats.push((earned.to_string(), tr!("Trophy" | "Trophies" % earned), 3)); }
        stats.push((self.profile_view.capture_count.to_string(), tr!("Capture" | "Captures" % self.profile_view.capture_count), 2));
        // The captures and the trophies, their art as it comes.
        let mut caps = Vec::new();
        for path in self.profile_view.captures.clone() {
            let img = self.profile_img(crate::present::shot_req(&path, 480));
            let video = crate::media::is_video(&path);
            let length = if video { crate::media::length_of(std::path::Path::new(&path)).map(crate::media::fmt_length).unwrap_or_default() } else { String::new() };
            caps.push(MediaTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), video, length: length.into() });
        }
        let mut set_rows = Vec::new();
        for i in 0..self.profile_view.sets.len() {
            let img = self.profile_img(self.trophy_art(i));
            set_rows.push(self.trophy_set_row(i, img));
        }
        let mut latest = Vec::new();
        for (s, t) in self.profile_view.latest.clone() {
            let (trophy, icon) = { let set = &self.profile_view.sets[s]; (set.trophies[t].clone(), set.icon(set.trophies[t].id)) };
            let img = self.profile_img(icon.is_file().then(|| crate::present::req_file(&icon, 160)));
            let line = [self.set_title(s), util::fmt_last_played(trophy.when as f64)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            latest.push(LatestTrophy { name: trophy_name(&trophy).into(), line: line.into(), grade: grade_no(trophy.grade), loaded: img.is_some(), icon: img.unwrap_or_default() });
        }
        let (shown, all) = (self.profile_view.captures.len(), self.profile_view.capture_count);
        let note = if all > shown { tr!("Your latest {0} of {1} · the Media gallery has them all", shown, all) } else { String::new() };
        let status = match self.live.first() { Some(s) => tr!("Playing {}", s.name), None => tr!("Online") };
        // The edit rows, as Settings has them now (a note under one, Remove's "press again", too).
        self.build_settings();
        let rows: Vec<(SId, crate::SettingData)> = EDIT.iter().filter_map(|id| {
            let i = self.settings_ids.iter().position(|s| s == id)?;
            Some((*id, self.settings_rows[i].clone()))
        }).collect();
        let people = self.cfg.lock().unwrap().profiles.len();
        self.profile_view.games = games;
        self.profile_view.rows = rows.iter().map(|(id, _)| *id).collect();
        let m = &self.profile_view.models;
        sync(&m.games, tiles);
        sync(&m.captures, caps);
        sync(&m.sets, set_rows);
        sync(&m.latest, latest);
        let ui = self.ui();
        ui.st().set_profile_status(status.into());
        ui.st().set_profile_playing(!self.live.is_empty());
        ui.st().set_prof_edit(self.profile_view.edit);
        ui.st().set_prof_tab(self.profile_view.tab);
        ui.st().set_prof_stats(model(stats.into_iter().map(|(v, l, icon)| ProfStat { value: v.into(), label: l.into(), icon }).collect()));
        ui.st().set_prof_buttons(model(vec![tr!("Edit profile").into(), tr!("Switch user").into()]));
        ui.st().set_prof_games(m.games.clone().into());
        ui.st().set_prof_captures(m.captures.clone().into());
        ui.st().set_prof_sets(m.sets.clone().into());
        ui.st().set_prof_latest(m.latest.clone().into());
        ui.st().set_prof_total(total);
        ui.st().set_prof_captures_note(note.into());
        ui.st().set_prof_rows(model(rows.into_iter().map(|(_, r)| r).collect()));
        ui.st().set_prof_people(tr!("{n} player on this PC" | "{n} players on this PC" % people).into());
    }

    /// A set's row: its art, title, how far along, its grades.
    fn trophy_set_row(&self, i: usize, img: Option<slint::Image>) -> TrophySetRow {
        let set = &self.profile_view.sets[i];
        let mut line = tr!("{} of {} trophies", set.earned(), set.total());
        if set.last() > 0 { line = format!("{} · {}", line, util::fmt_last_played(set.last() as f64)); }
        let [platinum, gold, silver, bronze] = set.grades();
        TrophySetRow { image: img.clone().unwrap_or_default(), loaded: img.is_some(), title: self.set_title(i).into(), line: line.into(), progress: set.progress(), platinum, gold, silver, bronze }
    }

    /// The open trophy list: its game and its rows.
    fn trophy_list(&mut self) -> Option<(TrophySetRow, Vec<TrophyRow>)> {
        let i = self.profile_view.trophy_open?;
        let img = self.profile_img(self.trophy_art(i));
        let head = self.trophy_set_row(i, img);
        let set = self.profile_view.sets[i].clone();
        self.profile_view.trophy_order = list_order(&set, self.profile_view.trophy_sort);
        let mut rows = Vec::new();
        for t in self.profile_view.trophy_order.clone() {
            let tr = &set.trophies[t];
            // A hidden one says nothing (nor shows its picture) until it's earned or asked for, as
            // on the console.
            let (secret, shown) = (secret(tr), self.profile_view.revealed.contains(&tr.id));
            let covered = secret && !shown;
            let icon = set.icon(tr.id);
            let img = self.profile_img((!covered && icon.is_file()).then(|| crate::present::req_file(&icon, 160)));
            let name = if covered { tr!("Hidden trophy") } else { trophy_name(tr) };
            let detail = if covered { tr!("Keep playing to find it") } else { tr.detail.clone() };
            let when = if tr.earned && tr.when > 0 { util::fmt_last_played(tr.when as f64) } else if tr.earned { tr!("Earned") } else { String::new() };
            rows.push(TrophyRow { name: name.into(), detail: detail.into(), grade: grade_no(tr.grade), earned: tr.earned, when: when.into(), icon: img.clone().unwrap_or_default(), loaded: img.is_some(), secret, shown });
        }
        Some((head, rows))
    }

    /// Art for a game, a capture or a trophy came in.
    pub fn profile_image(&mut self, key: &str) {
        if self.overlay == Overlay::Profile && self.images.get(key).is_some() && self.profile_view.keys.contains(key) { self.profile_render(); }
    }

    pub fn act_profile_page(&mut self, a: Act) {
        let i = self.idx.max(0);
        if self.profile_view.edit {
            let n = self.profile_view.rows.len() as i32;
            let id = self.profile_view.rows.get(i as usize).copied();
            let cycle = id.is_some_and(|id| matches!(id, SId::AvatarColor | SId::ThemeWallpaper | SId::ThemeAccent | SId::Language));
            match a {
                Act::Up if i > 0 => self.move_focus(Z_PROFILE_PAGE, i - 1),
                Act::Down if i + 1 < n => self.move_focus(Z_PROFILE_PAGE, i + 1),
                Act::Left if cycle => self.profile_edit(i as usize, Some(-1)),
                Act::Right if cycle => self.profile_edit(i as usize, Some(1)),
                Act::Confirm => self.profile_edit(i as usize, None),
                Act::Back => self.profile_edit_close(),
                _ => {}
            }
            return;
        }
        if self.profile_view.trophy_open.is_some() {
            let at = (i - TROPHIES).max(0) as usize;
            match a {
                Act::Back => self.trophy_list_close(),
                Act::Search => self.profile_sort(),
                Act::Confirm => self.trophy_reveal(at),
                _ => if let Some(to) = grid_move(at, self.profile_view.trophy_order.len(), 1, PAGE_LINES, a) { self.move_focus(Z_PROFILE_PAGE, TROPHIES + to as i32) },
            }
            return;
        }
        match a {
            Act::Back => return self.back_soft(),
            Act::Confirm => return self.profile_press(i),
            Act::TabPrev => return self.profile_tab(self.profile_view.tab - 1),
            Act::TabNext => return self.profile_tab(self.profile_view.tab + 1),
            Act::Search if self.profile_view.tab == TAB_TROPHIES => return self.profile_sort(),
            Act::Options if (GAMES..CAPS).contains(&i) => {
                if let Some(&l) = self.profile_view.games.get((i - GAMES) as usize) {
                    self.open_menu(Target { game: self.locals[l].cat, local: Some(l) });
                }
                return;
            }
            _ => {}
        }
        // The page's rows, top to bottom: the buttons, then the section's. In Overview each is one
        // line across; the other sections are one grid (or list).
        let rows = self.profile_rows();
        let row = rows.iter().position(|&(start, n, _)| i >= start && i < start + n as i32).unwrap_or(0);
        let (start, n, cols) = rows[row];
        let page = if start == SETS { PAGE_LINES } else { PAGE_ROWS };
        if let Some(to) = grid_move((i - start) as usize, n, cols, page, a) { return self.move_focus(Z_PROFILE_PAGE, start + to as i32); }
        match a {
            Act::Down | Act::PageDown if row + 1 < rows.len() => self.move_focus(Z_PROFILE_PAGE, rows[row + 1].0),
            Act::Up | Act::PageUp if row > 0 => self.move_focus(Z_PROFILE_PAGE, rows[row - 1].0),
            _ => {}
        }
    }

    /// The page's rows that have something, as (first focus index, how many, how many across).
    fn profile_rows(&self) -> Vec<(i32, usize, usize)> {
        let (v, ui) = (&self.profile_view, self.ui());
        let few = |n: usize| (n.min(OVERVIEW_MOST), usize::MAX);
        let body = match v.tab {
            TAB_GAMES => vec![(GAMES, (v.games.len(), ui.st().get_prof_cols() as usize))],
            TAB_TROPHIES => vec![(SETS, (v.sets.len(), 1))],
            TAB_CAPTURES => vec![(CAPS, (v.captures.len(), ui.st().get_prof_cap_cols() as usize))],
            _ => vec![(GAMES, few(v.games.len())), (LATEST, few(v.latest.len())), (CAPS, few(v.captures.len()))],
        };
        std::iter::once((0, (BUTTONS, BUTTONS))).chain(body).filter(|r| r.1.0 > 0).map(|(s, (n, cols))| (s, n, cols)).collect()
    }

    /// Another section (L1, R1, a click): its first thing selected, or the buttons when it's empty.
    fn profile_tab(&mut self, to: i32) {
        if self.profile_view.edit || self.profile_view.trophy_open.is_some() || !(0..TABS).contains(&to) || to == self.profile_view.tab { return; }
        audio::play(Sound::Tab);
        self.profile_view.tab = to;
        self.ui().st().set_prof_tab(to);
        self.profile_render();
        let first = self.profile_rows().get(1).map_or(0, |r| r.0);
        self.set_focus(Z_PROFILE_PAGE, first);
    }

    /// △: the next way to sort the list shown (a game's trophies, or the games), from its top.
    fn profile_sort(&mut self) {
        audio::play(Sound::Select);
        if self.profile_view.trophy_open.is_some() {
            let v = &mut self.profile_view;
            v.trophy_sort = match v.trophy_sort { TrophySort::Recent => TrophySort::Grade, TrophySort::Grade => TrophySort::Name, TrophySort::Name => TrophySort::Recent };
            self.set_focus(Z_PROFILE_PAGE, TROPHIES);
        } else {
            if self.profile_view.sets.is_empty() { return; }
            let v = &mut self.profile_view;
            v.set_sort = match v.set_sort { SetSort::Recent => SetSort::Progress, SetSort::Progress => SetSort::Name, SetSort::Name => SetSort::Recent };
            self.profile_sets_sorted(None);
            self.set_focus(Z_PROFILE_PAGE, SETS);
        }
        self.profile_render();
    }

    /// ✕ on a hidden trophy: what it is, or hidden again.
    fn trophy_reveal(&mut self, at: usize) {
        let v = &mut self.profile_view;
        let Some(t) = v.trophy_open.and_then(|s| v.sets.get(s)).and_then(|s| s.trophies.get(*v.trophy_order.get(at)?)) else { return };
        if !secret(t) { return; }
        let id = t.id;
        if !v.revealed.remove(&id) { v.revealed.insert(id); }
        audio::play(Sound::Select);
        self.profile_render();
    }

    /// A game's trophies over the page, on one of them (its place in the set) or the first.
    fn trophy_list_open(&mut self, set: usize, on: Option<usize>) {
        audio::play(Sound::Select);
        let v = &mut self.profile_view;
        v.trophy_open = Some(set);
        v.trophy_sort = TrophySort::default();
        v.revealed.clear();
        self.profile_render();
        let at = on.and_then(|t| self.profile_view.trophy_order.iter().position(|&o| o == t)).unwrap_or(0);
        self.set_focus(Z_PROFILE_PAGE, TROPHIES + at as i32);
    }

    fn trophy_list_close(&mut self) {
        // From the Game Hub there's no page behind: the list goes, and the Hub is there.
        if self.profile_view.direct { return self.back_soft(); }
        let Some(set) = self.profile_view.trophy_open.take() else { return };
        audio::play(Sound::Back);
        let to = if self.profile_view.tab == TAB_TROPHIES { SETS + set as i32 }
            else { LATEST + self.profile_view.latest.iter().position(|l| l.0 == set).unwrap_or(0) as i32 };
        self.set_focus(Z_PROFILE_PAGE, to);
        self.profile_render();
    }

    /// -1 is the back button; a button or a game: selected, or (already selected) pressed.
    pub fn click_profile_page(&mut self, idx: i32) {
        if idx == -1 {
            return if self.profile_view.trophy_open.is_some() { self.trophy_list_close() }
                else if self.profile_view.edit { self.profile_edit_close() } else { self.back_soft() };
        }
        if idx == CLICK_SORT { return self.profile_sort(); }
        if idx <= CLICK_TAB { return self.profile_tab(CLICK_TAB - idx); }
        if self.profile_view.trophy_open.is_some() {
            if idx < TROPHIES { return; }
            return if self.idx != idx { self.move_focus(Z_PROFILE_PAGE, idx) } else { self.trophy_reveal((idx - TROPHIES) as usize) };
        }
        // -2 - n: Left or Right (◂ ▸) on edit row n.
        if idx <= -2 {
            let (row, dir) = ((-idx - 2) / 2, if (-idx - 2) % 2 == 0 { -1 } else { 1 });
            if self.idx != row { self.move_focus(Z_PROFILE_PAGE, row); }
            return self.profile_edit(row as usize, Some(dir));
        }
        if self.idx != idx { return self.move_focus(Z_PROFILE_PAGE, idx); }
        if self.profile_view.edit { self.profile_edit(idx as usize, None) } else { self.profile_press(idx) }
    }

    fn profile_press(&mut self, i: i32) {
        match i {
            0 => {
                audio::play(Sound::Select);
                self.profile_view.edit = true;
                self.profile_page_push();
                self.set_focus(Z_PROFILE_PAGE, 0);
            }
            1 => { audio::play(Sound::Select); self.switch_user(); }
            _ if i >= LATEST => if let Some(&(set, t)) = self.profile_view.latest.get((i - LATEST) as usize) { self.trophy_list_open(set, Some(t)); },
            _ if i >= SETS => if ((i - SETS) as usize) < self.profile_view.sets.len() { self.trophy_list_open((i - SETS) as usize, None) },
            _ if i >= CAPS => if let Some(p) = self.profile_view.captures.get((i - CAPS) as usize).cloned() { self.open_gallery_at(Some(&p)); },
            _ if i >= GAMES => if let Some(&l) = self.profile_view.games.get((i - GAMES) as usize) {
                let t = Target { game: self.locals[l].cat, local: Some(l) };
                if self.session_for_local(l).is_some() { self.run_action("resume", t); } else { self.run_action("play", t); }
            },
            _ => {}
        }
    }

    /// An edit row pressed (`None`) or stepped Left/Right: as on Settings' own row.
    fn profile_edit(&mut self, row: usize, dir: Option<i32>) {
        let Some(id) = self.profile_view.rows.get(row).copied() else { return };
        let Some(k) = self.settings_ids.iter().position(|s| *s == id) else { return };
        match dir {
            Some(d) => self.settings_change(k, d),
            None => self.settings_activate(k),
        }
        // Remove this user went on to who's playing; the avatar's or the name's page opened over this.
        if self.overlay == Overlay::Profile { self.profile_page_push(); }
    }

    fn profile_edit_close(&mut self) {
        audio::play(Sound::Back);
        self.profile_view.edit = false;
        self.profile_page_push();
        self.set_focus(Z_PROFILE_PAGE, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: i32, grade: char, name: &str, hidden: bool, when: u64) -> Trophy {
        Trophy { id, grade, hidden, earned: when > 0, when, name: name.into(), detail: String::new() }
    }

    fn set() -> TrophySet {
        TrophySet { trophies: vec![t(0, 'P', "Zenith", false, 0), t(1, 'B', "First", false, 10), t(2, 'G', "Abyss", true, 0), t(3, 'S', "Deep", true, 20), t(4, 'B', "Again", false, 0)], ..Default::default() }
    }

    #[test]
    fn trophies_sort_by_when_by_grade_and_by_name() {
        assert_eq!(list_order(&set(), TrophySort::Recent), [3, 1, 0, 2, 4]);
        assert_eq!(list_order(&set(), TrophySort::Grade), [0, 2, 3, 1, 4]);
    }

    #[test]
    fn a_hidden_trophys_place_by_name_doesnt_give_it_away() {
        // "Abyss" would come first; earned "Deep" isn't a secret any more.
        assert_eq!(list_order(&set(), TrophySort::Name), [4, 3, 1, 0, 2]);
    }

    #[test]
    fn the_latest_trophies_come_from_every_game_newest_first() {
        let other = TrophySet { trophies: vec![t(0, 'B', "Other", false, 15), t(1, 'B', "Not yet", false, 0)], ..Default::default() };
        assert_eq!(latest_of(&[set(), other], 8), [(0, 3), (1, 0), (0, 1)]);
        assert_eq!(latest_of(&[set()], 1), [(0, 3)]);
    }

    #[test]
    fn a_grid_moves_within_its_rows_and_down_onto_a_short_last_one() {
        // 7 to a row, 10 things.
        let go = |i, a| grid_move(i, 10, 7, 2, a);
        assert_eq!((go(6, Act::Right), go(7, Act::Left), go(9, Act::Right)), (None, None, None), "a row's ends");
        assert_eq!((go(1, Act::Down), go(5, Act::Down), go(8, Act::Down)), (Some(8), Some(9), None));
        assert_eq!((go(8, Act::Up), go(3, Act::Up)), (Some(1), None), "up from the first row leaves the grid");
        assert_eq!((go(0, Act::PageDown), go(9, Act::PageUp), go(2, Act::PageUp)), (Some(9), Some(2), None));
        assert_eq!((go(4, Act::First), go(4, Act::Last), go(0, Act::First)), (Some(0), Some(9), None));
        assert_eq!(grid_move(0, 0, 7, 2, Act::Right), None);
        assert_eq!(grid_move(3, 5, usize::MAX, 2, Act::Right), Some(4), "one line across");
    }

    #[test]
    fn a_list_pages_and_stops_at_its_ends() {
        let go = |i, a| grid_move(i, 20, 1, 6, a);
        assert_eq!((go(0, Act::PageDown), go(17, Act::PageDown), go(19, Act::PageDown)), (Some(6), Some(19), None));
        assert_eq!((go(4, Act::PageUp), go(0, Act::PageUp), go(3, Act::Left)), (Some(0), None, None));
    }
}

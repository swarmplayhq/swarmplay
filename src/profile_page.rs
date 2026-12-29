//! Your profile, as a console's: a cover across the top (your wallpaper), your avatar large over
//! its edge, your name and what you're doing, your numbers (play time, games played, captures,
//! trophies), then the games you've played, most recent first, with your hours in each, your
//! latest captures and your trophies, a game a row (shadPS4's, src/trophies.rs); a game's row
//! opens its trophy list over the page. Edit profile turns the lower half into the rows to change
//! who you are (avatar, name, colour, look, language); they are Settings' own rows
//! (settings_activate/settings_change), as the setup's are. Opened from the profile card
//! (src/profile_card.rs).

use crate::app::*;
use crate::audio::{self, Sound};
use crate::settings::SId;
use crate::trophies::{self, TrophySet};
use crate::{util, LibTile, MediaTile, ProfStat, TrophyRow, TrophySetRow};
use tr::tr;

/// The buttons under your name; in the page's focus they are 0 and 1, the games from GAMES on,
/// the captures from CAPS, the trophy rows from SETS; a game's trophy list from TROPHIES.
const BUTTONS: usize = 2;
pub const GAMES: i32 = 100;
const CAPS: i32 = 200;
const SETS: i32 = 300;
const TROPHIES: i32 = 1000;
/// How many of the latest captures the page shows (the Media gallery has them all).
const CAPTURES: usize = 12;

/// What Edit profile changes, in order (a row Settings doesn't show right now is left out).
const EDIT: [SId; 7] = [SId::Avatar, SId::Name, SId::AvatarColor, SId::ThemeWallpaper, SId::ThemeAccent, SId::Language, SId::RemoveUser];

#[derive(Default)]
pub struct ProfileView {
    /// Edit profile is open (the rows instead of the games).
    pub edit: bool,
    /// Your games on the page (locals), most recently played first.
    pub games: Vec<usize>,
    /// Their art's keys, to put it in as it arrives.
    pub keys: Vec<String>,
    /// The edit rows' settings, in order.
    pub rows: Vec<SId>,
    /// Your latest captures (paths), newest first; and how many there are in all.
    pub captures: Vec<String>,
    pub capture_count: usize,
    /// Your trophies, a game a set, the latest earned first; the installed game each is of.
    pub sets: Vec<TrophySet>,
    pub set_game: Vec<Option<usize>>,
    /// The set whose trophy list is open, and its trophies in the list's order.
    pub trophy_open: Option<usize>,
    pub trophy_order: Vec<usize>,
}

/// A set's trophies as the list shows them: earned first, the latest on top, then the rest in
/// the game's order.
fn list_order(set: &TrophySet) -> Vec<usize> {
    let mut order: Vec<usize> = (0..set.trophies.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&set.trophies[a], &set.trophies[b]);
        b.earned.cmp(&a.earned).then(if a.earned { b.when.cmp(&a.when) } else { std::cmp::Ordering::Equal }).then(a.id.cmp(&b.id))
    });
    order
}

/// A set's grades as the row counts them: earned platinum, gold, silver, bronze.
fn grades(set: &TrophySet) -> [i32; 4] {
    ['P', 'G', 'S', 'B'].map(|g| set.grade(g).0 as i32)
}

impl App {
    pub fn open_profile_page(&mut self) {
        audio::play(Sound::Select);
        self.profile_view.edit = false;
        self.profile_view.trophy_open = None;
        self.push_overlay(Overlay::Profile, Z_PROFILE_PAGE, 0);
        self.profile_page_push();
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

    /// Captures and trophies read again from disk, then the page to the screen (on opening, back
    /// from what it opened, after an edit or a language change).
    pub fn profile_page_push(&mut self) {
        if self.overlay != Overlay::Profile && !self.stack.iter().any(|s| s.0 == Overlay::Profile) { return; }
        let all = crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()]);
        self.profile_view.capture_count = all.len();
        self.profile_view.captures = all.into_iter().take(CAPTURES).map(|p| p.to_string_lossy().into_owned()).collect();
        let sets = trophies::load(&trophies::user_dir(), crate::i18n::current() == crate::i18n::Lang::PtBr);
        self.profile_view.set_game = sets.iter().map(|s| self.trophy_game(s)).collect();
        self.profile_view.sets = sets;
        if self.profile_view.trophy_open.is_some_and(|i| i >= self.profile_view.sets.len()) { self.profile_view.trophy_open = None; }
        self.profile_render();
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

    /// The page to the screen as it is (again as art comes in).
    fn profile_render(&mut self) {
        self.push_user();
        let games = self.profile_games();
        let mut tiles = Vec::new();
        let mut keys = Vec::new();
        let mut hours = 0.0;
        for &l in &games {
            let (name, platform) = (self.locals[l].name.clone(), self.locals[l].l.platform.label().to_string());
            let pt = self.playtime(&self.locals[l].l);
            hours += pt.total / 3600.0;
            let played = if pt.total >= 3600.0 { tr!("{} h played", (pt.total / 3600.0).floor() as u64) } else { tr!("Under an hour played") };
            let sub = if self.session_for_local(l).is_some() { tr!("Playing now") }
                else if pt.last > 0.0 { format!("{} · {}", played, util::fmt_last_played(pt.last)) }
                else { played };
            let req = self.tile_req(RowItem::Local(l));
            keys.push(req.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&req, crate::images::prio::TILE);
            tiles.push(LibTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), label: name.into(), sub: sub.into(), badge: platform.into(), kind: 0, bar: -1.0, no_art: false });
        }
        let time = if hours >= 1.0 { tr!("{} h", hours.floor() as u64) } else { tr!("{} min", (hours * 60.0).floor() as u64) };
        let mut stats = vec![
            (time, tr!("Play time"), 0),
            (games.len().to_string(), tr!("Games played"), 1),
            (self.profile_view.capture_count.to_string(), tr!("Captures"), 2),
        ];
        let earned: usize = self.profile_view.sets.iter().map(|s| s.earned()).sum();
        if !self.profile_view.sets.is_empty() { stats.push((earned.to_string(), tr!("Trophies"), 3)); }
        // The captures and the trophy sets, their art as it comes.
        let mut caps = Vec::new();
        for path in self.profile_view.captures.clone() {
            let r = crate::present::shot_req(&path, 480);
            keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, crate::images::prio::TILE);
            let video = crate::media::is_video(&path);
            let length = if video { crate::media::length_of(std::path::Path::new(&path)).map(crate::media::fmt_length).unwrap_or_default() } else { String::new() };
            caps.push(MediaTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), video, length: length.into() });
        }
        let mut set_rows = Vec::new();
        for i in 0..self.profile_view.sets.len() {
            let r = self.trophy_art(i);
            keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, crate::images::prio::TILE);
            set_rows.push(self.trophy_set_row(i, img));
        }
        let list = self.trophy_list(&mut keys);
        let status = match self.live.first() { Some(s) => tr!("Playing {}", s.name), None => tr!("Online") };
        // The edit rows, as Settings has them now (a note under one, Remove's "press again", too).
        self.build_settings();
        let rows: Vec<(SId, crate::SettingData)> = EDIT.iter().filter_map(|id| {
            let i = self.settings_ids.iter().position(|s| s == id)?;
            Some((*id, self.settings_rows[i].clone()))
        }).collect();
        let people = self.cfg.lock().unwrap().profiles.len();
        self.profile_view.games = games;
        self.profile_view.keys = keys;
        self.profile_view.rows = rows.iter().map(|(id, _)| *id).collect();
        let ui = self.ui();
        ui.st().set_profile_status(status.into());
        ui.st().set_profile_playing(!self.live.is_empty());
        ui.st().set_prof_edit(self.profile_view.edit);
        ui.st().set_prof_stats(model(stats.into_iter().map(|(v, l, icon)| ProfStat { value: v.into(), label: l.into(), icon }).collect()));
        ui.st().set_prof_buttons(model(vec![tr!("Edit profile").into(), tr!("Switch user").into()]));
        ui.st().set_prof_games(model(tiles));
        ui.st().set_prof_captures(model(caps));
        ui.st().set_prof_sets(model(set_rows));
        ui.st().set_prof_trophy_open(self.profile_view.trophy_open.is_some());
        if let Some((head, rows)) = list {
            ui.st().set_prof_trophy_head(head);
            ui.st().set_prof_trophies(model(rows));
        }
        ui.st().set_prof_rows(model(rows.into_iter().map(|(_, r)| r).collect()));
        ui.st().set_prof_people(tr!("{n} player on this PC" | "{n} players on this PC" % people).into());
    }

    /// A set's row: its art, title, how far along, its grades.
    fn trophy_set_row(&self, i: usize, img: Option<slint::Image>) -> TrophySetRow {
        let set = &self.profile_view.sets[i];
        let title = match self.profile_view.set_game.get(i).copied().flatten() { Some(l) => self.locals[l].name.clone(), None => set.title.clone() };
        let mut line = tr!("{} of {} trophies", set.earned(), set.total());
        if set.last() > 0 { line = format!("{} · {}", line, util::fmt_last_played(set.last() as f64)); }
        let [platinum, gold, silver, bronze] = grades(set);
        TrophySetRow { image: img.clone().unwrap_or_default(), loaded: img.is_some(), title: title.into(), line: line.into(), progress: set.progress(), platinum, gold, silver, bronze }
    }

    /// The open trophy list: its game and its rows (their icons' keys added to `keys`).
    fn trophy_list(&mut self, keys: &mut Vec<String>) -> Option<(TrophySetRow, Vec<TrophyRow>)> {
        let i = self.profile_view.trophy_open?;
        let art = self.trophy_art(i);
        let img = self.get_img(&art, crate::images::prio::TILE);
        let head = self.trophy_set_row(i, img);
        let set = self.profile_view.sets[i].clone();
        self.profile_view.trophy_order = list_order(&set);
        let mut rows = Vec::new();
        for t in self.profile_view.trophy_order.clone() {
            let tr = &set.trophies[t];
            let icon = set.icon(tr.id);
            let r = icon.is_file().then(|| crate::present::req_file(&icon, 160));
            keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, crate::images::prio::TILE);
            // A hidden one says nothing until it's earned, as on the console.
            let secret = tr.hidden && !tr.earned;
            let name = if secret { tr!("Hidden trophy") } else if tr.name.is_empty() { tr!("Trophy {}", tr.id) } else { tr.name.clone() };
            let detail = if secret { tr!("Keep playing to find it") } else { tr.detail.clone() };
            let when = if tr.earned && tr.when > 0 { util::fmt_last_played(tr.when as f64) } else if tr.earned { tr!("Earned") } else { String::new() };
            let grade = match tr.grade { 'P' => 3, 'G' => 2, 'S' => 1, _ => 0 };
            rows.push(TrophyRow { name: name.into(), detail: detail.into(), grade, earned: tr.earned, when: when.into(), icon: img.clone().unwrap_or_default(), loaded: img.is_some() });
        }
        Some((head, rows))
    }

    /// Art for a game, a capture or a trophy came in.
    pub fn profile_image(&mut self, key: &str) {
        if self.overlay == Overlay::Profile && self.images.get(key).is_some() && self.profile_view.keys.iter().any(|k| k == key) { self.profile_render(); }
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
            let n = self.profile_view.trophy_order.len() as i32;
            match a {
                Act::Up if i > TROPHIES => self.move_focus(Z_PROFILE_PAGE, i - 1),
                Act::Down if i - TROPHIES + 1 < n => self.move_focus(Z_PROFILE_PAGE, i + 1),
                Act::Back => self.trophy_list_close(),
                _ => {}
            }
            return;
        }
        // The page's rows, top to bottom: the buttons, then each section that has something.
        let rows = self.profile_rows();
        let row = rows.iter().position(|&(start, n)| i >= start && i < start + n).unwrap_or(0);
        let (start, n) = rows[row];
        let on_games = (GAMES..CAPS).contains(&i);
        match a {
            Act::Left if i > start && start != SETS => self.move_focus(Z_PROFILE_PAGE, i - 1),
            Act::Right if i + 1 < start + n && start != SETS => self.move_focus(Z_PROFILE_PAGE, i + 1),
            Act::Down if start == SETS && i + 1 < start + n => self.move_focus(Z_PROFILE_PAGE, i + 1),
            Act::Up if start == SETS && i > start => self.move_focus(Z_PROFILE_PAGE, i - 1),
            Act::Down if row + 1 < rows.len() => self.move_focus(Z_PROFILE_PAGE, rows[row + 1].0),
            Act::Up if row > 0 => self.move_focus(Z_PROFILE_PAGE, rows[row - 1].0),
            Act::Confirm => self.profile_press(i),
            Act::Options if on_games => if let Some(&l) = self.profile_view.games.get((i - GAMES) as usize) {
                self.open_menu(Target { game: self.locals[l].cat, local: Some(l) });
            },
            Act::Back => self.back_soft(),
            _ => {}
        }
    }

    /// The page's rows that have something, as (first focus index, how many).
    fn profile_rows(&self) -> Vec<(i32, i32)> {
        let v = &self.profile_view;
        [(0, BUTTONS), (GAMES, v.games.len()), (CAPS, v.captures.len()), (SETS, v.sets.len())]
            .into_iter().filter(|r| r.1 > 0).map(|(s, n)| (s, n as i32)).collect()
    }

    fn trophy_list_open(&mut self, set: usize) {
        audio::play(Sound::Select);
        self.profile_view.trophy_open = Some(set);
        self.set_focus(Z_PROFILE_PAGE, TROPHIES);
        self.profile_render();
    }

    fn trophy_list_close(&mut self) {
        let Some(set) = self.profile_view.trophy_open.take() else { return };
        audio::play(Sound::Back);
        self.set_focus(Z_PROFILE_PAGE, SETS + set as i32);
        self.ui().st().set_prof_trophy_open(false);
    }

    /// -1 is the back button; a button or a game: selected, or (already selected) pressed.
    pub fn click_profile_page(&mut self, idx: i32) {
        if idx == -1 {
            return if self.profile_view.trophy_open.is_some() { self.trophy_list_close() }
                else if self.profile_view.edit { self.profile_edit_close() } else { self.back_soft() };
        }
        // A trophy in the open list: only selected (there's nothing to press).
        if self.profile_view.trophy_open.is_some() {
            if idx >= TROPHIES && self.idx != idx { self.move_focus(Z_PROFILE_PAGE, idx); }
            return;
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
            _ if i >= SETS => if ((i - SETS) as usize) < self.profile_view.sets.len() { self.trophy_list_open((i - SETS) as usize) },
            _ if i >= CAPS => if let Some(p) = self.profile_view.captures.get((i - CAPS) as usize).cloned() { self.open_gallery_at(Some(&p)); },
            _ => if let Some(&l) = self.profile_view.games.get((i - GAMES) as usize) {
                let t = Target { game: self.locals[l].cat, local: Some(l) };
                if self.session_for_local(l).is_some() { self.run_action("resume", t); } else { self.run_action("play", t); }
            },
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

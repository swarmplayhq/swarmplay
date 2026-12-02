//! Your profile, as a console's: a cover across the top (your wallpaper), your avatar large over
//! its edge, your name and what you're doing, your numbers (games played, hours, installed here),
//! then the games you've played, most recent first, with your hours in each. Edit profile turns
//! the lower half into the rows to change who you are (avatar, name, colour, look, language);
//! they are Settings' own rows (settings_activate/settings_change), as the setup's are.
//! Opened from the profile card (src/profile_card.rs).

use crate::app::*;
use crate::audio::{self, Sound};
use crate::settings::SId;
use crate::{util, Fact, LibTile};
use tr::tr;

/// The buttons under your name; in the page's focus they are 0 and 1, the games from GAMES on.
const BUTTONS: usize = 2;
pub const GAMES: i32 = 100;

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
}

impl App {
    pub fn open_profile_page(&mut self) {
        audio::play(Sound::Select);
        self.profile_view.edit = false;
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

    /// The page to the screen (again after an edit, a language change or art coming in).
    pub fn profile_page_push(&mut self) {
        if self.overlay != Overlay::Profile && !self.stack.iter().any(|s| s.0 == Overlay::Profile) { return; }
        self.push_user();
        let games = self.profile_games();
        let mut tiles = Vec::new();
        let mut keys = Vec::new();
        let (mut hours, mut times) = (0.0, 0);
        for &l in &games {
            let (name, platform) = (self.locals[l].name.clone(), self.locals[l].l.platform.label().to_string());
            let pt = self.playtime(&self.locals[l].l);
            hours += pt.total / 3600.0;
            times += pt.count;
            let played = if pt.total >= 3600.0 { tr!("{} h played", (pt.total / 3600.0).floor() as u64) } else { tr!("Under an hour played") };
            let sub = if self.session_for_local(l).is_some() { tr!("Playing now") }
                else if pt.last > 0.0 { format!("{} · {}", played, util::fmt_last_played(pt.last)) }
                else { played };
            let req = self.tile_req(RowItem::Local(l));
            keys.push(req.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&req, crate::images::prio::TILE);
            tiles.push(LibTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), label: name.into(), sub: sub.into(), badge: platform.into(), kind: 0, bar: -1.0 });
        }
        let stats = [
            (tr!("Games played"), games.len().to_string()),
            (tr!("Hours played"), (hours.floor() as u64).to_string()),
            (tr!("Times played"), times.to_string()),
            (tr!("Installed here"), self.locals.len().to_string()),
        ];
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
        ui.st().set_prof_stats(model(stats.into_iter().map(|(k, v)| Fact { key: k.into(), value: v.into(), kind: 0 }).collect()));
        ui.st().set_prof_buttons(model(vec![tr!("Edit profile").into(), tr!("Switch user").into()]));
        ui.st().set_prof_games(model(tiles));
        ui.st().set_prof_rows(model(rows.into_iter().map(|(_, r)| r).collect()));
        ui.st().set_prof_people(tr!("{n} player on this PC" | "{n} players on this PC" % people).into());
    }

    /// Art for a game came in.
    pub fn profile_image(&mut self, key: &str) {
        if self.overlay == Overlay::Profile && self.images.get(key).is_some() && self.profile_view.keys.iter().any(|k| k == key) { self.profile_page_push(); }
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
        let n = self.profile_view.games.len() as i32;
        let on_games = i >= GAMES;
        match a {
            Act::Left if !on_games && i > 0 => self.move_focus(Z_PROFILE_PAGE, i - 1),
            Act::Right if !on_games && (i as usize) + 1 < BUTTONS => self.move_focus(Z_PROFILE_PAGE, i + 1),
            Act::Left if on_games && i > GAMES => self.move_focus(Z_PROFILE_PAGE, i - 1),
            Act::Right if on_games && i - GAMES + 1 < n => self.move_focus(Z_PROFILE_PAGE, i + 1),
            Act::Down if !on_games && n > 0 => self.move_focus(Z_PROFILE_PAGE, GAMES),
            Act::Up if on_games => self.move_focus(Z_PROFILE_PAGE, 0),
            Act::Confirm => self.profile_press(i),
            Act::Options if on_games => if let Some(&l) = self.profile_view.games.get((i - GAMES) as usize) {
                self.open_menu(Target { game: self.locals[l].cat, local: Some(l) });
            },
            Act::Back => self.back_soft(),
            _ => {}
        }
    }

    /// -1 is the back button; a button or a game: selected, or (already selected) pressed.
    pub fn click_profile_page(&mut self, idx: i32) {
        if idx == -1 {
            return if self.profile_view.edit { self.profile_edit_close() } else { self.back_soft() };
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

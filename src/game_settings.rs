//! What's kept for one game: its own settings over everyone's, and whether it's hidden.
//!
//! Options → "Game settings" opens a page of its own (`Overlay::GameSettings`): each line is
//! "As in Settings" or this game's value. `Config::for_game` is the one place they're put together;
//! whatever starts or draws a game reads the settings through it. Options → "Hide from Home and Game
//! Library" leaves a game installed and out of sight; Settings → Games → "Hidden games" brings it
//! back (`Overlay::HiddenGames`). Both are kept by the game's key (`App::game_key`).

use crate::app::*;
use crate::audio::{self, Sound};
use crate::config::Config;
use crate::settings::SId;
use crate::{GameRowData, GameSetRow, SettingData};
use tr::tr;

/// What one game has of its own; None: as in Settings.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GameOverrides {
    pub gamescope: Option<bool>,
    pub perf_hud: Option<String>,
    pub framegen: Option<String>,
    pub fps: Option<u32>,
    pub filter: Option<String>,
    pub vrr: Option<bool>,
    pub hdr: Option<bool>,
}

impl GameOverrides {
    /// How many settings are its own.
    pub fn count(&self) -> usize {
        [self.gamescope.is_some(), self.perf_hud.is_some(), self.framegen.is_some(), self.fps.is_some(), self.filter.is_some(), self.vrr.is_some(), self.hdr.is_some()]
            .into_iter().filter(|own| *own).count()
    }
}

impl Config {
    /// The settings as the game `key` has them: its own over everyone's.
    pub fn for_game(&self, key: &str) -> Config {
        let mut c = self.clone();
        let Some(o) = self.per_game.get(key) else { return c };
        if let Some(v) = o.gamescope { c.game_gamescope = v; }
        if let Some(v) = &o.perf_hud { c.perf_hud = v.clone(); }
        if let Some(v) = &o.framegen { c.framegen = v.clone(); }
        if let Some(v) = o.fps { c.game_fps = v; }
        if let Some(v) = &o.filter { c.game_filter = v.clone(); }
        if let Some(v) = o.vrr { c.game_vrr = v; }
        if let Some(v) = o.hdr { c.game_hdr = v; }
        c
    }

    /// Change what `key` has of its own; nothing left of its own is nothing kept.
    pub fn change_game(&mut self, key: &str, f: impl FnOnce(&mut GameOverrides)) {
        let mut o = self.per_game.remove(key).unwrap_or_default();
        f(&mut o);
        if o != GameOverrides::default() { self.per_game.insert(key.to_string(), o); }
    }

    /// The game's folder moved, and its key with it.
    pub fn game_moved(&mut self, from: &str, to: &str) {
        if let Some(o) = self.per_game.remove(from) { self.per_game.insert(to.to_string(), o); }
        for k in self.hidden_games.iter_mut().filter(|k| *k == from) { *k = to.to_string(); }
    }

    fn hide_game(&mut self, key: &str, hide: bool) {
        self.hidden_games.retain(|k| k != key);
        if hide { self.hidden_games.push(key.to_string()); }
    }
}

/// The page's lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line { Gamescope, Fps, Filter, Vrr, Hdr, FrameGen, PerfHud, Clear }

/// One line's value.
#[derive(Clone, Debug, PartialEq)]
enum Val { On(bool), Fps(u32), Word(String) }

impl Line {
    /// The game's own value, if it has one.
    fn own(self, o: &GameOverrides) -> Option<Val> {
        let word = |s: &Option<String>| s.clone().map(Val::Word);
        match self {
            Line::Gamescope => o.gamescope.map(Val::On),
            Line::Fps => o.fps.map(Val::Fps),
            Line::Filter => word(&o.filter),
            Line::Vrr => o.vrr.map(Val::On),
            Line::Hdr => o.hdr.map(Val::On),
            Line::FrameGen => word(&o.framegen),
            Line::PerfHud => word(&o.perf_hud),
            Line::Clear => None,
        }
    }

    fn set(self, o: &mut GameOverrides, v: Option<Val>) {
        let on = match &v { Some(Val::On(b)) => Some(*b), _ => None };
        let word = match &v { Some(Val::Word(w)) => Some(w.clone()), _ => None };
        match self {
            Line::Gamescope => o.gamescope = on,
            Line::Fps => o.fps = match v { Some(Val::Fps(n)) => Some(n), _ => None },
            Line::Filter => o.filter = word,
            Line::Vrr => o.vrr = on,
            Line::Hdr => o.hdr = on,
            Line::FrameGen => o.framegen = word,
            Line::PerfHud => o.perf_hud = word,
            Line::Clear => *o = GameOverrides::default(),
        }
    }

    /// What Settings has.
    fn global(self, c: &Config) -> Val {
        match self {
            Line::Gamescope => Val::On(c.game_gamescope),
            Line::Fps => Val::Fps(c.game_fps),
            Line::Filter => Val::Word(c.game_filter.clone()),
            Line::Vrr => Val::On(c.game_vrr),
            Line::Hdr => Val::On(c.game_hdr),
            Line::FrameGen => Val::Word(c.framegen.clone()),
            Line::PerfHud => Val::Word(c.perf_hud.clone()),
            Line::Clear => Val::On(false),
        }
    }

    fn words(self, v: &Val) -> String {
        match v {
            Val::On(true) => tr!("On"),
            Val::On(false) => tr!("Off"),
            Val::Fps(n) => crate::picture::fps_label(*n),
            Val::Word(w) => match self {
                Line::Filter => crate::picture::filter_label(w),
                Line::FrameGen => crate::framegen::label(w),
                _ => crate::perf_hud::label(w),
            },
        }
    }

    fn label(self) -> String {
        match self {
            Line::Gamescope => tr!("Play in Gamescope"),
            Line::Fps => tr!("Frame rate limit"),
            Line::Filter => tr!("Upscaling"),
            Line::Vrr => tr!("Variable refresh rate (VRR)"),
            Line::Hdr => tr!("HDR"),
            Line::FrameGen => tr!("Frame generation"),
            Line::PerfHud => tr!("Performance overlay"),
            Line::Clear => tr!("Use Settings for everything"),
        }
    }
}

/// `dir` steps from the game's own value (None: as in Settings, the first choice), going round.
fn step(own: Option<Val>, values: &[Val], dir: i32) -> Option<Val> {
    let at = own.and_then(|v| values.iter().position(|x| *x == v)).map_or(0, |i| i as i32 + 1);
    let next = (at + dir).rem_euclid(values.len() as i32 + 1);
    (next > 0).then(|| values[next as usize - 1].clone())
}

/// The game whose page is open, and what's on it.
#[derive(Default)]
pub struct GamePage {
    key: String,
    lines: Vec<Line>,
    /// The hidden games shown, by key, and their art's image keys.
    hidden: Vec<String>,
    art: Vec<String>,
}

impl App {
    /// An installed game that's hidden from Home and the Game Library.
    pub fn is_hidden(&self, l: usize) -> bool {
        self.cfg.lock().unwrap().hidden_games.contains(&self.locals[l].l.id)
    }

    /// The installed games that show on Home and in the Game Library.
    pub fn shown_locals(&self) -> Vec<usize> {
        let cfg = self.cfg.lock().unwrap();
        (0..self.locals.len()).filter(|l| !cfg.hidden_games.contains(&self.locals[*l].l.id)).collect()
    }

    /// The settings as the game being played has them; everyone's when none is.
    pub fn playing_cfg(&self) -> Config {
        let cfg = self.cfg.lock().unwrap();
        match self.live.first() { Some(s) => cfg.for_game(&s.game_id), None => cfg.clone() }
    }

    /// Changed from the panel over a game: the game's own value when it has one, else everyone's.
    pub fn change_playing(&mut self, has: impl Fn(&GameOverrides) -> bool, own: impl FnOnce(&mut GameOverrides), all: impl FnOnce(&mut Config)) {
        let key = self.live.first().map(|s| s.game_id.clone()).unwrap_or_default();
        self.save_cfg(|c| if c.per_game.get(&key).is_some_and(has) { c.change_game(&key, own) } else { all(c) });
        self.play_files();
    }

    // -------------------------------------------------------------- Options

    /// The Options menu's own lines for an installed game.
    pub fn game_settings_items(&self, t: Target) -> Vec<ActionDef> {
        let mk = |id: &'static str, label: String, icon: &'static str| ActionDef { id, label, icon, primary: false, danger: false, round: false };
        let Some(l) = t.local else { return Vec::new() };
        let mut items = Vec::new();
        let own = self.cfg.lock().unwrap().per_game.get(&self.locals[l].l.id).map_or(0, GameOverrides::count);
        if !self.game_lines(&self.locals[l].l.id).is_empty() {
            items.push(mk("game_settings", if own > 0 { tr!("Game settings · {} changed", own) } else { tr!("Game settings") }, "sliders"));
        }
        if self.is_hidden(l) { items.push(mk("game_show", tr!("Show on Home and in Game Library"), "eye")); }
        else { items.push(mk("game_hide", tr!("Hide from Home and Game Library"), "eye-off")); }
        items
    }

    /// One of them pressed. False: not one of these.
    pub fn game_settings_action(&mut self, id: &str, t: Target) -> bool {
        let Some(l) = t.local else { return false };
        match id {
            "game_settings" => self.open_game_settings(l),
            "game_hide" | "game_show" => {
                let (key, name) = (self.locals[l].l.id.clone(), self.locals[l].name.clone());
                self.hide_game(&key, id == "game_hide");
                audio::play(Sound::Select);
                if id == "game_hide" { self.toast(&tr!("{} is hidden", name), &tr!("Bring it back in Settings → Games → Hidden games"), "eye-off", crate::toast::INFO); }
                else { self.toast(&tr!("{} shows again", name), &tr!("On Home and in Game Library"), "eye", crate::toast::DONE); }
            }
            _ => return false,
        }
        true
    }

    fn hide_game(&mut self, key: &str, hide: bool) {
        self.save_cfg(|c| c.hide_game(key, hide));
        self.home_tab_games_changed();
    }

    /// Home, the Library and the Store's cards, after a game was hidden or shown.
    fn home_tab_games_changed(&mut self) {
        self.build_row();
        self.push_all();
        self.lib_games_changed();
    }

    // -------------------------------------------------------------- one game's page

    /// The lines that mean something here: what this PC, this Gamescope and this screen can do.
    fn game_lines(&self, key: &str) -> Vec<Line> {
        let cfg = self.cfg.lock().unwrap();
        let mut v = Vec::new();
        if crate::gamescope::usable() { v.push(Line::Gamescope); }
        if let Some(p) = self.picture_can(&cfg.for_game(key)) {
            if p.caps.limit { v.push(Line::Fps); }
            if p.caps.filters.len() > 1 { v.push(Line::Filter); }
            if p.vrr() { v.push(Line::Vrr); }
            if p.hdr() { v.push(Line::Hdr); }
        }
        if crate::framegen::available() { v.push(Line::FrameGen); }
        if crate::perf_hud::available() { v.push(Line::PerfHud); }
        // Nothing to clear, nothing to press.
        if !v.is_empty() && cfg.per_game.contains_key(key) { v.push(Line::Clear); }
        v
    }

    fn game_line_values(&self, line: Line, cfg: &Config) -> Vec<Val> {
        let words = |all: &[&str]| all.iter().map(|w| Val::Word(w.to_string())).collect();
        match line {
            Line::Gamescope | Line::Vrr | Line::Hdr => vec![Val::On(true), Val::On(false)],
            Line::Fps => self.fps_choices(cfg).into_iter().map(Val::Fps).collect(),
            Line::Filter => crate::gamescope::caps().map(|c| words(&c.filters)).unwrap_or_default(),
            Line::FrameGen => words(&crate::framegen::LEVELS),
            Line::PerfHud => words(&crate::perf_hud::LEVELS),
            Line::Clear => Vec::new(),
        }
    }

    pub fn open_game_settings(&mut self, l: usize) {
        self.game_page.key = self.locals[l].l.id.clone();
        audio::play(Sound::Select);
        self.push_overlay(Overlay::GameSettings, Z_GAME_SETTINGS, 0);
        self.game_page_push();
    }

    pub fn game_page_push(&mut self) {
        let key = self.game_page.key.clone();
        let Some(l) = self.locals.iter().position(|lv| lv.l.id == key) else { return };
        // The same line stays selected as others come and go above it (Gamescope's).
        let before = self.game_page.lines.get(self.idx.max(0) as usize).copied();
        self.game_page.lines = self.game_lines(&key);
        let r = self.tile_req(RowItem::Local(l));
        self.game_page.art = r.iter().map(|r| r.key.clone()).collect();
        let img = self.get_img(&r, crate::images::prio::TILE);
        let (cfg, own) = { let c = self.cfg.lock().unwrap(); (c.clone(), c.per_game.get(&key).cloned().unwrap_or_default()) };
        let eff = cfg.for_game(&key);
        let rows: Vec<GameSetRow> = self.game_page.lines.iter().map(|line| {
            let mine = line.own(&own);
            GameSetRow {
                label: line.label().into(),
                value: match &mine { Some(v) => line.words(v), None => line.words(&line.global(&cfg)) }.into(),
                own: mine.is_some(),
                clear: *line == Line::Clear,
                help: self.game_line_help(*line, &eff).into(),
            }
        }).collect();
        let running = self.session_for_local(l).is_some();
        let n = own.count();
        let ui = self.ui();
        let st = ui.st();
        st.set_gset_name(self.locals[l].name.clone().into());
        st.set_gset_platform(self.locals[l].l.platform.label().into());
        st.set_gset_sub(if n == 0 { tr!("Plays as Settings has it") } else { tr!("{n} setting of its own" | "{n} settings of its own" % n) }.into());
        st.set_gset_note(if running { tr!("Playing now: most changes count from the next time it starts") } else { String::new() }.into());
        st.set_gset_has_art(img.is_some());
        st.set_gset_art(img.unwrap_or_default());
        let count = rows.len() as i32;
        // Set in place: the row being changed isn't made again under the player's thumb.
        let shown = st.get_gset_rows();
        if slint::Model::row_count(&shown) == rows.len() {
            for (i, r) in rows.into_iter().enumerate() { if slint::Model::row_data(&shown, i).as_ref() != Some(&r) { slint::Model::set_row_data(&shown, i, r); } }
        } else { st.set_gset_rows(model(rows)); }
        if self.overlay == Overlay::GameSettings && count > 0 {
            let at = before.and_then(|b| self.game_page.lines.iter().position(|x| *x == b)).map_or(self.idx.clamp(0, count - 1), |i| i as i32);
            if at != self.idx { self.set_focus(Z_GAME_SETTINGS, at); }
        }
    }

    fn game_line_help(&self, line: Line, eff: &Config) -> String {
        match line {
            Line::Gamescope => tr!("Off if this game has trouble starting in it"),
            Line::Fps => crate::picture::fps_help(eff),
            Line::Filter => crate::picture::filter_help(&eff.game_filter),
            Line::Vrr => crate::picture::vrr_help(),
            Line::Hdr => crate::picture::hdr_help(),
            Line::FrameGen => tr!("Makes frames between the game's, up to this many for each"),
            Line::PerfHud => tr!("Simple: the frame rate · Detailed: CPU, GPU and memory"),
            Line::Clear => tr!("Forgets what this game has of its own"),
        }
    }

    fn game_line_change(&mut self, i: usize, dir: i32) {
        let Some(line) = self.game_page.lines.get(i).copied() else { return };
        let key = self.game_page.key.clone();
        if line == Line::Clear {
            self.save_cfg(|c| { c.per_game.remove(&key); });
            audio::play(Sound::Select);
        } else {
            let (cfg, own) = { let c = self.cfg.lock().unwrap(); (c.for_game(&key), c.per_game.get(&key).cloned().unwrap_or_default()) };
            let next = step(line.own(&own), &self.game_line_values(line, &cfg), dir);
            self.save_cfg(|c| c.change_game(&key, |o| line.set(o, next)));
            audio::play(Sound::Move);
        }
        // What can change while it plays does so now.
        if self.live.first().is_some_and(|s| s.game_id == key) { self.play_files(); }
        self.game_page_push();
    }

    pub fn act_game_settings(&mut self, a: Act) {
        let (i, n) = (self.idx.max(0), self.game_page.lines.len() as i32);
        let clear = self.game_page.lines.get(i as usize) == Some(&Line::Clear);
        match a {
            Act::Up if i > 0 => self.move_focus(Z_GAME_SETTINGS, i - 1),
            Act::Down if i + 1 < n => self.move_focus(Z_GAME_SETTINGS, i + 1),
            Act::First => self.move_focus(Z_GAME_SETTINGS, 0),
            Act::Last if n > 0 => self.move_focus(Z_GAME_SETTINGS, n - 1),
            Act::Left if !clear => self.game_line_change(i as usize, -1),
            Act::Right if !clear => self.game_line_change(i as usize, 1),
            Act::Confirm => self.game_line_change(i as usize, 1),
            Act::Back => self.back_soft(),
            _ => {}
        }
    }

    pub fn click_game_settings(&mut self, idx: i32) {
        if idx < 0 { return self.back_soft(); }
        if self.idx == idx { self.game_line_change(idx as usize, 1); } else { self.move_focus(Z_GAME_SETTINGS, idx); }
    }

    // -------------------------------------------------------------- the hidden games

    /// The installed ones: a key whose game is gone (or on a drive that's out) isn't a game to show.
    fn hidden_locals(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.locals.len()).filter(|l| self.is_hidden(*l)).collect();
        v.sort_by_key(|l| self.locals[*l].name.to_lowercase());
        v
    }

    /// The hidden games' row, in Settings → Games → Your games.
    pub fn hidden_rows(&self, cfg: &Config) -> Vec<(SId, SettingData)> {
        let n = self.locals.iter().filter(|l| cfg.hidden_games.contains(&l.l.id)).count();
        if n == 0 { return Vec::new(); }
        let mut r = SettingData { kind: 4, label: tr!("Hidden games").into(), ..Default::default() };
        r.value = tr!("{n} game" | "{n} games" % n).into();
        r.help = tr!("Still installed, only out of Home and Game Library · bring them back here").into();
        vec![(SId::HiddenGames, r)]
    }

    /// A row pressed. False: not one of these.
    pub fn hidden_activate(&mut self, id: SId) -> bool {
        if id != SId::HiddenGames { return false; }
        audio::play(Sound::Select);
        self.push_overlay(Overlay::HiddenGames, Z_HIDDEN_GAMES, 0);
        self.hidden_push();
        true
    }

    pub fn hidden_push(&mut self) {
        let (mut rows, mut keys, mut art) = (Vec::new(), Vec::new(), Vec::new());
        for l in self.hidden_locals() {
            let r = self.tile_req(RowItem::Local(l));
            art.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, crate::images::prio::TILE);
            let lv = &self.locals[l];
            keys.push(lv.l.id.clone());
            rows.push(GameRowData { image: img.clone().unwrap_or_default(), loaded: img.is_some(), label: lv.name.clone().into(), sub: lv.l.platform.label().into(), ..Default::default() });
        }
        (self.game_page.hidden, self.game_page.art) = (keys, art);
        self.ui().st().set_hidden_rows(model(rows));
    }

    fn hidden_show(&mut self, i: usize) {
        let Some(key) = self.game_page.hidden.get(i).cloned() else { return };
        self.hide_game(&key, false);
        audio::play(Sound::Select);
        self.hidden_push();
        let n = self.game_page.hidden.len() as i32;
        if n == 0 { self.back_soft(); } else if self.idx >= n { self.set_focus(Z_HIDDEN_GAMES, n - 1); }
    }

    pub fn act_hidden_games(&mut self, a: Act) {
        let (i, n) = (self.idx.max(0), self.game_page.hidden.len() as i32);
        match a {
            Act::Up if i > 0 => self.move_focus(Z_HIDDEN_GAMES, i - 1),
            Act::Down if i + 1 < n => self.move_focus(Z_HIDDEN_GAMES, i + 1),
            Act::First => self.move_focus(Z_HIDDEN_GAMES, 0),
            Act::Last if n > 0 => self.move_focus(Z_HIDDEN_GAMES, n - 1),
            Act::Confirm => self.hidden_show(i as usize),
            Act::Back => self.back_soft(),
            _ => {}
        }
    }

    pub fn click_hidden_games(&mut self, idx: i32) {
        if idx < 0 { return self.back_soft(); }
        if self.idx == idx { self.hidden_show(idx as usize); } else { self.move_focus(Z_HIDDEN_GAMES, idx); }
    }

    /// Art for one of these pages came in.
    pub fn game_page_image(&mut self, key: &str) {
        if !self.game_page.art.iter().any(|k| k == key) || self.images.get(key).is_none() { return; }
        match self.overlay {
            Overlay::GameSettings => self.game_page_push(),
            Overlay::HiddenGames => self.hidden_push(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        let mut c = Config { perf_hud: "Simple".into(), framegen: "2x".into(), game_fps: 60, ..Default::default() };
        c.change_game("abc", |o| { o.framegen = Some("Off".into()); o.fps = Some(30); o.gamescope = Some(false); });
        c
    }

    #[test]
    fn a_games_own_settings_go_over_everyones_and_the_rest_stay() {
        let c = cfg();
        let g = c.for_game("abc");
        assert_eq!((g.framegen.as_str(), g.game_fps, g.game_gamescope, g.perf_hud.as_str()), ("Off", 30, false, "Simple"));
        let other = c.for_game("other");
        assert_eq!((other.framegen.as_str(), other.game_fps, other.game_gamescope), ("2x", 60, true));
        assert_eq!(c.for_game("").game_fps, 60, "a game SwarmPlay doesn't know");
    }

    #[test]
    fn a_value_that_matches_settings_is_still_the_games_own() {
        let mut c = cfg();
        c.change_game("abc", |o| o.perf_hud = Some("Simple".into()));
        c.perf_hud = "Full".into();
        assert_eq!(c.for_game("abc").perf_hud, "Simple", "Settings changing later doesn't change it");
        assert_eq!(c.per_game["abc"].count(), 4);
    }

    #[test]
    fn nothing_of_its_own_is_nothing_kept() {
        let mut c = cfg();
        c.change_game("abc", |o| Line::Clear.set(o, None));
        c.change_game("never", |_| {});
        assert!(c.per_game.is_empty());
    }

    #[test]
    fn every_line_reads_back_what_it_was_given() {
        for (line, v) in [(Line::Gamescope, Val::On(false)), (Line::Fps, Val::Fps(0)), (Line::Filter, Val::Word("FSR".into())), (Line::Vrr, Val::On(true)),
            (Line::Hdr, Val::On(true)), (Line::FrameGen, Val::Word("3x".into())), (Line::PerfHud, Val::Word("Full".into()))] {
            let mut c = Config::default();
            c.change_game("g", |o| line.set(o, Some(v.clone())));
            assert_eq!((line.own(&c.per_game["g"]), c.per_game["g"].count()), (Some(v.clone()), 1), "{line:?}");
            assert_eq!(line.global(&c.for_game("g")), v, "{line:?} reaches the game");
            c.change_game("g", |o| line.set(o, None));
            assert!(c.per_game.is_empty(), "{line:?}");
        }
    }

    #[test]
    fn a_line_goes_round_through_as_in_settings() {
        let all = [Val::On(true), Val::On(false)];
        assert_eq!(step(None, &all, 1), Some(Val::On(true)));
        assert_eq!(step(Some(Val::On(true)), &all, 1), Some(Val::On(false)));
        assert_eq!(step(Some(Val::On(false)), &all, 1), None);
        assert_eq!(step(None, &all, -1), Some(Val::On(false)));
        assert_eq!(step(Some(Val::Fps(7)), &all, 1), Some(Val::On(true)), "one not offered any more counts as none");
    }

    #[test]
    fn what_is_kept_follows_a_game_that_moves() {
        let mut c = cfg();
        c.hide_game("abc", true);
        c.hide_game("abc", true);
        assert_eq!(c.hidden_games, ["abc"], "once");
        c.game_moved("abc", "def");
        assert_eq!((c.hidden_games.clone(), c.for_game("def").game_fps, c.for_game("abc").game_fps), (vec!["def".to_string()], 30, 60));
        c.hide_game("def", false);
        assert!(c.hidden_games.is_empty());
    }

    #[test]
    fn a_config_from_before_these_loads_and_a_partial_one_too() {
        let old: Config = serde_json::from_str(r#"{"game_gamescope": false}"#).unwrap();
        assert!(!old.game_gamescope && old.per_game.is_empty() && old.hidden_games.is_empty());
        assert_eq!((old.game_fps, old.game_filter.as_str(), old.game_vrr, old.game_hdr), (0, "Linear", false, false));
        let one: Config = serde_json::from_str(r#"{"per_game": {"abc": {"fps": 30, "from_a_newer_one": 1}}}"#).unwrap();
        assert_eq!(one.per_game["abc"], GameOverrides { fps: Some(30), ..Default::default() });
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg()).unwrap()).unwrap();
        assert_eq!(back.per_game, cfg().per_game);
    }
}

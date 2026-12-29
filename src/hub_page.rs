//! What the Game Hub's cards show beyond the catalog (src/present.rs push_hub draws the page):
//! Activity (your trophies in the game, how long you've played, your captures, its files), the
//! trailer's card, and the technical details in groups. What's read from disk is kept a moment:
//! the page is drawn again for every picture that arrives.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::present::{req_file, shot_req, size_label, ImgReq};
use crate::trophies::{self, TrophySet};
use crate::{util, ActivityCard, Fact, FactGroup};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tr::tr;

/// How long what was read from disk is good for (a picture's arrival draws the page again).
const KEEP: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct HubView {
    /// The game this was read for (its key), and when.
    read: Option<(String, Instant)>,
    /// Your captures of it, newest first.
    captures: Vec<PathBuf>,
    /// Your trophies in it.
    trophies: Option<TrophySet>,
}

/// The set of the game: one its npbind.dat names, else the one with its title.
fn set_of<'a>(sets: &'a [TrophySet], ids: &[String], name: &str) -> Option<&'a TrophySet> {
    let name = trophies::plain(name);
    sets.iter().find(|s| ids.contains(&s.np_comm_id)).or_else(|| sets.iter().find(|s| !name.is_empty() && trophies::plain(&s.title) == name))
}

/// The technical details' groups, in the page's two columns: the game and its results, then the
/// release and the copy on this PC. Keys are present.rs's; one it doesn't know isn't lost: it goes
/// with the release.
const GAME: [&str; 10] = ["DEVELOPER", "PUBLISHER", "RELEASE", "MODE", "INTERFACE LANGUAGES", "AUDIO LANGUAGES", "METACRITIC", "STEAM", "TITLE ID", "REGION"];
const TESTS: [&str; 5] = ["YOUR RESULT", "ON LINUX", "ON WINDOWS", "LAST TESTED", "TESTED ON"];
const COPY: [&str; 5] = ["PLAY TIME", "LAST PLAYED", "INSTALLED VERSION", "STARTS WITH", "LOCATION"];

fn group_of(key: &str) -> usize {
    if GAME.contains(&key) { 0 } else if TESTS.contains(&key) { 1 } else if COPY.contains(&key) { 3 } else { 2 }
}

/// The facts by group (game, tests, release, copy), empty ones left out, each group in the order above.
fn grouped(facts: Vec<(&str, String)>) -> [Vec<(&str, String)>; 4] {
    let mut out: [Vec<(&str, String)>; 4] = Default::default();
    for (k, v) in facts.into_iter().filter(|(_, v)| !v.is_empty()) {
        let g = &mut out[group_of(k)];
        // Said twice (the catalog and Steam both name the developer): once is enough.
        if !g.iter().any(|(k2, _)| *k2 == k) { g.push((k, v)); }
    }
    for (g, order) in [(0, &GAME[..]), (1, &TESTS[..]), (3, &COPY[..])] {
        out[g].sort_by_key(|(k, _)| order.iter().position(|o| o == k));
    }
    out
}

/// A detail's name in the interface's language.
pub fn detail_label(key: &str) -> String {
    match key {
        "YOUR RESULT" => tr!("Your result"),
        "ON LINUX" => tr!("On Linux"),
        "ON WINDOWS" => tr!("On Windows"),
        "LAST TESTED" => tr!("Last tested"),
        "TESTED ON" => tr!("Tested on"),
        "PUBLISHER" => tr!("Publisher"),
        "RELEASE" => tr!("Release date"),
        "SIZE" => tr!("Size"),
        "MODE" | "PLAYERS" => tr!("Players"),
        "TITLE ID" => tr!("Title ID"),
        "REGION" => tr!("Region"),
        "UPDATE" => tr!("Update"),
        "SHARING IT (SEEDERS)" => tr!("Sharing it (seeders)"),
        "GETTING IT (LEECHERS)" => tr!("Getting it (leechers)"),
        "COUNTED" => tr!("Counted"),
        "RELEASE VERSION" | "VERSION" => tr!("Version"),
        "DEVELOPER" => tr!("Developer"),
        "FORMAT" => tr!("Format"),
        "CONSOLE FIRMWARE NOTE" => tr!("Console firmware"),
        "INTERFACE LANGUAGES" => tr!("Screen languages"),
        "AUDIO LANGUAGES" => tr!("Voice languages"),
        "SOURCE" => tr!("Source"),
        "PLAY TIME" => tr!("Play time"),
        "LAST PLAYED" => tr!("Last played"),
        "INSTALLED VERSION" => tr!("Installed version"),
        "LOCATION" => tr!("Location"),
        "AVAILABILITY" => tr!("Availability"),
        "DOWNLOAD SIZE" => tr!("Download size"),
        "METACRITIC" => tr!("Metacritic"),
        "STEAM" => tr!("Steam"),
        "STARTS WITH" => tr!("Starts with"),
        key => key.to_string(),
    }
}

/// The details for the page's two columns.
pub fn detail_columns(facts: Vec<(&str, String)>) -> (Vec<FactGroup>, Vec<FactGroup>) {
    let [game, tests, release, copy] = grouped(facts);
    let group = |title: String, items: Vec<(&str, String)>| (!items.is_empty()).then(|| FactGroup {
        title: title.into(),
        items: model(items.into_iter().map(|(k, v)| Fact { key: detail_label(k).into(), value: v.into(), kind: 0 }).collect()),
    });
    ([group(tr!("The game"), game), group(tr!("Test results"), tests)].into_iter().flatten().collect(),
     [group(tr!("This release"), release), group(tr!("On this PC"), copy)].into_iter().flatten().collect())
}

impl App {
    /// Read the shown game's captures and trophies again when next drawn (another page changed them).
    pub fn hub_reread(&mut self) { self.hub_view.read = None; }

    fn hub_read(&mut self, t: Target) {
        let key = self.game_key(t);
        if self.hub_view.read.as_ref().is_some_and(|(k, at)| *k == key && at.elapsed() < KEEP) { return; }
        let name = target_name(self, t);
        self.hub_view.captures = if t.local.is_none() { Vec::new() } else {
            let folder = crate::media::folder_for(&name);
            crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()])
                .into_iter().filter(|p| crate::media::game_of(p).as_deref() == Some(folder.as_str())).collect()
        };
        let sets = trophies::load(&trophies::user_dir(), crate::i18n::current() == crate::i18n::Lang::PtBr);
        let ids = t.local.map(|l| trophies::sets_of_game(&self.locals[l].l.path)).unwrap_or_default();
        self.hub_view.trophies = set_of(&sets, &ids, &name).cloned();
        self.hub_view.read = Some((key, Instant::now()));
    }

    /// The Game Hub's Activity row: your trophies in the game (when it has any), and for an
    /// installed game how long it's been played, your captures of it (the latest behind), its
    /// files (size and where).
    pub fn hub_activity_cards(&mut self, t: Target, keys: &mut HashSet<String>) -> Vec<ActivityCard> {
        self.hub_read(t);
        self.hub_activity.clear();
        self.hub_capture = None;
        let mut cards = Vec::new();
        if let Some(set) = self.hub_view.trophies.clone() {
            let [platinum, gold, silver, bronze] = set.grades();
            let mut card = ActivityCard {
                icon: "trophy".into(), kicker: tr!("Trophies").into(), value: format!("{}%", (set.progress() * 100.0).floor() as i32).into(),
                trophies: true, progress: set.progress(), platinum, gold, silver, bronze, ..Default::default()
            };
            card.sub = match set.latest() {
                Some(t) => {
                    let icon = set.icon(t.id);
                    let r = icon.is_file().then(|| req_file(&icon, 160));
                    if let Some(r) = &r { keys.insert(r.key.clone()); }
                    if let Some(img) = self.get_img(&r, crate::images::prio::DETAIL) { card.image = img; card.has_image = true; }
                    let name = if t.name.is_empty() { tr!("Trophy {}", t.id) } else { t.name.clone() };
                    let when = util::fmt_last_played(t.when as f64);
                    if when.is_empty() { tr!("Latest: {}", name) } else { format!("{} · {}", tr!("Latest: {}", name), when) }
                }
                None => tr!("{n} trophy to earn" | "{n} trophies to earn" % set.total()),
            }.into();
            cards.push(card);
            self.hub_activity.push("trophies");
        }
        let Some(l) = t.local else { return cards };
        let path = self.locals[l].l.path.clone();
        let pt = self.playtime(&self.locals[l].l);
        let (value, sub) = if pt.total >= 60.0 {
            let last = util::fmt_last_played(pt.last);
            let times = tr!("Played {n} time" | "Played {n} times" % pt.count.max(1));
            (util::fmt_duration_words(pt.total), if last.is_empty() { times } else { format!("{times} · {}", tr!("Last played {}", last.to_lowercase())) })
        } else {
            (tr!("Not played yet"), tr!("Your play time shows here"))
        };
        cards.push(ActivityCard { icon: "gamepad".into(), kicker: tr!("Play time").into(), value: value.into(), sub: sub.into(), ..Default::default() });
        self.hub_activity.push("playtime");

        let mine = &self.hub_view.captures;
        let mut card = ActivityCard { icon: "camera".into(), kicker: tr!("Your captures").into(), ..Default::default() };
        if let Some(latest) = mine.first().cloned() {
            card.value = tr!("{n} capture" | "{n} captures" % mine.len()).into();
            card.sub = crate::media::caption(&latest).into();
            let r = shot_req(&latest.to_string_lossy(), 480);
            if let Some(r) = &r { keys.insert(r.key.clone()); }
            if let Some(img) = self.get_img(&r, crate::images::prio::DETAIL) { card.image = img; card.has_image = true; }
            self.hub_capture = Some(latest.to_string_lossy().into_owned());
        } else {
            card.value = tr!("No captures yet").into();
            card.sub = crate::pad_kind::pick(tr!("In the game, Create takes a screenshot or a clip"), tr!("In the game, View takes a screenshot or a clip")).into();
        }
        cards.push(card);
        self.hub_activity.push("captures");

        let size = t.game.and_then(|g| size_label(&self.games[g].g)).unwrap_or_else(|| tr!("Installed"));
        let place = path.parent().map(|p| util::display_path(&p.to_string_lossy())).unwrap_or_default();
        cards.push(ActivityCard { icon: "disk".into(), kicker: tr!("Game files").into(), value: size.into(),
            sub: tr!("In {} · move or delete", place).into(), ..Default::default() });
        self.hub_activity.push("files");
        cards
    }

    /// ✕ on an Activity card: its part (the game's trophies, your play history, the capture, the
    /// installed games).
    pub fn hub_activity_pressed(&mut self) {
        let what = self.hub_activity.get(self.idx.max(0) as usize).copied();
        // Back from there it may have changed (a capture deleted).
        self.hub_reread();
        match what {
            Some("trophies") => if let Some(id) = self.hub_view.trophies.as_ref().map(|s| s.np_comm_id.clone()) { self.open_game_trophies(&id); },
            Some("playtime") => self.open_profile_page(),
            Some("captures") => match self.hub_capture.clone() {
                Some(at) => { self.open_gallery_at(Some(&at)); }
                None => self.open_media(),
            },
            Some("files") => {
                let path = self.hub.and_then(|t| t.local).map(|l| self.locals[l].l.path.clone());
                self.open_games(None, path.as_deref());
            }
            _ => {}
        }
    }

    /// The trailer comes first among the Hub's screenshots (0 or 1 card before them).
    pub fn hub_trailer_cards(&self) -> i32 {
        let has = self.hub.and_then(|t| self.target_info(t)).is_some_and(|i| !i.video.is_empty()) && crate::trailer::available();
        has as i32
    }

    /// The cards in Trailers & screenshots.
    pub fn hub_shot_count(&self) -> i32 { self.hub_shots.len() as i32 + self.hub_trailer_cards() }

    /// The trailer card's picture: the game's wide art (what the page has behind it already).
    pub fn hub_trailer_art(&self, t: Target) -> Option<ImgReq> {
        let info = self.target_info(t)?;
        let url = [&info.hub, &info.bg, &info.master].into_iter().find(|u| !u.is_empty()).cloned().or_else(|| info.shots.first().cloned())?;
        shot_req(&url, 480)
    }

    /// Will it run here: This PC's side of it, as a sentence.
    pub fn hub_pc_line(&self, t: Target) -> Option<String> {
        let platform = self.target_platform(t);
        self.pc_verdict(platform).map(|v| crate::pc_ui::explain(v, platform))
    }

    /// Compatibility's card pressed: what it's based on, in the technical details, opened.
    pub fn hub_open_details(&mut self) {
        audio::play(Sound::Select);
        self.ui().st().set_hub_details_open(true);
        self.set_focus(Z_HUB_DETAILS, 0);
        self.scroll_hub();
    }

    /// L2 and R2 on the Hub: four cards along the screenshots, else a section up or down.
    pub fn hub_page(&mut self, d: i32) {
        if self.zone == Z_SHOTS {
            let to = (self.idx + 4 * d).clamp(0, (self.hub_shot_count() - 1).max(0));
            if to != self.idx {
                self.move_focus(Z_SHOTS, to);
                return self.scroll_shots();
            }
        }
        if self.zone == Z_HUB_DETAILS && d > 0 { self.move_focus(Z_DESC, 0); } else { self.hub_step(d); }
        self.scroll_hub();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(id: &str, title: &str) -> TrophySet { TrophySet { np_comm_id: id.into(), title: title.into(), ..Default::default() } }

    #[test]
    fn a_games_set_is_the_one_its_files_name_then_the_one_with_its_title() {
        let sets = [set("NPWR1", "Astro Bot"), set("NPWR2", "Bloodborne")];
        assert_eq!(set_of(&sets, &["NPWR2".into()], "ASTRO BOT").unwrap().np_comm_id, "NPWR2");
        assert_eq!(set_of(&sets, &[], "ASTRO BOT™").unwrap().np_comm_id, "NPWR1");
        assert!(set_of(&sets, &[], "Returnal").is_none());
        assert!(set_of(&[set("NPWR3", "™")], &[], "").is_none(), "no name is nobody's");
    }

    #[test]
    fn details_go_in_their_groups_once_each_and_none_is_lost() {
        let [game, tests, release, copy] = grouped(vec![
            ("LOCATION", "~/Games".into()), ("DEVELOPER", "Team Asobi".into()), ("FORMAT", "7z".into()), ("ON LINUX", "Reaches gameplay".into()),
            ("DEVELOPER", "Asobi".into()), ("PLAY TIME", "5h".into()), ("SOMETHING NEW", "x".into()), ("REGION", String::new()),
        ]);
        assert_eq!(game, [("DEVELOPER", "Team Asobi".to_string())]);
        assert_eq!(tests.len(), 1);
        assert_eq!(release.iter().map(|f| f.0).collect::<Vec<_>>(), ["FORMAT", "SOMETHING NEW"]);
        assert_eq!(copy.iter().map(|f| f.0).collect::<Vec<_>>(), ["PLAY TIME", "LOCATION"], "in the page's order, not the facts'");
    }
}

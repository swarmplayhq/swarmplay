//! The wishlist, as the PS5's: games of the catalog marked to download later (the heart on their
//! Game Hub, or their Options menu), on the Store's third tab with the newest first. A game leaves
//! it by itself once it's installed. Each profile has its own, kept in the settings.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::platform::Platform;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tr::tr;

/// The Store's tab it's on.
pub const TAB: i32 = 2;

/// A game wanted. Its release is known by its topic; if that one leaves the catalog (uploaded
/// again), the game is found by its name and console instead.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Wish {
    pub topic: i64,
    pub name: String,
    pub console: String,
}

/// Where each wish is in the catalog (`games`: topic, name, console), None while it isn't there.
fn find<'a>(wishes: &[Wish], games: impl Iterator<Item = (i64, &'a str, Platform)> + Clone) -> Vec<Option<usize>> {
    if wishes.is_empty() { return Vec::new(); }
    let topics: HashMap<i64, usize> = games.clone().enumerate().map(|(i, (topic, ..))| (topic, i)).collect();
    wishes.iter().map(|w| topics.get(&w.topic).copied().or_else(|| {
        let key = crate::game_groups::art_key(&w.name);
        if key.is_empty() { return None; }
        games.clone().position(|(_, name, console)| console.label() == w.console && crate::game_groups::art_key(name) == key)
    })).collect()
}

impl App {
    fn wish_find(&self) -> Vec<Option<usize>> {
        let wishes = self.cfg.lock().unwrap().wishlist.clone();
        find(&wishes, self.games.iter().map(|g| (g.g.id, g.name.as_str(), g.g.platform)))
    }

    /// Look the wishlist up again: the catalog, the installed games, who's playing or the list
    /// itself changed. Every release of a wanted game for its console counts as wanted.
    pub fn wish_refresh(&mut self) {
        let found = self.wish_find();
        self.wished.clear();
        self.wishes.clear();
        for i in found.into_iter().flatten().rev() {
            // (Two wishes that turned out to be one game: once.)
            if self.wished.contains(&i) { continue; }
            let releases: Vec<usize> = self.platform_releases(i).collect();
            self.wishes.push(releases.iter().copied().max_by_key(|r| self.release_rank(*r)).unwrap_or(i));
            self.wished.extend(releases);
            self.wished.insert(i);
        }
    }

    /// Wanted games that are installed now leave the list.
    pub fn wish_prune(&mut self) {
        let found = self.wish_find();
        let got: Vec<bool> = found.iter().map(|f| f.is_some_and(|i| self.wish_installed(i))).collect();
        if !got.contains(&true) { return; }
        let mut got = got.into_iter();
        self.save_cfg(|c| c.wishlist.retain(|_| !got.next().unwrap_or(false)));
    }

    fn wish_installed(&self, game: usize) -> bool {
        self.games[game].local.is_some() || self.platform_releases(game).any(|r| self.games[r].local.is_some())
    }

    /// The heart on a card: one of its releases, on any console, is wanted.
    pub fn card_wished(&self, game: usize) -> bool {
        !self.wished.is_empty() && (self.wished.contains(&game) || self.groups.releases(game).iter().any(|r| self.wished.contains(r)))
    }

    /// The heart's button: a game that isn't installed goes on the list, or leaves it.
    pub fn wish_action(&self, t: Target) -> Option<ActionDef> {
        let g = t.game.filter(|g| t.local.is_none() && !self.wish_installed(*g))?;
        let (label, icon) = if self.wished.contains(&g) { (tr!("Remove from wishlist"), "heart") } else { (tr!("Add to wishlist"), "heart-outline") };
        Some(ActionDef { id: "wish", label, icon, primary: false, danger: false, round: true })
    }

    pub fn wish_toggle(&mut self, t: Target) {
        let Some(g) = t.game else { return };
        let on = !self.wished.contains(&g);
        let releases: Vec<usize> = self.platform_releases(g).chain([g]).collect();
        let mut found = self.wish_find().into_iter();
        let game = &self.games[g];
        let wish = Wish { topic: game.g.id, name: game.name.clone(), console: game.g.platform.label().to_string() };
        self.save_cfg(|c| {
            c.wishlist.retain(|_| !found.next().flatten().is_some_and(|i| releases.contains(&i)));
            if on { c.wishlist.push(wish); }
        });
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        // On the wishlist itself its card goes, and the next one takes the highlight.
        let anchor = self.catalog_anchor();
        self.wish_refresh();
        if self.store_tab == TAB { self.apply_filter(); }
        if self.view == 1 {
            self.push_grid();
            self.keep_grid_focus(&anchor);
            if self.store_tab == 0 { self.push_discover(); }
        }
        if self.overlay == Overlay::Hub {
            let key = self.game_key(t);
            self.note_game_brief(&key, &if on { tr!("Saved to your wishlist: it's in the Store, beside Browse.") } else { tr!("Removed from your wishlist.") }, false);
            self.push_hub();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wish(topic: i64, name: &str, console: Platform) -> Wish {
        Wish { topic, name: name.into(), console: console.label().into() }
    }

    #[test]
    fn a_wanted_game_is_found_by_its_topic_and_by_name_once_that_is_gone() {
        let games = [(10, "Hades", Platform::Pc), (11, "Hades", Platform::Ps5), (12, "Bloodborne: Game of the Year", Platform::Ps4)];
        let at = |w: Wish| find(&[w], games.iter().copied())[0];
        assert_eq!(at(wish(11, "Hades", Platform::Ps5)), Some(1));
        assert_eq!(at(wish(99, "Hades", Platform::Ps5)), Some(1), "uploaded again: the same console's");
        assert_eq!(at(wish(99, "Bloodborne", Platform::Ps4)), Some(2), "another edition of it");
        assert_eq!(at(wish(99, "Hades", Platform::Ps4)), None, "not on that console");
        assert_eq!(at(wish(99, "", Platform::Pc)), None);
    }

    #[test]
    fn wishes_keep_their_places_when_one_is_not_in_the_catalog() {
        let games = [(1, "A Game", Platform::Pc), (2, "Other", Platform::Pc)];
        let list = [wish(2, "Other", Platform::Pc), wish(7, "Gone", Platform::Pc), wish(1, "A Game", Platform::Pc)];
        assert_eq!(find(&list, games.iter().copied()), [Some(1), None, Some(0)]);
        assert!(find(&[], games.iter().copied()).is_empty());
    }
}

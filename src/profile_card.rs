//! The profile card, as a console's: pressing your avatar at the top opens who's playing (the
//! picture, the name, a game running or not, games and hours played) and where to go from there:
//! your profile page (src/profile_page.rs), switching user, the Media gallery, Power. The Control Center stays on Guide (F1).

use crate::app::*;
use crate::audio::{self, Sound};
use tr::tr;

/// The card's lines, in order.
const ITEMS: [&str; 4] = ["profile", "switch", "gallery", "power"];

impl App {
    pub fn open_profile_card(&mut self) {
        audio::play(Sound::Open);
        let playing = self.live.first().map(|s| s.name.clone());
        // Theirs: the games they've played and their hours (someone new starts at none).
        let mine: Vec<_> = self.locals.iter().map(|l| self.playtime(&l.l)).filter(|pt| pt.count > 0 || pt.total > 0.0).collect();
        let hours: f64 = mine.iter().map(|pt| pt.total).sum::<f64>() / 3600.0;
        let games = mine.len();
        let status = match playing { Some(name) => tr!("Playing {}", name), None => tr!("Online") };
        let played = if hours >= 1.0 { tr!("{} h played", hours.floor() as u64) } else { tr!("Under an hour played") };
        let mut stats = format!("{} · {}", tr!("{n} game played" | "{n} games played" % games), played);
        let trophies: usize = crate::trophies::load(&crate::trophies::user_dir(), false).iter().map(|s| s.earned()).sum();
        if trophies > 0 { stats = format!("{stats} · {}", tr!("{n} trophy" | "{n} trophies" % trophies)); }
        let labels = [tr!("Profile"), tr!("Switch user"), tr!("Media gallery"), tr!("Power")];
        let ui = self.ui();
        ui.st().set_profile_status(status.into());
        ui.st().set_profile_playing(!self.live.is_empty());
        ui.st().set_profile_stats(stats.into());
        ui.st().set_profile_items(model(labels.into_iter().map(slint::SharedString::from).collect()));
        self.push_overlay(Overlay::ProfileCard, Z_PROFILE_CARD, 0);
    }

    pub fn act_profile_card(&mut self, a: Act) {
        let i = self.idx.max(0);
        match a {
            Act::Up if i > 0 => self.move_focus(Z_PROFILE_CARD, i - 1),
            Act::Down if (i as usize) + 1 < ITEMS.len() => self.move_focus(Z_PROFILE_CARD, i + 1),
            Act::Confirm => self.profile_choose(i as usize),
            Act::Back | Act::Options => self.back_soft(),
            _ => {}
        }
    }

    pub fn click_profile_card(&mut self, idx: i32) {
        if idx < 0 { return self.back_soft(); }
        if self.idx == idx { self.profile_choose(idx as usize); } else { self.move_focus(Z_PROFILE_CARD, idx); }
    }

    fn profile_choose(&mut self, i: usize) {
        let Some(item) = ITEMS.get(i).copied() else { return };
        // The card goes, then what was chosen on it.
        self.leave_for(move |app| match item {
            "profile" => app.open_profile_page(),
            "switch" => app.switch_user(),
            "gallery" => app.open_media(),
            _ => app.open_power_menu(),
        });
    }
}

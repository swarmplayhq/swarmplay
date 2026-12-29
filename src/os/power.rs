//! Restart and shut down (the Power menu, SwarmPlayOS's Settings → SYSTEM and its "Restart to
//! update" row), and restarting SwarmPlay itself into a new version, asked first: a
//! controller's ✕ is pressed by habit, and turning the TV's PC off by mistake isn't something
//! to undo with ○. The card opens on Cancel; once confirmed it shows what's happening and takes
//! no more input until the PC goes. Rest mode goes at once, as a console's, a running game kept
//! as it was. For turning off or restarting, a game SwarmPlay started is closed first (its
//! progress saved), then the PC goes; on a desktop as on
//! SwarmPlayOS, through systemd (os/system.rs `power`). If the PC doesn't go, a notification says
//! why.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::system;
use crate::settings::SId;
use tr::tr;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    Restart,
    ShutDown,
    /// Rest mode: the PC sleeps.
    Rest,
    /// Restart into the downloaded system update.
    Update,
    /// Not the PC's: delete installed games (src/games.rs, what `games_view.doomed` holds). The
    /// same card asks, on Cancel first.
    Delete,
    /// Delete captures (src/media.rs, what `media_view.doomed` holds): the same.
    DeleteMedia,
    /// Not the PC's either: SwarmPlay closes and opens again (into the update it installed). The
    /// card says what stops meanwhile.
    App,
    /// Install a repack (src/repack_ui.rs): a button per drive (`power_choices`), then Cancel. It
    /// opens on the first drive: nothing is lost by pressing it.
    Repack,
    /// The settings as they came (src/about.rs), then SwarmPlay again: what stays is said first.
    Reset,
    /// Close the running game (src/flow.rs `stop_ask`, what `PowerAsk.game` holds), from anywhere.
    CloseGame,
    /// Leaving a network or turning Bluetooth off, when someone would be cut off (os/system_ui.rs says
    /// what `sys.ask` holds, and does it).
    Net,
}

/// The Settings row that asks for it.
fn power_row(what: Power) -> SId {
    match what {
        Power::Restart | Power::Rest => SId::Restart,
        Power::ShutDown => SId::ShutDown,
        Power::Update => SId::SystemUpdate,
        Power::Delete | Power::DeleteMedia => SId::Rescan,
        Power::App => SId::AppUpdate,
        Power::Repack | Power::CloseGame => SId::Rescan,
        Power::Reset => SId::ResetSettings,
        Power::Net => SId::Internet,
    }
}

#[derive(Default)]
pub struct PowerAsk {
    pub what: Option<Power>,
    /// The version the update brings (Power::Update, Power::App).
    pub next: String,
    /// 0: restart / shut down, 1: Cancel.
    pub sel: usize,
    /// Confirmed: waiting for the PC to restart or shut down.
    pub busy: bool,
    /// The game to close (Power::CloseGame): its process and name.
    pub game: Option<(u32, String)>,
}

/// Where Cancel is: last, after the one button (two buttons), or after every drive (a repack).
fn cancel_at(app: &App) -> usize {
    if app.power.what == Some(Power::Repack) { app.power_choices.len() } else { 1 }
}

impl App {
    /// Ask before restarting or shutting down. A game that's running is closed first, so its
    /// progress is saved (the card says so); SwarmPlay restarting or the system updating wait for
    /// it to be closed.
    pub fn power_ask(&mut self, what: Power) {
        if matches!(what, Power::Update | Power::App | Power::Reset) && !self.live.is_empty() {
            return self.note_setting(power_row(what), &tr!("A game is running: close it first, so its progress is saved"), 2);
        }
        // Rest mode at once, as a console's, a game and all: suspending keeps it where it was, and
        // it carries on when the PC wakes (nothing is closed for it).
        if what == Power::Rest {
            audio::play(Sound::Rest);
            self.power = PowerAsk { what: Some(what), ..Default::default() };
            return self.power_go(what);
        }
        // A card asking first: Repack's is a choice, the others a question.
        audio::play(if what == Power::Repack { Sound::Open } else { Sound::Warning });
        let next = if what == Power::App { self.upd.installed.clone() } else { self.sys.update.as_ref().and_then(|u| u.staged.clone()) }.unwrap_or_default();
        self.power = PowerAsk { what: Some(what), next, ..Default::default() };
        self.power.sel = if what == Power::Repack { 0 } else { cancel_at(self) };
        self.push_overlay(Overlay::Power, Z_POWER, 0);
        self.power_push();
    }

    /// Asked already, over the game (src/overlay_ui.rs): it happens now, as from the card's button.
    pub fn power_now(&mut self, what: Power) {
        self.power = PowerAsk { what: Some(what), ..Default::default() };
        self.push_overlay(Overlay::Power, Z_POWER, 0);
        self.power_choose(0);
    }

    pub fn act_power(&mut self, a: Act) {
        if self.power.busy {
            return;
        }
        match a {
            Act::Left | Act::Up if self.power.sel > 0 => self.power.sel -= 1,
            Act::Right | Act::Down if self.power.sel < cancel_at(self) => self.power.sel += 1,
            Act::Confirm => return self.power_choose(self.power.sel),
            Act::Back => { self.power_install = None; return self.back_soft() }
            _ => return,
        }
        audio::play(Sound::Move);
        self.power_push();
    }

    /// A button clicked with the mouse (negative: the backdrop, which cancels).
    pub fn click_power(&mut self, idx: i32) {
        if self.power.busy {
            return;
        }
        if idx < 0 {
            return self.back_soft();
        }
        self.power.sel = (idx as usize).min(cancel_at(self));
        self.power_choose(self.power.sel);
    }

    fn power_choose(&mut self, sel: usize) {
        let Some(what) = self.power.what else { return self.back_soft() };
        if sel == cancel_at(self) {
            self.power_install = None;
            return self.back_soft();
        }
        if what == Power::Repack {
            let base = self.power_choices.get(sel).map(|(p, _)| p.clone());
            return self.leave_for(move |app| if let Some(base) = base { app.repack_start(base); });
        }
        if what == Power::Delete { return self.leave_for(|app| app.delete_games()); }
        if what == Power::CloseGame {
            let game = self.power.game.take();
            return self.leave_for(move |app| if let Some((pid, _)) = game { app.stop_session(pid); });
        }
        if what == Power::DeleteMedia { return self.leave_for(|app| app.media_delete()); }
        if what == Power::Net { return self.leave_for(|app| app.sys_ask_go()); }
        if what == Power::Reset && !self.settings_reset() {
            return self.back();
        }
        let app_only = matches!(what, Power::App | Power::Reset);
        audio::play(if app_only { Sound::Select } else { Sound::PowerOff });
        self.power.busy = true;
        self.power_push();
        if !app_only && !self.live.is_empty() {
            self.stop_game(None);
            return self.power_after_game(what, 0);
        }
        if app_only {
            // A moment for "Restarting…" to show: stopping the downloads holds the window up.
            return slint::Timer::single_shot(std::time::Duration::from_millis(120), || with_app(|app| {
                app.app_restart();
                // Still here: it couldn't start the new one (app_restart said why).
                app.power.busy = false;
                if app.overlay == Overlay::Power { app.back_soft(); }
            }));
        }
        self.power_go(what);
    }

    /// The game was asked to close (sessions.rs saves it on the way): the PC goes once it has,
    /// or, if it hasn't after 20 s, the screen comes back with why.
    fn power_after_game(&mut self, what: Power, tries: u32) {
        slint::Timer::single_shot(std::time::Duration::from_millis(500), move || with_app(move |app| {
            if !app.power.busy { return; }
            if app.live.is_empty() { return app.power_go(what); }
            if tries >= 40 { return app.power_failed(what, &tr!("The game didn't close. Close it, then try again.")); }
            app.power_after_game(what, tries + 1);
        }));
    }

    /// Restart, turn off or rest now (systemd, in the background: it can take a moment).
    fn power_go(&mut self, what: Power) {
        let pc = match what {
            Power::ShutDown => system::PcPower::Off,
            Power::Rest => system::PcPower::Rest,
            _ => system::PcPower::Restart,
        };
        crate::log!("power: {pc:?}");
        std::thread::spawn(move || {
            // The sound first: asleep at once, the PC would play its end on waking.
            if what == Power::Rest { std::thread::sleep(audio::REST_LEAD); }
            let result = system::power(pc);
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| match result {
                Err(e) => app.power_failed(what, &e),
                // Rest mode: asleep in a moment, and back here as it was when woken.
                Ok(()) if what == Power::Rest => {
                    app.power.busy = false;
                    if app.overlay == Overlay::Power { app.back_soft(); }
                }
                // The session ends within moments. If the PC is still here long after, something
                // held it up: give the screen back rather than leave it waiting forever.
                Ok(()) => slint::Timer::single_shot(std::time::Duration::from_secs(30), move || with_app(move |app| {
                    if app.power.busy {
                        app.power_failed(what, &tr!("It didn't happen. Try again in a moment."));
                    }
                })),
            }));
        });
    }

    /// It didn't happen: the screen back, and a notification saying why (on SwarmPlayOS, on the
    /// Settings row that asked too).
    fn power_failed(&mut self, what: Power, why: &str) {
        crate::log!("power: {what:?} failed: {why}");
        self.power.busy = false;
        if self.overlay == Overlay::Power {
            self.back_soft();
        }
        let title = match what {
            Power::ShutDown => tr!("Couldn't shut down"),
            Power::Rest => tr!("Couldn't enter rest mode"),
            _ => tr!("Couldn't restart"),
        };
        if matches!(what, Power::Restart | Power::ShutDown | Power::Update) && system::on_os() {
            self.note_setting(power_row(what), &format!("{title}: {why}"), 2);
        }
        self.toast(&title, why, "power", crate::toast::FAILED);
    }

    /// What restarting SwarmPlay does to what's going on: downloads pause and go on by themselves
    /// after (update.rs passes them to the new one), an installation stops and has to begin again.
    fn app_restart_words(&self) -> String {
        let downloads = self.downloads.snapshot().iter().filter(|j| j.state.active()).count();
        let installing = self.installer.snapshot().iter().any(|r| r.state.active());
        restart_words(&self.power.next, downloads, installing)
    }

    pub fn power_push(&self) {
        let ui = self.ui();
        let p = &self.power;
        let delete = (p.what == Some(Power::Delete)).then(|| self.delete_words());
        let pc = p.what.and_then(|w| pc_words(w, p.busy, system::on_os(), !self.live.is_empty()));
        let (title, text, yes) = if let Some(words) = pc { words } else { match (p.what, p.busy) {
            (Some(Power::Delete), _) => { let (t, x) = delete.unwrap_or_default(); (t, x, tr!("Delete")) }
            (Some(Power::Net), _) => self.sys_ask_words(),
            (Some(Power::DeleteMedia), _) => { let (t, x) = self.media_delete_words(); (t, x, tr!("Delete")) }
            (Some(Power::Repack), _) => { let (t, x) = self.repack_card_words(); (t, x, String::new()) }
            (Some(Power::CloseGame), _) => (tr!("Close {}?", p.game.as_ref().map_or("", |g| &g.1)), tr!("Progress you haven't saved will be lost."), tr!("Close game")),
            (Some(Power::App), false) => (tr!("Restart SwarmPlay?"), self.app_restart_words(), tr!("Restart")),
            (Some(Power::Reset), false) => (tr!("Reset settings?"),
                tr!("Every setting goes back to how it came, and SwarmPlay starts again. Your games, downloads, saves and users stay, with your folders, VPN and remote play."), tr!("Reset")),
            (Some(Power::App | Power::Reset), true) => (tr!("Restarting SwarmPlay…"), tr!("It's back in a moment."), String::new()),
            (Some(Power::ShutDown), true) => (tr!("Shutting down…"), tr!("See you soon."), String::new()),
            (Some(Power::Update), false) => (tr!("Restart and update?"),
                tr!("SwarmPlayOS {} is downloaded. The PC restarts into it and comes back here.", p.next), tr!("Restart and update")),
            (_, false) => (tr!("Restart now?"), tr!("The PC restarts and comes back here."), tr!("Restart")),
            (_, true) => (tr!("Restarting…"), tr!("The PC comes back here in a moment."), String::new()),
        } };
        ui.st().set_power_title(title.into());
        ui.st().set_power_text(text.into());
        let buttons: Vec<slint::SharedString> = if p.what == Some(Power::Repack) {
            self.power_choices.iter().map(|(_, words)| words.into()).chain(std::iter::once(tr!("Cancel").into())).collect()
        } else { vec![yes.into(), tr!("Cancel").into()] };
        ui.st().set_power_buttons(std::rc::Rc::new(slint::VecModel::from(buttons)).into());
        ui.st().set_power_stack(p.what == Some(Power::Repack));
        let installing = p.what == Some(Power::App) && self.installer.snapshot().iter().any(|r| r.state.active());
        ui.st().set_power_danger(matches!(p.what, Some(Power::ShutDown | Power::Delete | Power::DeleteMedia | Power::CloseGame | Power::Reset)) || installing);
        ui.st().set_power_icon(match p.what { Some(Power::Delete | Power::DeleteMedia) => "trash", Some(Power::CloseGame) => "close", Some(Power::App | Power::Reset) => "retry", Some(Power::Repack) => "download",
            Some(Power::Net) => if self.sys.ask == Some(crate::os::system_ui::NetAsk::BluetoothOff) { "bluetooth" } else { "wifi" }, _ => "" }.into());
        ui.st().set_power_sel(p.sel as i32);
        ui.st().set_power_busy(p.busy);
    }
}

/// A desktop's restart and turn off, and rest mode anywhere: the card's title, words and button.
/// None: the card's other words (SwarmPlayOS's restart and shut down, the others).
pub(crate) fn pc_words(what: Power, busy: bool, on_os: bool, game: bool) -> Option<(String, String, String)> {
    let first = if game && !busy { format!(" {}", tr!("The game closes first, so its progress is saved.")) } else { String::new() };
    Some(match (what, busy) {
        (Power::Rest, false) => (tr!("Enter rest mode?"), tr!("The PC sleeps. Its power button wakes it.") + &first, tr!("Enter rest mode")),
        (Power::Rest, true) => (tr!("Entering rest mode…"), tr!("See you soon."), String::new()),
        (Power::ShutDown, false) if !on_os => (tr!("Turn off the PC?"), tr!("Every app closes and the PC turns off.") + &first, tr!("Turn off")),
        (Power::ShutDown, true) if !on_os => (tr!("Turning off…"), tr!("See you soon."), String::new()),
        (Power::Restart, false) if !on_os => (tr!("Restart the PC?"), tr!("Every app closes and the PC starts again.") + &first, tr!("Restart")),
        (Power::Restart, true) if !on_os => (tr!("Restarting…"), tr!("The PC starts again in a moment."), String::new()),
        // SwarmPlayOS's own words, with the game's note.
        (Power::ShutDown, false) => (tr!("Shut down now?"), tr!("The PC turns off. Its power button turns it on again.") + &first, tr!("Shut down")),
        (Power::Restart, false) => (tr!("Restart now?"), tr!("The PC restarts and comes back here.") + &first, tr!("Restart")),
        _ => return None,
    })
}

fn restart_words(version: &str, downloads: usize, installing: bool) -> String {
    let mut words = vec![if version.is_empty() { tr!("SwarmPlay closes and opens again in a moment.") }
        else { tr!("SwarmPlay {} is installed: it closes and opens again in the new version.", version) }];
    if downloads > 0 {
        words.push(tr!("{n} download pauses and picks up again by itself after." | "{n} downloads pause and pick up again by themselves after." % downloads));
    }
    if installing { words.push(tr!("The game being installed stops and has to install again from the start.")); }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_turns_the_pc_off_in_its_own_words_and_says_a_game_closes_first() {
        let (title, text, yes) = pc_words(Power::ShutDown, false, false, false).unwrap();
        assert_eq!((title.as_str(), yes.as_str()), ("Turn off the PC?", "Turn off"));
        assert!(!text.contains("game"));
        assert!(pc_words(Power::Restart, false, false, true).unwrap().1.ends_with("The game closes first, so its progress is saved."));
        assert_eq!(pc_words(Power::Rest, false, true, false).unwrap().2, "Enter rest mode", "rest mode on SwarmPlayOS too");
        assert_eq!(pc_words(Power::ShutDown, false, true, false).unwrap().0, "Shut down now?", "SwarmPlayOS keeps its words");
        assert!(pc_words(Power::Restart, true, true, false).is_none(), "SwarmPlayOS's restarting card as before");
        assert!(pc_words(Power::App, false, false, true).is_none() && pc_words(Power::Delete, false, false, false).is_none());
    }

    #[test]
    fn restarting_says_what_stops() {
        assert!(restart_words("1.35.0", 0, false).contains("1.35.0"));
        assert!(!restart_words("", 0, false).contains("download"));
        assert!(restart_words("1.35.0", 2, false).contains("2 downloads pause"));
        assert!(restart_words("1.35.0", 1, true).contains("1 download pauses") && restart_words("", 0, true).contains("install again"));
    }
}

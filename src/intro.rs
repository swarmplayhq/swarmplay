//! The start-up animation, as a console's power-on: black, SwarmPlay's dot logo coming together
//! with a chime, the swarm dissolving, then the start screen's light, words and profiles coming in
//! one after another (ui/intro.slint, the boot screen in ui/app.slint). It plays once per start of
//! the launcher, over whatever comes first (the start screen, the setup, SwarmPlayOS's welcome), and
//! the catalog and pictures load behind it meanwhile. Any button skips the logo.
//! It takes after the controller in hand (src/pad_kind.rs): a green light and a ring of dots with an
//! Xbox one, blue-white waves with a PlayStation one, the logo alone with neither.
//! `SWARMPLAY_NO_INTRO=1` leaves it out, and so does Reduce motion. The Home's own entrance after the start screen is here too.

use crate::app::*;
use crate::audio::{self, Sound};
use std::time::{Duration, Instant};

/// When the swarm starts leaving: a skip jumps here (ui: `skip-intro`).
const LEAVING: Duration = Duration::from_millis(2300);
/// The logo is gone and the start screen is coming in: buttons work on it from here.
const LOGO_GONE: Duration = Duration::from_millis(3000);
/// Every part of the start screen has come in (ui: the last ramp ends at 4.8 s).
const DONE: Duration = Duration::from_millis(5000);

#[derive(Default)]
pub struct Intro {
    /// Playing (black from the first frame).
    pub on: bool,
    /// When its clock started, moved back by a skip; None while the window is still coming up.
    pub at: Option<Instant>,
    /// Whose opening it is (ui `Pads.family`); fixed once the first dot shows.
    kind: i32,
}

impl Intro {
    fn elapsed(&self) -> Duration {
        self.at.map_or(Duration::ZERO, |at| at.elapsed())
    }

    fn chime(&self) -> Sound {
        if self.kind == 2 { Sound::BootOrb } else { Sound::Boot }
    }

    /// The logo is still on screen: a button skips it rather than reaching what's underneath.
    pub fn covering(&self) -> bool {
        self.on && self.elapsed() < LOGO_GONE
    }
}

impl App {
    /// Black at once; the clock starts once the event loop runs, so the window is up and the
    /// logo isn't half-way through when it first shows.
    pub fn intro_begin(&mut self) {
        if std::env::var_os("SWARMPLAY_NO_INTRO").is_some_and(|v| v != "0") || self.cfg.lock().unwrap().reduce_motion {
            return;
        }
        self.intro = Intro { on: true, ..Default::default() };
        self.ui().st().set_intro_on(true);
        self.intro_kind();
        slint::Timer::single_shot(Duration::from_millis(80), || with_app(|app| {
            app.intro.at = Some(Instant::now());
            app.ui().st().invoke_start_intro();
            app.intro_end_later();
        }));
        // The chime as the first dots arrive.
        slint::Timer::single_shot(Duration::from_millis(80 + 300), || with_app(|app| {
            if app.intro.on && app.intro.elapsed() < LEAVING {
                // Black until now: a controller found meanwhile (Windows) still gets its own.
                app.intro_kind();
                audio::play(app.intro.chime());
            }
        }));
    }

    fn intro_kind(&mut self) {
        let ui = self.ui();
        self.intro.kind = slint::ComponentHandle::global::<crate::Pads>(&ui).get_family();
        ui.st().set_intro_kind(self.intro.kind);
    }

    /// A button (or a click) while the logo shows: straight to the swarm leaving.
    pub fn intro_skip(&mut self) {
        let Some(at) = self.intro.at else { return };
        if self.intro.on && at.elapsed() < LEAVING {
            self.intro.at = Instant::now().checked_sub(LEAVING);
            self.ui().st().invoke_skip_intro();
            // Its chime leaves with it.
            audio::fade(self.intro.chime(), 0.5);
        }
    }

    /// Home coming in after the start screen, as a console's: the game's art lights up, the
    /// games slide in from the right, the logo, the buttons and the Hub's cards rise (ui: `hin`).
    pub fn home_in_begin(&mut self) {
        self.ui().st().invoke_start_home_in();
        // Everything has come in by 1.8 s: the clock stops ticking.
        slint::Timer::single_shot(Duration::from_millis(2000), || with_app(|app| app.ui().st().set_home_in_on(false)));
    }

    /// Off once everything has come in: the UI's clock stops ticking then.
    fn intro_end_later(&self) {
        let wait = DONE.saturating_sub(self.intro.elapsed());
        slint::Timer::single_shot(wait, || with_app(|app| {
            if !app.intro.on {
                return;
            }
            // A skip moved the clock on, never back: it's done by now.
            if app.intro.elapsed() < DONE {
                return app.intro_end_later();
            }
            app.intro.on = false;
            app.ui().st().set_intro_on(false);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_skip_the_logo_only_while_it_shows() {
        let mut i = Intro { on: true, ..Default::default() };
        assert!(i.covering(), "black before the clock starts");
        i.at = Instant::now().checked_sub(Duration::from_millis(2900));
        assert!(i.covering());
        i.at = Instant::now().checked_sub(Duration::from_millis(3100));
        assert!(!i.covering(), "the start screen is coming in: buttons are its own");
        assert!(!Intro::default().covering(), "off: nothing covered");
    }
}

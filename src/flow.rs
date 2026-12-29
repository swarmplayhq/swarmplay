//! Leaving and returning, as a console's: every layer (a page, a card, a menu) goes out the way it
//! came in before it closes, what's pressed meanwhile isn't lost, and coming back from a game lands
//! on its tile.
//!
//! Leaving: `AppState.closing` holds the number of the layer that's going (its file in ui/screens/
//! fades or slides it by that), and it's really closed once it has gone. The wait follows Motion.k:
//! with Reduce motion there's none.
//!
//! Returning: a game starting covers the screen with its art (ui/screens/launch.slint). Once the
//! game is up the art stays there behind it (`Cover`), with Home already on the game's tile under
//! it; when the launcher is in front again the art goes back into the tile, and Home with it.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::power::{Power, PowerAsk};
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Presses made while a layer goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press { Act(Act), Guide }

/// The game's art, on screen behind the game it's for.
pub struct Cover {
    game: String,
    since: Instant,
    /// SwarmPlay's window isn't the one in front since: back in front, the art goes.
    left: bool,
}

#[derive(Default)]
pub struct Flow {
    /// The last press made while a layer was going: done once it has.
    queued: Option<Press>,
    /// It goes because something on it was chosen (✕), not because of Back.
    chosen: bool,
    cover: Option<Cover>,
    /// The cover's last change (an older one's timer does nothing).
    seq: u64,
    /// A game was in front at the last look (`flow_tick`).
    in_front: bool,
}

/// The cover's way back into its tile (ui/screens/launch.slint: Motion.long).
const COVER_BACK: u64 = 420;

/// How long a layer takes to go, before it's closed: as long as its fade is seen.
fn leave_ms(ov: Overlay) -> u64 {
    match ov {
        Overlay::None => 0,
        // They slide the whole way out.
        Overlay::Filters | Overlay::LibFilters | Overlay::Setup | Overlay::Hub | Overlay::ControlCenter => 240,
        _ => 180,
    }
}

/// As long as Motion.k says (0: Reduce motion, at once).
fn scaled(ms: u64, k: f32) -> Duration { Duration::from_millis((ms as f32 * k.max(0.0)).round() as u64) }

/// Whether a press made while a layer goes is done once it has. A second ✕ on something just
/// chosen is the same press, bounced: it would press whatever comes next.
fn kept(p: Press, chosen: bool) -> bool { !(chosen && p == Press::Act(Act::Confirm)) }

/// The screens as ui/app.slint draws them, the first under the others.
const PAGES: [Overlay; 9] = [Overlay::Hub, Overlay::Settings, Overlay::Downloads, Overlay::Media, Overlay::GameLibrary, Overlay::Profile, Overlay::Games, Overlay::GameSettings, Overlay::Notifications];

/// Whether `page` is drawn, of what's `open` (the top one last): not while a screen opened from it
/// is one of those drawn under it (Settings, from Downloads), which it would hide.
fn drawn(open: &[Overlay], page: Overlay) -> bool {
    let place = |ov: &Overlay| PAGES.iter().position(|p| p == ov);
    let Some(at) = open.iter().rposition(|o| *o == page) else { return false };
    !open[at + 1..].iter().any(|o| place(o).is_some_and(|p| Some(p) < place(&page)))
}

/// SwarmPlay's window lost the focus: with a game starting, to the game's window. On Wayland it's the
/// only sign that one came up (no program sees another's windows there).
pub static LEFT: AtomicBool = AtomicBool::new(false);

impl App {
    fn motion_k(&self) -> f32 { self.ui().global::<crate::MotionPrefs>().get_k() }

    /// A layer is on its way out.
    pub fn leaving(&self) -> bool {
        let ui = self.ui();
        ui.st().get_closing() != 0 || ui.st().get_all_leaving()
    }

    /// Pressed while a layer goes: the last one waits for it.
    pub fn press_later(&mut self, p: Press) {
        if kept(p, self.flow.chosen) { self.flow.queued = Some(p); }
    }

    fn press_queued(&mut self) {
        match self.flow.queued.take() {
            Some(Press::Act(a)) => self.act(a),
            Some(Press::Guide) => self.toggle_control_center(),
            None => {}
        }
    }

    /// Back (or a click outside): what's on top goes the way it came, then closes. (Code that needs
    /// it gone right away calls `back`.)
    pub fn back_soft(&mut self) {
        match self.overlay {
            // Nothing over Home and the Store; the setup turns its own pages.
            Overlay::None | Overlay::Onboard => return self.back(),
            Overlay::Launch => return self.hide_launch_splash(),
            _ => {}
        }
        if self.leaving() { return; }
        audio::play(closing_sound(self.overlay));
        self.leave(false, |_| {});
    }

    /// Something on the top layer was chosen: heard now, the layer goes, then `then`.
    pub fn leave_for(&mut self, then: impl FnOnce(&mut App) + 'static) {
        audio::play(Sound::Select);
        self.leave(true, move |app| audio::after_press(|| then(app)));
    }

    /// The top layer goes the way it came, closes, then `then`, then what was pressed meanwhile.
    pub(crate) fn leave(&mut self, chosen: bool, then: impl FnOnce(&mut App) + 'static) {
        let ov = self.overlay;
        if ov == Overlay::None || self.leaving() { return then(self); }
        (self.flow.queued, self.flow.chosen) = (None, chosen);
        self.ui().st().set_closing(ov as i32);
        self.after(scaled(leave_ms(ov), self.motion_k()), move |app| {
            // (Something else may have closed it, or come over it, meanwhile.)
            if app.overlay == ov { app.back(); }
            app.ui().st().set_closing(0);
            then(app);
            app.press_queued();
        });
    }

    /// Everything open goes, together, down to Home or the Store; then `then`.
    pub(crate) fn leave_all(&mut self, chosen: bool, then: impl FnOnce(&mut App) + 'static) {
        if self.overlay == Overlay::None || self.leaving() { return then(self); }
        (self.flow.queued, self.flow.chosen) = (None, chosen);
        let ui = self.ui();
        ui.st().set_closing(self.overlay as i32);
        ui.st().set_all_leaving(self.stack.len() > 1);
        self.after(scaled(leave_ms(self.overlay), self.motion_k()), move |app| {
            app.close_panels(&[]);
            app.ui().st().set_closing(0);
            app.ui().st().set_all_leaving(false);
            then(app);
            app.press_queued();
        });
    }

    /// `f` after `wait`, or now when there's none.
    fn after(&mut self, wait: Duration, f: impl FnOnce(&mut App) + 'static) {
        if wait.is_zero() { f(self) } else { slint::Timer::single_shot(wait, move || with_app(f)); }
    }

    /// Which screens are open, on top or under what's over them: each stays drawn behind it.
    pub(crate) fn push_layers(&self) {
        let open_now: Vec<Overlay> = self.stack.iter().map(|s| s.0).chain([self.overlay]).collect();
        let open = |ov: Overlay| drawn(&open_now, ov);
        let ui = self.ui();
        let st = ui.st();
        st.set_overlay(self.overlay as i32);
        st.set_hub_open(self.hub.is_some() && open(Overlay::Hub));
        st.set_games_open(open(Overlay::Games));
        st.set_gset_open(open(Overlay::GameSettings));
        st.set_settings_open(open(Overlay::Settings));
        st.set_lib_open(open(Overlay::GameLibrary));
        st.set_media_open(open(Overlay::Media));
        st.set_viewer_open(open(Overlay::Viewer));
        st.set_prof_open(open(Overlay::Profile));
        st.set_dl_open(open(Overlay::Downloads));
        st.set_notes_open(open(Overlay::Notifications));
    }

    // ------------------------------------------------------------------ a game starting and ending

    /// Home shows this game's tile big, where its art comes from and goes back to.
    fn at_tile(&self, game: &str) -> bool {
        self.overlay == Overlay::None && self.view == 0 && self.zone != Z_HOME_PEEK
            && matches!(self.row.get(self.sel), Some(RowItem::Local(l)) if self.locals[*l].l.id == game)
    }

    /// Where the art of the game starting comes from: called before anything opens over it.
    pub(crate) fn launch_from_here(&mut self, l: usize) {
        // (A game started again at once: the last one's art is still there, and becomes its splash.)
        self.flow.cover = None;
        self.flow.seq += 1;
        let ui = self.ui();
        ui.st().set_launch_cover(false);
        ui.st().set_launch_back(false);
        ui.st().set_launch_at_tile(self.at_tile(&self.locals[l].l.id));
    }

    /// The game's window came up (`up`), or it ended, while its splash was showing.
    pub(crate) fn launch_done(&mut self, l_id: &str, up: bool) {
        if self.overlay != Overlay::Launch { return; }
        if !up || !self.in_game() { return self.hide_launch_splash(); }
        // Behind the game now: the art stays, Home on its tile under it.
        self.splash_off(l_id, true);
        self.land_on(l_id);
    }

    /// The splash's layer goes, its art still up (`uncover` takes it back into its tile).
    fn splash_off(&mut self, game: &str, left: bool) {
        let (ov, z, i) = self.stack.pop().unwrap_or((Overlay::None, Z_ROW, 0));
        self.overlay = ov;
        self.cover_on(game, left);
        self.push_layers();
        self.set_focus(z, i);
        self.music_update();
    }

    fn cover_on(&mut self, game: &str, left: bool) {
        self.flow.seq += 1;
        self.flow.cover = Some(Cover { game: game.into(), since: Instant::now(), left });
        let ui = self.ui();
        ui.st().set_launch_back(false);
        ui.st().set_launch_cover(true);
    }

    /// Going back to the running game: its art comes forward again as its window does.
    pub(crate) fn cover_for_resume(&mut self) {
        let Some(l) = self.live.first().and_then(|s| self.local_of(s)) else { return };
        let id = self.locals[l].l.id.clone();
        self.launch_from_here(l);
        self.push_launch(l);
        self.cover_on(&id, false);
        let seq = self.flow.seq;
        // Home on its tile once the art hides the move.
        slint::Timer::single_shot(Duration::from_millis(600), move || with_app(move |app| {
            if app.flow.seq == seq && app.flow.cover.is_some() { app.land_on(&id); }
        }));
    }

    fn local_of(&self, s: &crate::sessions::Session) -> Option<usize> {
        self.locals.iter().position(|v| v.l.id == s.game_id || (!s.title_id.is_empty() && v.l.title_id == s.title_id))
    }

    /// The running game's name as its tile says it (its files may only know its title ID).
    pub(crate) fn session_name(&self, s: &crate::sessions::Session) -> String {
        self.local_of(s).map(|l| self.locals[l].name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| s.name.clone())
    }

    /// The splash goes back where it came from: Back, or the game ended before it was up.
    pub fn hide_launch_splash(&mut self) {
        if self.overlay != Overlay::Launch { return; }
        let game = self.launch_local.and_then(|l| self.locals.get(l)).map(|v| v.l.id.clone()).unwrap_or_default();
        self.splash_off(&game, false);
        self.uncover();
    }

    /// The art goes back into its tile (or just goes, when something else is on screen), and Home
    /// comes in around it.
    pub(crate) fn uncover(&mut self) {
        let Some(c) = self.flow.cover.take() else { return };
        let at_tile = self.at_tile(&c.game);
        let ui = self.ui();
        ui.st().set_launch_at_tile(at_tile);
        ui.st().set_launch_back(true);
        if at_tile { self.home_back(); }
        self.flow.seq += 1;
        let seq = self.flow.seq;
        self.after(scaled(COVER_BACK, self.motion_k()), move |app| {
            if app.flow.seq != seq { return; }
            app.ui().st().set_launch_cover(false);
            app.ui().st().set_launch_back(false);
        });
    }

    /// The art covers the screen: a press only takes it away.
    pub(crate) fn uncover_pressed(&mut self) -> bool {
        let covered = self.flow.cover.is_some();
        self.uncover();
        covered
    }

    /// Home coming back after a game: its parts come in in 0.4 s (not the start's 1.8 s).
    fn home_back(&self) {
        if self.motion_k() <= 0.0 { return; }
        self.ui().st().invoke_start_home_back();
        slint::Timer::single_shot(scaled(700, self.motion_k()), || with_app(|app| app.ui().st().set_home_back_on(false)));
    }

    /// Home, on this game's tile, with nothing over it: unseen (a game or its art is in front).
    pub(crate) fn land_on(&mut self, game: &str) {
        if self.boot.active || self.in_setup() { return; }
        let ui = self.ui();
        // Closed without a sound.
        if self.overlay != Overlay::None {
            ui.st().set_closing(self.overlay as i32);
            self.close_panels(&[]);
            ui.st().set_closing(0);
        }
        if self.view != 0 { self.show_view(0, false); }
        if self.home_tab != 0 { self.switch_home_tab(0, false); }
        self.build_row();
        let is = |r: &RowItem| matches!(r, RowItem::Local(l) if self.locals[*l].l.id == game);
        if let Some(i) = self.row.iter().position(is) { self.sel = i; }
        self.push_row();
        self.push_hero();
        self.show_row_background(self.sel);
        if self.overlay == Overlay::None { self.set_focus(self.home_zone(), 0); }
    }

    /// Home by the PS button (held): with a game running, on its tile.
    pub(crate) fn go_home(&mut self) {
        let running = self.live.first().and_then(|s| self.local_of(s)).map(|l| self.locals[l].l.id.clone());
        match running {
            Some(id) => {
                // Asked for while it still starts: the splash has nothing more to wait for.
                if self.overlay == Overlay::Launch { self.splash_off(&id, true); }
                self.land_on(&id);
                if self.flow.cover.is_none() { return self.home_back(); }
                // As the window comes to the front (`window_focus`), or soon, where nothing says so.
                let seq = self.flow.seq;
                slint::Timer::single_shot(Duration::from_millis(400), move || with_app(move |app| if app.flow.seq == seq { app.uncover() }));
            }
            None => {
                if self.overlay == Overlay::ControlCenter { self.back(); }
                if self.view != 0 { self.switch_view(0, true); }
            }
        }
    }

    /// The last game ended. It was in front: Home on its tile. Else what's on screen stays.
    pub(crate) fn game_over(&mut self, game: &str) {
        // Still on its splash: the splash's own thread sees it end.
        if self.overlay == Overlay::Launch { return; }
        if self.flow.cover.is_some() {
            self.land_on(game);
            self.uncover();
        } else if std::mem::take(&mut self.flow.in_front) {
            self.land_on(game);
            self.home_back();
        }
    }

    /// SwarmPlay's window came to the front, or left it.
    pub fn window_focus(&mut self, on: bool) {
        LEFT.store(!on, Ordering::Relaxed);
        // (Under Gamescope the window always has it.)
        let always = self.sessions_in_gamescope();
        let Some(c) = self.flow.cover.as_mut() else { return };
        if !on { c.left = true; } else if c.left && !always { self.uncover(); }
    }

    /// The launcher itself is in a Gamescope, whose windows never learn they lost the focus.
    fn sessions_in_gamescope(&self) -> bool {
        use crate::overlay::Desktop;
        matches!(crate::overlay::desktop(), Desktop::Gamescope | Desktop::SteamGameMode)
    }

    /// Every second: whether a game is in front, and the art gone if it isn't (its window never
    /// came, or nothing said SwarmPlay's was back).
    pub(crate) fn flow_tick(&mut self) {
        self.flow.in_front = !self.live.is_empty() && !self.window_focused();
        let Some(c) = &self.flow.cover else { return };
        if c.since.elapsed() < Duration::from_millis(2500) { return; }
        let front = if self.sessions_in_gamescope() { self.in_game() } else { self.flow.in_front };
        if !front { self.uncover(); }
    }

    // ------------------------------------------------------------------ closing a game

    /// Close the running game (`local`: this one): asked first, from everywhere.
    pub fn stop_ask(&mut self, local: Option<usize>) {
        let s = match local {
            Some(l) => self.session_for_local(l).cloned(),
            None => self.live.first().cloned(),
        };
        let Some(s) = s else { return };
        // Already closing.
        if s.stopping { return audio::play(Sound::Boundary); }
        audio::play(Sound::Warning);
        self.power = PowerAsk { what: Some(Power::CloseGame), sel: 1, game: Some((s.pid, self.session_name(&s))), ..Default::default() };
        self.push_overlay(Overlay::Power, Z_POWER, 0);
        self.power_push();
    }

    /// The game the card asks about ended by itself: nothing left to ask.
    pub(crate) fn stop_ask_check(&mut self) {
        let Some((pid, _)) = &self.power.game else { return };
        if self.overlay == Overlay::Power && self.power.what == Some(Power::CloseGame) && !self.live.iter().any(|s| s.pid == *pid) {
            self.leave(false, |_| {});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_goes_as_long_as_motion_says_and_at_once_with_reduce_motion() {
        assert_eq!(scaled(leave_ms(Overlay::Settings), 1.0), Duration::from_millis(180));
        assert_eq!(scaled(leave_ms(Overlay::Settings), 0.5), Duration::from_millis(90));
        for ov in [Overlay::Hub, Overlay::Trailer, Overlay::Power, Overlay::Remote, Overlay::Setup, Overlay::Sort, Overlay::OsInstall, Overlay::Menu] {
            assert!(leave_ms(ov) > 0, "{ov:?} goes out too, not in one frame");
            assert!(scaled(leave_ms(ov), 0.0).is_zero(), "{ov:?} at once with Reduce motion");
        }
    }

    #[test]
    fn a_screen_stays_drawn_under_what_opened_over_it_unless_it_would_hide_it() {
        use Overlay::*;
        assert!(drawn(&[None, Downloads, ControlCenter], Downloads), "the Control Center opens over Downloads as it is");
        assert!(drawn(&[None, Settings, WifiJoin], Settings) && drawn(&[None, Hub, Viewer], Hub));
        assert!(!drawn(&[None, Downloads, Settings], Downloads), "Settings, from Downloads, is drawn under it");
        assert!(drawn(&[None, Downloads, Settings], Settings) && drawn(&[None, Settings, Downloads], Settings));
        assert!(!drawn(&[None, Settings], Downloads));
    }

    #[test]
    fn a_press_while_a_layer_goes_waits_but_a_bounced_confirm_does_not() {
        assert!(kept(Press::Act(Act::Back), false), "Back twice closes two pages");
        assert!(kept(Press::Act(Act::Confirm), false), "Back, then ✕: on what's under it");
        assert!(kept(Press::Act(Act::Down), true));
        assert!(kept(Press::Guide, true));
        assert!(!kept(Press::Act(Act::Confirm), true), "✕ twice on a menu's line isn't ✕ on what it opens");
    }
}

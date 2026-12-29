//! Settings → Controllers → General: each controller with its battery, vibration, how long the PS
//! button is held; and the screen that tries a controller's buttons (ui/screens/pad-test.slint).
//! Also what a press from a controller goes through first (`on_pad_press`): whether it's felt
//! (src/haptics.rs), and how a held direction runs on.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::battery::Battery;
use crate::gamepad::{self, Button, Pad, BUTTONS};
use crate::haptics;
use crate::settings::SId;
use crate::{PadTestState, SettingData};
use slint::ComponentHandle;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tr::tr;

/// How long the PS button can be asked to be held, in milliseconds.
const HOLDS: [u32; 3] = [400, 600, 1000];

/// On the test screen every button only lights up, so leaving it and trying the vibration are held
/// for this long (Motion.slow, the bar filling meanwhile).
const TEST_HOLD: Duration = Duration::from_millis(900);

/// How often the controllers' batteries are read while something shows them.
const BATTERIES_EVERY: f64 = 5.0;

#[derive(Default)]
pub struct State {
    /// The press being handled is a held button's next step, and the end it ran into was told.
    again: bool,
    bumped: bool,
    /// By `Connected::id`, read in the background (a controller can be slow to say).
    batteries: HashMap<String, Battery>,
    reading: bool,
    read: f64,
    /// The controllers the rows were last built with: which, its battery, whether it can vibrate.
    shown: Vec<Shown>,
    /// Settings' test sound is playing (src/mic_ui.rs).
    pub testing_sound: bool,
    test: Test,
}

type Shown = (String, Option<(u8, bool)>, bool);

/// The test screen's: which buttons have worked so far, and what's being held.
#[derive(Default)]
struct Test {
    down: u32,
    tried: u32,
    /// Holding ○ to leave, △ to vibrate: which press it is.
    leave: Option<u64>,
    shake: Option<u64>,
    seq: u64,
}

/// The next choice in `HOLDS`, round the end.
fn hold_step(now: u32, dir: i32) -> u32 {
    let at = HOLDS.iter().position(|h| *h == now).unwrap_or(1) as i32;
    HOLDS[(at + dir.signum()).rem_euclid(HOLDS.len() as i32) as usize]
}

fn hold_label(ms: u32) -> String {
    tr!("{} s", crate::i18n::num(ms as f64 / 1000.0, 1))
}

/// The names as the rows show them: a second one of the same name is "… (2)".
fn numbered(names: &[&str]) -> Vec<String> {
    names.iter().enumerate().map(|(i, n)| match names[..i].iter().filter(|m| *m == n).count() {
        0 => n.to_string(),
        k => format!("{n} ({})", k + 1),
    }).collect()
}

impl App {
    /// A press from a controller: `on_pad`, felt in the hand when that's on.
    pub fn on_pad_press(&mut self, press: gamepad::Press) {
        let (p, again) = (press.pad, press.again);
        // L2 and R2 held go on turning pages in a long list; anywhere else they're one press.
        if again && matches!(p, Pad::L2 | Pad::R2) && !self.in_long_list() { return; }
        // Trying the buttons: they only light up (`pad_test_live`). PS held still goes Home.
        if self.overlay == Overlay::PadTest && !self.ov_open && p != Pad::PsHold { return; }
        self.held_on(again);
        // Never while a game runs: the controller is the game's, even with SwarmPlay in front of it.
        let felt = self.live.is_empty() && !self.ov_open && self.cfg.lock().unwrap().pad_rumble && self.window_focused();
        haptics::during(felt, || self.on_pad(p));
        // Not `held_on(false)`: that would forget the bump, and the next step would bump again.
        self.pad.again = false;
        gamepad::PACE.store(self.held_pace(), Ordering::Relaxed);
    }

    /// The press about to be handled is a new one, or a held key's next.
    pub fn held_on(&mut self, again: bool) {
        self.pad.again = again;
        if !again { self.pad.bumped = false; }
    }

    /// The end of a list, a row or a bar: a bump, once however long the direction is held.
    pub fn bump(&mut self) {
        if !(self.pad.again && self.pad.bumped) { audio::play(Sound::Boundary); }
        self.pad.bumped = true;
    }

    fn in_long_list(&self) -> bool {
        match self.overlay {
            Overlay::None => self.view == 1 && self.zone == Z_GRID,
            o => matches!(o, Overlay::GameLibrary | Overlay::Games | Overlay::Folders | Overlay::Media | Overlay::Downloads | Overlay::Notifications | Overlay::Setup),
        }
    }

    /// How held directions run on where the focus is now.
    fn held_pace(&self) -> u8 {
        match self.overlay {
            Overlay::None if self.view == 1 && self.zone == Z_GRID => gamepad::PACE_GRID,
            Overlay::GameLibrary | Overlay::Media | Overlay::Avatar => gamepad::PACE_GRID,
            // Home's row, Discover's covers, the gallery's pictures: each one is looked at.
            Overlay::None | Overlay::Viewer | Overlay::Trailer => gamepad::PACE_ROW,
            _ => gamepad::PACE_LISTS,
        }
    }

    /// Once a second: what the reader goes by, and the batteries while Settings or the test shows them.
    pub fn pad_tick(&mut self) {
        // Set here rather than where they change: the settings can change whole (another user, a reset).
        gamepad::PS_HOLD_MS.store(self.cfg.lock().unwrap().ps_hold_ms.clamp(200, 3000), Ordering::Relaxed);
        gamepad::DOUBLE_SHARE.store(!self.live.is_empty(), Ordering::Relaxed);
        if !matches!(self.overlay, Overlay::Settings | Overlay::PadTest) { return; }
        let list = gamepad::controllers();
        let now = crate::util::now_secs();
        if !self.pad.reading && !list.is_empty() && now - self.pad.read >= BATTERIES_EVERY {
            self.pad.reading = true;
            std::thread::spawn(move || {
                let read: HashMap<_, _> = list.into_iter().filter_map(|c| crate::battery::controller(&c.id).map(|b| (c.id, b))).collect();
                let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                    (app.pad.reading, app.pad.read, app.pad.batteries) = (false, crate::util::now_secs(), read);
                    app.pads_changed();
                }));
            });
        }
        self.pads_changed();
    }

    /// Rows and screen follow a controller coming, going, or its battery.
    fn pads_changed(&mut self) {
        let now = self.pads_now();
        if now == self.pad.shown { return; }
        self.pad.shown = now;
        match self.overlay {
            Overlay::Settings if self.edit_index < 0 => self.refresh_settings(),
            Overlay::PadTest => self.pad_test_live(),
            _ => {}
        }
    }

    fn pads_now(&self) -> Vec<Shown> {
        gamepad::controllers().into_iter().map(|c| {
            let battery = self.pad.batteries.get(&c.id).map(|b| (b.percent, b.plugged));
            // (Known once the reader has opened it, a moment after it's listed.)
            let shakes = haptics::available(Some(&c.id));
            (c.id, battery, shakes)
        }).collect()
    }

    pub fn pad_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let mut rows = Vec::new();
        let pads = gamepad::controllers();
        let names = numbered(&pads.iter().map(|p| p.name.as_str()).collect::<Vec<_>>());
        for (i, (pad, name)) in pads.iter().zip(&names).enumerate() {
            let mut r = row(4, name);
            match self.pad.batteries.get(&pad.id) {
                Some(b) => {
                    r.has_bar = true;
                    r.bar = b.percent as f32 / 100.0;
                    r.value = if b.plugged { tr!("{}% · Charging", b.percent) } else { format!("{}%", b.percent) }.into();
                    r.value_kind = if b.plugged { 1 } else if b.percent <= 15 { 2 } else { 0 };
                }
                None => (r.value, r.value_kind) = (tr!("Connected").into(), 1),
            }
            r.help = if haptics::available(Some(&pad.id)) { tr!("Press to make it vibrate, to know which one it is") } else { tr!("Press to try its buttons") }.into();
            rows.push((SId::PadBattery(i as u16), r));
        }
        if !pads.is_empty() {
            let mut r = row(4, &tr!("Test controller"));
            r.help = tr!("Its buttons, sticks and triggers light up as you try them").into();
            rows.push((SId::PadTest, r));
        }
        if haptics::available(None) {
            let mut r = row(2, &tr!("Vibration in menus"));
            r.on = cfg.pad_rumble;
            r.help = tr!("A slight touch as you move, choose and reach the end of a list · games vibrate as they always do").into();
            rows.push((SId::PadRumble, r));
        }
        let mut r = row(3, &crate::pad_kind::pick(tr!("Hold the PS button for"), tr!("Hold the Xbox button for")));
        r.value = hold_label(cfg.ps_hold_ms).into();
        r.help = tr!("Held this long it goes Home · a short press opens the Control Center · F1 on a keyboard").into();
        rows.push((SId::PsHold, r));
        rows.push(self.pad_icons_row(cfg));
        rows
    }

    /// A row pressed. False: not one of these.
    pub fn pad_activate(&mut self, id: SId) -> bool {
        if self.pad_icons_change(id, 1) { return true; }
        match id {
            SId::PadBattery(i) => {
                let Some(pad) = gamepad::controllers().into_iter().nth(i as usize) else { return true };
                if !haptics::available(Some(&pad.id)) { self.open_pad_test(); return true; }
                audio::play(Sound::Select);
                // Not while a game runs: its controller is left alone.
                if self.live.is_empty() { haptics::try_out(Some(&pad.id)); }
            }
            SId::PadTest => self.open_pad_test(),
            SId::PadRumble => { let on = self.cfg.lock().unwrap().pad_rumble; return self.pad_change(id, if on { -1 } else { 1 }); }
            SId::PsHold => return self.pad_change(id, 1),
            _ => return false,
        }
        true
    }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn pad_change(&mut self, id: SId, dir: i32) -> bool {
        if self.pad_icons_change(id, dir) { return true; }
        match id {
            SId::PadRumble => {
                let on = dir > 0;
                self.save_cfg(|c| c.pad_rumble = on);
                audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
                // Turned on: this is how it feels (the press itself came before it was on).
                if on && self.live.is_empty() { haptics::show(); }
            }
            SId::PsHold => {
                let next = hold_step(self.cfg.lock().unwrap().ps_hold_ms, dir);
                self.save_cfg(|c| c.ps_hold_ms = next);
                gamepad::PS_HOLD_MS.store(next, Ordering::Relaxed);
                audio::play(Sound::Move);
            }
            _ => return false,
        }
        self.refresh_settings();
        true
    }

    // ------------------------------------------------------------------ trying the buttons

    pub fn open_pad_test(&mut self) {
        audio::play(Sound::Select);
        self.pad.test = Test::default();
        let ui = self.ui();
        let st = ui.global::<PadTestState>();
        st.set_leaving(false);
        st.set_shaking(false);
        st.set_shaken(false);
        gamepad::WATCH.store(true, Ordering::Relaxed);
        self.push_overlay(Overlay::PadTest, Z_PAD_TEST, 0);
        self.pad_test_live();
        self.pad_test_buttons();
    }

    /// The screen went (from `back`): the reader stops following every movement.
    pub fn pad_test_closed(&mut self) {
        gamepad::WATCH.store(false, Ordering::Relaxed);
        (self.pad.test.leave, self.pad.test.shake) = (None, None);
    }

    pub fn act_pad_test(&mut self, a: Act) {
        match a {
            Act::Back => self.back_soft(),
            Act::Confirm => self.pad_test_shake(),
            _ => {}
        }
    }

    pub fn click_pad_test(&mut self, idx: i32) {
        self.act_pad_test(if idx == 1 { Act::Confirm } else { Act::Back });
    }

    /// The controller in hand moved (src/gamepad.rs `live`): shown as it stands now.
    pub fn pad_test_live(&mut self) {
        let live = gamepad::live();
        if self.overlay != Overlay::PadTest { return; }
        // In another window the buttons are that one's.
        let live = live.filter(|_| self.window_focused());
        let pads = gamepad::controllers();
        let at = live.as_ref().and_then(|l| pads.iter().position(|p| p.id == l.id)).unwrap_or(0);
        let names = numbered(&pads.iter().map(|p| p.name.as_str()).collect::<Vec<_>>());
        let ui = self.ui();
        let st = ui.global::<PadTestState>();
        st.set_connected(!pads.is_empty());
        st.set_name(names.get(at).cloned().unwrap_or_default().into());
        let battery = pads.get(at).and_then(|p| self.pad.batteries.get(&p.id));
        st.set_battery(battery.map(|b| if b.plugged { tr!("{}% · Charging", b.percent) } else { format!("{}%", b.percent) }).unwrap_or_default().into());
        st.set_can_shake(pads.get(at).is_some_and(|p| haptics::available(Some(&p.id))) && self.live.is_empty());
        let l = live.unwrap_or_default();
        st.set_left_x(l.left.0); st.set_left_y(l.left.1);
        st.set_right_x(l.right.0); st.set_right_y(l.right.1);
        st.set_l2(l.l2); st.set_r2(l.r2);
        let before = std::mem::replace(&mut self.pad.test.down, l.down);
        if before == l.down { return; }
        // The hints name the controller's buttons once it's the one in use.
        if !self.pad_hints { self.pad_hints = true; ui.st().set_pad_hints(true); }
        self.pad.test.tried |= l.down;
        self.pad_test_buttons();
        let was = |b: Button| before >> b as u8 & 1 == 1;
        // ○ held leaves, △ held vibrates.
        if l.is(Button::Circle) != was(Button::Circle) {
            self.pad.test.leave = self.pad_test_hold(l.is(Button::Circle), |app, seq| if app.pad.test.leave == Some(seq) { app.back_soft(); });
            self.ui().global::<PadTestState>().set_leaving(self.pad.test.leave.is_some());
        }
        if l.is(Button::Triangle) != was(Button::Triangle) {
            self.pad.test.shake = self.pad_test_hold(l.is(Button::Triangle), |app, seq| if app.pad.test.shake == Some(seq) { app.pad_test_shake(); });
            self.ui().global::<PadTestState>().set_shaking(self.pad.test.shake.is_some());
        }
    }

    /// A button went down or up: held `TEST_HOLD`, `then` is told which press it was.
    fn pad_test_hold(&mut self, down: bool, then: fn(&mut App, u64)) -> Option<u64> {
        if !down { return None; }
        self.pad.test.seq += 1;
        let seq = self.pad.test.seq;
        slint::Timer::single_shot(TEST_HOLD, move || with_app(move |app| if app.overlay == Overlay::PadTest { then(app, seq) }));
        Some(seq)
    }

    fn pad_test_shake(&mut self) {
        let ui = self.ui();
        let st = ui.global::<PadTestState>();
        if !st.get_can_shake() { return; }
        // The one whose buttons are showing.
        let which = gamepad::live().map(|l| l.id);
        haptics::try_out(which.as_deref());
        st.set_shaken(true);
        st.set_shaking(false);
        slint::Timer::single_shot(Duration::from_millis(700), || with_app(|app| app.ui().global::<PadTestState>().set_shaken(false)));
    }

    /// Which buttons are down, which have worked, and how many.
    fn pad_test_buttons(&mut self) {
        let bits = |n: u32| slint::ModelRc::new(slint::VecModel::from((0..BUTTONS).map(|b| n >> b & 1 == 1).collect::<Vec<bool>>()));
        let ui = self.ui();
        let st = ui.global::<PadTestState>();
        st.set_down(bits(self.pad.test.down));
        st.set_tried(bits(self.pad.test.tried));
        st.set_count(self.pad.test.tried.count_ones() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ps_buttons_hold_goes_round_its_three_times() {
        assert_eq!([400, 600, 1000].map(|h| hold_step(h, 1)), [600, 1000, 400]);
        assert_eq!([400, 600, 1000].map(|h| hold_step(h, -1)), [1000, 400, 600]);
        assert_eq!(hold_step(777, 1), 1000, "one written by hand counts as the usual");
    }

    #[test]
    fn two_controllers_of_one_name_are_told_apart() {
        assert_eq!(numbered(&["DualSense", "Xbox", "DualSense"]), ["DualSense", "Xbox", "DualSense (2)"]);
    }
}

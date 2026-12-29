//! Control Center: what rises from the bottom over whatever is on screen, opened with a tap of the
//! controller's Guide button (or F1); held, either goes straight Home. As a console's, a row of
//! round icons at the foot of the screen, the chosen one's name and how it stands under it, and
//! above them a card for each thing going on (the game that's running, a device playing remotely,
//! what's downloading): with nothing going on, just the icons.
//!
//! `items()` is their focus order, which ui/screens/control-center.slint mirrors from
//! `running.active`, `cc-remote-on` and `cc-dl-on`.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::settings::SId;

/// Overlays the Control Center doesn't open over: something is starting, or a question is waiting.
const BUSY: [Overlay; 7] = [Overlay::Launch, Overlay::OsInstall, Overlay::WifiJoin, Overlay::Power, Overlay::Setup, Overlay::SearchKeys, Overlay::Remote];

/// The screens it opens over, as they are: Back returns to them. Anything else closes first.
const SCREENS: [Overlay; 6] = [Overlay::Hub, Overlay::Settings, Overlay::Games, Overlay::GameLibrary, Overlay::Media, Overlay::Profile];

/// How long F1 is held to mean Home, as the controller's Guide (src/gamepad.rs).
const F1_HOLD_MS: u64 = 600;

/// The cards, then the round icons; the count returned is how many are cards.
pub(crate) fn items(running: bool, remote: bool, downloading: bool) -> (Vec<&'static str>, usize) {
    let mut items = Vec::new();
    if running { items.extend(["resume", "stop"]); }
    if remote { items.push("remote"); }
    if downloading { items.push("downloading"); }
    let top = items.len();
    items.extend(["home", "store", "notifications", "downloads", "media", "sound", "pad", "network", "settings", "profile", "power"]);
    (items, top)
}

impl App {
    fn cc_items(&self) -> (Vec<&'static str>, usize) {
        items(!self.live.is_empty(), self.remote.stream.is_some(), self.cc_downloading)
    }

    /// Guide (or F1): open the panel, or close it when it's open.
    pub fn toggle_control_center(&mut self) {
        if self.overlay == Overlay::ControlCenter {
            return self.back_soft();
        }
        // Guide answers the start screen's "Press the button".
        if self.boot.active && !self.boot.first && !self.boot.pressed && !self.in_setup() {
            return self.boot_press(true);
        }
        // And the setup's: the button a console asks for is this one.
        if self.onboard_waits_for_press() {
            return self.onboard_go(1);
        }
        if self.boot.active || BUSY.contains(&self.overlay) || self.in_setup() {
            return;
        }
        // It opens over the screens underneath, not over another panel: those close first.
        self.close_panels(&SCREENS);
        // What was being typed into a setting is dropped, as when Settings closes.
        if self.overlay == Overlay::Settings && self.edit_index >= 0 { self.finish_edit(None); }
        self.cc_vol_edit = false;
        // The cards as they are now; the slower ones (sound, network) follow when read.
        self.cc_pad = crate::battery::controllers().first().copied();
        // Whether it has a downloads card is settled as it opens: one that finished under your
        // thumb would move every item along.
        self.cc_downloading = self.downloads.snapshot().iter().any(|j| j.state.active());
        self.cc_push();
        self.cc_read();
        // A running game's "Back to game" comes first: Guide, then Enter, returns to it.
        self.push_overlay(Overlay::ControlCenter, Z_CONTROL_CENTER, 0);
        audio::play(Sound::Open);
    }

    /// Every panel closes, down to Home or one of `keep` (not a question, nor something starting).
    fn close_panels(&mut self, keep: &[Overlay]) {
        for _ in 0..8 {
            if self.overlay == Overlay::None || BUSY.contains(&self.overlay) || keep.contains(&self.overlay) { break; }
            self.back();
        }
    }

    /// Guide (or F1) held: Home, from wherever, the game going on behind it.
    pub fn hold_home(&mut self) {
        if self.boot.active || self.in_setup() { return; }
        self.ov_home();
        self.close_panels(&[]);
    }

    /// F1 went down: a tap opens the Control Center as it's let go; held, it's Home.
    pub fn f1_down(&mut self) {
        if self.f1_held.is_some() { return; }
        self.f1_seq += 1;
        let seq = self.f1_seq;
        self.f1_held = Some(seq);
        slint::Timer::single_shot(std::time::Duration::from_millis(F1_HOLD_MS), move || with_app(move |app| {
            if app.f1_held == Some(seq) {
                app.f1_held = None;
                app.hold_home();
            }
        }));
    }

    /// F1 let go before the hold time: the Control Center.
    pub fn f1_up(&mut self) {
        if self.f1_held.take().is_some() { self.toggle_control_center(); }
    }

    /// The network and the volume, read in the background (nmcli and pactl can be slow).
    fn cc_read(&mut self) {
        self.sound_poll();
        std::thread::spawn(|| {
            let net = crate::os::system::network();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.cc_net = Some(net);
                if app.overlay == Overlay::ControlCenter { app.cc_push(); }
            }));
        });
    }

    /// The cards' words, as they are now.
    pub fn cc_push(&mut self) {
        let ui = self.ui();
        let st = ui.st();
        let v = self.sound.volume;
        st.set_cc_volume(match v { Some(_) if self.sound.muted => tr::tr!("Muted"), Some(v) => format!("{v}%"), None => tr::tr!("Not available") }.into());
        st.set_cc_vol_level(if self.sound.muted { 0.0 } else { v.map_or(0.0, |v| v as f32 / 100.0) });
        st.set_cc_vol_edit(self.cc_vol_edit);
        st.set_cc_dl_on(self.cc_downloading);
        st.set_cc_pad(self.cc_pad.map(|b| format!("{}%", b.percent)).unwrap_or_default().into());
        st.set_cc_pad_level(self.cc_pad.map_or(0.0, |b| b.percent as f32 / 100.0));
        st.set_cc_pad_charging(self.cc_pad.is_some_and(|b| b.plugged));
        let (title, sub, on) = match &self.cc_net {
            None => (tr::tr!("Checking…"), String::new(), true),
            Some(n) if n.kind.is_empty() => (tr::tr!("Not connected"), tr::tr!("Set up Internet"), false),
            Some(n) => (n.name.clone(), if n.kind == "Cable" { tr::tr!("Cable") } else { tr::tr!("Wi-Fi") }, true),
        };
        st.set_cc_net_title(title.into());
        st.set_cc_net_sub(sub.into());
        st.set_cc_net_on(on);
    }

    pub fn act_control_center(&mut self, a: Act) {
        let (items, top) = self.cc_items();
        let i = (self.idx.max(0) as usize).min(items.len() - 1);
        // Sound, after ✕: ◂ ▸ turn the volume down and up; ✕, ○ (or moving off it) are done.
        if self.cc_vol_edit {
            match a {
                Act::Left | Act::Right => { self.sound_change(SId::SoundVolume, if a == Act::Left { -1 } else { 1 }); }
                Act::Confirm | Act::Back | Act::Up | Act::Down => { self.cc_vol_edit = false; audio::play(Sound::Back); }
                _ => {}
            }
            return self.cc_push();
        }
        if let Some(to) = step(items.len(), top, i, a) {
            return self.move_focus(Z_CONTROL_CENTER, to as i32);
        }
        match a {
            Act::Back => self.back_soft(),
            Act::Confirm if items[i] == "sound" => {
                if self.sound.volume.is_none() { return audio::play(Sound::Error); }
                self.cc_vol_edit = true;
                audio::play(Sound::Select);
                self.cc_push();
            }
            Act::Confirm => {
                let item = items[i];
                // The panel slides away first, then what's chosen opens: a menu or a question over the
                // screen underneath, another screen in its place.
                audio::play(Sound::Select);
                self.ui().st().set_closing(Overlay::ControlCenter as i32);
                slint::Timer::single_shot(std::time::Duration::from_millis(170), move || with_app(move |app| {
                    if app.overlay == Overlay::ControlCenter { app.back(); }
                    if !matches!(item, "remote" | "power") { app.close_panels(&[]); }
                    app.ui().st().set_closing(0);
                    // (The press was heard as the panel left.)
                    audio::after_press(|| match item {
                        "resume" => app.resume_game(None),
                        "stop" => app.stop_game(None),
                        "downloads" | "downloading" => { let key = app.ring_key.clone(); app.open_downloads(key.as_deref()) }
                        "notifications" => app.open_notifications(None),
                        "pad" => app.run_note_action(&crate::toast::Action::Settings("CONTROLLERS".into())),
                        "remote" => app.open_remote_menu(),
                        "network" => app.run_note_action(&crate::toast::Action::Settings("NETWORK".into())),
                        "home" => app.switch_view(0, true),
                        "store" => app.switch_view(1, true),
                        "media" => app.open_media(),
                        "settings" => app.open_settings(),
                        "profile" => app.open_profile_page(),
                        _ => app.open_power_menu(),
                    });
                }));
            }
            _ => {}
        }
    }
}

impl App {
    /// Power, as a console's: a small card of choices by the corner, not straight off.
    pub fn open_power_menu(&mut self) {
        let mk = |(id, label): (&'static str, String)| ActionDef { id, label: label.into(), icon: "power", primary: false, danger: false, round: false };
        self.menu_actions = power_menu(crate::os::system::on_os()).into_iter().map(mk).collect();
        self.menu_target = None;
        audio::play(Sound::Menu);
        self.ui().st().set_menu_anchor(2);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        self.push_menu(&tr::tr!("Power"));
    }

    /// A device playing remotely (its card): end it, or Remote play's settings.
    pub fn open_remote_menu(&mut self) {
        let mk = |id: &'static str, label: &str, danger: bool| ActionDef { id, label: label.into(), icon: "cast", primary: false, danger, round: false };
        self.menu_actions = vec![mk("remote_end", &tr::tr!("End remote play"), true), mk("remote_settings", &tr::tr!("Remote play settings"), false)];
        self.menu_target = None;
        audio::play(Sound::Menu);
        self.ui().st().set_menu_anchor(0);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        let device = self.remote.stream.as_ref().map(|s| s.device.clone()).unwrap_or_default();
        self.push_menu(&if device.is_empty() { tr::tr!("Remote play") } else { tr::tr!("Remote play · {device}", device) });
    }

    /// A choice on the Power card (or the remote play card's).
    pub fn power_choice(&mut self, id: &str) {
        match id {
            "remote_end" => { audio::play(Sound::Select); self.stream_stop() }
            "remote_settings" => self.run_note_action(&crate::toast::Action::Settings(crate::remote_ui::SECTION.into())),
            "power_rest" => self.power_ask(crate::os::power::Power::Rest),
            "sleep_timer" => self.open_sleep_timer_menu(),
            t if t.starts_with("timer_") => self.sleep_timer_choice(t),
            "power_off" => self.power_ask(crate::os::power::Power::ShutDown),
            "power_restart" => self.power_ask(crate::os::power::Power::Restart),
            "app_restart" => self.power_ask(crate::os::power::Power::App),
            // For real, even while Keep running when closed is on (closing the window only hides it).
            _ => { crate::app::quit("Power → Quit SwarmPlay"); }
        }
    }
}

/// The Power menu's choices, as a PS5's: rest mode, the PC off or restarted, then SwarmPlay's own.
/// SwarmPlayOS keeps its list (the launcher is the whole screen: nothing to quit to).
pub(crate) fn power_menu(on_os: bool) -> Vec<(&'static str, String)> {
    use tr::tr;
    if on_os {
        vec![("power_rest", tr!("Enter rest mode")), ("sleep_timer", tr!("Sleep timer")), ("power_off", tr!("Turn off")), ("power_restart", tr!("Restart")),
            ("app_restart", tr!("Restart SwarmPlay"))]
    } else {
        vec![("power_rest", tr!("Enter rest mode")), ("sleep_timer", tr!("Sleep timer")), ("power_off", tr!("Turn off the PC")), ("power_restart", tr!("Restart the PC")),
            ("app_restart", tr!("Restart SwarmPlay")), ("quit", tr!("Quit SwarmPlay"))]
    }
}

/// Where focus goes among `len` items whose first `top` are the top row: across a row, and up
/// and down between the rows. None: it stays.
pub(crate) fn step(len: usize, top: usize, i: usize, a: Act) -> Option<usize> {
    let upper = i < top;
    match a {
        Act::Left if i > 0 && (upper || i > top) => Some(i - 1),
        Act::Right if i + 1 < len && (!upper || i + 1 < top) => Some(i + 1),
        Act::Down if upper => Some(top),
        Act::Up if !upper && top > 0 => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{items, power_menu, step};
    use crate::app::Act;

    #[test]
    fn focus_stays_in_its_row_and_moves_between_rows() {
        // A game running: Back to game, Close game, Downloads | Library, Settings, Controls, Power.
        let (n, top) = (7, 3);
        assert_eq!(step(n, top, 0, Act::Right), Some(1));
        assert_eq!(step(n, top, 2, Act::Right), None, "the top row ends at Downloads");
        assert_eq!(step(n, top, 3, Act::Left), None, "the bottom row starts at Library");
        assert_eq!(step(n, top, 1, Act::Down), Some(3));
        assert_eq!(step(n, top, 5, Act::Up), Some(0), "up lands on Back to game");
        assert_eq!(step(n, top, 6, Act::Right), None);
        assert_eq!(step(n, top, 4, Act::Confirm), None);
        // No game: Downloads | Library, Settings, Controls, Power.
        let (n, top) = (5, 1);
        assert_eq!(step(n, top, 0, Act::Down), Some(1));
        assert_eq!(step(n, top, 4, Act::Up), Some(0));
        assert_eq!(step(n, top, 0, Act::Right), None);
        assert_eq!(step(n, top, 0, Act::Up), None);
        // Nothing going on: the icons alone, nothing above them.
        assert_eq!(step(11, 0, 4, Act::Up), None, "no cards to go up to");
        assert_eq!(step(11, 0, 4, Act::Left), Some(3));
    }

    #[test]
    fn there_is_a_card_only_for_what_is_going_on() {
        let icons = ["home", "store", "notifications", "downloads", "media", "sound", "pad", "network", "settings", "profile", "power"];
        let (all, top) = items(true, true, true);
        assert_eq!(&all[..top], ["resume", "stop", "remote", "downloading"], "the game first: Guide, then Enter, goes back to it");
        assert_eq!(&all[top..], icons);
        let (none, top) = items(false, false, false);
        assert_eq!((none.as_slice(), top), (&icons[..], 0), "nothing going on: just the icons, Home first");
        assert_eq!(items(false, false, true).0[0], "downloading");
    }

    #[test]
    fn the_power_menu_turns_a_desktop_pc_off_as_a_console_does() {
        let ids = |os| power_menu(os).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(false), ["power_rest", "sleep_timer", "power_off", "power_restart", "app_restart", "quit"]);
        assert_eq!(power_menu(false).iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(),
            ["Enter rest mode", "Sleep timer", "Turn off the PC", "Restart the PC", "Restart SwarmPlay", "Quit SwarmPlay"]);
        assert_eq!(ids(true), ["power_rest", "sleep_timer", "power_off", "power_restart", "app_restart"], "SwarmPlayOS: nothing to quit to");
    }
}

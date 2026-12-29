//! Settings → Network → Internet, as a console's: what the PC is connected to on top (press it for the
//! address and the rest), a test, Wi-Fi's switch, then the networks around with the one in use and the
//! saved ones first. A network that's known opens a small menu (connect, disconnect, forget); a new one
//! asks for its password (wifi_join.rs). The setup's Internet page shows the same rows.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::net::{self, Net, Network, Reach, Refused, Tested, Wifi};
use crate::os::system_ui::{row, Chosen, NetAsk};
use crate::settings::SId;
use crate::SettingData;
use tr::tr;

/// While the networks are on screen, they're looked for again this often, in seconds.
pub const LOOK_EVERY: f64 = 20.0;
/// Networks listed before "More networks…": in Settings, and in the setup, which has no room to scroll.
const SHOWN: usize = 8;
const SHOWN_SETUP: usize = 5;

/// What a press on a network does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    /// It's known: its menu.
    Menu,
    Connect,
    Password,
    /// A company's: it can't be joined from here.
    Elsewhere,
}

fn press(w: &Wifi, saved: bool, setup: bool) -> Press {
    if (w.in_use || saved) && !setup { Press::Menu }
    else if saved || !w.secured { Press::Connect }
    else if w.enterprise { Press::Elsewhere }
    else { Press::Password }
}

/// The connection in one line under its name.
fn link_words(net: &Net, wifi: Option<&Wifi>) -> (String, i32) {
    let mut parts = vec![match net.link.kind {
        "Cable" => tr!("Cable"),
        "" if !net.wifi_device.is_empty() && !net.wifi_on => return (tr!("Wi-Fi is off · turn it on, or plug in a cable"), 0),
        "" if net.wifi_device.is_empty() => return (tr!("Plug in a network cable"), 0),
        "" => return (tr!("Choose a network below, or plug in a cable"), 0),
        _ => tr!("Wi-Fi"),
    }];
    if let Some(w) = wifi.filter(|_| net.link.kind == "Wi-Fi") { parts.push(tr!("Signal: {}", w.strength().to_lowercase())); }
    let kind = match net.reach {
        Reach::Unknown => 0,
        Reach::Internet => { parts.push(tr!("The internet works")); 0 }
        Reach::SignIn => { parts.push(tr!("This network wants you to sign in: open a web page in a browser")); 2 }
        Reach::Nothing => { parts.push(tr!("No internet")); 2 }
    };
    (parts.join(" · "), kind)
}

impl App {
    /// The networks are what's on screen (or right under the column its name is in).
    pub(super) fn on_net_page(&self) -> bool {
        self.on_settings_page("INTERNET") || self.onboard_on_internet()
    }

    /// The network in use, as last heard.
    fn wifi_now(&self) -> Option<&Wifi> {
        self.sys.wifi.iter().find(|w| w.in_use)
    }

    fn wifi_saved(&self, ssid: &str) -> Option<String> {
        self.sys.saved.iter().find(|s| s.ssid == ssid).map(|s| s.uuid.clone())
    }

    pub(super) fn net_rows(&self) -> Vec<(SId, SettingData)> {
        let (s, net) = (&self.sys, &self.sys.net);
        if !net.running { return Vec::new(); }
        let mut rows = Vec::new();
        let busy = |id: SId| self.sys_busy(id);

        // How it stands.
        let mut r = row(7, &if net.link.kind.is_empty() { tr!("Not connected") } else { net.link.name.clone() });
        r.icon = if net.link.kind == "Cable" { "cable" } else { "wifi" }.into();
        let (words, kind) = link_words(net, self.wifi_now());
        (r.hint, r.hint_kind) = (words.into(), kind);
        r.value_kind = match (net.link.kind, kind) { ("", _) => 0, (_, 2) => 2, _ => 1 };
        r.plain = true;
        rows.push((SId::Internet, r));
        if let Some(d) = s.details.as_ref().filter(|_| !net.link.kind.is_empty()) {
            let band = self.wifi_now().filter(|_| net.link.kind == "Wi-Fi").map(|w| w.band()).unwrap_or_default();
            for (i, (label, value)) in [(tr!("IP address"), d.address.as_str()), (tr!("Router"), &d.router), ("DNS".into(), &d.dns), (tr!("Wi-Fi band"), band), (tr!("MAC address"), &d.mac)].into_iter().enumerate() {
                if value.is_empty() { continue; }
                let mut r = row(4, &label);
                (r.value, r.plain) = (value.into(), true);
                rows.push((SId::NetDetail(i as u8), r));
            }
        }
        let mut r = row(4, &tr!("Test the connection"));
        (r.value, r.value_kind) = match busy(SId::NetTest) { Some(text) => (text.into(), 0), None => (tr!("Test").into(), 3) };
        r.help = tr!("Tries the router, then the internet, and says where it stops").into();
        rows.push((SId::NetTest, r));

        if net.wifi_device.is_empty() {
            let mut r = row(4, &tr!("Wi-Fi"));
            (r.value, r.plain) = (tr!("Not on this PC").into(), true);
            r.help = tr!("A network cable works as it is · a USB Wi-Fi adapter adds it").into();
            rows.push((SId::WifiRadio, r));
            return rows;
        }
        let mut r = row(2, &tr!("Wi-Fi"));
        // Being turned on or off, it shows where it's going.
        r.on = net.wifi_on != busy(SId::WifiRadio).is_some();
        if net.wifi_blocked { (r.hint, r.hint_kind) = (tr!("A switch or key on the PC keeps it off").into(), 2); }
        rows.push((SId::WifiRadio, r));
        if !net.wifi_on { return rows; }

        // The networks around.
        let at = rows.len();
        let shown = if s.wifi_all { s.wifi.len() } else { s.wifi.len().min(if self.in_setup() { SHOWN_SETUP } else { SHOWN }) };
        for (i, w) in s.wifi.iter().enumerate().take(shown) {
            let id = SId::WifiNet(i as u16);
            let mut r = row(4, &w.ssid);
            (r.signal, r.lock) = (w.bars(), w.secured);
            let saved = self.wifi_saved(&w.ssid).is_some();
            if let Some(text) = busy(id) {
                r.value = text.into();
            } else if w.in_use {
                // With a cable in, Wi-Fi stays connected but isn't the one used.
                let text = if net.link.kind == "Cable" { tr!("Connected · backup") } else { tr!("Connected") };
                (r.value, r.value_kind, r.icon) = (text.into(), 1, "check".into());
            } else if saved {
                r.value = tr!("Saved").into();
            } else if w.enterprise {
                r.value = tr!("Needs a user name").into();
            } else if !w.secured {
                r.value = tr!("Open · no password").into();
            }
            rows.push((id, r));
        }
        if s.wifi.is_empty() {
            let mut r = row(4, &if s.looking { tr!("Looking for networks…") } else { tr!("No networks found") });
            r.busy = s.looking;
            if !s.looking { (r.value, r.value_kind) = (tr!("Look again").into(), 3); }
            r.plain = s.looking;
            rows.push((SId::WifiMore, r));
        } else if shown < s.wifi.len() {
            let mut r = row(4, &tr!("More networks…"));
            (r.value, r.value_kind) = (tr!("{} more", s.wifi.len() - shown).into(), 3);
            rows.push((SId::WifiMore, r));
        }
        if let Some((_, r)) = rows.get_mut(at) { r.group = tr!("Networks").into(); }
        let mut r = row(4, &tr!("Join a hidden network"));
        r.help = tr!("One that doesn't show its name in the list: you type it").into();
        rows.push((SId::WifiHidden, r));
        rows
    }

    /// What Network says beside its name on Settings' first page.
    pub fn net_note(&self) -> (String, i32) {
        let net = &self.sys.net;
        if !net.running { return Default::default(); }
        match net.link.kind {
            "" => (tr!("Not connected"), 2),
            "Cable" => (tr!("Cable"), 0),
            _ => (net.link.name.clone(), 0),
        }
    }

    /// This PC can join a Wi-Fi network from here.
    pub fn joins_wifi(&self) -> bool {
        self.sys.net.running && !self.sys.net.wifi_device.is_empty()
    }

    pub(super) fn net_activate(&mut self, id: SId) -> bool {
        match id {
            SId::Internet => {
                if self.sys.net.device.is_empty() {
                    // Nothing to tell about it: to the networks.
                    self.select_setting(if self.sys.net.wifi_on { SId::WifiNet(0) } else { SId::WifiRadio });
                    return true;
                }
                audio::play(Sound::Select);
                if self.sys.details.take().is_none() {
                    let device = self.sys.net.device.clone();
                    std::thread::spawn(move || {
                        let d = net::details(&device);
                        let _ = slint::invoke_from_event_loop(move || with_app(move |app| { app.sys.details = Some(d); app.sys_show(); }));
                    });
                }
                self.refresh_settings();
            }
            SId::NetDetail(_) => {}
            SId::NetTest => self.net_test(),
            SId::WifiRadio => {
                let net = &self.sys.net;
                if self.sys.busy.is_some() || net.wifi_device.is_empty() { return true; }
                if net.wifi_blocked { audio::play(Sound::Error); return true; }
                // Off, the internet can go with it: said first, if anything would notice.
                if net.wifi_on && self.net_loss_words().is_some() { self.sys_ask(NetAsk::WifiOff) } else { self.wifi_power(!net.wifi_on) }
            }
            SId::WifiMore => {
                audio::play(Sound::Select);
                if self.sys.wifi.is_empty() { self.wifi_look(); self.refresh_settings(); return true; }
                let first = self.settings_ids.iter().filter(|i| matches!(i, SId::WifiNet(_))).count();
                self.sys.wifi_all = true;
                self.refresh_settings();
                // The first of the networks just shown, where "More networks…" was.
                self.select_setting(SId::WifiNet(first as u16));
            }
            SId::WifiNet(i) => {
                let Some(w) = self.sys.wifi.get(i as usize).cloned() else { return true };
                if self.sys.busy.is_some() { return true; }
                let saved = self.wifi_saved(&w.ssid);
                match press(&w, saved.is_some(), self.in_setup()) {
                    Press::Menu => {
                        let first = if w.in_use { ("sys_leave", tr!("Disconnect"), false) } else { ("sys_connect", tr!("Connect"), false) };
                        self.sys_menu(Chosen::Wifi(w.ssid.clone()), &w.ssid, vec![first, ("sys_forget", tr!("Forget this network"), true)]);
                    }
                    Press::Connect if w.in_use => {}
                    Press::Connect => self.wifi_connect(&w.ssid),
                    Press::Password => self.wifi_join_open(&w, None),
                    Press::Elsewhere => {
                        audio::play(Sound::Error);
                        self.note_setting_named(id, &w.ssid, &tr!("It asks for a user name and a certificate: join it once in your system's network settings"), 0);
                        self.refresh_settings();
                    }
                }
            }
            SId::WifiHidden => self.text_card_open(SId::WifiHidden, &tr!("Join a hidden network"), &tr!("Type its name exactly, capitals and all"), String::new()),
            _ => return false,
        }
        true
    }

    pub(super) fn wifi_menu_choice(&mut self, ssid: &str, act: &str) {
        let in_use = self.sys.net.link.wifi == ssid;
        let asks = in_use && self.net_loss_words().is_some();
        match act {
            "sys_connect" => self.wifi_connect(ssid),
            "sys_leave" if asks => self.sys_ask(NetAsk::Leave),
            "sys_leave" => self.wifi_leave(),
            "sys_forget" if asks => self.sys_ask(NetAsk::Forget(ssid.into())),
            "sys_forget" => self.wifi_forget(ssid),
            _ => {}
        }
    }

    /// What would stop without the Wi-Fi in use: someone playing remotely, remote play at all,
    /// downloads. None: nothing (or a cable carries it all).
    pub(super) fn net_loss_words(&self) -> Option<String> {
        if self.sys.net.link.kind != "Wi-Fi" { return None; }
        let downloads = self.downloads.snapshot().iter().filter(|j| j.state.active()).count();
        loss_words(self.remote.stream.is_some(), self.cfg.lock().unwrap().remote_play, downloads)
    }

    /// The row a network is on now.
    fn wifi_row(&self, ssid: &str) -> SId {
        self.sys.wifi.iter().position(|w| w.ssid == ssid).map_or(SId::Internet, |i| SId::WifiNet(i as u16))
    }

    /// A saved or open network: it connects without a password. One whose saved password no longer
    /// works asks for it again.
    fn wifi_connect(&mut self, ssid: &str) {
        audio::play(Sound::Select);
        let (id, uuid, name) = (self.wifi_row(ssid), self.wifi_saved(ssid), ssid.to_string());
        let (job_name, job_uuid) = (name.clone(), uuid.clone());
        self.sys_task(id, &tr!("Connecting…"), move |app, r: Result<(), Refused>| {
            match r {
                Ok(()) => app.wifi_joined(&name),
                Err(Refused::Password) => {
                    let w = app.sys.wifi.iter().find(|w| w.ssid == name).cloned().unwrap_or_else(|| Wifi { ssid: name.clone(), secured: true, ..Default::default() });
                    // Only over the list it was pressed on: not over whatever they went on to.
                    if matches!(app.overlay, Overlay::Settings | Overlay::Onboard) { app.wifi_join_open(&w, uuid); }
                    else { app.note_setting_named(app.wifi_row(&name), &name, &tr!("The saved password doesn't work"), 2); }
                }
                Err(Refused::Other(e)) => app.note_setting_named(app.wifi_row(&name), &name, &tr!("Couldn't connect: {e}", e), 2),
            }
            app.sys_changed();
        }, move || net::join(&job_name, "", false, job_uuid.as_deref()));
    }

    pub(super) fn wifi_leave(&mut self) {
        audio::play(Sound::Select);
        let ssid = self.sys.net.link.wifi.clone();
        let (id, device) = (self.wifi_row(&ssid), self.sys.net.wifi_device.clone());
        self.sys_task(id, &tr!("Disconnecting…"), move |app, r: Result<(), String>| {
            match r {
                Ok(()) => app.wifi_gone(),
                Err(e) => app.note_setting_named(app.wifi_row(&ssid), &ssid, &tr!("Couldn't disconnect: {e}", e), 2),
            }
            app.sys_changed();
        }, move || net::leave(&device));
    }

    pub(super) fn wifi_forget(&mut self, ssid: &str) {
        audio::play(Sound::Select);
        let (id, name, job_name) = (self.wifi_row(ssid), ssid.to_string(), ssid.to_string());
        self.sys_task(id, &tr!("Forgetting…"), move |app, r: Result<(), String>| {
            match r {
                Ok(()) => {
                    app.sys.saved.retain(|s| s.ssid != name);
                    if app.sys.net.link.wifi == name { app.wifi_gone(); }
                }
                Err(e) => app.note_setting_named(app.wifi_row(&name), &name, &tr!("Couldn't forget it: {e}", e), 2),
            }
            app.sys_changed();
        }, move || net::forget(&job_name));
    }

    /// Off the Wi-Fi network: shown at once, without waiting for the next reading.
    fn wifi_gone(&mut self) {
        for w in &mut self.sys.wifi { w.in_use = false; }
        self.sys.net.link.wifi.clear();
        if self.sys.net.link.kind == "Wi-Fi" { (self.sys.net.link, self.sys.details) = (Network::default(), None); self.sys.net.device.clear(); }
    }

    pub(super) fn wifi_power(&mut self, on: bool) {
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        self.sys_task(SId::WifiRadio, "…", move |app, r: Result<(), String>| {
            match r {
                Ok(()) => {
                    app.sys.net.wifi_on = on;
                    if !on { app.wifi_gone(); app.sys.wifi.clear(); }
                    // Just on, it has heard nobody yet.
                    app.sys.looked = 0.0;
                }
                Err(e) => app.note_setting(SId::WifiRadio, &tr!("Couldn't change it: {error}", error = e), 2),
            }
            app.sys_changed();
        }, move || net::set_wifi(on));
    }

    /// Look around for networks, in the background; the list shows them as they're found.
    pub(super) fn wifi_look(&mut self) {
        let net = &self.sys.net;
        if self.sys.looking || !net.running || !net.wifi_on || net.wifi_device.is_empty() { return; }
        self.sys.looking = true;
        if self.sys.wifi.is_empty() { self.sys_show(); }
        std::thread::spawn(|| {
            let list = net::scan();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                (app.sys.looking, app.sys.looked) = (false, crate::util::now_secs());
                let empty = app.sys.wifi.is_empty();
                // Being joined or left meanwhile: the next reading has it right.
                if app.sys.busy.is_none() && !app.sys_covered() && list.is_ok_and(|l| app.wifi_listed(l)) || empty { app.sys_show(); }
            }));
        });
    }

    /// The networks heard now. True: the list looks different.
    pub(super) fn wifi_listed(&mut self, new: Vec<Wifi>) -> bool {
        // A reading between two searches can come back empty for a moment.
        if new.is_empty() && self.sys.looking { return false; }
        let list = net::ordered(&self.sys.wifi, new, &self.sys.saved, self.on_net_page());
        let looks = |l: &[Wifi]| l.iter().map(|w| (w.ssid.clone(), w.bars(), w.secured, w.in_use)).collect::<Vec<_>>();
        let changed = looks(&list) != looks(&self.sys.wifi);
        self.sys.wifi = list;
        changed
    }

    /// A network was joined (from the list or its password's card): shown at once, on top of the list,
    /// with the highlight on it.
    pub fn wifi_joined(&mut self, ssid: &str) {
        for w in &mut self.sys.wifi { w.in_use = w.ssid == ssid; }
        self.sys.net.link.wifi = ssid.into();
        if self.sys.net.link.kind != "Cable" {
            self.sys.net.link = Network { kind: "Wi-Fi", name: ssid.into(), wifi: ssid.into() };
            (self.sys.net.device, self.sys.net.reach) = (self.sys.net.wifi_device.clone(), Reach::Unknown);
            if self.sys.details.is_some() { self.sys.details = Some(Default::default()); }
        }
        let list = std::mem::take(&mut self.sys.wifi);
        self.sys.wifi = net::ordered(&list, list.clone(), &self.sys.saved, true);
        self.setting_notes.remove(&SId::NetTest);
        self.sys_changed();
        if self.overlay == Overlay::Settings {
            self.refresh_settings();
            self.select_setting(self.wifi_row(ssid));
        }
    }

    fn net_test(&mut self) {
        if self.sys.busy.is_some() { return; }
        audio::play(Sound::Select);
        let device = self.sys.net.device.clone();
        self.sys_task(SId::NetTest, &tr!("Testing…"), |app, r: Tested| {
            let (text, kind) = tested_words(r);
            audio::play(if kind == 1 { Sound::Complete } else { Sound::Error });
            app.note_setting(SId::NetTest, &text, kind);
            app.sys_changed();
        }, move || net::test(&device));
    }
}

fn loss_words(playing: bool, remote: bool, downloads: usize) -> Option<String> {
    let mut words = Vec::new();
    if playing { words.push(tr!("Someone is playing remotely right now: they'd be cut off, and only someone at this PC could connect it again.")); }
    else if remote { words.push(tr!("Remote play is on: your devices won't reach this PC until it's connected again.")); }
    if downloads > 0 { words.push(tr!("{n} download waits until it's connected again." | "{n} downloads wait until it's connected again." % downloads)); }
    (!words.is_empty()).then(|| words.join(" "))
}

fn tested_words(t: Tested) -> (String, i32) {
    match t {
        Tested::Works => (tr!("Everything works: the router and the internet answer"), 1),
        Tested::SignIn => (tr!("This network wants you to sign in: open a web page in a browser"), 2),
        Tested::NoLink => (tr!("Not connected to any network"), 2),
        Tested::NoInternet => (tr!("The router answers, but the internet doesn't · restart the router, or ask your provider"), 2),
        Tested::NoRouter => (tr!("The router doesn't answer · move closer to it, or connect again"), 2),
        Tested::NoNames => (tr!("The internet answers, but can't find sites by name (DNS) · restart the router"), 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_does_what_the_network_needs() {
        let home = Wifi { ssid: "Home".into(), secured: true, ..Default::default() };
        assert_eq!(press(&home, false, false), Press::Password);
        assert_eq!(press(&home, true, false), Press::Menu, "known: connect or forget");
        assert_eq!(press(&home, true, true), Press::Connect, "the setup has one thing to do with it");
        assert_eq!(press(&Wifi { in_use: true, ..home.clone() }, true, false), Press::Menu);
        assert_eq!(press(&Wifi { enterprise: true, ..home.clone() }, false, false), Press::Elsewhere);
        assert_eq!(press(&Wifi { enterprise: true, ..home }, true, false), Press::Menu, "set up elsewhere, it connects from here");
        assert_eq!(press(&Wifi::default(), false, false), Press::Connect, "open");
    }

    #[test]
    fn only_what_would_stop_is_warned_about() {
        assert_eq!(loss_words(false, false, 0), None);
        assert!(loss_words(true, true, 0).unwrap().starts_with("Someone is playing"));
        let both = loss_words(false, true, 2).unwrap();
        assert!(both.starts_with("Remote play is on") && both.contains("2 downloads wait"));
    }

    #[test]
    fn the_card_says_how_far_the_connection_gets() {
        let mut net = Net { running: true, wifi_on: true, wifi_device: "wlan0".into(), ..Default::default() };
        assert!(link_words(&net, None).0.starts_with("Choose a network"));
        net.wifi_on = false;
        assert!(link_words(&net, None).0.starts_with("Wi-Fi is off"));
        assert!(link_words(&Net { running: true, ..Default::default() }, None).0.starts_with("Plug in"), "no Wi-Fi hardware: only a cable");
        net.link = Network { kind: "Wi-Fi", name: "Home".into(), wifi: "Home".into() };
        let w = Wifi { signal: 80, ..Default::default() };
        net.reach = Reach::Internet;
        assert_eq!(link_words(&net, Some(&w)), ("Wi-Fi · Signal: strong · The internet works".into(), 0));
        net.reach = Reach::Nothing;
        assert_eq!(link_words(&net, None), ("Wi-Fi · No internet".into(), 2));
    }
}

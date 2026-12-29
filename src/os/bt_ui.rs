//! Settings → Controllers → Bluetooth, as a console's Bluetooth accessories: its switch, the devices
//! paired with this PC (each opens a small menu: connect, disconnect, forget), then finding a new
//! one. The setup's "Play without the cable" page shows the same rows.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::bluetooth::{self, Device, Kind, Radio};
use crate::os::system_ui::{row, Chosen, NetAsk};
use crate::settings::SId;
use crate::SettingData;
use tr::tr;

/// How long a search for devices goes on, in seconds.
const SEARCH: u32 = 20;

/// The devices' names as listed: two alike (a pair of DualSense) are told apart by a number.
fn names(list: &[Device]) -> Vec<String> {
    list.iter().enumerate().map(|(i, d)| match list[..i].iter().filter(|o| o.name == d.name).count() {
        0 => d.name.clone(),
        n => format!("{} ({})", d.name, n + 1),
    }).collect()
}

impl App {
    pub(super) fn bluetooth_rows(&self) -> Vec<(SId, SettingData)> {
        let s = &self.sys;
        let busy = |id: SId| self.sys_busy(id);
        let mut rows = Vec::new();
        let absent = |value: String, help: String| {
            let mut r = row(4, &tr!("Bluetooth"));
            (r.value, r.help, r.plain) = (value.into(), help.into(), true);
            vec![(SId::BtRadio, r)]
        };
        match s.bt.radio {
            Radio::Unknown => return rows,
            Radio::Missing => return absent(tr!("Not on this PC"), tr!("Wired controllers work as they are · a USB Bluetooth adapter adds wireless ones")),
            Radio::Silent => return absent(tr!("Not running"), tr!("The adapter is there, but the system's Bluetooth service (BlueZ) doesn't answer")),
            Radio::Off | Radio::On => {}
        }
        let on = s.bt.radio == Radio::On;
        let mut r = row(2, &tr!("Bluetooth"));
        r.on = on != busy(SId::BtRadio).is_some();
        r.help = if on { tr!("For wireless controllers and headphones") } else { tr!("Turn it on for wireless controllers and headphones") }.into();
        rows.push((SId::BtRadio, r));
        if !on { return rows; }

        for (i, (d, name)) in s.bt.paired.iter().zip(names(&s.bt.paired)).enumerate() {
            let id = SId::BtDevice(i as u16);
            let mut r = row(4, &name);
            r.lead = d.kind.icon().into();
            (r.value, r.value_kind) = match (busy(id), d.connected, d.battery) {
                (Some(text), ..) => (text.into(), 0),
                (None, true, Some(n)) => (tr!("Connected · {n}%", n).into(), 1),
                (None, true, None) => (tr!("Connected").into(), 1),
                (None, false, _) => (tr!("Not connected").into(), 0),
            };
            if i == 0 { r.group = tr!("Your devices").into(); }
            rows.push((id, r));
        }

        let mut r = row(4, &tr!("Pair a controller or headset"));
        (r.value, r.value_kind) = match busy(SId::BtPair) {
            // Counting down, so a long search never looks stuck.
            Some(_) => (tr!("Searching · {} s", (s.scan_until - crate::util::now_secs()).ceil().max(1.0)).into(), 0),
            None => (tr!("Search").into(), 3),
        };
        r.help = tr!("DualSense: hold PS and Create until the light flashes · Xbox: hold the pair button").into();
        r.group = tr!("Add a device").into();
        rows.push((SId::BtPair, r));
        for (i, (d, name)) in s.found.iter().zip(names(&s.found)).enumerate() {
            let id = SId::BtFound(i as u16);
            let mut r = row(4, &name);
            r.lead = d.kind.icon().into();
            (r.value, r.value_kind) = match busy(id) { Some(text) => (text.into(), 0), None => (tr!("Pair").into(), 3) };
            rows.push((id, r));
        }
        rows
    }

    pub(super) fn bluetooth_activate(&mut self, id: SId) -> bool {
        match id {
            SId::BtRadio => {
                if self.sys.busy.is_some() { return true; }
                match self.sys.bt.radio {
                    // Whatever is connected goes with it: said first.
                    Radio::On if self.sys.bt.paired.iter().any(|d| d.connected) => self.sys_ask(NetAsk::BluetoothOff),
                    Radio::On => self.bluetooth_power(false),
                    Radio::Off => self.bluetooth_power(true),
                    _ => {}
                }
            }
            SId::BtPair => {
                if self.sys.busy.is_some() { return true; }
                audio::play(Sound::Select);
                self.sys.scan_until = crate::util::now_secs() + SEARCH as f64;
                self.sys.scan_tick.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), || with_app(|app| app.sys_show()));
                self.sys.found.clear();
                self.sys_task(SId::BtPair, &tr!("Searching…"), |app, found: Vec<Device>| {
                    app.sys.scan_tick.stop();
                    if found.is_empty() {
                        app.note_setting(SId::BtPair, &tr!("Nothing found: put the controller in pairing mode, then search again"), 0);
                    }
                    app.sys.found = found;
                    app.sys_changed();
                }, || bluetooth::scan(SEARCH, |found| {
                    let _ = slint::invoke_from_event_loop(move || with_app(move |app| if !app.sys_covered() { app.sys.found = found; app.sys_show(); }));
                }));
            }
            SId::BtFound(i) => {
                let Some(d) = self.sys.found.get(i as usize).cloned() else { return true };
                // Found while the search still goes on: it ends by itself in a moment.
                if self.sys.busy.is_some() {
                    audio::play(Sound::Error);
                    self.note_setting_named(id, &d.name, &tr!("Still searching: pair it once the search ends"), 0);
                    self.refresh_settings();
                    return true;
                }
                audio::play(Sound::Select);
                let address = d.address.clone();
                self.sys_task(id, &tr!("Pairing…"), move |app, r: Result<(), String>| {
                    match r {
                        Ok(()) => {
                            audio::play(Sound::Complete);
                            app.sys.found.retain(|f| f.address != d.address);
                            // Listed (and selected) at once: its row among the found is gone.
                            if !app.sys.bt.paired.iter().any(|p| p.address == d.address) { app.sys.bt.paired.insert(0, Device { connected: true, ..d.clone() }); }
                            if app.overlay == Overlay::Settings {
                                app.refresh_settings();
                                if let Some(i) = app.sys.bt.paired.iter().position(|p| p.address == d.address) { app.select_setting(SId::BtDevice(i as u16)); }
                            }
                        }
                        Err(e) => { audio::play(Sound::Error); app.note_setting_named(id, &d.name, &tr!("Couldn't pair: {e}", e), 2) }
                    }
                    app.sys_changed();
                }, move || bluetooth::pair(&address));
            }
            SId::BtDevice(i) => {
                let Some(d) = self.sys.bt.paired.get(i as usize).cloned() else { return true };
                if self.sys.busy.is_some() { return true; }
                // The setup has one thing to do with it.
                if self.in_setup() { if !d.connected { self.device_connect(&d.address); } return true; }
                let first = if d.connected { ("sys_leave", tr!("Disconnect"), false) } else { ("sys_connect", tr!("Connect"), false) };
                let name = names(&self.sys.bt.paired).swap_remove(i as usize);
                self.sys_menu(Chosen::Device(d.address), &name, vec![first, ("sys_forget", tr!("Forget this device"), true)]);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn device_menu_choice(&mut self, address: &str, act: &str) {
        match act {
            "sys_connect" => self.device_connect(address),
            "sys_leave" => self.device_task(address, &tr!("Disconnecting…"), |e| tr!("Couldn't disconnect: {e}", e), bluetooth::disconnect),
            "sys_forget" => self.device_task(address, &tr!("Forgetting…"), |e| tr!("Couldn't forget it: {e}", e), bluetooth::forget),
            _ => {}
        }
    }

    fn device_connect(&mut self, address: &str) {
        self.device_task(address, &tr!("Connecting…"), |e| tr!("Couldn't connect: {e}", e), bluetooth::connect);
    }

    /// Do `job` with a paired device, `text` on its row meanwhile; what failed is said there.
    fn device_task(&mut self, address: &str, text: &str, failed: fn(String) -> String, job: fn(&str) -> Result<(), String>) {
        let Some(i) = self.sys.bt.paired.iter().position(|d| d.address == address) else { return };
        audio::play(Sound::Select);
        let (address, label) = (address.to_string(), names(&self.sys.bt.paired).swap_remove(i));
        let id = SId::BtDevice(i as u16);
        self.sys_task(id, text, move |app, r: Result<(), String>| {
            if let Err(e) = r { audio::play(Sound::Error); app.note_setting_named(id, &label, &failed(e), 2); }
            app.sys_changed();
        }, move || job(&address));
    }

    pub(super) fn bluetooth_power(&mut self, on: bool) {
        audio::play(if on { Sound::ToggleOn } else { Sound::ToggleOff });
        self.sys_task(SId::BtRadio, "…", move |app, r: Result<(), String>| {
            match r {
                Ok(()) => {
                    app.sys.bt.radio = if on { Radio::On } else { Radio::Off };
                    app.sys.found.clear();
                    if !on { for d in &mut app.sys.bt.paired { d.connected = false; } }
                }
                Err(e) => app.note_setting(SId::BtRadio, &tr!("Couldn't change it: {error}", error = e), 2),
            }
            app.sys_changed();
        }, move || bluetooth::set_power(on));
    }

    pub(super) fn bluetooth_off_words(&self) -> String {
        off_words(&self.sys.bt.paired)
    }

    /// Pairing a controller here is worth a page of the setup: there's Bluetooth, and no controller yet.
    pub fn pairs_controllers(&self) -> bool {
        match self.sys.bt.radio {
            // Not looked at yet: the adapter alone says.
            Radio::Unknown => bluetooth::adapter(),
            Radio::On | Radio::Off => !self.sys.bt.paired.iter().any(|d| d.kind == Kind::Pad),
            Radio::Missing | Radio::Silent => false,
        }
    }
}

/// What turning Bluetooth off takes away: who it cuts off, and that the controller in hand can't bring
/// it back.
fn off_words(paired: &[Device]) -> String {
    let on: Vec<&Device> = paired.iter().filter(|d| d.connected).collect();
    let mut words = tr!("Disconnects: {}.", on.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "));
    if on.iter().any(|d| d.kind == Kind::Pad) { words = format!("{words} {}", tr!("To turn it on again you'll need a cable for the controller, or a keyboard or mouse.")); }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, kind: Kind, connected: bool) -> Device {
        Device { name: name.into(), kind, connected, ..Default::default() }
    }

    #[test]
    fn two_controllers_alike_are_told_apart() {
        let list = ["DualSense", "EarFun", "DualSense", "DualSense"].map(|n| device(n, Kind::Pad, false));
        assert_eq!(names(&list), ["DualSense", "EarFun", "DualSense (2)", "DualSense (3)"]);
    }

    #[test]
    fn turning_bluetooth_off_names_what_goes_and_warns_whoever_holds_a_controller() {
        let words = off_words(&[device("EarFun", Kind::Sound, true), device("Xbox", Kind::Pad, false)]);
        assert_eq!(words, "Disconnects: EarFun.");
        assert!(off_words(&[device("DualSense", Kind::Pad, true)]).contains("cable for the controller"));
    }
}

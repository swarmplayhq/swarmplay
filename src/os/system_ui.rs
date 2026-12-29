//! What Settings knows of the system it runs on: the network (net_ui.rs), Bluetooth (bt_ui.rs) and, on
//! SwarmPlayOS, its updates and its installer. The tools behind them are slow and run off the UI
//! thread: Settings shows what they last said, read again every few seconds while it's open.

use crate::app::*;
use crate::settings::SId;
use crate::os::bluetooth::{self, Bluetooth, Device};
use crate::os::net::{self, Details, Net, Saved, Wifi};
use crate::os::power::Power;
use crate::os::system::{self, Update};
use crate::SettingData;
use tr::tr;

/// How often what's on screen is read again, in seconds.
const POLL: f64 = 4.0;

#[derive(Default)]
pub struct SysUi {
    pub net: Net,
    /// The Wi-Fi networks around, in the order they're listed.
    pub wifi: Vec<Wifi>,
    pub saved: Vec<Saved>,
    /// "More networks…" was pressed: the list shows them all, not only the first few.
    pub wifi_all: bool,
    /// Looking around for networks, and when that last ended.
    pub looking: bool,
    pub looked: f64,
    /// What the connection is, under its card (None: folded).
    pub details: Option<Details>,
    pub bt: Bluetooth,
    /// Devices in pairing mode found by the last search.
    pub found: Vec<Device>,
    pub update: Option<Update>,
    /// Something in progress, shown on its row: (row, text).
    pub busy: Option<(SId, String)>,
    /// What the small menu open is about, and what the card asks before doing.
    pub chosen: Option<Chosen>,
    pub ask: Option<NetAsk>,
    /// While searching for devices: when the search ends, and a timer counting down to it.
    pub scan_until: f64,
    pub scan_tick: slint::Timer,
    polling: bool,
    pub polled: f64,
    /// Bumped when the launcher itself changes the system (joins a network, pairs): a reading
    /// started before that is out of date and is read again.
    epoch: u32,
    /// Something changed while a menu or a card was over the rows: they're made again once it goes.
    stale: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Chosen {
    /// A Wi-Fi network, by name.
    Wifi(String),
    /// A paired device, by address.
    Device(String),
}

/// What's asked first, because it can cut someone off: from the internet, or from their controller.
#[derive(Clone, Debug, PartialEq)]
pub enum NetAsk {
    WifiOff,
    Leave,
    Forget(String),
    BluetoothOff,
}

pub(super) fn row(kind: i32, label: &str) -> SettingData {
    SettingData { kind, label: label.into(), ..Default::default() }
}

impl App {
    /// Read the system's state in the background (at most every few seconds), then refresh Settings.
    pub fn sys_poll(&mut self) {
        if cfg!(windows) { return; }
        if !self.sys_covered() && std::mem::take(&mut self.sys.stale) { self.refresh_settings(); }
        let now = crate::util::now_secs();
        // Networks come and go: looked for again while their page is in front.
        if self.on_net_page() && self.sys.busy.is_none() && now - self.sys.looked > crate::os::net_ui::LOOK_EVERY { self.wifi_look(); }
        if self.sys.polling || now - self.sys.polled < POLL { return; }
        self.sys.polling = true;
        let (epoch, details) = (self.sys.epoch, self.sys.details.is_some());
        std::thread::spawn(move || {
            let (net, wifi) = net::read();
            let saved = if net.wifi_device.is_empty() { Ok(Vec::new()) } else { net::saved() };
            let details = (details && !net.device.is_empty()).then(|| net::details(&net.device));
            let bt = bluetooth::read();
            // rpm-ostree is on other systems too (Bazzite), which update themselves their own way.
            let update = if system::on_os() { system::update_status() } else { None };
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.sys.polling = false;
                // Out of date already, or it would move the rows under a menu about one of them.
                if app.sys.epoch != epoch || app.sys_covered() {
                    app.sys.polled = 0.0;
                    return if app.sys.epoch != epoch { app.sys_poll() };
                }
                app.sys.polled = crate::util::now_secs();
                let mut changed = app.sys.net != net || app.sys.bt != bt || app.sys.update != update;
                (app.sys.net, app.sys.bt, app.sys.update) = (net, bt, update);
                if let Ok(saved) = saved { changed |= app.sys.saved != saved; app.sys.saved = saved; }
                if app.sys.details.is_some() && app.sys.details != details { (app.sys.details, changed) = (details, true); }
                changed |= app.wifi_listed(wifi);
                if changed { app.sys_show(); }
            }));
        });
    }

    /// A menu or a card is over Settings or the setup: their rows stay as they are under it.
    pub(super) fn sys_covered(&self) -> bool {
        let rows = |o: Overlay| matches!(o, Overlay::Settings | Overlay::Onboard);
        !rows(self.overlay) && self.stack.iter().any(|s| rows(s.0))
    }

    /// Show what changed, where these rows are.
    pub(super) fn sys_show(&mut self) {
        if self.sys_covered() { self.sys.stale = true; }
        else if matches!(self.overlay, Overlay::Settings | Overlay::Onboard) { self.refresh_settings(); }
    }

    /// The system's rows: Settings puts the network's in Network, Bluetooth's in Controllers and
    /// SwarmPlayOS's update in System.
    pub fn system_rows(&self) -> Vec<(SId, SettingData)> {
        let mut rows = Vec::new();
        if cfg!(windows) { return rows; }
        if system::on_usb() {
            let mut r = row(4, &tr!("Install SwarmPlayOS on this PC"));
            (r.value, r.value_kind) = (tr!("Start").into(), 3);
            r.help = tr!("You're running SwarmPlayOS from the USB stick · installing erases the disk you choose").into();
            rows.push((SId::InstallOs, r));
        }
        rows.extend(self.net_rows());
        rows.extend(self.bluetooth_rows());
        if let Some(u) = &self.sys.update {
            let mut r = row(4, "SwarmPlayOS");
            (r.value, r.value_kind, r.help) = match &u.staged {
                Some(next) => (tr!("Restart to update to {next}", next).into(), 3, tr!("Press to restart and update · now running {}", u.version).into()),
                None => (tr!("{} · Up to date", u.version).into(), 1, tr!("Updates download by themselves and wait for a restart").into()),
            };
            rows.push((SId::SystemUpdate, r));
        }
        // Whatever is in progress turns a spinner on its row.
        if let Some((id, _)) = &self.sys.busy {
            for (_, r) in rows.iter_mut().filter(|(row_id, _)| row_id == id) { r.busy = true; }
        }
        rows
    }

    /// What row `id` is busy with.
    pub(super) fn sys_busy(&self, id: SId) -> Option<String> {
        self.sys.busy.as_ref().filter(|(b, _)| *b == id).map(|(_, t)| t.clone())
    }

    /// Press a system row. False: not one of these.
    pub fn system_activate(&mut self, id: SId) -> bool {
        match id {
            SId::SystemUpdate => {
                if self.sys.update.as_ref().is_some_and(|u| u.staged.is_some()) { self.power_ask(Power::Update); }
                true
            }
            SId::InstallOs => { crate::audio::play(crate::audio::Sound::Select); self.os_install_open(); self.refresh_settings(); true }
            SId::Restart => { self.power_ask(Power::Restart); true }
            SId::ShutDown => { self.power_ask(Power::ShutDown); true }
            _ => self.net_activate(id) || self.bluetooth_activate(id),
        }
    }

    /// The small menu over a network or a device: what can be done with it.
    pub(super) fn sys_menu(&mut self, about: Chosen, title: &str, items: Vec<(&'static str, String, bool)>) {
        self.sys.chosen = Some(about);
        self.menu_target = None;
        self.menu_download = None;
        self.menu_actions = items.into_iter().map(|(id, label, danger)| ActionDef { id, label, icon: "", primary: false, danger, round: false }).collect();
        crate::audio::play(crate::audio::Sound::Menu);
        self.ui().st().set_menu_anchor(0);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        self.push_menu(title);
    }

    /// A choice in that menu (its id starts with "sys_").
    pub fn sys_menu_choice(&mut self, act: &str) {
        match self.sys.chosen.take() {
            Some(Chosen::Wifi(ssid)) => self.wifi_menu_choice(&ssid, act),
            Some(Chosen::Device(address)) => self.device_menu_choice(&address, act),
            None => {}
        }
    }

    /// Ask before what could cut someone off (the Power card, on Cancel).
    pub(super) fn sys_ask(&mut self, what: NetAsk) {
        self.sys.ask = Some(what);
        self.power_ask(Power::Net);
    }

    /// The card's words, button and icon.
    pub fn sys_ask_words(&self) -> (String, String, String) {
        match &self.sys.ask {
            Some(NetAsk::BluetoothOff) => (tr!("Turn Bluetooth off?"), self.bluetooth_off_words(), tr!("Turn off")),
            Some(NetAsk::WifiOff) => (tr!("Turn Wi-Fi off?"), self.net_loss_words().unwrap_or_default(), tr!("Turn off")),
            Some(NetAsk::Leave) => (tr!("Disconnect from {}?", self.sys.net.link.wifi), self.net_loss_words().unwrap_or_default(), tr!("Disconnect")),
            Some(NetAsk::Forget(ssid)) => (tr!("Forget {}?", ssid), self.net_loss_words().unwrap_or_default(), tr!("Forget")),
            None => Default::default(),
        }
    }

    /// Answered yes.
    pub fn sys_ask_go(&mut self) {
        match self.sys.ask.take() {
            Some(NetAsk::BluetoothOff) => self.bluetooth_power(false),
            Some(NetAsk::WifiOff) => self.wifi_power(false),
            Some(NetAsk::Leave) => self.wifi_leave(),
            Some(NetAsk::Forget(ssid)) => self.wifi_forget(&ssid),
            None => {}
        }
    }

    /// The launcher changed the system: read it again now.
    pub fn sys_changed(&mut self) {
        self.sys.epoch += 1;
        self.sys.polled = 0.0;
        self.sys_poll();
    }

    /// Run `job` off the UI thread with `text` on row `id`, then `done` with its result.
    pub(super) fn sys_task<T: Send + 'static>(&mut self, id: SId, text: &str, done: impl FnOnce(&mut App, T) + Send + 'static,
        job: impl FnOnce() -> T + Send + 'static) {
        self.sys.busy = Some((id, text.into()));
        self.sys_show();
        std::thread::spawn(move || {
            let value = job();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.sys.busy = None;
                done(app, value);
                app.sys_show();
            }));
        });
    }
}

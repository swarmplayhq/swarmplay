//! Bluetooth, through BlueZ's `bluetoothctl`: its adapter on or off, the controllers and headphones
//! paired with this PC, finding and pairing new ones. On SwarmPlayOS and on any Linux desktop with an
//! adapter and BlueZ running. Everything here waits on the system: call it off the UI thread.

use super::system::{run, run_for};
use std::collections::HashMap;
use std::sync::Mutex;
use tr::tr;

/// What a device is, from the icon BlueZ gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Pad,
    Sound,
    Keyboard,
    Mouse,
    #[default]
    Other,
}

impl Kind {
    fn of(icon: &str) -> Kind {
        match icon {
            "input-gaming" => Kind::Pad,
            i if i.starts_with("audio-") => Kind::Sound,
            "input-keyboard" => Kind::Keyboard,
            "input-mouse" | "input-tablet" => Kind::Mouse,
            _ => Kind::Other,
        }
    }

    /// Its drawing (ui/theme.slint Icons.get).
    pub fn icon(self) -> &'static str {
        match self { Kind::Pad => "gamepad", Kind::Sound => "headphones", Kind::Keyboard => "keyboard", Kind::Mouse => "mouse", Kind::Other => "bluetooth" }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub address: String,
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    /// In percent, when it says.
    pub battery: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radio {
    /// Not looked at yet.
    #[default]
    Unknown,
    /// This PC has no adapter.
    Missing,
    /// It has one, but BlueZ doesn't answer (its service is off, or it isn't installed).
    Silent,
    Off,
    On,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    pub radio: Radio,
    /// The connected ones first, then as BlueZ lists them.
    pub paired: Vec<Device>,
}

/// This PC has a Bluetooth adapter.
pub fn adapter() -> bool {
    // Screenshots, on a PC with one or without (scripts/ui_matrix.py): a file that stands for it.
    if let Some(file) = std::env::var_os("SWARMPLAY_BLUETOOTH") { return std::path::Path::new(&file).exists(); }
    cfg!(unix) && std::fs::read_dir("/sys/class/bluetooth").is_ok_and(|d| d.flatten().any(|e| is_adapter(&e.file_name().to_string_lossy())))
}

/// "hci0": an adapter; "hci0:256" is a connection on it.
fn is_adapter(name: &str) -> bool {
    name.strip_prefix("hci").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Bluetooth as it is now.
pub fn read() -> Bluetooth {
    if !cfg!(unix) || !adapter() { return Bluetooth { radio: Radio::Missing, paired: Vec::new() }; }
    let radio = run_for(5, "bluetoothctl", &["show"]).map_or(Radio::Silent, |t| parse_show(&t));
    if matches!(radio, Radio::Silent) { return Bluetooth { radio, paired: Vec::new() }; }
    let paired = run("bluetoothctl", &["devices", "Paired"]).map(|t| parse_devices(&t)).unwrap_or_default();
    // Before BlueZ 5.65 it had a word of its own.
    let paired = if paired.is_empty() { run("bluetoothctl", &["paired-devices"]).map(|t| parse_devices(&t)).unwrap_or_default() } else { paired };
    // Which are connected, in one question; an older BlueZ is asked about each.
    let connected = run("bluetoothctl", &["devices", "Connected"]).ok().map(|t| parse_devices(&t));
    let mut list: Vec<Device> = paired.into_iter().map(|d| {
        let known = KINDS.lock().ok().and_then(|k| k.as_ref()?.get(&d.address).copied());
        match (&connected, known) {
            (Some(on), Some(kind)) if !on.iter().any(|c| c.address == d.address) => Device { kind, ..d },
            _ => about(d),
        }
    }).collect();
    list.sort_by_key(|d| !d.connected);
    Bluetooth { radio, paired: list }
}

/// What each device is: asked once.
static KINDS: Mutex<Option<HashMap<String, Kind>>> = Mutex::new(None);

fn parse_show(text: &str) -> Radio {
    let line = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)).map(str::trim);
    match line("Powered:") { Some("yes") => Radio::On, Some(_) => Radio::Off, None => Radio::Silent }
}

fn parse_devices(text: &str) -> Vec<Device> {
    text.lines().filter_map(|l| {
        let rest = l.trim().strip_prefix("Device ")?;
        let (address, name) = rest.split_once(' ').unwrap_or((rest, ""));
        // Unnamed devices show their address again (with dashes): not worth listing.
        (address.len() == 17 && !name.is_empty() && name.replace('-', ":") != address)
            .then(|| Device { address: address.into(), name: name.trim().into(), ..Default::default() })
    }).collect()
}

/// The device with what BlueZ knows about it.
fn about(d: Device) -> Device {
    let Ok(text) = run("bluetoothctl", &["info", &d.address]) else { return d };
    let d = parse_info(&text, d);
    if let Ok(mut kinds) = KINDS.lock() { kinds.get_or_insert_default().insert(d.address.clone(), d.kind); }
    d
}

fn parse_info(text: &str, d: Device) -> Device {
    let line = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)).map(str::trim);
    Device {
        kind: line("Icon:").map_or(Kind::Other, Kind::of),
        connected: line("Connected:") == Some("yes"),
        // "0x50 (80)"
        battery: line("Battery Percentage:").and_then(|v| v.split_once('(')).and_then(|(_, n)| n.trim_end_matches(')').parse().ok()).filter(|p| *p <= 100),
        ..d
    }
}

/// Look for devices in pairing mode for `seconds`; `each` gets the new ones as they turn up,
/// controllers first.
pub fn scan(seconds: u32, mut each: impl FnMut(Vec<Device>)) -> Vec<Device> {
    if read().radio == Radio::Off { let _ = set_power(true); }
    let paired: Vec<String> = read().paired.into_iter().map(|d| d.address).collect();
    let search = std::thread::spawn(move || { let _ = run_for(seconds as u64 + 5, "bluetoothctl", &["--timeout", &seconds.to_string(), "scan", "on"]); });
    let mut found: Vec<Device> = Vec::new();
    loop {
        let done = search.is_finished();
        let mut new = false;
        for d in run("bluetoothctl", &["devices"]).map(|t| parse_devices(&t)).unwrap_or_default() {
            if !paired.contains(&d.address) && !found.iter().any(|f| f.address == d.address) { found.push(about(d)); new = true; }
        }
        // Stable: within a kind, in the order they turned up.
        if new { found.sort_by_key(|d| d.kind); each(found.clone()); }
        if done { return found; }
        for _ in 0..10 { if search.is_finished() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    }
}

/// Pair, trust (so it reconnects by itself) and connect.
pub fn pair(address: &str) -> Result<(), String> {
    run_for(30, "bluetoothctl", &["--timeout", "25", "pair", address]).map_err(|e| why(&e))?;
    run("bluetoothctl", &["trust", address]).map_err(|e| why(&e))?;
    connect(address)
}

/// Connect a paired device that's on (a controller turned on reconnects by itself; this is for
/// one that didn't, e.g. a headset).
pub fn connect(address: &str) -> Result<(), String> {
    let said = run_for(20, "bluetoothctl", &["--timeout", "15", "connect", address]).map_err(|e| why(&e))?;
    // Out of time, some versions end as if all went well: the device itself is asked.
    let on = said.contains("Connection successful") || run("bluetoothctl", &["info", address]).is_ok_and(|t| parse_info(&t, Device::default()).connected);
    if on { Ok(()) } else { Err(why("page-timeout")) }
}

pub fn disconnect(address: &str) -> Result<(), String> {
    run_for(15, "bluetoothctl", &["disconnect", address]).map(|_| ()).map_err(|e| why(&e))
}

pub fn forget(address: &str) -> Result<(), String> {
    run("bluetoothctl", &["remove", address]).map(|_| ()).map_err(|e| why(&e))
}

pub fn set_power(on: bool) -> Result<(), String> {
    // Turned off by the desktop's own switch, it's blocked: BlueZ alone can't turn it on.
    if on { let _ = run_for(5, "rfkill", &["unblock", "bluetooth"]); }
    let ask = || run("bluetoothctl", &["power", if on { "on" } else { "off" }]).map(|_| ());
    // Just unblocked, the adapter takes a moment to come back.
    ask().or_else(|e| { if !on { return Err(e); } std::thread::sleep(std::time::Duration::from_millis(1200)); ask() }).map_err(|e| why(&e))
}

/// BlueZ's reason in the player's language; one not known here stays as it came.
fn why(e: &str) -> String {
    let has = |parts: &[&str]| parts.iter().any(|p| e.contains(p));
    if has(&["page-timeout", "Host is down", "ConnectionAttemptFailed", "not available", "le-connection-abort", "didn't answer"]) { tr!("it didn't answer. Is it on, and near?") }
    else if has(&["Authentication", "Rejected"]) { tr!("it turned this PC down. Put it in pairing mode and try again") }
    else if has(&["Blocked", "rfkill"]) { tr!("a switch or key on the PC keeps Bluetooth off") }
    else if has(&["profile-unavailable", "NotReady"]) { tr!("this PC isn't ready for it. Try again in a moment") }
    else { e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_adapter() {
        assert_eq!(parse_show("Controller A8:41:F4:00:00:01 (public)\n\tName: pc\n\tPowered: yes\n\tPowerState: on\n"), Radio::On);
        assert_eq!(parse_show("Controller A8:41:F4:00:00:01 (public)\n\tPowered: no\n\tPowerState: off-blocked\n"), Radio::Off);
        assert_eq!(parse_show("No default controller available\n"), Radio::Silent);
        assert!(is_adapter("hci0") && !is_adapter("hci0:256") && !is_adapter("hci"));
    }

    #[test]
    fn reads_bluetooth_devices() {
        let text = "Device 70:5A:6F:6D:EF:70 EarFun Wave Pro\nDevice A0:5A:5C:11:22:33 DualSense Wireless Controller\nDevice 4C:11:22:33:44:55 4C-11-22-33-44-55\n";
        assert_eq!(parse_devices(text).iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["EarFun Wave Pro", "DualSense Wireless Controller"]);
    }

    #[test]
    fn a_device_says_what_it_is_and_its_battery() {
        let d = parse_info("Device A0:5A:5C:11:22:33 (public)\n\tName: DualSense\n\tIcon: input-gaming\n\tConnected: yes\n\tBattery Percentage: 0x50 (80)\n", Device::default());
        assert_eq!((d.kind, d.connected, d.battery), (Kind::Pad, true, Some(80)));
        let d = parse_info("Device 70:5A:6F:6D:EF:70 (public)\n\tIcon: audio-headset\n\tConnected: no\n", Device::default());
        assert_eq!((d.kind, d.connected, d.battery), (Kind::Sound, false, None));
        assert_eq!(parse_info("", Device::default()).kind, Kind::Other);
    }

    #[test]
    fn a_failure_is_told_in_a_players_words() {
        assert!(why("Failed to connect: org.bluez.Error.Failed br-connection-page-timeout").contains("Is it on"));
        assert!(why("Failed to pair: org.bluez.Error.AuthenticationFailed").contains("pairing mode"));
        assert_eq!(why("something new"), "something new");
    }
}

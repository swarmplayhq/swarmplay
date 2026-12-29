//! The network, through NetworkManager's `nmcli`: what this PC is connected to, the Wi-Fi networks
//! around, joining, leaving and forgetting one, and whether the internet answers. On SwarmPlayOS and
//! on any Linux desktop where NetworkManager runs (`Net::running`; installed isn't enough). Everything
//! here waits on the system: call it off the UI thread.
//!
//! A password goes to nmcli the way a person types it (`--ask`, over its stdin), never as an argument:
//! those can be read by every program on the PC. Nothing here logs what nmcli prints.

use super::system::{run, run_for, run_with};
use std::collections::HashSet;
use tr::tr;

/// How long to wait for a network to let us in: a router that's slow to give an address takes 20 s.
const JOIN_SECS: u64 = 45;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    /// "Wi-Fi", "Cable" or empty for none.
    pub kind: &'static str,
    /// The Wi-Fi network's name (or the cable's connection).
    pub name: String,
    /// The Wi-Fi network connected too, even when a cable is the one in use.
    pub wifi: String,
}

/// How far this connection gets, as NetworkManager last saw it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    /// It doesn't look (some systems turn the check off).
    #[default]
    Unknown,
    Internet,
    /// A hotel's or café's page wants a sign-in first.
    SignIn,
    /// The network is there, the internet isn't.
    Nothing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    /// NetworkManager answers.
    pub running: bool,
    pub link: Network,
    /// The interface the connection in use is on.
    pub device: String,
    /// The Wi-Fi interface it manages ("": no Wi-Fi hardware, or something else looks after it).
    pub wifi_device: String,
    pub wifi_on: bool,
    /// Off by a switch or key on the PC itself: no program can turn it on.
    pub wifi_blocked: bool,
    pub reach: Reach,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub ssid: String,
    pub signal: u8,
    pub secured: bool,
    /// The old WEP security, whose passwords can be as short as 5 characters.
    pub wep: bool,
    /// A company's or school's (802.1X): it wants a user name and certificates, not just a password.
    pub enterprise: bool,
    pub in_use: bool,
    /// In MHz: 2412–2484, 5000s, 6000s.
    pub freq: u32,
}

impl Wifi {
    /// Signal bars (1–4).
    pub fn bars(&self) -> i32 {
        match self.signal { 75.. => 4, 50..=74 => 3, 30..=49 => 2, _ => 1 }
    }

    /// The signal in a word, as many as the bars.
    pub fn strength(&self) -> String {
        match self.bars() { 4 => tr!("Strong"), 3 => tr!("Good"), _ => tr!("Weak") }
    }

    pub fn band(&self) -> &'static str {
        match self.freq { 0 => "", 1..=2999 => "2.4 GHz", 3000..=5924 => "5 GHz", _ => "6 GHz" }
    }
}

/// A Wi-Fi network NetworkManager remembers (its password with it).
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub uuid: String,
    pub ssid: String,
}

/// Split one line of `nmcli -t` output: fields are ':'-separated, with '\:' inside a field.
fn fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => fields.last_mut().unwrap().extend(chars.next()),
            ':' => fields.push(String::new()),
            c => fields.last_mut().unwrap().push(c),
        }
    }
    fields
}

// ------------------------------------------------------------------ as it stands

/// The network as it is now, and the Wi-Fi networks last heard (no new search: that's `scan`).
pub fn read() -> (Net, Vec<Wifi>) {
    if !cfg!(unix) { return Default::default(); }
    let Ok(status) = run("nmcli", &["-t", "-f", "RUNNING,CONNECTIVITY,WIFI-HW,WIFI", "general", "status"]) else { return Default::default() };
    let devices = run("nmcli", &["-t", "-f", "TYPE,STATE,CONNECTION,DEVICE", "device"]).unwrap_or_default();
    let mut net = parse_net(&status, &devices);
    let list = if net.wifi_device.is_empty() || !net.wifi_on { Vec::new() } else { list("no").unwrap_or_default() };
    // The connection can have been given any name: the network's own is what people know.
    if let Some(w) = list.iter().find(|w| w.in_use) {
        if net.link.kind == "Wi-Fi" { net.link.name = w.ssid.clone(); }
        net.link.wifi = w.ssid.clone();
    }
    (net, list)
}

pub fn network() -> Network {
    read().0.link
}

fn parse_net(status: &str, devices: &str) -> Net {
    let s = fields(status.lines().next().unwrap_or(""));
    if s.len() < 4 || s[0] != "running" { return Net::default(); }
    let rows: Vec<Vec<String>> = devices.lines().map(fields).filter(|f| f.len() >= 4).collect();
    let connected = |kind: &str| rows.iter().find(|f| f[0] == kind && f[1] == "connected");
    let (cable, wifi) = (connected("ethernet"), connected("wifi"));
    let wifi_name = wifi.map(|f| f[2].clone()).unwrap_or_default();
    // A cable is used before Wi-Fi.
    let link = match (cable, wifi) {
        (Some(c), _) => Network { kind: "Cable", name: c[2].clone(), wifi: wifi_name },
        (None, Some(_)) => Network { kind: "Wi-Fi", name: wifi_name.clone(), wifi: wifi_name },
        _ => Network::default(),
    };
    Net {
        running: true,
        device: cable.or(wifi).map(|f| f[3].clone()).unwrap_or_default(),
        wifi_device: wifi.or_else(|| rows.iter().find(|f| f[0] == "wifi" && f[1] != "unmanaged")).map(|f| f[3].clone()).unwrap_or_default(),
        wifi_on: s[3] == "enabled",
        wifi_blocked: s[2] == "disabled",
        reach: parse_reach(&s[1]),
        link,
    }
}

fn parse_reach(word: &str) -> Reach {
    match word.trim() { "full" => Reach::Internet, "portal" => Reach::SignIn, "limited" | "none" => Reach::Nothing, _ => Reach::Unknown }
}

fn list(rescan: &str) -> Result<Vec<Wifi>, String> {
    run_for(30, "nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY,FREQ", "device", "wifi", "list", "--rescan", rescan]).map(|t| parse_wifi(&t))
}

/// On 2.4 GHz, a faster network of the same home that's in range: one this PC remembers, or the
/// same name but for its band ("Casa_2G" and "Casa_5G"). Never just any neighbour's.
pub fn faster_band(list: &[Wifi], saved: &[Saved]) -> Option<Wifi> {
    let now = list.iter().find(|w| w.in_use && w.band() == "2.4 GHz")?;
    let home = without_band(&now.ssid);
    let known = |w: &Wifi| saved.iter().any(|s| s.ssid == w.ssid);
    list.iter()
        .filter(|w| !w.in_use && w.freq >= 3000 && w.signal >= FASTER_SIGNAL)
        .filter(|w| known(w) || (!w.enterprise && !home.is_empty() && without_band(&w.ssid) == home))
        .max_by_key(|w| (known(w), w.signal)).cloned()
}

/// 5 GHz fades sooner with distance: weaker than this it may be no faster.
const FASTER_SIGNAL: u8 = 45;

/// A network's name without what says its band, to tell a router's two networks are the same home's.
fn without_band(ssid: &str) -> String {
    static BAND: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(||
        regex::Regex::new(r"(?:^|[^a-z0-9])(?:2[.,]?4|2|5|6)\s?g(?:hz)?|(?:2[.,]?4|2|5|6)\s?g(?:hz)?$|[^a-z0-9]2[.,]4$").unwrap());
    BAND.replace_all(&ssid.to_lowercase(), "").chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Look around for Wi-Fi networks (a few seconds): the one in use, then the strongest, one entry per name.
pub fn scan() -> Result<Vec<Wifi>, String> {
    list("yes")
}

fn parse_wifi(text: &str) -> Vec<Wifi> {
    let mut list: Vec<Wifi> = text.lines().map(fields).filter(|f| f.len() >= 4 && !f[1].is_empty()).map(|f| Wifi {
        in_use: f[0] == "*",
        ssid: f[1].clone(),
        signal: f[2].parse().unwrap_or(0),
        // OWE ("enhanced open") is encrypted, but asks nothing.
        secured: !f[3].is_empty() && f[3] != "--" && !f[3].starts_with("OWE"),
        wep: f[3].contains("WEP"),
        enterprise: f[3].contains("802.1X"),
        freq: f.get(4).and_then(|f| f.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0),
    }).collect();
    list.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal.cmp(&a.signal)));
    let mut seen = HashSet::new();
    list.retain(|w| seen.insert(w.ssid.clone()));
    list
}

/// A new list in the order to show it: the one in use, the saved ones, the others. Those already
/// listed keep their places (`keep`): a network a little stronger than a moment ago mustn't slide
/// under someone's thumb.
pub fn ordered(old: &[Wifi], new: Vec<Wifi>, saved: &[Saved], keep: bool) -> Vec<Wifi> {
    let mut list = new;
    let was = |w: &Wifi| if keep { old.iter().position(|o| o.ssid == w.ssid).unwrap_or(usize::MAX) } else { 0 };
    // Stable: `new` comes strongest first.
    list.sort_by_key(|w| (!w.in_use, !saved.iter().any(|s| s.ssid == w.ssid), was(w)));
    list
}

/// The Wi-Fi networks remembered here, by the name they broadcast (a connection's own name can be
/// anything). Err: it couldn't be read, which isn't "none".
pub fn saved() -> Result<Vec<Saved>, String> {
    let list = run("nmcli", &["-t", "-f", "UUID,TYPE", "connection", "show"])?;
    let uuids: Vec<String> = list.lines().map(fields).filter(|f| f.len() >= 2 && f[1] == "802-11-wireless").map(|mut f| f.swap_remove(0)).collect();
    if uuids.is_empty() { return Ok(Vec::new()); }
    let mut args = vec!["-t", "-f", "connection.uuid,802-11-wireless.ssid", "connection", "show"];
    for u in &uuids { args.extend(["uuid", u.as_str()]); }
    run("nmcli", &args).map(|t| parse_saved(&t))
}

fn parse_saved(text: &str) -> Vec<Saved> {
    let mut out: Vec<Saved> = Vec::new();
    for line in text.lines() {
        // One property a line here, and nothing escaped.
        match line.split_once(':') {
            Some(("connection.uuid", v)) => out.push(Saved { uuid: v.into(), ssid: String::new() }),
            Some(("802-11-wireless.ssid", v)) => if let Some(s) = out.last_mut() { s.ssid = v.into() },
            _ => {}
        }
    }
    out.retain(|s| !s.ssid.is_empty());
    out
}

// ------------------------------------------------------------------ changing it

/// Why a network didn't let us in.
#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// It wants a password: none was given, or this one is wrong.
    Password,
    Other(String),
}

/// What this account may do without an administrator's password (polkit).
#[derive(Clone, Copy, Debug, PartialEq)]
struct May {
    connect: bool,
    /// Save a network for everyone on the PC (an administrator's account, on most systems).
    save_for_all: bool,
}

fn parse_may(text: &str) -> May {
    // Not listed: an older NetworkManager; it says no itself if it must.
    let yes = |what: &str| text.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.strip_prefix("org.freedesktop.NetworkManager.") == Some(what)).is_none_or(|(_, v)| v == "yes");
    May { connect: yes("network-control"), save_for_all: yes("settings.modify.system") }
}

/// nmcli's arguments for a network that isn't saved. `ask`: the password follows, typed.
fn join_args<'a>(ssid: &'a str, wait: &'a str, ask: bool, hidden: bool, private: bool) -> Vec<&'a str> {
    let mut args = vec!["--wait", wait];
    if ask { args.push("--ask"); }
    args.extend(["device", "wifi", "connect", ssid]);
    if hidden { args.extend(["hidden", "yes"]); }
    if private { args.extend(["private", "yes"]); }
    args
}

/// Join a network. `saved`: the one remembered as this uuid (its password with it; one given here takes
/// its place). A network that turns a password down isn't left behind as saved.
pub fn join(ssid: &str, password: &str, hidden: bool, saved: Option<&str>) -> Result<(), Refused> {
    let may = parse_may(&run("nmcli", &["-t", "general", "permissions"]).unwrap_or_default());
    if !may.connect { return Err(Refused::Other(not_allowed())); }
    let (wait, typed) = (JOIN_SECS.to_string(), format!("{password}\n"));
    let ask = !password.is_empty();
    let input = ask.then_some(typed.as_str());
    if let Some(uuid) = saved {
        let mut args = vec!["--wait", wait.as_str()];
        if ask { args.push("--ask"); }
        args.extend(["connection", "up", "uuid", uuid]);
        return run_with(JOIN_SECS + 10, "nmcli", &args, input).map(|_| ()).map_err(|e| refused(&e));
    }
    let before = self::saved().ok();
    // Someone who isn't an administrator keeps it for themselves: that needs nobody's password.
    let args = join_args(ssid, &wait, ask, hidden, !may.save_for_all);
    let result = run_with(JOIN_SECS + 10, "nmcli", &args, input).map(|_| ()).map_err(|e| refused(&e));
    if let (Err(_), Some(before), Ok(after)) = (&result, before, self::saved()) {
        // nmcli leaves it saved, wrong password and all: it would be tried for ever.
        for uuid in added(&before, &after, ssid) { let _ = run("nmcli", &["connection", "delete", "uuid", &uuid]); }
    }
    result
}

/// The connections to `ssid` that weren't there before.
fn added(before: &[Saved], after: &[Saved], ssid: &str) -> Vec<String> {
    after.iter().filter(|s| s.ssid == ssid && !before.contains(s)).map(|s| s.uuid.clone()).collect()
}

fn refused(e: &str) -> Refused {
    // nmcli asking again, once what was typed is used up, is a wrong password.
    const ASKS: [&str; 6] = ["Passwords or encryption keys are required", "Secrets were required", "No valid secrets", "no secrets",
        "802-11-wireless-security", "password for"];
    if ASKS.iter().any(|a| e.contains(a)) { Refused::Password } else { Refused::Other(why(e)) }
}

fn not_allowed() -> String {
    tr!("this account can't change the network. Ask whoever looks after this PC")
}

/// nmcli's reason in the player's language; one not known here stays as it came.
fn why(e: &str) -> String {
    let has = |parts: &[&str]| parts.iter().any(|p| e.contains(p));
    if has(&["Not authorized", "not authorized", "Insufficient privileges", "not have permission"]) { not_allowed() }
    else if has(&["No network with SSID", "network could not be found"]) { tr!("it's out of reach") }
    else if has(&["IP configuration", "ip-config"]) { tr!("the router didn't give this PC an address") }
    else if has(&["Timeout", "timed out", "took too long"]) { tr!("it took too long to answer") }
    else if has(&["No Wi-Fi device"]) { tr!("there's no Wi-Fi on this PC") }
    else { e.to_string() }
}

/// Turn Wi-Fi on or off (its radio, every adapter).
pub fn set_wifi(on: bool) -> Result<(), String> {
    run("nmcli", &["radio", "wifi", if on { "on" } else { "off" }]).map(|_| ()).map_err(|e| why(&e))
}

/// Leave the Wi-Fi network `device` is on, and stay off it: taking the connection down would have
/// NetworkManager join the next one it knows.
pub fn leave(device: &str) -> Result<(), String> {
    run_for(20, "nmcli", &["device", "disconnect", device]).map(|_| ()).map_err(|e| why(&e))
}

/// Forget a network: every connection saved for it.
pub fn forget(ssid: &str) -> Result<(), String> {
    for s in saved()?.iter().filter(|s| s.ssid == ssid) {
        run_for(20, "nmcli", &["connection", "delete", "uuid", &s.uuid]).map_err(|e| why(&e))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ what it is, and whether it works

/// What this connection is, for whoever helps someone over the phone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub address: String,
    pub router: String,
    pub dns: String,
    pub mac: String,
}

pub fn details(device: &str) -> Details {
    run("nmcli", &["-t", "-f", "GENERAL.HWADDR,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS,IP6.ADDRESS,IP6.GATEWAY,IP6.DNS", "device", "show", device])
        .map(|t| parse_details(&t)).unwrap_or_default()
}

fn parse_details(text: &str) -> Details {
    let all = |key: &str| -> Vec<String> {
        text.lines().filter_map(|l| l.split_once(':')).filter(|(k, v)| k.split('[').next() == Some(key) && !v.is_empty() && *v != "--")
            .map(|(_, v)| v.split('/').next().unwrap_or(v).to_string()).collect()
    };
    // The everyday one first; the newer kind only where it's all there is.
    let first = |four: &str, six: &str| all(four).into_iter().next().or_else(|| all(six).into_iter().next()).unwrap_or_default();
    let dns = { let four = all("IP4.DNS"); if four.is_empty() { all("IP6.DNS") } else { four } };
    Details {
        address: first("IP4.ADDRESS", "IP6.ADDRESS"),
        router: first("IP4.GATEWAY", "IP6.GATEWAY"),
        dns: dns.into_iter().take(2).collect::<Vec<_>>().join(" · "),
        mac: all("GENERAL.HWADDR").into_iter().next().unwrap_or_default(),
    }
}

/// How the test ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tested {
    Works,
    SignIn,
    /// Connected to nothing.
    NoLink,
    /// The router is there; past it, nothing.
    NoInternet,
    /// Not even the router answers.
    NoRouter,
    /// The internet is there, but names (github.com) aren't found.
    NoNames,
}

/// Try the connection: the router, the internet, and finding a site by its name.
pub fn test(device: &str) -> Tested {
    if device.is_empty() { return Tested::NoLink; }
    let reach = run_for(20, "nmcli", &["networking", "connectivity", "check"]).map(|t| parse_reach(&t)).unwrap_or_default();
    let names = crate::util::network_up();
    let router = if names { true } else { answers(&details(device).router) };
    outcome(reach, names, router)
}

fn outcome(reach: Reach, names: bool, router: bool) -> Tested {
    match (reach, names, router) {
        (Reach::SignIn, ..) => Tested::SignIn,
        // A name found is the internet answering, whatever the check says (its own site can be down).
        (_, true, _) => Tested::Works,
        (Reach::Internet, false, _) => Tested::NoNames,
        (_, false, true) => Tested::NoInternet,
        (_, false, false) => Tested::NoRouter,
    }
}

/// Something is at this address: it takes a connection, or turns it down.
fn answers(address: &str) -> bool {
    let Ok(ip) = address.parse::<std::net::IpAddr>() else { return false };
    [53, 80].iter().any(|port| match std::net::TcpStream::connect_timeout(&(ip, *port).into(), std::time::Duration::from_millis(1500)) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionRefused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: &str = "running:full:enabled:enabled\n";

    #[test]
    fn a_cable_is_used_before_wifi_which_stays_as_a_backup() {
        let net = parse_net(UP, "ethernet:unavailable::enp2s0\nwifi:connected:Home\\: 5G:wlp3s0\nloopback:connected (externally):lo:lo\n");
        assert_eq!(net.link, Network { kind: "Wi-Fi", name: "Home: 5G".into(), wifi: "Home: 5G".into() });
        assert_eq!((net.device.as_str(), net.wifi_device.as_str(), net.reach), ("wlp3s0", "wlp3s0", Reach::Internet));
        let net = parse_net(UP, "wifi:connected:Home:wlp3s0\nethernet:connected:Wired connection 1:enp2s0\n");
        assert_eq!(net.link, Network { kind: "Cable", name: "Wired connection 1".into(), wifi: "Home".into() });
        assert_eq!((net.device.as_str(), net.wifi_device.as_str()), ("enp2s0", "wlp3s0"));
    }

    #[test]
    fn nothing_shows_unless_networkmanager_runs_and_looks_after_the_wifi() {
        assert!(!parse_net("not running:unknown:unknown:unknown\n", "").running);
        assert!(!parse_net("", "").running, "it isn't installed");
        // Another program's Wi-Fi (iwd, wpa_supplicant): it can't be changed from here.
        let net = parse_net("running:none:enabled:enabled\n", "wifi:unmanaged::wlan0\n");
        assert!(net.running && net.wifi_device.is_empty() && net.link == Network::default());
        // Off, it's still there to turn on; by a switch on the laptop, only the switch does.
        let net = parse_net("running:none:enabled:disabled\n", "wifi:unavailable::wlan0\n");
        assert!(!net.wifi_on && !net.wifi_blocked && net.wifi_device == "wlan0");
        assert!(parse_net("running:none:disabled:enabled\n", "wifi:unavailable::wlan0\n").wifi_blocked);
    }

    #[test]
    fn networks_come_strongest_first_and_once_each() {
        let list = parse_wifi(":Cafe:40::2437 MHz\n*:Home\\: 5G:78:WPA2:5180 MHz\n:Neighbour:90:WPA1 WPA2:2412 MHz\n:Neighbour:30:WPA2:5200 MHz\n::70:WPA2:2412 MHz\n:Old:20:WEP:2412 MHz\n:Work:60:WPA2 802.1X:5955 MHz\n:Library:50:OWE:2412 MHz\n");
        let names: Vec<_> = list.iter().map(|w| (w.ssid.as_str(), w.signal, w.secured, w.in_use)).collect();
        assert_eq!(names, [("Home: 5G", 78, true, true), ("Neighbour", 90, true, false), ("Work", 60, true, false), ("Library", 50, false, false), ("Cafe", 40, false, false), ("Old", 20, true, false)]);
        assert_eq!(list.iter().filter(|w| w.wep).map(|w| w.ssid.as_str()).collect::<Vec<_>>(), ["Old"]);
        assert_eq!(list.iter().filter(|w| w.enterprise).map(|w| w.ssid.as_str()).collect::<Vec<_>>(), ["Work"]);
        assert_eq!([list[0].band(), list[1].band(), list[2].band()], ["5 GHz", "2.4 GHz", "6 GHz"]);
        assert_eq!([list[0].bars(), list[3].bars(), list[4].bars(), list[5].bars()], [4, 3, 2, 1]);
    }

    #[test]
    fn a_faster_network_is_the_same_homes_never_a_neighbours() {
        let w = |ssid: &str, signal: u8, freq: u32| Wifi { ssid: ssid.into(), signal, freq, secured: true, ..Default::default() };
        let on = |ssid: &str, freq: u32| Wifi { in_use: true, ..w(ssid, 80, freq) };
        let pick = |list: &[Wifi], saved: &[&str]| {
            let saved: Vec<_> = saved.iter().map(|s| Saved { uuid: String::new(), ssid: s.to_string() }).collect();
            faster_band(list, &saved).map(|w| w.ssid)
        };
        for (slow, fast) in [("Casa_2G", "Casa_5G"), ("Casa", "Casa_5G"), ("CLARO_2GAB12CD", "CLARO_5GAB12CD"), ("Home 2.4GHz", "Home 5 GHz"), ("home2.4", "x")] {
            let found = pick(&[on(slow, 2412), w(fast, 60, 5180), w("Neighbour_5G", 90, 5200)], &[]);
            assert_eq!(found.as_deref(), (fast != "x").then_some(fast), "{slow}");
        }
        assert_eq!(pick(&[on("Casa_2G", 2412), w("Upstairs", 50, 5180), w("Casa_5G", 90, 5200)], &["Upstairs"]).as_deref(), Some("Upstairs"), "one whose password it has");
        assert_eq!(pick(&[on("Casa_2G", 2412), w("Casa_5G", 30, 5180)], &[]), None, "too far");
        assert_eq!(pick(&[on("Casa_2G", 2412), w("Casa_Guest", 90, 2437)], &["Casa_Guest"]), None, "the same band");
        assert_eq!(pick(&[on("Casa_5G", 5180), w("Casa_6G", 90, 5975)], &[]), None, "already on a fast one");
        assert_eq!(pick(&[on("2.4GHz", 2412), w("5G", 90, 5180)], &[]), None, "names that say nothing else");
    }

    #[test]
    fn a_network_keeps_its_place_while_the_list_is_open() {
        let w = |ssid: &str, signal: u8| Wifi { ssid: ssid.into(), signal, ..Default::default() };
        let saved = [Saved { uuid: "u".into(), ssid: "C".into() }];
        let names = |l: Vec<Wifi>| l.into_iter().map(|w| w.ssid).collect::<String>();
        let first = ordered(&[], vec![w("A", 80), w("B", 70), w("C", 60)], &saved, false);
        assert_eq!(names(first.clone()), "CAB", "the saved one first");
        assert_eq!(names(ordered(&first, vec![w("D", 90), w("B", 85), w("A", 60), w("C", 50)], &saved, true)), "CABD", "a new one at the end");
        assert_eq!(names(ordered(&first, vec![w("B", 85), w("A", 60)], &saved, false)), "BA", "afresh once it's opened again");
        let mut used = w("B", 40);
        used.in_use = true;
        assert_eq!(names(ordered(&first, vec![w("A", 60), used, w("C", 50)], &saved, true)), "BCA", "joined: on top");
    }

    #[test]
    fn saved_networks_go_by_what_they_broadcast_not_by_the_connections_name() {
        let text = "connection.uuid:4b9e\n802-11-wireless.ssid:Home: 5G\n\nconnection.uuid:e658\n802-11-wireless.ssid:Cafe\\Bar\n\nconnection.uuid:0000\n";
        assert_eq!(parse_saved(text), [Saved { uuid: "4b9e".into(), ssid: "Home: 5G".into() }, Saved { uuid: "e658".into(), ssid: "Cafe\\Bar".into() }]);
    }

    #[test]
    fn a_password_is_never_among_the_arguments() {
        let args = join_args("Home", "45", true, true, true);
        assert_eq!(args, ["--wait", "45", "--ask", "device", "wifi", "connect", "Home", "hidden", "yes", "private", "yes"]);
        assert!(!join_args("Cafe", "45", false, false, false).contains(&"--ask"), "nothing is asked for an open one");
    }

    #[test]
    fn whoever_isnt_an_administrator_saves_it_for_themselves() {
        let text = "org.freedesktop.NetworkManager.network-control:yes\norg.freedesktop.NetworkManager.settings.modify.own:yes\norg.freedesktop.NetworkManager.settings.modify.system:auth\n";
        assert_eq!(parse_may(text), May { connect: true, save_for_all: false });
        assert!(!parse_may("org.freedesktop.NetworkManager.network-control:no\n").connect);
        assert_eq!(parse_may(""), May { connect: true, save_for_all: true }, "not said: tried");
    }

    #[test]
    fn a_wrong_password_is_told_from_the_rest() {
        assert_eq!(refused("Passwords or encryption keys are required to access the wireless network 'Home'."), Refused::Password);
        assert_eq!(refused("Connection activation failed: Secrets were required, but not provided"), Refused::Password);
        assert_eq!(refused("No network with SSID 'Home' found."), Refused::Other("it's out of reach".into()));
        assert_eq!(refused("Connection activation failed: IP configuration could not be reserved (no available address, timeout, etc.)"),
            Refused::Other("the router didn't give this PC an address".into()));
        assert_eq!(refused("something new"), Refused::Other("something new".into()));
    }

    #[test]
    fn only_what_a_failed_try_left_behind_is_removed() {
        let s = |uuid: &str, ssid: &str| Saved { uuid: uuid.into(), ssid: ssid.into() };
        let before = [s("1", "Home"), s("2", "Cafe")];
        assert_eq!(added(&before, &[s("1", "Home"), s("2", "Cafe"), s("3", "Home"), s("4", "Other")], "Home"), ["3"]);
        assert!(added(&before, &before, "Home").is_empty());
    }

    #[test]
    fn reads_what_the_connection_is() {
        let d = parse_details("GENERAL.HWADDR:EA:A6:EB:00:00:01\nIP4.ADDRESS[1]:10.0.0.74/24\nIP4.GATEWAY:10.0.0.1\nIP4.DNS[1]:10.0.0.1\nIP4.DNS[2]:1.1.1.1\nIP6.ADDRESS[1]:fe80::1/64\nIP6.GATEWAY:fe80::2\nIP6.DNS[1]:fe80::2\n");
        assert_eq!(d, Details { address: "10.0.0.74".into(), router: "10.0.0.1".into(), dns: "10.0.0.1 · 1.1.1.1".into(), mac: "EA:A6:EB:00:00:01".into() });
        let six = parse_details("GENERAL.HWADDR:EA:A6:EB:00:00:01\nIP4.GATEWAY:--\nIP6.ADDRESS[1]:2804::1/64\nIP6.GATEWAY:fe80::2\nIP6.DNS[1]:fe80::2\n");
        assert_eq!((six.address.as_str(), six.router.as_str(), six.dns.as_str()), ("2804::1", "fe80::2", "fe80::2"));
    }

    #[test]
    fn the_test_says_where_it_stops() {
        assert_eq!(outcome(Reach::Internet, true, true), Tested::Works);
        assert_eq!(outcome(Reach::Unknown, true, true), Tested::Works, "systems that don't check");
        assert_eq!(outcome(Reach::SignIn, true, true), Tested::SignIn);
        assert_eq!(outcome(Reach::Internet, false, true), Tested::NoNames);
        assert_eq!(outcome(Reach::Nothing, false, true), Tested::NoInternet);
        assert_eq!(outcome(Reach::Nothing, false, false), Tested::NoRouter);
    }
}

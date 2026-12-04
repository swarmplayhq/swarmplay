//! "Turn on from your devices": Wake-on-LAN on the PC's wired connection, so SwarmPlay Link and
//! Moonlight can wake it from sleep or switch it on at home (they send the "magic packet" to the
//! network card, which listens for it while the PC is off). NetworkManager sets it on the card
//! each time the connection comes up; the PC's BIOS or UEFI has to allow it too, which no program
//! can change. Wi-Fi cards can't be woken this way on most PCs, so only a cable counts.
//!
//! Everything goes through `nmcli`, behind `Nm` so the tests never touch the PC's network.

use std::process::Command;
use tr::tr;

/// How `nmcli` is run: the real one, or a stand-in in tests.
pub trait Nm {
    /// `nmcli <args>`: what it printed, or what went wrong.
    fn run(&self, args: &[String]) -> Result<String, String>;
    /// The same with the administrator's rights (asks for the password once).
    fn run_admin(&self, args: &[String]) -> Result<String, String>;
}

pub struct RealNm;

fn output(mut cmd: Command) -> Result<String, String> {
    let out = cmd.env("LC_ALL", "C").output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) }
    else { Err(String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("Error: ").to_string()) }
}

impl Nm for RealNm {
    fn run(&self, args: &[String]) -> Result<String, String> {
        let mut c = Command::new("nmcli");
        c.args(args);
        output(c)
    }
    fn run_admin(&self, args: &[String]) -> Result<String, String> {
        let mut c = Command::new("pkexec");
        c.arg("nmcli").args(args);
        output(c)
    }
}

/// The wired connection and whether it wakes the PC.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Wake {
    pub connection: String,
    pub device: String,
    pub on: bool,
}

fn args(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

/// A line of `nmcli -t`: fields split at `:`, with `\:` and `\\` meaning the characters.
fn fields(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut esc) = (Vec::new(), String::new(), false);
    for ch in line.chars() {
        match (esc, ch) {
            (true, _) => { cur.push(ch); esc = false; }
            (false, '\\') => esc = true,
            (false, ':') => out.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

/// The first active wired connection in `nmcli -t -f NAME,TYPE,DEVICE connection show --active`.
fn wired(list: &str) -> Option<(String, String)> {
    list.lines().map(fields).find(|f| f.len() >= 3 && f[1] == "802-3-ethernet" && !f[2].is_empty())
        .map(|f| (f[0].clone(), f[2].clone()))
}

/// Whether the connection's `802-3-ethernet.wake-on-lan` wakes on the magic packet.
fn wakes(value: &str) -> bool { value.split([',', ' ', '\n']).any(|v| v.trim() == "magic") }

/// The command that turns it on (magic packet) or back to NetworkManager's default.
fn modify_args(connection: &str, on: bool) -> Vec<String> {
    args(&["connection", "modify", connection, "802-3-ethernet.wake-on-lan", if on { "magic" } else { "default" }])
}

/// What NetworkManager says when this user may not change the connection.
fn not_allowed(err: &str) -> bool {
    let e = err.to_lowercase();
    e.contains("insufficient privileges") || e.contains("not authorized") || e.contains("permission denied")
}

/// The wired connection and its setting: Ok(None) with no cable connected, Err without
/// NetworkManager.
pub fn state(nm: &dyn Nm) -> Result<Option<Wake>, String> {
    let list = nm.run(&args(&["-t", "-f", "NAME,TYPE,DEVICE", "connection", "show", "--active"]))?;
    let Some((connection, device)) = wired(&list) else { return Ok(None) };
    let value = nm.run(&args(&["-g", "802-3-ethernet.wake-on-lan", "connection", "show", &connection])).unwrap_or_default();
    Ok(Some(Wake { on: wakes(&value), connection, device }))
}

/// Turn it on or off, asking for the password when NetworkManager wants it, then put it on the
/// card now (otherwise it would only be set the next time the connection comes up).
pub fn set(nm: &dyn Nm, w: &Wake, on: bool) -> Result<(), String> {
    let cmd = modify_args(&w.connection, on);
    match nm.run(&cmd) {
        Ok(_) => {}
        Err(e) if not_allowed(&e) => { nm.run_admin(&cmd).map_err(|_| tr!("The password wasn't given"))?; }
        Err(e) => return Err(e),
    }
    let _ = nm.run(&args(&["device", "reapply", &w.device]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// nmcli as a list of answers, keeping what it was asked.
    struct Fake {
        list: &'static str,
        wol: RefCell<String>,
        deny: bool,
        asked: RefCell<Vec<String>>,
    }

    impl Nm for Fake {
        fn run(&self, a: &[String]) -> Result<String, String> {
            let line = a.join(" ");
            self.asked.borrow_mut().push(line.clone());
            if line.contains("--active") { return Ok(self.list.into()); }
            if line.starts_with("-g ") { return Ok(self.wol.borrow().clone()); }
            if line.starts_with("connection modify") {
                if self.deny { return Err("Failed to modify connection 'Wired': Insufficient privileges".into()); }
                *self.wol.borrow_mut() = a[4].clone();
            }
            Ok(String::new())
        }
        fn run_admin(&self, a: &[String]) -> Result<String, String> {
            self.asked.borrow_mut().push(format!("ADMIN {}", a.join(" ")));
            *self.wol.borrow_mut() = a[4].clone();
            Ok(String::new())
        }
    }

    fn fake(list: &'static str, wol: &str, deny: bool) -> Fake {
        Fake { list, wol: RefCell::new(wol.into()), deny, asked: RefCell::new(Vec::new()) }
    }

    #[test]
    fn the_wired_connection_is_found_among_the_active_ones() {
        let list = "Home Wi\\:Fi:802-11-wireless:wlp4s0\nlo:loopback:lo\nWired connection 1:802-3-ethernet:enp9s0\n";
        assert_eq!(wired(list), Some(("Wired connection 1".into(), "enp9s0".into())));
        assert_eq!(fields("a\\:b:c\\\\d:e"), vec!["a:b", "c\\d", "e"]);
        assert_eq!(wired("Home:802-11-wireless:wlp4s0\n"), None, "Wi-Fi only: nothing to wake");
    }

    #[test]
    fn the_setting_is_read_from_its_flags() {
        assert!(wakes("magic\n"));
        assert!(wakes("unicast, magic"));
        assert!(!wakes("default\n"));
        assert!(!wakes("ignore"));
        assert!(!wakes(""));
    }

    #[test]
    fn turning_it_on_and_off_builds_the_commands() {
        assert_eq!(modify_args("Wired connection 1", true).join("|"), "connection|modify|Wired connection 1|802-3-ethernet.wake-on-lan|magic");
        assert_eq!(modify_args("Wired connection 1", false).last().unwrap(), "default");
    }

    #[test]
    fn state_and_set_go_through_nmcli() {
        let nm = fake("Wired connection 1:802-3-ethernet:enp9s0\n", "default\n", false);
        let w = state(&nm).unwrap().unwrap();
        assert_eq!((w.connection.as_str(), w.device.as_str(), w.on), ("Wired connection 1", "enp9s0", false));
        set(&nm, &w, true).unwrap();
        assert!(state(&nm).unwrap().unwrap().on);
        let asked = nm.asked.borrow().join("\n");
        assert!(asked.contains("connection modify Wired connection 1 802-3-ethernet.wake-on-lan magic"));
        assert!(asked.contains("device reapply enp9s0"), "put on the card now");
        assert!(!asked.contains("ADMIN"));
    }

    #[test]
    fn a_refusal_asks_for_the_password_once() {
        let nm = fake("W:802-3-ethernet:eth0\n", "default", true);
        let w = state(&nm).unwrap().unwrap();
        set(&nm, &w, true).unwrap();
        assert!(nm.asked.borrow().iter().any(|l| l == "ADMIN connection modify W 802-3-ethernet.wake-on-lan magic"));
        assert!(*nm.wol.borrow() == "magic");
    }

    #[test]
    fn no_cable_and_no_networkmanager_are_told_apart() {
        assert_eq!(state(&fake("Home:802-11-wireless:wlp4s0\n", "", false)), Ok(None));
        struct Missing;
        impl Nm for Missing {
            fn run(&self, _: &[String]) -> Result<String, String> { Err("No such file or directory".into()) }
            fn run_admin(&self, _: &[String]) -> Result<String, String> { unreachable!() }
        }
        assert!(state(&Missing).is_err());
    }
}

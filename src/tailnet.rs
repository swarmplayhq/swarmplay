//! Remote play away from home: Tailscale, a private network between the player's own devices.
//! It gets through the shared addresses (CGNAT) many internet providers give, where opening a
//! port on the router does nothing, and falls back to Tailscale's relays when no direct path
//! exists. The PC's Tailscale is used when it has one (Bazzite ships it); otherwise SwarmPlay
//! downloads the official static build and runs it as the user, without a network device of its
//! own (`--tun=userspace-networking`): no password needed, and it can't clash with a Tailscale
//! installed later.

use serde_json::Value;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use tr::tr;

pub const OWN_UNIT: &str = "swarmplay-tailscale.service";
pub const OWN_VERSION: &str = "1.104.7";
const OWN_URL: &str = "https://pkgs.tailscale.com/stable/tailscale_1.104.7_amd64.tgz";
const OWN_SHA256: &str = "e56693ff74a64f2591b7e819c280635a100aae1ddfb0ef058fcd052b7cd8d16c";
const OWN_SIZE: u64 = 41_386_551;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The PC's own (`tailscale` on PATH, its service run by the system).
    System,
    /// SwarmPlay's copy, in `own_dir()`.
    Own,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tailscale {
    pub kind: Kind,
}

/// Where Tailscale stands.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Status {
    /// Its service doesn't answer.
    pub down: bool,
    /// Tailscale's own word: Running, NeedsLogin, NeedsMachineAuth, Stopped, Starting, NoState.
    pub state: String,
    /// The page to sign in at, while it waits for that.
    pub auth_url: String,
    /// This PC on the private network: its name and address.
    pub name: String,
    pub ip: String,
    /// The player's other devices that are online now.
    pub online: usize,
}

impl Status {
    pub fn running(&self) -> bool { !self.down && self.state == "Running" }
}

/// An address on a Tailscale network: 100.64.0.0/10, the shared range Tailscale gives devices.
pub fn is_tailnet_ip(ip: &str) -> bool {
    ip.trim().parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.octets()[0] == 100 && (64..128).contains(&a.octets()[1]))
}

pub fn own_dir() -> PathBuf { crate::util::data_dir().join("remote").join("tailscale") }

fn own_socket() -> PathBuf { own_dir().join("state").join("tailscaled.sock") }

pub fn own_supported() -> bool { cfg!(target_arch = "x86_64") }

/// The Tailscale to use: the PC's, else SwarmPlay's once downloaded.
pub fn find() -> Option<Tailscale> {
    let on_path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join("tailscale").is_file());
    if on_path {
        return Some(Tailscale { kind: Kind::System });
    }
    own_dir().join("tailscaled").is_file().then_some(Tailscale { kind: Kind::Own })
}

impl Tailscale {
    fn cli(&self) -> Command {
        match self.kind {
            Kind::System => Command::new("tailscale"),
            Kind::Own => {
                let mut c = Command::new(own_dir().join("tailscale"));
                c.arg(format!("--socket={}", own_socket().display()));
                c
            }
        }
    }


    pub fn status(&self) -> Status {
        let Ok(out) = self.cli().args(["status", "--json"]).stderr(Stdio::null()).output() else { return Status { down: true, ..Default::default() } };
        match serde_json::from_slice::<Value>(&out.stdout) {
            Ok(v) if v.is_object() => parse_status(&v),
            _ => Status { down: true, ..Default::default() },
        }
    }

    /// Start its service (asking for the password once for the PC's own, which the system runs,
    /// and letting the user run it from then on).
    pub fn start(&self) -> Result<(), String> {
        match self.kind {
            Kind::Own => {
                write_own_unit()?;
                systemctl_user(&["enable", "--now", OWN_UNIT])
            }
            Kind::System => {
                let user = crate::remote::user_name();
                let script = format!("systemctl enable --now tailscaled && for i in 1 2 3 4 5 6 7 8 9 10; do tailscale status >/dev/null 2>&1; [ $? -ne 1 ] && break; sleep 0.5; done; tailscale set --operator='{}'", user.replace('\'', ""));
                let out = Command::new("pkexec").args(["sh", "-c", &script]).output().map_err(|e| e.to_string())?;
                if out.status.success() { Ok(()) } else { Err(tr!("The password wasn't given")) }
            }
        }
    }

    /// Stop SwarmPlay's copy. The PC's own stays as it is: other apps may use it.
    pub fn stop(&self) -> Result<(), String> {
        match self.kind { Kind::Own => systemctl_user(&["disable", "--now", OWN_UNIT]), Kind::System => Ok(()) }
    }

    /// Begin signing in: Tailscale then shows its page's address in `status().auth_url`. The
    /// child waits until the sign-in ends; kill it to give up. Err(true): this user may not run
    /// it yet (see `start`).
    pub fn login(&self) -> Result<Child, bool> {
        let mut child = self.cli().args(["login", "--timeout=10m"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|_| false)?;
        std::thread::sleep(std::time::Duration::from_millis(1200));
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() { use std::io::Read; let _ = e.read_to_string(&mut err); }
                return Err(denied(&err));
            }
        }
        Ok(child)
    }
}

/// The CLI's "you're not allowed" (a user who isn't Tailscale's operator).
fn denied(err: &str) -> bool {
    let e = err.to_lowercase();
    e.contains("access denied") || e.contains("operator") || e.contains("permission denied")
}

fn parse_status(v: &Value) -> Status {
    let me = &v["Self"];
    let name = me["DNSName"].as_str().unwrap_or_default().trim_end_matches('.').to_string();
    let name = if name.is_empty() { me["HostName"].as_str().unwrap_or_default().to_string() } else { name };
    let ip = me["TailscaleIPs"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).find(|i| i.contains('.')).unwrap_or_default().to_string();
    let online = v["Peer"].as_object().map_or(0, |p| p.values().filter(|p| p["Online"].as_bool() == Some(true)).count());
    Status {
        down: false,
        state: v["BackendState"].as_str().unwrap_or_default().to_string(),
        auth_url: v["AuthURL"].as_str().unwrap_or_default().to_string(),
        name,
        ip,
        online,
    }
}

fn systemctl_user(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl").arg("--user").args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

fn write_own_unit() -> Result<(), String> {
    let d = own_dir();
    let state = d.join("state");
    std::fs::create_dir_all(&state).map_err(|e| e.to_string())?;
    let text = format!("[Unit]\nDescription=Tailscale for SwarmPlay's remote play\nAfter=network-online.target\n\n\
        [Service]\nExecStart=\"{}\" --tun=userspace-networking --statedir=\"{}\" --socket=\"{}\" --port=0\nRestart=on-failure\nRestartSec=5s\n\n\
        [Install]\nWantedBy=default.target\n", d.join("tailscaled").display(), state.display(), own_socket().display());
    let dir = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| crate::util::home().join(".config")).join("systemd/user");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(OWN_UNIT);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        systemctl_user(&["daemon-reload"])?;
    }
    Ok(())
}

/// Download SwarmPlay's own Tailscale (the official static build).
pub fn install_own(progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let dir = own_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tgz = dir.join("tailscale.tgz");
    crate::kyty::download_file(OWN_URL, OWN_SIZE, OWN_SHA256, &tgz, progress)?;
    // tailscale_<v>_amd64/{tailscale,tailscaled,systemd/…}: only the two programs.
    let ok = Command::new("tar").args(["-xzf"]).arg(&tgz).args(["--strip-components=1", "-C"]).arg(&dir)
        .args([format!("tailscale_{OWN_VERSION}_amd64/tailscale"), format!("tailscale_{OWN_VERSION}_amd64/tailscaled")])
        .status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&tgz);
    if !ok || !dir.join("tailscaled").is_file() { return Err(tr!("Tailscale's download couldn't be unpacked")); }
    std::fs::write(dir.join("version"), OWN_VERSION).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reads_the_name_address_and_devices_online() {
        let v: Value = serde_json::from_str(r#"{"BackendState":"Running","AuthURL":"",
            "Self":{"DNSName":"bazzite.tail1234.ts.net.","HostName":"bazzite","TailscaleIPs":["fd7a:115c::1","100.78.148.55"]},
            "Peer":{"a":{"Online":true},"b":{"Online":false},"c":{"Online":true}}}"#).unwrap();
        let s = parse_status(&v);
        assert!(s.running());
        assert_eq!(s.name, "bazzite.tail1234.ts.net");
        assert_eq!(s.ip, "100.78.148.55");
        assert_eq!(s.online, 2);
    }

    #[test]
    fn waiting_for_sign_in_has_the_page() {
        let v: Value = serde_json::from_str(r#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com/a/abc","Self":{"HostName":"pc"}}"#).unwrap();
        let s = parse_status(&v);
        assert!(!s.running());
        assert_eq!(s.auth_url, "https://login.tailscale.com/a/abc");
        assert_eq!(s.name, "pc");
    }

    #[test]
    fn tailscale_addresses_are_told_apart() {
        assert!(is_tailnet_ip("100.78.148.55"));
        assert!(is_tailnet_ip("100.64.0.1"));
        assert!(is_tailnet_ip("100.127.255.254"));
        assert!(!is_tailnet_ip("100.128.0.1"));
        assert!(!is_tailnet_ip("192.168.1.20"));
        assert!(!is_tailnet_ip("bazzite.tail1234.ts.net"));
        assert!(!is_tailnet_ip(""));
    }

    #[test]
    fn not_being_allowed_is_told_apart() {
        assert!(denied("Access denied: checkprefs access denied\n\nUse 'sudo tailscale login'"));
        assert!(!denied("timeout waiting for login"));
    }
}

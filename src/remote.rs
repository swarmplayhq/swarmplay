//! Remote play: the PC's games on a phone, a TV or another PC, through Sunshine (the streaming
//! host) and Moonlight (the player on the other device). SwarmPlay doesn't stream anything
//! itself: it finds Sunshine (a flatpak, a package or Homebrew), or downloads its own copy when
//! there's none, runs it as a service of the user's session, gives it a login of SwarmPlay's own,
//! puts "SwarmPlay" in its list of apps and pairs devices with the PIN they show.
//!
//! Sunshine's web API (https://localhost:47990/api/…) is reached with `curl`: its certificate is
//! its own, made up on the PC, and the login goes in through curl's standard input rather than
//! its arguments, where any program could read it.

use crate::sys::libc;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tr::tr;

pub const FLATPAK_ID: &str = "dev.lizardbyte.app.Sunshine";
/// The service SwarmPlay writes when Sunshine came without one.
pub const OWN_UNIT: &str = "swarmplay-sunshine.service";
/// The name of SwarmPlay in Sunshine's apps, the one Moonlight shows.
pub const APP_NAME: &str = "SwarmPlay";
/// Its own copy, for a PC without Sunshine: the official AppImage, unpacked once (no FUSE
/// needed to run it). Bumped with SwarmPlay's releases.
pub const OWN_VERSION: &str = "2026.914.233613";
const OWN_URL: &str = "https://github.com/SunshineStream/Sunshine/releases/download/v2026.914.233613/Sunshine_2026.914.233613_x86_64.AppImage";
const OWN_SHA256: &str = "6f80297a853bcf8cda114ff131b5c0a8c9a4d96a2a9c3dee1f04c39c54206846";
const OWN_SIZE: u64 = 43_883_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Flatpak,
    /// A package or Homebrew: the `sunshine` program at this path.
    Native(PathBuf),
    /// SwarmPlay's copy (`own_dir()`).
    Own,
}

/// The Sunshine this PC has: what it is, the service that runs it and where it keeps its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sunshine {
    pub kind: Kind,
    pub unit: String,
    pub config_dir: PathBuf,
}

/// A device waiting to be paired: Moonlight shows a PIN on it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Pending {
    pub id: String,
    pub name: String,
}

/// A paired device.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Client {
    pub name: String,
    pub uuid: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ApiError {
    /// Nothing answers: Sunshine isn't running (yet).
    Down,
    /// It answers, but not to SwarmPlay's login.
    Login,
    Other(String),
}

impl ApiError {
    pub fn words(&self) -> String {
        match self {
            ApiError::Down => tr!("Sunshine isn't running"),
            ApiError::Login => tr!("Sunshine didn't accept SwarmPlay's login"),
            ApiError::Other(e) => e.clone(),
        }
    }
}

fn home() -> PathBuf { crate::util::home() }

pub fn own_dir() -> PathBuf { crate::util::data_dir().join("remote").join("sunshine") }

fn own_program() -> PathBuf { own_dir().join("app").join("AppRun") }

fn own_conf() -> PathBuf { own_dir().join("config").join("sunshine.conf") }

/// Whether `prog` runs at all (and says so with exit code 0).
fn runs(prog: &str, args: &[&str]) -> bool {
    Command::new(prog).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A program on PATH, or in Homebrew's folder (not on PATH for programs started by the desktop).
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([PathBuf::from("/home/linuxbrew/.linuxbrew/bin")])
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A service the user's session knows about.
fn unit_known(unit: &str) -> bool {
    Command::new("systemctl").args(["--user", "show", "-p", "LoadState", "--value", unit]).output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "loaded")
}

/// The Sunshine to use: one the PC has (its own service kept: it may be how the player set it up),
/// else SwarmPlay's copy once downloaded.
pub fn find() -> Option<Sunshine> {
    if runs("flatpak", &["info", FLATPAK_ID]) {
        let unit = ["app-dev.lizardbyte.app.Sunshine.service"].into_iter().find(|u| unit_known(u)).unwrap_or(OWN_UNIT);
        return Some(Sunshine { kind: Kind::Flatpak, unit: unit.into(), config_dir: home().join(".var/app").join(FLATPAK_ID).join("config/sunshine") });
    }
    if let Some(prog) = which("sunshine") {
        let unit = ["homebrew.sunshine.service", "sunshine.service"].into_iter().find(|u| unit_known(u)).unwrap_or(OWN_UNIT);
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
        return Some(Sunshine { kind: Kind::Native(prog), unit: unit.into(), config_dir: config.join("sunshine") });
    }
    own_program().is_file().then(|| Sunshine { kind: Kind::Own, unit: OWN_UNIT.into(), config_dir: own_dir().join("config") })
}

/// SwarmPlay can bring its own Sunshine here (the AppImage is built for this kind of PC).
pub fn own_supported() -> bool { cfg!(target_arch = "x86_64") }

impl Sunshine {
    /// How to run its program (with the settings file, for SwarmPlay's copy).
    pub fn command(&self) -> Vec<String> {
        match &self.kind {
            Kind::Flatpak => ["flatpak", "run", "--command=sunshine", FLATPAK_ID].map(String::from).to_vec(),
            Kind::Native(p) => vec![p.to_string_lossy().into_owned()],
            Kind::Own => vec![own_program().to_string_lossy().into_owned(), own_conf().to_string_lossy().into_owned()],
        }
    }


    fn file(&self, key: &str, default: &str) -> PathBuf {
        let conf = std::fs::read_to_string(self.config_dir.join("sunshine.conf")).unwrap_or_default();
        conf_value(&conf, key).map(PathBuf::from).unwrap_or_else(|| self.config_dir.join(default))
    }

    pub fn apps_file(&self) -> PathBuf { self.file("file_apps", "apps.json") }

    pub fn log_file(&self) -> PathBuf { self.file("log_path", "sunshine.log") }

    pub fn state_file(&self) -> PathBuf { self.file("file_state", "sunshine_state.json") }

    /// Older copies of a device saved again with the same certificate (see `duplicates`).
    pub fn duplicates(&self) -> Vec<String> {
        std::fs::read_to_string(self.state_file()).map(|t| duplicates(&t)).unwrap_or_default()
    }

    /// The web page's port: one after the base port (47989 unless changed).
    pub fn web_port(&self) -> u16 {
        let conf = std::fs::read_to_string(self.config_dir.join("sunshine.conf")).unwrap_or_default();
        conf_value(&conf, "port").and_then(|p| p.parse::<u16>().ok()).unwrap_or(47989).saturating_add(1)
    }

    pub fn active(&self) -> bool { runs("systemctl", &["--user", "is-active", "--quiet", &self.unit]) }

    /// Write SwarmPlay's own service when this Sunshine came without one.
    fn ensure_unit(&self) -> Result<(), String> {
        if self.unit != OWN_UNIT {
            return Ok(());
        }
        let dir = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("systemd/user");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = unit_text(&self.command());
        let path = dir.join(OWN_UNIT);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            systemctl(&["daemon-reload"])?;
        }
        Ok(())
    }

    /// Start it, and with the session from now on.
    pub fn start(&self) -> Result<(), String> {
        self.ensure_unit()?;
        systemctl(&["enable", "--now", &self.unit])
    }

    pub fn stop(&self) -> Result<(), String> { systemctl(&["disable", "--now", &self.unit]) }

    pub fn restart(&self) -> Result<(), String> {
        self.ensure_unit()?;
        systemctl(&["restart", &self.unit])
    }

    /// Give its web page this login (the one SwarmPlay uses). Sunshine reads it when it starts:
    /// restart it after.
    pub fn set_login(&self, user: &str, pass: &str) -> Result<(), String> {
        let cmd = self.command();
        let mut child = Command::new(&cmd[0]).args(&cmd[1..]).args(["--creds", user, pass])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(s) if s.success() => return Ok(()),
                Some(_) => return Err(tr!("Sunshine couldn't save the login")),
                None if Instant::now() > until => { let _ = child.kill(); return Err(tr!("Sunshine took too long to save the login")); }
                None => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }

    /// Put SwarmPlay in Sunshine's apps (in place of an older entry of that name; the others stay).
    /// Sunshine reads the list when it starts. True: the list changed (Sunshine needs a restart to
    /// see it).
    pub fn register_app(&self, exe: &Path) -> Result<bool, String> {
        let (start, end) = match self.kind {
            // Sunshine's flatpak runs SwarmPlay outside its box through a small script of its own,
            // which hands on the device's name (flatpak-spawn passes no environment by itself).
            Kind::Flatpak => {
                let script = self.config_dir.join(WRAPPER);
                let text = wrapper_text(exe);
                if std::fs::read_to_string(&script).ok().as_deref() != Some(text.as_str()) {
                    std::fs::create_dir_all(&self.config_dir).map_err(|e| e.to_string())?;
                    crate::util::atomic_write(&script, text.as_bytes()).map_err(|e| e.to_string())?;
                }
                (format!("sh {} --remote", quoted(&script.to_string_lossy())), format!("sh {} --remote-end", quoted(&script.to_string_lossy())))
            }
            _ => app_commands(exe),
        };
        let path = self.apps_file();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let out = with_app(&text, &start, &end)?;
        if out == text { return Ok(false); }
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
        crate::util::atomic_write(&path, out.as_bytes()).map_err(|e| e.to_string())?;
        Ok(true)
    }

    fn conf_path(&self) -> PathBuf { self.config_dir.join("sunshine.conf") }

    /// The address Sunshine gives devices for when they're away from home (`external_ip`).
    pub fn external_ip(&self) -> Option<String> {
        conf_value(&std::fs::read_to_string(self.conf_path()).unwrap_or_default(), "external_ip")
    }

    /// Set (or clear) the away-from-home address: the PC's Tailscale address, so a device paired at
    /// home keeps both and uses whichever answers. Only an address SwarmPlay put there (or none) is
    /// replaced: one the player typed in Sunshine's page stays. True: the file changed (Sunshine
    /// reads it when it starts).
    pub fn set_external_ip(&self, ip: Option<&str>) -> Result<bool, String> {
        let path = self.conf_path();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let now = conf_value(&text, "external_ip");
        if !external_is_ours(now.as_deref()) || now.as_deref() == ip { return Ok(false); }
        let out = with_conf_value(&text, "external_ip", ip);
        std::fs::create_dir_all(&self.config_dir).map_err(|e| e.to_string())?;
        crate::util::atomic_write(&path, out.as_bytes()).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Whether a device is streaming now, by Sunshine's log since it last started: None when the
    /// log says nothing either way.
    pub fn streaming(&self) -> Option<bool> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(self.log_file()).ok()?;
        let len = f.metadata().ok()?.len();
        // The end is enough: a stream's start and end are logged as they happen.
        f.seek(SeekFrom::Start(len.saturating_sub(1 << 20))).ok()?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).ok()?;
        stream_in_log(&String::from_utf8_lossy(&buf))
    }

    /// Whether Sunshine said, since it last started, that it can't capture the screen (on GNOME
    /// and KDE that's the desktop's "share your screen" permission not given).
    pub fn cant_capture(&self) -> bool {
        std::fs::read_to_string(self.log_file()).is_ok_and(|log| capture_failed(&log))
    }

    fn api(&self, login: (&str, &str), method: &str, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
        let url = format!("https://localhost:{}{path}", self.web_port());
        let mut cmd = Command::new("curl");
        cmd.args(["-sk", "--max-time", "6", "-X", method, "-w", "\n%{http_code}", "--config", "-", url.as_str()]);
        if let Some(b) = body {
            cmd.args(["-H", "Content-Type: application/json", "--data-binary", b.to_string().as_str()]);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| ApiError::Other(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = writeln!(stdin, "user = \"{}:{}\"", curl_quote(login.0), curl_quote(login.1));
        }
        let out = child.wait_with_output().map_err(|e| ApiError::Other(e.to_string()))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
        match code.trim().parse::<u16>().unwrap_or(0) {
            0 => Err(ApiError::Down),
            401 | 403 => Err(ApiError::Login),
            200..=299 => Ok(serde_json::from_str(body).unwrap_or(Value::Null)),
            c => Err(ApiError::Other(serde_json::from_str::<Value>(body).ok()
                .and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_else(|| tr!("Sunshine answered {c}", c)))),
        }
    }

    /// Devices waiting to be paired.
    pub fn pending(&self, login: (&str, &str)) -> Result<Vec<Pending>, ApiError> {
        let v = self.api(login, "GET", "/api/pin", None)?;
        Ok(v["pairings"].as_array().into_iter().flatten().filter_map(|p| Some(Pending {
            id: p["id"].as_str()?.to_string(),
            name: p["name"].as_str().unwrap_or_default().to_string(),
        })).collect())
    }

    /// Pair the device with the PIN it shows. False: wrong PIN (or it stopped waiting).
    pub fn pair(&self, login: (&str, &str), pending: &Pending, pin: &str) -> Result<bool, ApiError> {
        let name = if pending.name.trim().is_empty() { tr!("Device") } else { pending.name.clone() };
        let v = self.api(login, "POST", "/api/pin", Some(&json!({ "pairing_id": pending.id, "pin": pin, "name": name })))?;
        Ok(v["status"].as_bool().unwrap_or(false))
    }

    pub fn clients(&self, login: (&str, &str)) -> Result<Vec<Client>, ApiError> {
        let v = self.api(login, "GET", "/api/clients/list", None)?;
        Ok(v["named_certs"].as_array().into_iter().flatten().filter_map(|c| Some(Client {
            name: c["name"].as_str().unwrap_or_default().to_string(),
            uuid: c["uuid"].as_str()?.to_string(),
        })).collect())
    }

    pub fn unpair(&self, login: (&str, &str), uuid: &str) -> Result<(), ApiError> {
        self.api(login, "POST", "/api/clients/unpair", Some(&json!({ "uuid": uuid }))).map(|_| ())
    }

    /// End what a device is playing: the stream stops and the device goes back to its list.
    pub fn close_app(&self, login: (&str, &str)) -> Result<(), ApiError> {
        self.api(login, "POST", "/api/apps/close", Some(&json!({}))).map(|_| ())
    }

    /// Forget the desktop's screen-sharing answer, so it asks again when Sunshine restarts.
    pub fn reset_screen_permission(&self, login: (&str, &str)) -> Result<(), ApiError> {
        self.api(login, "POST", "/api/reset-portal-token", Some(&json!({}))).map(|_| ())
    }

    /// Wait for the web page to answer after a start (Sunshine takes a few seconds).
    pub fn wait_up(&self, login: (&str, &str), secs: u64) -> Result<(), ApiError> {
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            match self.clients(login) {
                Err(ApiError::Down) if Instant::now() < until => std::thread::sleep(Duration::from_millis(700)),
                other => return other.map(|_| ()),
            }
        }
    }
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl").arg("--user").args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// curl's config syntax: a quoted string escapes `\` and `"`.
fn curl_quote(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"") }

/// `key = value` in sunshine.conf (comments start with #).
fn conf_value(conf: &str, key: &str) -> Option<String> {
    conf.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn unit_text(command: &[String]) -> String {
    let exec = command.iter().map(|a| if a.contains([' ', '"', '\\']) { format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\"")) } else { a.clone() })
        .collect::<Vec<_>>().join(" ");
    format!("[Unit]\nDescription=Sunshine for SwarmPlay's remote play\nAfter=graphical-session.target xdg-desktop-portal.service\n\n\
        [Service]\n# The desktop's screen sharing has to be up first.\nExecStartPre=/bin/sleep 5\nExecStart={exec}\nRestart=on-failure\nRestartSec=5s\n\n\
        [Install]\nWantedBy=graphical-session.target\n")
}

/// The script Sunshine's flatpak runs to reach SwarmPlay (in its settings folder, which the
/// flatpak sees at the same path).
const WRAPPER: &str = "swarmplay-remote.sh";

/// A path for Sunshine's command line: in double quotes when it has a space.
fn quoted(p: &str) -> String { if p.contains(' ') { format!("\"{p}\"") } else { p.to_string() } }

/// What Sunshine runs when a device chooses SwarmPlay (the one running comes to the front and
/// knows it's being streamed, or it starts), and when the device quits it (`--remote-end`).
/// Sunshine passes the device's name in SUNSHINE_CLIENT_NAME.
fn app_commands(exe: &Path) -> (String, String) {
    let exe = quoted(&exe.to_string_lossy());
    (format!("{exe} --remote"), format!("{exe} --remote-end"))
}

/// The flatpak's script: SwarmPlay outside the box, with the device's name.
fn wrapper_text(exe: &Path) -> String {
    let exe = exe.to_string_lossy().replace('\'', "'\\''");
    format!("#!/bin/sh\n# Written by SwarmPlay: Sunshine runs this when a device chooses SwarmPlay, or quits it.\n\
        exec flatpak-spawn --host --env=SUNSHINE_CLIENT_NAME=\"$SUNSHINE_CLIENT_NAME\" '{exe}' \"$@\"\n")
}

/// `key = value` set in sunshine.conf (None: the line goes), every other line kept.
fn with_conf_value(conf: &str, key: &str, value: Option<&str>) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut done = false;
    for line in conf.lines() {
        let is_key = line.split_once('=').is_some_and(|(k, _)| k.trim() == key) && !line.trim_start().starts_with('#');
        if !is_key { out.push(line.to_string()); continue; }
        if let (Some(v), false) = (value, done) { out.push(format!("{key} = {v}")); done = true; }
    }
    if let (Some(v), false) = (value, done) { out.push(format!("{key} = {v}")); }
    let mut text = out.join("\n");
    if !text.is_empty() { text.push('\n'); }
    text
}

/// An away-from-home address SwarmPlay may replace: none, or a Tailscale one (its own doing).
fn external_is_ours(now: Option<&str>) -> bool {
    now.is_none_or(crate::tailnet::is_tailnet_ip)
}

/// Since Sunshine's last start in its log: whether the last word about a device was that it
/// connected (true) or left (false); None when there's neither.
fn stream_in_log(log: &str) -> Option<bool> {
    let since = log.rfind("Sunshine version:").map_or(log, |i| &log[i..]);
    let (on, off) = (since.rfind("CLIENT CONNECTED"), since.rfind("CLIENT DISCONNECTED"));
    match (on, off) {
        (None, None) => None,
        (Some(a), Some(b)) => Some(a > b),
        (a, _) => Some(a.is_some()),
    }
}

/// apps.json with SwarmPlay's entry set (`cmd`, and `undo` when the device quits it), keeping
/// every other app and setting.
fn with_app(text: &str, cmd: &str, undo: &str) -> Result<String, String> {
    let mut v: Value = if text.trim().is_empty() { json!({ "env": {}, "apps": [] }) }
        else { serde_json::from_str(text).map_err(|e| tr!("Sunshine's list of apps can't be read: {e}", e = e.to_string()))? };
    let entry = json!({
        "name": APP_NAME,
        "cmd": cmd,
        "auto-detach": true,
        "wait-all": true,
        "exit-timeout": 5,
        "elevated": false,
        "exclude-global-prep-cmd": false,
        "image-path": "",
        "output": "",
        "working-dir": "",
        "prep-cmd": [{ "do": "", "undo": undo, "elevated": false }],
    });
    let apps = v.as_object_mut().ok_or_else(|| tr!("Sunshine's list of apps can't be read"))?
        .entry("apps").or_insert_with(|| json!([]));
    let list = apps.as_array_mut().ok_or_else(|| tr!("Sunshine's list of apps can't be read"))?;
    match list.iter_mut().find(|a| a["name"] == APP_NAME) {
        Some(old) if old["cmd"] == entry["cmd"] && old["prep-cmd"] == entry["prep-cmd"] => return Ok(text.to_string()),
        Some(old) => *old = entry,
        None => list.push(entry),
    }
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// Devices whose certificate is saved again after them: Moonlight keeps one certificate per
/// install, so pairing an already paired device (or trying again after a failed pairing) saves a
/// second copy, and Sunshine then refuses that certificate for good ("Client certificate identity
/// is not enabled"). All but the newest copy (the last) go.
fn duplicates(state: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(state).unwrap_or(Value::Null);
    let devices = v["root"]["named_devices"].as_array().cloned().unwrap_or_default();
    devices.iter().enumerate().filter(|(i, d)| {
        let cert = d["cert"].as_str().unwrap_or_default();
        !cert.is_empty() && devices[i + 1..].iter().any(|later| later["cert"].as_str() == Some(cert))
    }).filter_map(|(_, d)| d["uuid"].as_str().map(String::from)).collect()
}

/// Since the last start in the log: no display or encoder found (what a refused screen-sharing
/// permission ends in).
fn capture_failed(log: &str) -> bool {
    let since = log.rfind("Sunshine version:").map_or(log, |i| &log[i..]);
    since.contains("Unable to find display or encoder") || since.contains("Video failed to find working encoder")
}

/// A login for SwarmPlay to use on Sunshine's web page.
pub fn new_login() -> (String, String) {
    let mut bytes = [0u8; 12];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| { use std::io::Read; f.read_exact(&mut bytes) }).is_ok();
    if !ok { bytes = ((crate::util::now_secs() * 1e6) as u128).wrapping_mul(6364136223846793005).to_le_bytes()[..12].try_into().unwrap_or_default(); }
    ("swarmplay".into(), data_encoding::BASE32_NOPAD.encode(&bytes).to_lowercase())
}

/// Controllers and keyboards that Sunshine makes need /dev/uinput writable by the user.
pub fn input_ok() -> bool {
    std::ffi::CString::new("/dev/uinput").is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::W_OK) } == 0)
}

/// The rule that lets the person at the PC (and their services) use /dev/uinput, as Sunshine's
/// packages install it; asks for the password once.
pub fn allow_input() -> Result<(), String> {
    let rule = r#"KERNEL=="uinput", SUBSYSTEM=="misc", OPTIONS+="static_node=uinput", TAG+="uaccess""#;
    let script = format!("printf '%s\\n' '{rule}' > /etc/udev/rules.d/60-swarmplay-uinput.rules && udevadm control --reload-rules && udevadm trigger --name-match=uinput");
    let out = Command::new("pkexec").args(["sh", "-c", &script]).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(tr!("The password wasn't given")) }
}

/// Download and unpack SwarmPlay's own Sunshine. `progress` gets bytes done and the total.
pub fn install_own(progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let dir = own_dir();
    std::fs::create_dir_all(dir.join("config")).map_err(|e| e.to_string())?;
    let image = dir.join("Sunshine.AppImage");
    crate::kyty::download_file(OWN_URL, OWN_SIZE, OWN_SHA256, &image, progress)?;
    use crate::sys::fs::PermissionsExt;
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(dir.join("squashfs-root"));
    let ok = Command::new(&image).arg("--appimage-extract").current_dir(&dir).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&image);
    if !ok { return Err(tr!("Sunshine's download couldn't be unpacked")); }
    let _ = std::fs::remove_dir_all(dir.join("app"));
    std::fs::rename(dir.join("squashfs-root"), dir.join("app")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("version"), OWN_VERSION).map_err(|e| e.to_string())?;
    let conf = own_conf();
    if !conf.exists() {
        let c = dir.join("config");
        let p = |f: &str| c.join(f).to_string_lossy().into_owned();
        let text = format!("# Written by SwarmPlay: its own copy of Sunshine keeps everything here.\nfile_apps = {}\nfile_state = {}\ncredentials_file = {}\nlog_path = {}\npkey = {}\ncert = {}\n",
            p("apps.json"), p("sunshine_state.json"), p("sunshine_state.json"), p("sunshine.log"), p("credentials/cakey.pem"), p("credentials/cacert.pem"));
        std::fs::write(&conf, text).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The path Sunshine should run: the installed SwarmPlay (what updates replace), else this one.
pub fn swarmplay_exe() -> PathBuf {
    let installed = home().join(".local/bin/swarmplay");
    if installed.is_file() { installed } else { std::env::current_exe().unwrap_or(installed) }
}

/// The user's login name (for Tailscale's operator).
pub fn user_name() -> String {
    std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| {
        Command::new("id").arg("-un").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
    })
}

/// This PC's address on the home network (the one a route to the internet leaves from; no packet
/// is sent).
pub fn lan_address() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then(|| ip.to_string())
}

/// The PC's name, as Moonlight lists it.
pub fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").map(|h| h.trim().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swarmplay_joins_the_apps_and_keeps_the_others() {
        let text = r#"{"apps":[{"name":"Desktop","image-path":"desktop.png"}],"env":{"PATH":"$(PATH)"}}"#;
        let out = with_app(text, "/x/swarmplay --remote", "/x/swarmplay --remote-end").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["apps"][0]["name"], "Desktop");
        assert_eq!(v["apps"][1]["name"], "SwarmPlay");
        assert_eq!(v["apps"][1]["cmd"], "/x/swarmplay --remote");
        assert_eq!(v["apps"][1]["prep-cmd"][0]["undo"], "/x/swarmplay --remote-end");
        assert_eq!(v["apps"][1]["prep-cmd"][0]["do"], "");
        assert_eq!(v["env"]["PATH"], "$(PATH)");
        // Again with the same commands: nothing to write.
        assert_eq!(with_app(&out, "/x/swarmplay --remote", "/x/swarmplay --remote-end").unwrap(), out);
        // A new place replaces the entry instead of adding a second one.
        let moved: Value = serde_json::from_str(&with_app(&out, "/y/swarmplay --remote", "/y/swarmplay --remote-end").unwrap()).unwrap();
        assert_eq!(moved["apps"].as_array().unwrap().len(), 2);
        assert_eq!(moved["apps"][1]["cmd"], "/y/swarmplay --remote");
    }

    #[test]
    fn an_entry_from_before_the_end_command_is_brought_up_to_date() {
        let old = r#"{"apps":[{"name":"SwarmPlay","cmd":"/x/swarmplay --remote"}]}"#;
        let v: Value = serde_json::from_str(&with_app(old, "/x/swarmplay --remote", "/x/swarmplay --remote-end").unwrap()).unwrap();
        assert_eq!(v["apps"][0]["prep-cmd"][0]["undo"], "/x/swarmplay --remote-end");
    }

    #[test]
    fn an_empty_apps_file_starts_a_list() {
        let v: Value = serde_json::from_str(&with_app("", "s --remote", "s --remote-end").unwrap()).unwrap();
        assert_eq!(v["apps"][0]["name"], "SwarmPlay");
        assert!(with_app("not json", "s", "e").is_err());
    }

    #[test]
    fn commands_quote_a_path_with_spaces() {
        assert_eq!(app_commands(Path::new("/home/a/.local/bin/swarmplay")), ("/home/a/.local/bin/swarmplay --remote".into(), "/home/a/.local/bin/swarmplay --remote-end".into()));
        assert_eq!(app_commands(Path::new("/opt/my apps/swarmplay")).0, "\"/opt/my apps/swarmplay\" --remote");
    }

    #[test]
    fn the_flatpak_script_hands_on_the_device_name() {
        let text = wrapper_text(Path::new("/home/a/it's/swarmplay"));
        assert!(text.starts_with("#!/bin/sh\n"));
        assert!(text.contains("exec flatpak-spawn --host --env=SUNSHINE_CLIENT_NAME=\"$SUNSHINE_CLIENT_NAME\" '/home/a/it'\\''s/swarmplay' \"$@\"\n"));
    }

    #[test]
    fn conf_values_are_set_replaced_and_cleared_keeping_the_rest() {
        let conf = "port = 50989\n# external_ip = 1.2.3.4\nexternal_ip = 100.1.2.3\nlog_path = /x\n";
        let set = with_conf_value(conf, "external_ip", Some("100.78.148.55"));
        assert_eq!(set, "port = 50989\n# external_ip = 1.2.3.4\nexternal_ip = 100.78.148.55\nlog_path = /x\n");
        assert_eq!(with_conf_value(conf, "external_ip", None), "port = 50989\n# external_ip = 1.2.3.4\nlog_path = /x\n");
        assert_eq!(with_conf_value("", "external_ip", Some("100.1.1.1")), "external_ip = 100.1.1.1\n");
        assert_eq!(with_conf_value("port = 1", "external_ip", Some("100.1.1.1")), "port = 1\nexternal_ip = 100.1.1.1\n");
        assert_eq!(with_conf_value("", "external_ip", None), "");
    }

    #[test]
    fn only_a_tailscale_address_or_none_is_replaced() {
        assert!(external_is_ours(None));
        assert!(external_is_ours(Some("100.78.148.55")));
        assert!(!external_is_ours(Some("203.0.113.9")), "one the player typed stays");
        assert!(!external_is_ours(Some("my.dyndns.org")));
    }

    #[test]
    fn the_external_address_follows_tailscale_in_the_file() {
        let dir = std::env::temp_dir().join(format!("swarmplay-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Sunshine { kind: Kind::Own, unit: OWN_UNIT.into(), config_dir: dir.clone() };
        assert_eq!(s.set_external_ip(Some("100.78.148.55")), Ok(true));
        assert_eq!(s.external_ip().as_deref(), Some("100.78.148.55"));
        assert_eq!(s.set_external_ip(Some("100.78.148.55")), Ok(false), "the same address: nothing to write");
        assert_eq!(s.set_external_ip(Some("100.64.0.9")), Ok(true), "Tailscale's address changed");
        assert_eq!(s.set_external_ip(None), Ok(true), "Tailscale off: cleared");
        assert_eq!(s.external_ip(), None);
        std::fs::write(dir.join("sunshine.conf"), "external_ip = 203.0.113.9\n").unwrap();
        assert_eq!(s.set_external_ip(Some("100.78.148.55")), Ok(false), "the player's own address stays");
        assert_eq!(s.external_ip().as_deref(), Some("203.0.113.9"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_says_whether_a_device_is_streaming() {
        assert_eq!(stream_in_log(""), None);
        assert_eq!(stream_in_log("Sunshine version: 1\nInfo: CLIENT CONNECTED\n"), Some(true));
        assert_eq!(stream_in_log("Info: CLIENT CONNECTED\nInfo: CLIENT DISCONNECTED\n"), Some(false));
        assert_eq!(stream_in_log("CLIENT DISCONNECTED\nCLIENT CONNECTED\n"), Some(true));
        // A restart since: nothing said yet.
        assert_eq!(stream_in_log("CLIENT CONNECTED\nSunshine version: 2\nInfo: Found display\n"), None);
    }

    #[test]
    fn a_device_saved_twice_keeps_only_its_newest_copy() {
        let state = r#"{"root":{"named_devices":[
            {"name":"iphone","cert":"A","uuid":"old"},
            {"name":"tv","cert":"B","uuid":"tv"},
            {"name":"roth","cert":"A","uuid":"mid"},
            {"name":"roth","cert":"A","uuid":"new"}]}}"#;
        assert_eq!(duplicates(state), vec!["old".to_string(), "mid".to_string()]);
        assert!(duplicates(r#"{"root":{"named_devices":[{"cert":"A","uuid":"a"},{"cert":"B","uuid":"b"}]}}"#).is_empty());
        assert!(duplicates("").is_empty());
    }

    #[test]
    fn only_the_last_start_counts_for_capture() {
        let broken = "Sunshine version: 1\nFatal: Unable to find display or encoder during startup.\n";
        assert!(capture_failed(broken));
        assert!(!capture_failed(&format!("{broken}Sunshine version: 1\nInfo: Found display\n")));
        assert!(!capture_failed(""));
    }

    #[test]
    fn conf_values_ignore_spaces_and_blanks() {
        let conf = "port = 50989\n# file_apps = /nope\nlog_path=\n";
        assert_eq!(conf_value(conf, "port").as_deref(), Some("50989"));
        assert_eq!(conf_value(conf, "log_path"), None);
        assert_eq!(conf_value(conf, "file_apps"), None);
    }

    #[test]
    fn the_unit_quotes_paths_with_spaces() {
        let text = unit_text(&["/a b/AppRun".into(), "/c/sunshine.conf".into()]);
        assert!(text.contains("ExecStart=\"/a b/AppRun\" /c/sunshine.conf\n"));
    }

    #[test]
    fn logins_are_random_and_plain() {
        let (u, a) = new_login();
        let (_, b) = new_login();
        assert_eq!(u, "swarmplay");
        assert_ne!(a, b);
        assert!(a.len() >= 16 && a.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn curl_quotes_escape() {
        assert_eq!(curl_quote(r#"a"b\c"#), r#"a\"b\\c"#);
    }
}

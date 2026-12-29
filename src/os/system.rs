//! The system's tools, run off the UI thread and never waited on forever: the sound outputs
//! (PipeWire), power (systemd), SwarmPlayOS's updates (rpm-ostree) and its installer. The network is in
//! net.rs and Bluetooth in bluetooth.rs, on SwarmPlayOS and on any Linux desktop that has them.

use std::path::Path;
use std::process::Command;
use tr::tr;

/// Written into the OS image (built in github.com/swarmplayhq/swarmplay-os).
pub const MARKER: &str = "/usr/lib/swarmplay-os/release";
/// What an image built under Azrak Launcher's name writes instead: still recognised.
const LEGACY_MARKER: &str = "/usr/lib/azrak-os/release";

/// An environment flag under SwarmPlay's name, or the one images from before the rename set.
fn flag(name: &str) -> bool {
    let legacy = name.replacen("SWARMPLAY_", "AZRAK_", 1);
    [name, legacy.as_str()].iter().any(|n| std::env::var_os(n).is_some_and(|v| v == "1"))
}

/// Running on SwarmPlayOS (or pretending to, for screenshots: `SWARMPLAY_OS=1`).
pub fn on_os() -> bool {
    // SwarmPlayOS is Linux: on Windows a stray C:\usr\lib\… must not turn the console side on.
    cfg!(unix) && (flag("SWARMPLAY_OS") || Path::new(MARKER).exists() || Path::new(LEGACY_MARKER).exists())
}

/// Run a system tool and wait at most `seconds` (some wait forever for missing hardware, e.g.
/// bluetoothctl without a Bluetooth adapter).
pub(super) fn run_for(seconds: u64, program: &str, args: &[&str]) -> Result<String, String> {
    run_with(seconds, program, args, None)
}

/// The same, with `input` typed into it: every process on the PC can read another's arguments, so a
/// password never goes there.
pub(super) fn run_with(seconds: u64, program: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    let mut cmd = Command::new(program);
    // Windows: console tools (shutdown.exe) without a console window flashing up.
    #[cfg(windows)]
    crate::winsys::no_console(&mut cmd);
    // Their answers are read here: always the same words, whatever the PC's language (LANGUAGE
    // would still win over C.UTF-8).
    cmd.env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE");
    let mut child = cmd.args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|_| tr!("{program} isn't installed", program))?;
    // Closed once written, so a tool that asks again gets an end instead of waiting.
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) { let _ = pipe.write_all(text.as_bytes()); }
    // Read as it comes: a long answer (every sound output, as JSON) would fill the pipe and stop it.
    fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || { let mut all = Vec::new(); if let Some(mut p) = pipe { let _ = p.read_to_end(&mut all); } all })
    }
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { break status; }
        if std::time::Instant::now() > deadline {
            // Killed, not asked: nmcli waiting for a password ignores being asked.
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr!("{program} didn't answer", program));
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    };
    let text = |t: std::thread::JoinHandle<Vec<u8>>| String::from_utf8_lossy(&t.join().unwrap_or_default()).into_owned();
    let (out, err) = (text(out), text(err));
    if status.success() { Ok(out) } else { Err(error_line(&err, &out)) }
}

/// Why it failed, in the tool's words: the line that says so (bluetoothctl says what it's trying
/// first, nmcli that a password is needed), else the first there is.
fn error_line(err: &str, out: &str) -> String {
    let lines = || err.lines().chain(out.lines()).map(str::trim).filter(|l| !l.is_empty());
    lines().find(|l| l.starts_with("Error: ") || l.starts_with("Failed to ") || l.contains("org.bluez.Error")).or_else(|| lines().next())
        .map(|l| l.trim_start_matches("Error: ").to_string()).unwrap_or_else(|| tr!("failed"))
}

pub(super) fn run(program: &str, args: &[&str]) -> Result<String, String> {
    run_for(10, program, args)
}

// ------------------------------------------------------------------ sound

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub label: String,
}

/// Sound outputs and the current one's index.
pub fn outputs() -> (Vec<Output>, Option<usize>) {
    // In English: what it answers is read, not shown.
    let pactl = |args: &[&str]| run("env", &[&["LC_ALL=C.UTF-8", "pactl"], args].concat());
    let list = pactl(&["-f", "json", "list", "sinks"]).map(|t| parse_outputs(&t)).unwrap_or_default();
    let current = pactl(&["get-default-sink"]).ok().map(|s| s.trim().to_string());
    let index = current.and_then(|c| list.iter().position(|o| o.name == c));
    (list, index)
}

fn parse_outputs(json: &str) -> Vec<Output> {
    let Ok(serde_json::Value::Array(sinks)) = serde_json::from_str(json) else { return vec![] };
    sinks.iter().filter_map(|s| {
        let name = s["name"].as_str()?.to_string();
        let description = s["description"].as_str().unwrap_or(&name);
        let port = s["active_port"].as_str().unwrap_or("");
        // "GA102 High Definition Audio Controller Digital Stereo (HDMI)" says less than "TV (HDMI)".
        let label = if port.starts_with("hdmi") || description.contains("HDMI") { tr!("TV or monitor (HDMI)") }
            else if port.contains("headphones") { tr!("Headphones") }
            else { description.replace(" Analog Stereo", "").replace(" Digital Stereo", "") };
        Some(Output { name, label })
    }).collect()
}

pub fn set_output(name: &str) -> Result<(), String> {
    run("pactl", &["set-default-sink", name]).map(|_| ())
}

// ------------------------------------------------------------------ installing from the USB stick

/// The SwarmPlayOS USB stick's installer (github.com/swarmplayhq/swarmplay-os, live/), or a stand-in for
/// screenshots and tests (`SWARMPLAY_INSTALLER`, run as the user instead of through pkexec).
fn installer() -> (String, bool) {
    match std::env::var("SWARMPLAY_INSTALLER") {
        Ok(p) if !p.is_empty() => (p, true),
        // A stick built under Azrak Launcher's name has it at the old path.
        _ if !Path::new("/usr/libexec/swarmplay-os/install").exists() && Path::new("/usr/libexec/azrak-os/install").exists() =>
            ("/usr/libexec/azrak-os/install".into(), false),
        _ => ("/usr/libexec/swarmplay-os/install".into(), false),
    }
}

/// Running from the SwarmPlayOS USB stick, so "Install SwarmPlayOS on this PC" is offered (or pretending
/// to, for screenshots: `SWARMPLAY_USB=1`).
pub fn on_usb() -> bool {
    if flag("SWARMPLAY_USB") {
        return true;
    }
    on_os() && Path::new(&installer().0).exists()
        && std::fs::read_to_string("/proc/cmdline").is_ok_and(|c| c.split_whitespace().any(|a| a == "rd.live.image"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    pub path: String,
    pub bytes: u64,
    pub model: String,
    /// Windows (an NTFS or BitLocker partition) is on it.
    pub windows: bool,
    pub usb: bool,
}

impl Disk {
    /// "512 GB": disks are sold in decimal gigabytes, so that's the number on the box.
    pub fn size(&self) -> String {
        let gb = self.bytes as f64 / 1e9;
        if gb >= 1000.0 {
            let tb = crate::i18n::num(gb / 1000.0, 1);
            format!("{} TB", tb.trim_end_matches(".0").trim_end_matches(",0"))
        } else { format!("{gb:.0} GB") }
    }
}

/// The disks SwarmPlayOS can be installed on (not the USB stick it runs from, nothing under 40 GB).
pub fn install_disks() -> Result<Vec<Disk>, String> {
    run(&installer().0, &["--disks"]).map(|t| parse_disks(&t))
}

fn parse_disks(text: &str) -> Vec<Disk> {
    text.lines().filter_map(|l| {
        let mut f = l.splitn(6, ' ');
        if f.next()? != "disk" {
            return None;
        }
        let path = f.next()?.to_string();
        let bytes = f.next()?.parse().ok()?;
        let windows = f.next()? == "1";
        let usb = f.next()? == "1";
        let model = f.next().map(|m| m.replace('_', " ").trim().to_string()).unwrap_or_else(|| tr!("Disk"));
        Some(Disk { path, bytes, model, windows, usb })
    }).collect()
}

/// One line the installer printed.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallEvent {
    Progress(f32, String),
    /// Installed; the edition (`minimal` or `minimal-nvidia`), whether Secure Boot's key screen
    /// comes at the restart, and whether NVIDIA's driver downloads on the installed system.
    Done { tag: String, mok: bool, nvidia_later: bool },
    Failed(String),
}

pub fn parse_install_line(line: &str) -> Option<InstallEvent> {
    let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    match word {
        "progress" => {
            let (pct, text) = rest.split_once(' ').unwrap_or((rest, ""));
            Some(InstallEvent::Progress(pct.parse::<f32>().ok()? / 100.0, text.to_string()))
        }
        "done" => {
            let mut f = rest.split_whitespace();
            let tag = f.next().unwrap_or("minimal").to_string();
            let flags: Vec<&str> = f.collect();
            Some(InstallEvent::Done { tag, mok: flags.contains(&"mok"), nvidia_later: flags.contains(&"nvidia-later") })
        }
        "error" => Some(InstallEvent::Failed(rest.to_string())),
        _ => None,
    }
}

/// Erase `disk` and install SwarmPlayOS on it, as root through pkexec (the stick allows it for the
/// console's user without a password). `each` gets every line the installer prints; the result
/// is how it ended.
pub fn install(disk: &str, mut each: impl FnMut(InstallEvent)) -> InstallEvent {
    use std::io::BufRead;
    use std::process::Stdio;
    let (program, stand_in) = installer();
    let mut command = if stand_in { Command::new(&program) } else { Command::new("pkexec") };
    if !stand_in {
        command.arg(&program);
    }
    let child = command.arg(disk).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return InstallEvent::Failed(tr!("The installer didn't start: {e}", e)),
    };
    let mut end = None;
    if let Some(out) = child.stdout.take() {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            match parse_install_line(&line) {
                Some(e @ InstallEvent::Progress(..)) => each(e),
                Some(e) => end = Some(e),
                None => {}
            }
        }
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    end.unwrap_or_else(|| InstallEvent::Failed(if ok { tr!("The installer stopped without finishing.") } else { tr!("The installer stopped.") }))
}

// ------------------------------------------------------------------ power and updates

/// What the Power menu can do to the PC (SwarmPlayOS's, and a desktop's too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcPower {
    /// Rest mode: the PC sleeps (suspend to RAM), its power button wakes it.
    Rest,
    Off,
    Restart,
}

/// The command for each: systemd's, which logind lets the active local user run (polkit's
/// allow_active; with someone else logged in too it may ask for a password).
#[cfg(unix)]
pub fn power_command(what: PcPower) -> (&'static str, &'static [&'static str]) {
    match what {
        PcPower::Rest => ("systemctl", &["suspend"]),
        PcPower::Off => ("systemctl", &["poweroff"]),
        PcPower::Restart => ("systemctl", &["reboot"]),
    }
}

/// Windows: shutdown.exe, which any signed-in user may run, at once (/t 0). Rest mode isn't a
/// command here (`power` asks Windows to sleep directly); this is only what tests look at.
#[cfg(windows)]
pub fn power_command(what: PcPower) -> (&'static str, &'static [&'static str]) {
    match what {
        PcPower::Rest => ("SetSuspendState", &[]),
        PcPower::Off => ("shutdown", &["/s", "/t", "0"]),
        PcPower::Restart => ("shutdown", &["/r", "/t", "0"]),
    }
}

/// Run `what` through `run` (the real one runs the command; tests hand a stand-in).
pub fn power_with(what: PcPower, run: impl Fn(&str, &[&str]) -> Result<String, String>) -> Result<(), String> {
    let (program, args) = power_command(what);
    run(program, args).map(|_| ())
}

/// Do it. A minute at most: polkit may ask for a password first.
#[cfg(unix)]
pub fn power(what: PcPower) -> Result<(), String> {
    power_with(what, |program, args| run_for(60, program, args))
}

/// Windows: sleep (not hibernate) through powrprof, which needs the shutdown privilege switched
/// on in our token first (every user has it, off by default); off and restart through shutdown.exe.
#[cfg(windows)]
pub fn power(what: PcPower) -> Result<(), String> {
    if what == PcPower::Rest {
        if let Err(e) = enable_shutdown_privilege() {
            crate::log!("power: could not enable the shutdown privilege: {e}");
        }
        let ok = unsafe { windows_sys::Win32::System::Power::SetSuspendState(false, false, false) };
        if ok { return Ok(()); }
        let e = std::io::Error::last_os_error();
        crate::log!("power: SetSuspendState failed: {e}");
        return Err(e.to_string());
    }
    power_with(what, |program, args| run_for(60, program, args))
}

/// Switch SE_SHUTDOWN_NAME on in this process's token.
#[cfg(windows)]
fn enable_shutdown_privilege() -> Result<(), std::io::Error> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_SUCCESS, HANDLE, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let result = if LookupPrivilegeValueW(std::ptr::null(), SE_SHUTDOWN_NAME, &mut luid) == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            let wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            // Succeeds even when the privilege wasn't granted; GetLastError says (NOT_ALL_ASSIGNED).
            let ok = AdjustTokenPrivileges(token, 0, &wanted, 0, std::ptr::null_mut(), std::ptr::null_mut());
            let last = GetLastError();
            if ok == 0 || last != ERROR_SUCCESS { Err(std::io::Error::from_raw_os_error(last as i32)) } else { Ok(()) }
        };
        CloseHandle(token);
        result
    }
}

pub fn restart() -> Result<(), String> {
    power(PcPower::Restart)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Update {
    /// The running system's version, e.g. "44.20261007".
    pub version: String,
    /// A newer system is downloaded and starts at the next restart.
    pub staged: Option<String>,
}

pub fn update_status() -> Option<Update> {
    run("rpm-ostree", &["status", "--json"]).ok().and_then(|t| parse_update(&t))
}

fn parse_update(json: &str) -> Option<Update> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let deployments = v["deployments"].as_array()?;
    let version = |d: &serde_json::Value| d["version"].as_str().map(str::to_string)
        .or_else(|| d["container-image-reference-digest"].as_str().map(|s| s.chars().rev().take(7).collect::<String>().chars().rev().collect()))
        .unwrap_or_default();
    let booted = deployments.iter().find(|d| d["booted"].as_bool() == Some(true))?;
    let staged = deployments.iter().find(|d| d["staged"].as_bool() == Some(true)).map(version);
    Some(Update { version: version(booted), staged })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn on_windows_off_and_restart_are_shutdown_exe_at_once() {
        assert_eq!(power_command(PcPower::Off), ("shutdown", &["/s", "/t", "0"][..]));
        assert_eq!(power_command(PcPower::Restart), ("shutdown", &["/r", "/t", "0"][..]));
        assert!(!on_os(), "never SwarmPlayOS on Windows");
    }

    #[test]
    #[cfg(unix)]
    fn each_power_choice_runs_systemds_command_and_says_why_it_failed() {
        // A stand-in runs nothing: it remembers what it was asked and answers as told.
        let asked = std::cell::RefCell::new(Vec::new());
        let ok = |p: &str, a: &[&str]| { asked.borrow_mut().push(format!("{p} {}", a.join(" "))); Ok(String::new()) };
        for what in [PcPower::Rest, PcPower::Off, PcPower::Restart] {
            assert_eq!(power_with(what, ok), Ok(()));
        }
        assert_eq!(*asked.borrow(), ["systemctl suspend", "systemctl poweroff", "systemctl reboot"]);
        let refused = |_: &str, _: &[&str]| Err("Operation inhibited by \"GNOME Shell\"".to_string());
        assert_eq!(power_with(PcPower::Off, refused), Err("Operation inhibited by \"GNOME Shell\"".into()));
    }

    #[test]
    #[cfg(unix)]
    fn a_tool_answers_in_english_whatever_the_language_and_is_typed_into_unseen() {
        assert_eq!(run("sh", &["-c", "echo $LC_ALL${LANGUAGE-unset}"]).unwrap().trim(), "C.UTF-8unset");
        // What's typed arrives whole, and then there's an end: a second question isn't waited on.
        let echo = run_with(5, "sh", &["-c", "read -r a; echo \"[$a]\"; read -r b || echo end"], Some("p\\9 a:s\n")).unwrap();
        assert_eq!(echo, "[p\\9 a:s]\nend\n");
        // More than a pipe holds.
        assert_eq!(run("sh", &["-c", "head -c 300000 /dev/zero | tr '\\0' x"]).unwrap().len(), 300_000);
        assert!(run_for(0, "sleep", &["5"]).is_err());
    }

    #[test]
    fn a_failure_is_told_by_the_line_that_says_it() {
        assert_eq!(error_line("", "Attempting to connect to A0:5A\nFailed to connect: org.bluez.Error.Failed br-connection-page-timeout\n"),
            "Failed to connect: org.bluez.Error.Failed br-connection-page-timeout");
        assert_eq!(error_line("Error: No network with SSID 'x' found.\n", "Passwords or encryption keys are required\n"), "No network with SSID 'x' found.");
        assert_eq!(error_line("", "No default controller available\n"), "No default controller available");
        assert_eq!(error_line("", ""), "failed");
    }

    #[test]
    fn reads_sound_outputs() {
        let json = r#"[{"name":"alsa_output.usb-Shure_Inc_Shure_MV7-00.analog-stereo","description":"Shure MV7 Analog Stereo","active_port":"analog-output"},
            {"name":"alsa_output.pci-0000_01_00.1.hdmi-stereo","description":"GA102 High Definition Audio Controller Digital Stereo (HDMI)","active_port":"hdmi-output-0"},
            {"name":"bluez_output.70_5A_6F_6D_EF_70.1","description":"EarFun Wave Pro","active_port":"headset-output"}]"#;
        let labels: Vec<_> = parse_outputs(json).into_iter().map(|o| o.label).collect();
        assert_eq!(labels, vec!["Shure MV7", "TV or monitor (HDMI)", "EarFun Wave Pro"]);
    }

    #[test]
    fn reads_the_installer() {
        let disks = parse_disks("disk /dev/nvme0n1 512110190592 1 0 Samsung_SSD 970 EVO\ndisk /dev/sdb 2000398934016 0 1 CT2000BX500SSD1\nnoise\n");
        assert_eq!(disks.len(), 2);
        assert_eq!((disks[0].model.as_str(), disks[0].size(), disks[0].windows, disks[0].usb), ("Samsung SSD 970 EVO", "512 GB".to_string(), true, false));
        assert_eq!((disks[1].size(), disks[1].usb), ("2 TB".to_string(), true));
        assert_eq!(parse_install_line("progress 35 Copying SwarmPlayOS"), Some(InstallEvent::Progress(0.35, "Copying SwarmPlayOS".into())));
        assert_eq!(parse_install_line("done minimal-nvidia mok"), Some(InstallEvent::Done { tag: "minimal-nvidia".into(), mok: true, nvidia_later: false }));
        assert_eq!(parse_install_line("done minimal nvidia-later"), Some(InstallEvent::Done { tag: "minimal".into(), mok: false, nvidia_later: true }));
        assert_eq!(parse_install_line("done minimal"), Some(InstallEvent::Done { tag: "minimal".into(), mok: false, nvidia_later: false }));
        assert_eq!(parse_install_line("error Installing on /dev/sda failed."), Some(InstallEvent::Failed("Installing on /dev/sda failed.".into())));
        assert_eq!(parse_install_line("Deploying container image"), None);
    }

    #[test]
    fn reads_system_updates() {
        let json = r#"{"deployments":[{"booted":false,"staged":true,"version":"44.20261008"},{"booted":true,"version":"44.20261007"},{"booted":false,"version":"44.20261001"}]}"#;
        assert_eq!(parse_update(json), Some(Update { version: "44.20261007".into(), staged: Some("44.20261008".into()) }));
        assert_eq!(parse_update(r#"{"deployments":[{"booted":true,"version":"44.1"}]}"#).unwrap().staged, None);
    }
}

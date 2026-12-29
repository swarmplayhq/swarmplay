//! Settings → System: the clock's format (Language), what this PC and SwarmPlay are (About, as a
//! console's System Information: lines to read, after "This PC"'s verdict on PS5 and PS4 games), and
//! starting over with the settings as they came (Start-up).

use crate::app::*;
use crate::audio::{self, Sound};
use crate::config::Config;
use crate::i18n::CLOCKS;
use crate::os::power::Power;
use crate::settings::SId;
use crate::SettingData;
use std::path::{Path, PathBuf};
use tr::tr;

fn clock_label(format: &str) -> String {
    match format {
        "12" => tr!("12-hour"),
        "24" => tr!("24-hour"),
        _ => tr!("Automatic"),
    }
}

/// The system's name ("Nobara Linux 44 (GNOME)") and its kernel.
#[cfg(unix)]
fn system_names() -> (String, String) {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    (os_name(&read("/etc/os-release")), read("/proc/sys/kernel/osrelease").trim().to_string())
}

/// Windows: the edition and version, and the build in the kernel's place.
#[cfg(windows)]
fn system_names() -> (String, String) {
    let nt = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let get = |name: &str| crate::windesk::reg_get(crate::windesk::HKLM, nt, name).unwrap_or_default();
    let build = get("CurrentBuildNumber");
    let mut product = get("ProductName");
    // Windows 11 still calls itself "Windows 10" there; its builds start at 22000.
    if build.parse().unwrap_or(0) >= 22000 { product = product.replacen("Windows 10", "Windows 11", 1); }
    (format!("{product} {}", get("DisplayVersion")).trim().to_string(), if build.is_empty() { build } else { format!("Windows NT {build}") })
}

#[cfg_attr(not(unix), allow(dead_code))]
fn os_name(release: &str) -> String {
    let field = |key: &str| release.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim().trim_matches(['"', '\'']).to_string()).filter(|v| !v.is_empty());
    field("PRETTY_NAME=").or_else(|| field("NAME=")).unwrap_or_else(|| "Linux".into())
}

/// This PC's address on its network: the one it would reach the internet from. Nothing is sent
/// (connecting a UDP socket only picks the way out); the address asked about is kept for examples.
fn ip_address() -> Option<String> {
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect(("192.0.2.1", 9)).ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified() && !ip.is_loopback()).map(|ip| ip.to_string())
}

/// The settings as they came, keeping what isn't a preference: where games, downloads and emulators
/// are, who plays here, the display SwarmPlay is on, the language it's read in, how remote play is
/// paired, the games hidden, and downloads kept to a VPN (turning that off by itself would show the
/// player's address to strangers).
fn as_it_came(old: &Config) -> Config {
    let mut new = Config {
        emulator: old.emulator.clone(),
        game_dirs: old.game_dirs.clone(),
        download_dir: old.download_dir.clone(),
        install_dir: old.install_dir.clone(),
        storage: old.storage.clone(),
        drives: old.drives.clone(),
        monitor: old.monitor.clone(),
        vpn_only: old.vpn_only,
        vpn_interface: old.vpn_interface.clone(),
        remote_play: old.remote_play,
        remote_user: old.remote_user.clone(),
        remote_pass: old.remote_pass.clone(),
        remote_away: old.remote_away,
        hidden_games: old.hidden_games.clone(),
        wishlist: old.wishlist.clone(),
        recent_searches: old.recent_searches.clone(),
        last_digest_day: old.last_digest_day,
        language: old.language.clone(),
        setup_done: old.setup_done,
        user_name: old.user_name.clone(),
        avatar_color: old.avatar_color.clone(),
        avatar_image: old.avatar_image.clone(),
        profiles: old.profiles.clone(),
        profile: old.profile,
        ..Config::default()
    };
    // The one playing's entry follows the fields (their theme as it came); the others' stay theirs.
    new.keep_profile();
    new
}

/// A copy of the settings file beside it, named by the day and time, never over an earlier one.
fn back_up(file: &Path, stamp: &str) -> std::io::Result<PathBuf> {
    for n in 1.. {
        let to = file.with_file_name(if n == 1 { format!("config-{stamp}.json") } else { format!("config-{stamp}-{n}.json") });
        if to.exists() { continue; }
        std::fs::copy(file, &to)?;
        return Ok(to);
    }
    unreachable!()
}

impl App {
    /// About's lines: what each is, and what it says here.
    fn about_lines(&self) -> Vec<(String, String)> {
        let (os, kernel) = system_names();
        let mut lines = vec![(tr!("SwarmPlay version"), crate::update::current_version().to_string()), (tr!("System"), os), (tr!("Kernel"), kernel)];
        if let Some(specs) = self.pc.as_ref().map(|pc| pc.specs()) {
            lines.push((tr!("Processor"), format!("{} · {}", specs.cpu_name(), tr!("{n} core" | "{n} cores" % specs.cores))));
            lines.push((tr!("Memory"), format!("{} GB", specs.ram_gb.round())));
            if let Some(g) = specs.gpu() {
                lines.push((tr!("Graphics card"), if g.discrete { format!("{} · {} GB", g.short_name(), g.vram_gb.round()) } else { g.short_name() }));
                lines.push((tr!("Graphics driver"), g.driver.clone()));
            }
        }
        lines.push((tr!("IP address"), ip_address().unwrap_or_else(|| tr!("Not connected"))));
        if let Some(p) = self.storage_places().into_iter().find(|p| p.default).filter(|p| p.total > 0) {
            lines.push((tr!("Storage"), tr!("{free} free of {total}", free = crate::storage::size(p.free), total = crate::storage::size(p.total))));
        }
        lines.retain(|(_, v)| !v.is_empty());
        lines
    }

    pub fn about_rows(&self, cfg: &Config) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let mut r = row(3, &tr!("Clock"));
        r.value = clock_label(&cfg.clock_format).into();
        r.help = tr!("Automatic follows the language").into();
        let mut rows = vec![(SId::ClockFormat, r)];
        for (i, (label, value)) in self.about_lines().into_iter().enumerate() {
            let mut r = row(10, &label);
            r.value = value.into();
            rows.push((SId::AboutLine(i as u8), r));
        }
        rows
    }

    /// The last of Start-up's rows.
    pub fn reset_row(&self) -> (SId, SettingData) {
        let mut r = SettingData { kind: 4, label: tr!("Reset settings").into(), danger: true, ..Default::default() };
        r.help = tr!("Every setting as it came · games, downloads, saves and users stay").into();
        (SId::ResetSettings, r)
    }

    /// A row pressed. False: not one of these.
    pub fn about_activate(&mut self, id: SId) -> bool {
        match id {
            SId::ClockFormat => return self.about_change(id, 1),
            // A line to read.
            SId::AboutLine(_) => {}
            SId::ResetSettings => self.power_ask(Power::Reset),
            _ => return false,
        }
        true
    }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn about_change(&mut self, id: SId, dir: i32) -> bool {
        if id != SId::ClockFormat { return false; }
        let cur = self.cfg.lock().unwrap().clock_format.clone();
        let at = CLOCKS.iter().position(|c| *c == cur).unwrap_or(0) as i32;
        let next = CLOCKS[(at + dir).rem_euclid(CLOCKS.len() as i32) as usize];
        self.save_cfg(|c| c.clock_format = next.into());
        crate::i18n::set_clock(next);
        audio::play(Sound::Move);
        // The clock itself, at once.
        self.tick();
        self.refresh_settings();
        true
    }

    /// Reset settings, confirmed: a copy of the file as it was, the settings as they came, and
    /// SwarmPlay starts again with them (as a console does), so every part of it reads them anew.
    /// False: nothing was changed (the row says why).
    pub fn settings_reset(&mut self) -> bool {
        let tm = crate::util::local_time();
        let stamp = format!("{:04}-{:02}-{:02}-{:02}{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min);
        // As it stands now, on the disk, before it's copied.
        self.cfg.lock().unwrap().save();
        match back_up(&Config::path(), &stamp) {
            Ok(copy) => crate::log!("settings reset; as they were: {}", copy.display()),
            Err(e) => {
                crate::log!("settings not reset, no copy could be made: {e}");
                audio::play(Sound::Error);
                self.note_setting(SId::ResetSettings, &tr!("Nothing changed: couldn't keep a copy of the settings ({e})", e), 2);
                return false;
            }
        }
        {
            let mut c = self.cfg.lock().unwrap();
            *c = as_it_came(&c);
            c.save();
        }
        // These two are files the games read, not SwarmPlay.
        let hud = Config::default().perf_hud;
        self.set_perf_hud(&hud);
        self.framegen_change(|_| {});
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    #[test]
    fn a_reset_keeps_where_things_are_and_who_plays() {
        let ana = Profile { id: "p1".into(), user_name: "Ana".into(), theme_accent: "Pink".into(), language: "pt_BR".into(), ..Default::default() };
        let old = Config {
            emulator: "/opt/kyty".into(), game_dirs: vec!["/mnt/a".into(), "/mnt/b".into()], download_dir: "/mnt/dl".into(), install_dir: "/mnt/a".into(),
            storage: vec!["/mnt/b".into()], vpn_only: true, vpn_interface: "wg0".into(), remote_play: true, remote_pass: "secret".into(),
            hidden_games: vec!["x".into()], wishlist: vec![crate::wishlist::Wish { topic: 7, ..Default::default() }], setup_done: true, user_name: "Leo".into(), language: "pt_BR".into(), monitor: "HDMI-1".into(),
            profiles: vec![Profile { id: "p0".into(), user_name: "Leo".into(), theme_accent: "Green".into(), ..Default::default() }, ana.clone()], profile: 0,
            // Preferences.
            theme_accent: "Green".into(), text_size: 130, high_contrast: true, bold_text: true, screen_awake: false, clock_format: "24".into(),
            upload_limit_mb: 1, fullscreen: false, notify_popups: false, extra_args: "--x".into(), width: 3840, height: 2160, ..Config::default()
        };
        let new = as_it_came(&old);
        assert_eq!((&new.emulator, &new.game_dirs, &new.download_dir, &new.install_dir, &new.storage), (&old.emulator, &old.game_dirs, &old.download_dir, &old.install_dir, &old.storage));
        assert!(new.vpn_only && new.vpn_interface == "wg0", "downloads never leave the VPN by themselves");
        assert!(new.remote_play && new.remote_pass == "secret" && new.setup_done && new.monitor == "HDMI-1" && new.hidden_games == old.hidden_games && new.wishlist == old.wishlist);
        assert_eq!((new.user_name.as_str(), new.language.as_str(), new.profiles.len()), ("Leo", "pt_BR", 2));
        assert_eq!(new.profiles[1], ana, "someone else's look stays theirs");
        let came = Config::default();
        assert_eq!((new.theme_accent.as_str(), new.profiles[0].theme_accent.as_str()), ("Blue", "Blue"));
        assert_eq!((new.text_size, new.high_contrast, new.bold_text, new.screen_awake, new.clock_format.as_str()), (100, false, false, true, "Automatic"));
        assert_eq!((new.upload_limit_mb, new.fullscreen, new.notify_popups, new.extra_args.as_str(), new.width), (came.upload_limit_mb, true, true, "", 1920));
    }

    #[test]
    fn the_settings_are_copied_beside_the_file_and_no_copy_is_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        std::fs::write(&file, "one").unwrap();
        let first = back_up(&file, "2026-12-28-2130").unwrap();
        std::fs::write(&file, "two").unwrap();
        let second = back_up(&file, "2026-12-28-2130").unwrap();
        assert_eq!(first, dir.path().join("config-2026-12-28-2130.json"));
        assert_eq!((std::fs::read_to_string(first).unwrap(), std::fs::read_to_string(second).unwrap()), ("one".into(), "two".into()));
        assert!(back_up(&dir.path().join("gone.json"), "x").is_err(), "nothing to copy: the reset doesn't go on");
    }

    #[test]
    fn the_system_goes_by_its_own_name() {
        assert_eq!(os_name("NAME=\"Nobara Linux\"\nPRETTY_NAME=\"Nobara Linux 44 (GNOME)\"\n"), "Nobara Linux 44 (GNOME)");
        assert_eq!(os_name("NAME=Arch\n"), "Arch");
        assert_eq!(os_name(""), "Linux");
    }
}

//! Settings, as a console's: one list of sections, then a section's own pages on the left and the
//! chosen page's rows on the right; controller-friendly editing, instant save.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::config::{PRESENT_MODES, RESOLUTIONS};
use crate::util;
use crate::{SettingData, SettingSection};
use tr::tr;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SId {
    Header,
    // The network (os/net_ui.rs) and Bluetooth (os/bt_ui.rs), where the system lets SwarmPlay change them
    Internet,
    WifiNet(u16),
    WifiMore,
    /// Wi-Fi on or off, a network that hides its name, what this connection is (a line of it) and
    /// whether it reaches the internet.
    WifiRadio,
    WifiHidden,
    NetDetail(u8),
    NetTest,
    BtRadio,
    BtPair,
    BtFound(u16),
    BtDevice(u16),
    // Power (src/os/power_ui.rs)
    ScreenAwake,
    AwakeDownload,
    SleepTimer,
    PowerProfile,
    ChargeLimit,
    Brightness,
    // Clock, About, starting over (src/about.rs)
    ClockFormat,
    AboutLine(u8),
    ResetSettings,
    // Microphone and the output's test (src/mic_ui.rs)
    MicInput,
    MicLevel,
    MicMute,
    SoundTest,
    // Controllers (src/pad_ui.rs): each one's battery, trying the buttons, vibration, the PS button's hold
    PadBattery(u16),
    PadTest,
    PadRumble,
    PsHold,
    /// Which buttons the interface shows (src/pad_kind.rs).
    PadIcons,
    // The game's picture, through Gamescope (src/picture.rs)
    GameVrr,
    GameFps,
    GameFilter,
    GameSharp,
    GameHdr,
    /// Games hidden from Home and the Game Library (src/game_settings.rs).
    HiddenGames,
    SystemUpdate,
    InstallOs,
    Restart,
    ShutDown,
    // Games
    /// A game folder (src/storage.rs), and the row that adds one with the folder picker.
    GameDir(u16),
    /// The installed games' list (src/games.rs).
    InstalledGames,
    GameDirAdd,
    InstallDir,
    DownloadDir,
    Rescan,
    // Playing
    Fullscreen,
    ReturnOnExit,
    Controls,
    ThisPc,
    // Remote play (src/remote_ui.rs)
    /// The section's top card: how remote play stands, and its switch.
    RemotePlay,
    /// The one thing to do when it needs you.
    RemoteFix,
    RemotePair,
    /// A paired device.
    RemoteDevice(u16),
    RemoteAway,
    RemoteTailnet,
    /// Wake-on-LAN (src/remote_wake.rs).
    RemoteWake,
    RemoteAdvanced,
    RemoteAddress,
    RemoteWeb,
    RemoteRestart,
    // Downloads
    VpnOnly,
    Vpn,
    VpnAdd,
    SeedCompleted,
    UploadLimit,
    Downloads,
    // Updates
    AppUpdate,
    KytyUpdate,
    ShadUpdate,
    AutoUpdate,
    KytyRollback,
    ShadRollback,
    // Notifications (src/toast.rs)
    NotifPopups,
    NotifSecs,
    NotifSound,
    NotifGames,
    NotifDesktop,
    NotifDnd,
    NotifCat(u8),
    // Controllers in Windows games (src/wine_pads.rs)
    WineSdlPads,
    /// Which controller native PC games see (src/pc_pads.rs).
    PcPad,
    // In-game overlay (src/overlay_ui.rs)
    OverlayHelper,
    OverlayPause,
    /// Games inside a Gamescope of their own (src/gamescope.rs).
    GameGamescope,
    /// How much "Save recent gameplay" keeps.
    ReplayLength,
    /// The performance overlay's level (src/perf_hud.rs).
    PerfHud,
    /// Frame generation, how carefully, at whose pace, and back to how it came (src/framegen.rs).
    FrameGen,
    FrameGenQuality,
    FrameGenPace,
    FrameGenReset,
    // Storage (src/storage.rs)
    StoragePlace(u16),
    /// A line of a drive's legend: games, downloads, media, other.
    StoragePart(u16, u8),
    StorageAdd,
    // Sound (src/sound.rs)
    SoundVolume,
    SoundMute,
    SoundOut,
    // Theme (src/theme.rs)
    ThemeWallpaper,
    ThemeImage,
    ThemeAccent,
    // Accessibility
    ReduceMotion,
    TextSize,
    BigFocus,
    HighContrast,
    BoldText,
    // Launcher
    Display,
    Language,
    /// The name on the avatar (src/onboard.rs types it).
    Name,
    /// The avatar's picture (src/avatar.rs).
    Avatar,
    AvatarColor,
    /// The first-run setup again (src/onboard.rs).
    RunSetup,
    /// Who's playing (src/profiles.rs).
    SwitchUser,
    RemoveUser,
    /// System: start in the background when someone logs in, and closing only hides the window
    /// (src/background.rs). Not on SwarmPlayOS.
    StartWithPc,
    KeepRunning,
    Sounds,
    HomeMusic,
    Share,
    // Advanced
    Emulator,
    Resolution,
    Present,
    Amd,
    Extra,
    Refresh,
    Quit,
}

/// The avatar's colour as Settings shows it ("Same as accent" when it has none of its own).
pub fn avatar_label(key: &str) -> String {
    if key.is_empty() { tr!("Same as accent") } else { crate::theme::accent_label(key) }
}

fn row(kind: i32, label: &str) -> SettingData {
    SettingData { kind, label: label.into(), ..Default::default() }
}

/// What Settings shows about VPNs, to notice when one connects or drops.
pub fn vpn_signature() -> String {
    crate::vpn::list().iter().map(|v| format!("{}:{} ", v.name, v.connected)).collect()
}

/// A download's progress on its row, which already names the app: "Downloading KytyPS5 0.4 · 45%"
/// → "0.4 · 45%" (from the version on, in any language); without it, the whole text.
fn from_version(progress: &str, version: Option<&str>) -> String {
    match version.filter(|v| !v.is_empty()).and_then(|v| progress.find(v)) {
        Some(i) => progress[i..].to_string(),
        None => progress.to_string(),
    }
}

/// Where a row went after Settings was rebuilt: the same row and name; else the same kind of row
/// with that name (a device that moved in the list); else the same row.
fn same_row(row: (SId, &str), rows: &[(SId, &str)]) -> Option<usize> {
    let kind = std::mem::discriminant(&row.0);
    rows.iter().position(|r| *r == row)
        .or_else(|| rows.iter().position(|r| std::mem::discriminant(&r.0) == kind && r.1 == row.1))
        .or_else(|| rows.iter().position(|r| r.0 == row.0))
}


/// Rows for what the Windows build doesn't have (docs/WINDOWS.md): Gamescope, MangoHud, Wine's
/// controllers, the Linux in-game overlay and its captures, remote play (Sunshine and Tailscale as
/// Linux runs them, Wake-on-LAN through NetworkManager) and the VPN rows (NetworkManager, and
/// downloads bound to the VPN's interface).
pub fn linux_only(id: SId) -> bool {
    matches!(id, SId::GameGamescope | SId::PerfHud | SId::FrameGen | SId::FrameGenQuality | SId::FrameGenPace | SId::FrameGenReset | SId::WineSdlPads | SId::PcPad | SId::OverlayHelper | SId::OverlayPause
        | SId::ReplayLength | SId::RemotePlay | SId::RemoteFix | SId::RemotePair | SId::RemoteDevice(_) | SId::RemoteAway
        | SId::RemoteTailnet | SId::RemoteWake | SId::RemoteAdvanced | SId::RemoteAddress | SId::RemoteWeb | SId::RemoteRestart
        | SId::VpnOnly | SId::Vpn | SId::VpnAdd
        | SId::GameVrr | SId::GameFps | SId::GameFilter | SId::GameSharp | SId::GameHdr
        | SId::PowerProfile | SId::ChargeLimit | SId::Brightness | SId::MicInput | SId::MicLevel | SId::MicMute)
}

/// Drop the Linux-only rows, then any named section left with no rows under its header.
fn hide_linux_only(rows: &mut Vec<(SId, SettingData)>) {
    rows.retain(|(id, _)| !linux_only(*id));
    let mut keep = vec![true; rows.len()];
    for i in 0..rows.len() {
        let empty = rows.get(i + 1).is_none_or(|(id, _)| *id == SId::Header);
        if rows[i].0 == SId::Header && !rows[i].1.label.is_empty() && empty { keep[i] = false; }
    }
    let mut keep = keep.into_iter();
    rows.retain(|_| keep.next().unwrap_or(true));
}

impl App {
    /// Every row, as it stands now; `place` puts each on its page. Each row shows its value; `help`
    /// says what it's for (under the row while it's selected), `hint` how it stands now.
    pub fn build_settings(&mut self) {
        let cfg = self.cfg.lock().unwrap().clone();
        let mut rows: Vec<(SId, SettingData)> = Vec::new();
        let header = |rows: &mut Vec<(SId, SettingData)>, label: &str| rows.push((SId::Header, row(0, label)));

        // The system's (src/os/system_ui.rs), each in the section a player looks in: the internet in
        // Network, Bluetooth in Controllers, and SwarmPlayOS's update in System.
        let system = self.system_rows();
        let take = |section: &str| system.iter().filter(|(id, _)| place(*id).is_some_and(|p| p.0 == section)).cloned().collect::<Vec<_>>();
        let (network, bluetooth, os_update) = (take("NETWORK"), take("CONTROLLERS"), take("SYSTEM"));
        if !network.is_empty() {
            header(&mut rows, "NETWORK");
            rows.extend(network);
        }

        header(&mut rows, "GAMES");
        rows.extend(self.game_folder_rows());
        rows.extend(self.hidden_rows(&cfg));
        let mut r = row(2, &tr!("Return to SwarmPlay when a game closes"));
        r.on = cfg.return_on_exit;
        r.help = tr!("Off: SwarmPlay stays in the background after you play").into();
        rows.push((SId::ReturnOnExit, r));
        let unshared = self.my_results.unshared().len();
        let mut r = row(4, &tr!("Share your game ratings"));
        (r.value, r.value_kind) = if unshared > 0 { (tr!("{unshared} to share", unshared).into(), 3) } else { (tr!("Nothing new").into(), 0) };
        r.help = if self.my_results.games.is_empty() {
            tr!("Rate a game from its Options menu after you play it, then share it here").into()
        } else if cfg!(windows) {
            tr!("Tells the emulator teams which games work on Windows · needs a free GitHub account").into()
        } else {
            tr!("Tells the emulator teams which games work on Linux · needs a free GitHub account").into()
        };
        rows.push((SId::Share, r));

        header(&mut rows, "STORAGE");
        rows.extend(self.storage_rows().0);
        rows.extend(self.storage_folder_rows());

        header(&mut rows, "DOWNLOADS");
        rows.extend(self.download_rows(&cfg));

        header(&mut rows, "SCREEN");
        let mut r = row(3, &tr!("Display"));
        r.value = match self.monitors.iter().find(|m| m.name == cfg.monitor) {
            Some(m) => format!("{} · {}×{}", crate::display::monitor_label(&m.name), m.w, m.h),
            None => tr!("Primary display"),
        }
        .into();
        r.help = tr!("Where SwarmPlay and your games show · SwarmPlay restarts there").into();
        rows.push((SId::Display, r));
        let mut r = row(2, &tr!("Play games in fullscreen"));
        r.on = cfg.fullscreen;
        r.help = tr!("PS5 and PS4 games · off: they open in a window").into();
        rows.push((SId::Fullscreen, r));
        rows.extend(self.gamescope_row(&cfg));
        rows.extend(self.picture_rows(&cfg));
        rows.extend(self.framegen_rows(&cfg));
        let mut r = row(3, &tr!("Resolution (PS5 games)"));
        r.value = format!("{} × {}", cfg.width, cfg.height).into();
        r.help = tr!("Higher looks sharper · lower runs faster").into();
        rows.push((SId::Resolution, r));
        let mut r = row(3, &tr!("Frame sync (PS5 games)"));
        r.value = crate::config::present_label(&cfg.present_mode).into();
        r.help = tr!("Try V-Sync if the picture tears").into();
        rows.push((SId::Present, r));

        header(&mut rows, "SOUND");
        rows.extend(self.sound_rows());
        rows.extend(self.mic_rows(&cfg));

        header(&mut rows, "CONTROLLERS");
        rows.extend(bluetooth);
        rows.extend(self.pad_rows(&cfg));
        let connected = !crate::gamepad::connected().is_empty();
        let mut r = row(4, &tr!("Controller & keyboard"));
        r.value = crate::gamepad::status().into();
        r.value_kind = if connected { 1 } else { 0 };
        r.help = if connected { tr!("Works in games with no setup · open to see its buttons") } else { tr!("Games play best with a controller · open to see the keyboard keys") }.into();
        rows.push((SId::Controls, r));
        let mut r = row(3, &tr!("Controller in PC games"));
        r.value = crate::pc_pads::label(&cfg.pc_pad).into();
        r.help = tr!("For games that see your controller twice · Automatic follows the one connected").into();
        rows.push((SId::PcPad, r));
        let mut r = row(2, &tr!("Show controllers as Xbox ones in Windows games"));
        r.on = cfg.wine_xinput_pads;
        r.help = tr!("Only for Windows games that don't see your controller").into();
        rows.push((SId::WineSdlPads, r));

        header(&mut rows, "OVERLAY");
        rows.extend(self.overlay_rows(&cfg));

        header(&mut rows, crate::remote_ui::SECTION);
        rows.extend(self.remote_rows(&cfg));

        header(&mut rows, "NOTIFICATIONS");
        rows.extend(self.notify_rows(&cfg));

        header(&mut rows, "THEME");
        rows.extend(self.theme_rows());

        header(&mut rows, "ACCESSIBILITY");
        let mut r = row(2, &tr!("Reduce motion"));
        r.on = cfg.reduce_motion;
        r.help = tr!("Screens and highlights appear in place instead of sliding and growing").into();
        rows.push((SId::ReduceMotion, r));
        let mut r = row(3, &tr!("Text size"));
        r.value = crate::theme::text_size_label(cfg.text_size).into();
        r.help = tr!("Bigger words everywhere, for reading from the sofa").into();
        rows.push((SId::TextSize, r));
        let mut r = row(2, &tr!("Bigger focus highlight"));
        r.on = cfg.big_focus;
        r.help = tr!("A thicker outline and a brighter glow around what's selected").into();
        rows.push((SId::BigFocus, r));
        let mut r = row(2, &tr!("High contrast"));
        r.on = cfg.high_contrast;
        r.help = tr!("Solid panels, brighter words and stronger outlines").into();
        rows.push((SId::HighContrast, r));
        let mut r = row(2, &tr!("Bold text"));
        r.on = cfg.bold_text;
        r.help = tr!("Heavier letters on every screen and over your games").into();
        rows.push((SId::BoldText, r));

        header(&mut rows, "USERS");
        let mut r = row(4, &tr!("Your name"));
        r.value = self.player_name().into();
        r.help = tr!("On your avatar and the start screen").into();
        rows.push((SId::Name, r));
        let mut r = row(4, &tr!("Avatar"));
        r.value = if cfg.avatar_image.is_empty() { tr!("Your initial") } else { tr!("A picture") }.into();
        r.help = tr!("A game's art, your account's picture or one of yours").into();
        rows.push((SId::Avatar, r));
        let mut r = row(3, &tr!("Avatar colour"));
        r.value = avatar_label(&cfg.avatar_color).into();
        rows.push((SId::AvatarColor, r));
        let mut r = row(4, &tr!("Switch user"));
        r.value = tr!("{n} user" | "{n} users" % cfg.profiles.len().max(1)).into();
        r.help = tr!("Everyone has their own name, avatar, theme, language and play history").into();
        rows.push((SId::SwitchUser, r));
        if cfg.profiles.len() > 1 {
            let mut r = row(4, &tr!("Remove this user"));
            r.danger = true;
            r.help = tr!("{}'s name, avatar and play history go · games and downloads stay", self.player_name()).into();
            rows.push((SId::RemoveUser, r));
        }

        header(&mut rows, "SYSTEM");
        let mut r = row(3, &tr!("Language"));
        r.value = crate::i18n::current().name().into();
        rows.push((SId::Language, r));
        rows.extend(self.update_rows(&cfg));
        rows.extend(os_update);
        rows.extend(self.energy_rows(&cfg));
        rows.push((SId::ThisPc, self.this_pc_row()));
        rows.extend(self.about_rows(&cfg));
        // On a desktop only: SwarmPlayOS's session starts the launcher, and its window never closes.
        if !crate::os::system::on_os() {
            let mut r = row(2, &tr!("Start with the computer"));
            r.on = crate::background::autostart();
            r.help = crate::pad_kind::pick(tr!("SwarmPlay starts in the background when you log in · the PS button brings it up"), tr!("SwarmPlay starts in the background when you log in · the Xbox button brings it up")).into();
            rows.push((SId::StartWithPc, r));
            let mut r = row(2, &tr!("Keep running when closed"));
            r.on = cfg.keep_running;
            r.help = tr!("Closing the window leaves downloads and sharing going · Power → Quit SwarmPlay closes it for good").into();
            rows.push((SId::KeepRunning, r));
        }
        let mut r = row(4, &tr!("Set up again"));
        r.help = tr!("The first-run setup: language, text size, where games go, your name and avatar").into();
        rows.push((SId::RunSetup, r));
        rows.push(self.reset_row());

        // KytyPS5's own options: a page of Games.
        header(&mut rows, "ADVANCED");
        let ok = cfg.emulator_ok();
        let mut r = row(1, &tr!("KytyPS5 location"));
        r.value = util::display_path(&cfg.emulator).into();
        (r.hint, r.hint_kind) = if ok { (tr!("Found").into(), 1) } else { (tr!("Nothing runnable at this path").into(), 2) };
        rows.push((SId::Emulator, r));
        // Only an AMD processor has a use for these (or one that's turned on already, to undo).
        if cfg.amd_cpu || crate::pc::cpu_is_amd() {
            let mut r = row(2, &tr!("AMD CPU patches (PS5 games)"));
            r.on = cfg.amd_cpu;
            r.help = tr!("For PS5 games that stop at once on this AMD processor").into();
            rows.push((SId::Amd, r));
        }
        let mut r = row(1, &tr!("Extra KytyPS5 arguments"));
        r.value = cfg.extra_args.clone().into();
        r.help = tr!("For example --vblank-frequency 60 --tessellation").into();
        rows.push((SId::Extra, r));

        header(&mut rows, "");
        if crate::os::system::on_os() {
            // The launcher is the whole screen here: quitting it would only start it again.
            rows.push((SId::Restart, row(4, &tr!("Restart"))));
            let mut r = row(4, &tr!("Shut down"));
            r.danger = true;
            rows.push((SId::ShutDown, r));
        } else {
            let mut r = row(4, &tr!("Quit SwarmPlay"));
            r.value = "Ctrl+Q".into();
            r.danger = true;
            rows.push((SId::Quit, r));
        }

        // Windows: what only works on Linux goes, and a section it leaves empty with it.
        if cfg!(windows) { hide_linux_only(&mut rows); }

        // Onto their pages, in a console's order (`place`); Quit (or Restart and Shut down) goes
        // under the sections. The page shown stays the one shown, though others come and go
        // (Bluetooth, once a controller is paired).
        let shown = self.settings_pages.get(self.settings_page).copied();
        let mut rows = arrange(rows);
        let mut pages: Vec<(&'static str, &'static str)> = Vec::new();
        let mut sections: Vec<&'static str> = Vec::new();
        for (at, _, r) in rows.iter_mut() {
            let Some(at) = *at else { (r.section, r.page) = (-1, -1); continue };
            if pages.last() != Some(&at) { pages.push(at); }
            if sections.last() != Some(&at.0) { sections.push(at.0); }
            (r.section, r.page) = (sections.len() as i32 - 1, pages.len() as i32 - 1);
        }
        let mut rows: Vec<(SId, SettingData)> = rows.into_iter().map(|(_, id, r)| (id, r)).collect();
        self.settings_page = shown.and_then(|s| pages.iter().position(|p| *p == s).or_else(|| pages.iter().position(|p| p.0 == s.0))).unwrap_or(0);
        self.settings_section = sections.iter().position(|s| *s == pages[self.settings_page].0).unwrap_or(0);
        self.settings_about = pages.iter().position(|p| *p == ("SYSTEM", "PC")).map_or(-1, |i| i as i32);
        self.settings_sections = sections.iter().map(|t| self.section_info(t)).collect();
        self.settings_headers = sections;
        self.settings_pages = pages;
        // What a row just did, in place of its hint (see App::note_setting): on the row of that
        // name in a list (a network, a device). What just happened (good or bad) covers a problem
        // the row shows itself; a passing remark doesn't.
        for (id, r) in rows.iter_mut() {
            let found = self.setting_notes.iter().find(|(nid, (_, _, label))| note_row(**nid, label, *id, &r.label));
            if let Some((_, (note, note_kind, _))) = found {
                if r.hint_kind != 2 || *note_kind != 0 { (r.hint, r.hint_kind) = (note.into(), *note_kind); }
            }
        }
        self.settings_ids = rows.iter().map(|(id, _)| *id).collect();
        self.settings_rows = rows.into_iter().map(|(_, r)| r).collect();
    }

    /// Settings → Downloads: the list itself, the VPN, sharing and the Store's list.
    fn download_rows(&mut self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let mut rows = Vec::new();
        // No controller button opens Downloads (the top bar's icon does), so a controller player
        // just presses this row; Ctrl+D is only worth showing to keyboard players.
        let active = self.downloads.snapshot().iter().filter(|j| j.state.active()).count();
        let mut r = row(4, &tr!("Downloads"));
        (r.value, r.value_kind) = match (active, self.pad_hints) {
            (0, true) => (tr!("Open").into(), 0),
            (0, false) => (tr!("Open · Ctrl+D").into(), 0),
            (n, _) => (tr!("{active} active", active = n).into(), 1),
        };
        rows.push((SId::Downloads, r));
        // VPN: the toggle keeps downloads off every other connection; the row below manages the
        // VPN itself through NetworkManager, or just reports one that another app connected.
        self.vpn_seen = vpn_signature();
        let connected = crate::vpn::active(&cfg.vpn_interface);
        let nm = crate::vpn::nm_available();
        let saved = if nm { crate::vpn::nm_saved() } else { Vec::new() };
        let mut r = row(2, &tr!("Download only through a VPN"));
        r.on = cfg.vpn_only;
        match (&connected, cfg.vpn_only) {
            (_, false) => r.help = tr!("Hides your IP address from other players · uses your own VPN").into(),
            (Some(iface), true) => (r.hint, r.hint_kind) = (tr!("Protected · downloads only use {iface}", iface).into(), 1),
            (None, true) => (r.hint, r.hint_kind) = (tr!("Downloads wait until your VPN is connected").into(), 2),
        }
        rows.push((SId::VpnOnly, r));
        let mut r = row(4, &tr!("Your VPN"));
        let active_saved = saved.iter().find(|v| v.active);
        if !self.vpn_busy.is_empty() {
            r.value = self.vpn_busy.clone().into();
            r.busy = true;
        } else if let Some(v) = active_saved {
            (r.value, r.value_kind, r.help) = (tr!("{} · Connected", v.name).into(), 1, tr!("Press to disconnect").into());
        } else if let Some(iface) = &connected {
            (r.value, r.value_kind, r.hint) = (tr!("{} · Connected", iface).into(), 1, tr!("Connected by your VPN app").into());
        } else if let Some(v) = saved.first() {
            (r.value, r.value_kind, r.help) = (tr!("{} · Connect", v.name).into(), 3, tr!("Press to connect").into());
        } else if nm {
            (r.value, r.value_kind, r.help) = (tr!("Add one").into(), 3, tr!("From your VPN provider: a WireGuard .conf or OpenVPN .ovpn file").into());
        } else {
            (r.value, r.help) = (tr!("None").into(), tr!("Connect your VPN app, and downloads use it").into());
        }
        rows.push((SId::Vpn, r));
        // Without a file dialog, its path is typed here (even for the first one).
        let dialog = crate::vpn::has_file_dialog();
        if nm && (!saved.is_empty() || !dialog) {
            let mut r = row(if dialog { 4 } else { 1 }, &tr!("Add a VPN from a file"));
            r.value = if dialog { "WireGuard .conf · OpenVPN .ovpn".into() } else { "".into() };
            r.help = if dialog { tr!("Download the file from your VPN provider's website") } else { tr!("Type the path of a WireGuard .conf or OpenVPN .ovpn file") }.into();
            rows.push((SId::VpnAdd, r));
        }
        let mut r = row(2, &tr!("Keep sharing finished downloads"));
        r.on = cfg.seed_after_download;
        r.help = tr!("Helps other players download faster").into();
        rows.push((SId::SeedCompleted, r));
        let mut r = row(3, &tr!("Upload limit"));
        r.value = crate::downloads::upload_label(cfg.upload_limit_mb).into();
        r.help = tr!("Sending more makes downloads faster too · Unlimited uses all of your connection").into();
        rows.push((SId::UploadLimit, r));
        let mut r = row(4, &tr!("Update the Store"));
        if self.syncing {
            (r.value, r.busy) = (tr!("Reloading…").into(), true);
        } else {
            let snapshot = self.games.first().map(|game| util::fmt_date(util::parse_iso_date(&game.g.peers_observed))).unwrap_or_default();
            let snapshot = if snapshot.is_empty() { tr!("date unknown") } else { snapshot };
            r.value = tr!("{n} release · {date}" | "{n} releases · {date}" % self.games.len(), date = snapshot).into();
        }
        r.help = tr!("New releases and seeder counts · SwarmPlay also checks by itself every 6 hours").into();
        rows.push((SId::Refresh, r));
        rows
    }

    /// Settings → System: SwarmPlay and its emulators, kept up to date.
    fn update_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let mut rows = Vec::new();
        // SwarmPlay
        let cur = crate::update::current_version();
        let latest = self.upd.latest.as_ref().map(|r| r.version.clone());
        let mut r = row(4, "SwarmPlay");
        let (value, kind) = if let Some(v) = &self.upd.installed {
            (tr!("Restart to finish · {v}", v), 3)
        } else if self.upd.busy {
            r.busy = true;
            (from_version(&self.upd.progress, latest.as_deref()), 0)
        } else if self.upd.checking {
            r.busy = true;
            (tr!("Checking…"), 0)
        } else if self.app_update_available() {
            (latest.map(|l| tr!("Update to {l}", l)).unwrap_or_default(), 3)
        } else if latest.is_some() {
            (tr!("{cur} · Up to date", cur), 1)
        } else {
            (cur.to_string(), 0)
        };
        (r.value, r.value_kind) = (value.into(), kind);
        r.help = if self.upd.installed.is_some() { tr!("This app · press to restart and finish") }
            else if self.app_update_available() { tr!("This app · press to download and install it") }
            else { tr!("This app · press to look for a new version now") }.into();
        if !self.upd.error.is_empty() {
            (r.hint, r.hint_kind) = (self.upd.error.clone().into(), 2);
        }
        rows.push((SId::AppUpdate, r));

        // KytyPS5
        let ok = cfg.emulator_ok();
        let managed = self.kyty_managed();
        let kyty_state = crate::kyty::load_state();
        let mut r = row(4, "KytyPS5");
        r.help = tr!("Runs PS5 games").into();
        let (value, kind) = if self.kyty.busy {
            r.busy = true;
            (from_version(&self.kyty.progress, self.kyty.latest.as_ref().map(|l| crate::kyty::pretty(&l.tag)).as_deref()), 0)
        } else if self.kyty.checking {
            r.busy = true;
            (tr!("Checking…"), 0)
        } else if !managed && !ok {
            (tr!("Install"), 3)
        } else if !managed {
            r.help = tr!("Runs PS5 games · you use your own build{} · switching keeps your saves",
                self.kyty.version.strip_prefix("Self-built").map(|v| format!(" ({})", v.trim())).unwrap_or_default()).into();
            (tr!("Switch to official builds"), 3)
        } else if self.kyty_update_available() {
            (self.kyty.latest.as_ref().map(|l| tr!("Update to {l}", l = crate::kyty::pretty(&l.tag))).unwrap_or_default(), 3)
        } else if self.kyty.latest.is_some() {
            (tr!("{cur} · Up to date", cur = crate::kyty::pretty(&kyty_state.installed)), 1)
        } else {
            (crate::kyty::pretty(&kyty_state.installed), 0)
        };
        (r.value, r.value_kind) = (value.into(), kind);
        if !self.kyty.error.is_empty() {
            (r.hint, r.hint_kind) = (self.kyty.error.clone().into(), 2);
        }
        rows.push((SId::KytyUpdate, r));

        // shadPS4
        let shad_state = crate::shad::load_state();
        let shad_installed = crate::shad::installed();
        let mut r = row(4, "shadPS4");
        r.help = if shad_installed {
            tr!("Runs PS4 games")
        } else if cfg.shad_auto_update {
            tr!("Runs PS4 games · installs by itself in the background")
        } else {
            tr!("Runs PS4 games · installs when you first play one")
        }
        .into();
        let (value, kind) = if self.shad.busy {
            r.busy = true;
            (self.shad.progress.clone(), 0)
        } else if !shad_installed {
            (tr!("Install"), 3)
        } else if shad_state.latest == shad_state.installed {
            (tr!("{cur} · Up to date", cur = crate::shad::pretty(&shad_state.installed)), 1)
        } else {
            (crate::shad::pretty(&shad_state.installed), 0)
        };
        (r.value, r.value_kind) = (value.into(), kind);
        if !self.shad.error.is_empty() {
            (r.hint, r.hint_kind) = (self.shad.error.clone().into(), 2);
        }
        rows.push((SId::ShadUpdate, r));

        let mut r = row(2, &tr!("Update automatically"));
        r.on = cfg.app_auto_update && cfg.kyty_auto_update && cfg.shad_auto_update;
        r.help = tr!("Checks every few hours · updates wait until you close your game").into();
        rows.push((SId::AutoUpdate, r));
        // Rollbacks only when there is something to go back to.
        let rollback_help = tr!("For when an update breaks a game");
        if managed && !kyty_state.previous.is_empty() && crate::kyty::root().join("versions").join(&kyty_state.previous).is_dir() {
            let mut r = row(4, &tr!("Go back to the previous KytyPS5"));
            r.value = crate::kyty::pretty(&kyty_state.previous).into();
            r.help = rollback_help.clone().into();
            rows.push((SId::KytyRollback, r));
        }
        if !shad_state.previous.is_empty() && crate::shad::root().join("versions").join(&shad_state.previous).is_dir() {
            let mut r = row(4, &tr!("Go back to the previous shadPS4"));
            r.value = crate::shad::pretty(&shad_state.previous).into();
            r.help = rollback_help.into();
            rows.push((SId::ShadRollback, r));
        }
        rows
    }

    /// Row `i` by what it is (its id and name), to find it again after the rows are rebuilt.
    pub fn settings_row(&self, i: i32) -> Option<(SId, String)> {
        let i = usize::try_from(i).ok()?;
        Some((*self.settings_ids.get(i)?, self.settings_rows.get(i)?.label.to_string()))
    }

    /// Where that row is now; none for a network or device that left the list (what took its
    /// place isn't what was pressed).
    pub fn settings_row_now(&self, row: &(SId, String)) -> Option<usize> {
        let rows: Vec<(SId, &str)> = self.settings_ids.iter().zip(&self.settings_rows).map(|(id, r)| (*id, r.label.as_str())).collect();
        same_row((row.0, &row.1), &rows).filter(|&i| note_row(row.0, &row.1, rows[i].0, rows[i].1))
    }

    /// What row `i` said last time goes (it's being pressed again).
    fn forget_setting_note(&mut self, i: usize) {
        let (Some(id), Some(r)) = (self.settings_ids.get(i).copied(), self.settings_rows.get(i)) else { return };
        let label = r.label.to_string();
        self.setting_notes.retain(|nid, (_, _, l)| !note_row(*nid, l, id, &label));
    }

    /// A section's name and icon on the first page, and a note at its right (what needs you, or how
    /// it stands).
    fn section_info(&self, header: &str) -> SettingSection {
        let none = || (String::new(), 0);
        let (note, note_kind) = match header {
            "STORAGE" => match self.storage_places().into_iter().find(|p| p.default) {
                Some(p) if p.total > 0 => (tr!("{gb} GB free", gb = crate::i18n::num(p.free as f64 / (1u64 << 30) as f64, 0)), if p.free < 50 << 30 { 2 } else { 0 }),
                Some(_) => (tr!("Not connected"), 2),
                None => none(),
            },
            "DOWNLOADS" => {
                let active = self.downloads.snapshot().iter().filter(|j| j.state.active()).count();
                if active > 0 { (tr!("{active} active", active), 1) } else { none() }
            }
            "SOUND" => if self.sound.muted { (tr!("Muted"), 2) } else { (self.sound.volume.map(|v| format!("{v}%")).unwrap_or_default(), 0) },
            "CONTROLLERS" => crate::gamepad::connected().first().map_or_else(none, |name| (name.clone(), 0)),
            "NETWORK" => self.net_note(),
            "NOTIFICATIONS" => if cfg_dnd(self) { (tr!("Do not disturb"), 2) } else { none() },
            "USERS" => (self.player_name(), 0),
            // An update first (it's what needs you), else remote play's.
            "SYSTEM" => match self.page_note(("SYSTEM", "SOFTWARE")) {
                (note, _) if note.is_empty() => self.remote_section_note(),
                note => note,
            },
            _ => none(),
        };
        // Its icon (ui/theme.slint Icons.get).
        let icon = match header {
            "NETWORK" => "wifi", "GAMES" => "grid", "STORAGE" => "disk", "DOWNLOADS" => "download", "SCREEN" => "tv",
            "SOUND" => "sound", "CONTROLLERS" => "gamepad", "OVERLAY" => "camera", "NOTIFICATIONS" => "bell",
            "THEME" => "palette", "ACCESSIBILITY" => "eye", "USERS" => "user", "SYSTEM" => "gear", _ => "info",
        };
        // Named for what people look for, where there is Bluetooth to set up.
        let bluetooth = header == "CONTROLLERS" && matches!(self.sys.bt.radio, crate::os::bluetooth::Radio::On | crate::os::bluetooth::Radio::Off);
        let label = if bluetooth { tr!("Controllers and Bluetooth") } else { section_title(header) };
        SettingSection { label: label.into(), note: note.into(), note_kind, icon: icon.into() }
    }

    /// What a page says beside its name (ui: a dot, for what needs you).
    fn page_note(&self, page: (&str, &str)) -> (String, i32) {
        match page {
            ("SYSTEM", "SOFTWARE") => {
                let ready = [self.app_update_available(), self.kyty_update_available()].iter().filter(|r| **r).count();
                let os_staged = self.sys.update.as_ref().is_some_and(|u| u.staged.is_some());
                // Installed and waiting: a restart is what's needed.
                if self.upd.installed.is_some() || os_staged { (tr!("Restart"), 2) }
                else if ready > 0 { (tr!("{ready} ready", ready), 2) } else { (String::new(), 0) }
            }
            ("SYSTEM", crate::remote_ui::SECTION) => self.remote_section_note(),
            _ => (String::new(), 0),
        }
    }

    /// The pages of the section shown, by page number.
    fn section_pages(&self) -> Vec<usize> {
        let Some(section) = self.settings_headers.get(self.settings_section) else { return Vec::new() };
        self.settings_pages.iter().enumerate().filter(|(_, p)| p.0 == *section).map(|(i, _)| i).collect()
    }

    /// The page shown is this one ("REMOTE PLAY"), with its section open.
    pub fn on_settings_page(&self, key: &str) -> bool {
        self.overlay == Overlay::Settings && !self.settings_root && self.settings_pages.get(self.settings_page).is_some_and(|p| p.1 == key)
    }

    /// The launcher's version and whether it's up to date, under the sections.
    fn version_line(&self) -> String {
        let cur = crate::update::current_version();
        if self.upd.installed.is_some() { tr!("SwarmPlay {cur} · restart to update", cur) }
        else if self.app_update_available() { tr!("SwarmPlay {cur} · update ready", cur) }
        else if self.upd.latest.is_some() { tr!("SwarmPlay {cur} · up to date", cur) }
        else { format!("SwarmPlay {cur}") }
    }

    /// The rows under the sections (Quit, or Restart and Shut down), by row number.
    fn settings_footer(&self) -> Vec<usize> {
        self.settings_rows.iter().enumerate().filter(|(_, r)| r.kind != 0 && r.section < 0).map(|(i, _)| i).collect()
    }

    /// The rows of the page shown that can have focus, by row number.
    fn section_rows(&self) -> Vec<usize> {
        let p = self.settings_page as i32;
        self.settings_rows.iter().enumerate().filter(|(_, r)| r.kind != 0 && r.page == p).map(|(i, _)| i).collect()
    }

    /// Open Settings at a section or one of its pages, by key (or one an older version saved: see
    /// place_of); just Settings when this PC hasn't got it.
    pub fn open_settings_at(&mut self, key: &str) {
        self.open_settings();
        let (section, page) = place_of(key);
        let Some(p) = self.settings_pages.iter().position(|p| *p == (section, page)).or_else(|| self.settings_pages.iter().position(|p| p.0 == section)) else { return };
        self.show_settings_page(p);
        self.enter_settings_section();
    }

    /// Show page `p`, and the section it's in.
    fn show_settings_page(&mut self, p: usize) {
        if p != self.settings_page { self.ui().st().set_settings_y(0.0); }
        self.settings_page = p;
        self.settings_section = self.settings_headers.iter().position(|h| *h == self.settings_pages[p].0).unwrap_or(0);
    }

    /// Focus a row, showing its page.
    pub fn focus_setting_row(&mut self, i: usize) {
        if let Some(p) = self.settings_rows.get(i).map(|r| r.page).filter(|p| *p >= 0) {
            self.set_settings_root(false);
            self.show_settings_page(p as usize);
            self.set_focus(Z_SETTINGS, i as i32);
            self.push_settings_nav();
            self.scroll_settings();
        }
    }

    /// On the first page: section `i`, or a row under them (Quit) past the last one. In a section:
    /// its page `i`, in the left column. Silent: callers play the sound that fits (Move, or Back
    /// from the rows).
    pub fn focus_settings_nav(&mut self, i: usize) {
        self.settings_direct = false;
        if self.settings_root {
            // The section's first page is the one it opens on.
            if let Some(p) = self.settings_headers.get(i).and_then(|h| self.settings_pages.iter().position(|p| p.0 == *h)) { self.show_settings_page(p); }
        } else if let Some(&p) = self.section_pages().get(i) {
            self.show_settings_page(p);
        }
        self.set_focus(Z_SETTINGS_NAV, i as i32);
        self.push_settings_nav();
    }

    /// The notes beside the sections ("1 active", "1 ready") as they are now.
    pub fn refresh_settings_notes(&mut self) {
        let sections: Vec<SettingSection> = self.settings_headers.iter().map(|h| self.section_info(h)).collect();
        if sections != self.settings_sections {
            self.settings_sections = sections;
            self.ui().st().set_settings_sections(model(self.settings_sections.clone()));
            self.push_settings_nav();
        }
    }

    /// The glass behind the sheet: the art behind it, blurred (none over the dimmed Library).
    pub fn push_settings_glass(&mut self, make: bool) {
        // Over Home only: over another page (Downloads) the art behind isn't Home's.
        let over_home = self.stack.last().is_some_and(|(overlay, _, _)| *overlay == Overlay::None);
        let Ok(glass) = (if over_home { self.bg_glass(make) } else { Ok(None) }) else { return };
        let ui = self.ui();
        ui.st().set_settings_has_glass(glass.is_some());
        ui.st().set_settings_glass(glass.unwrap_or_default());
    }

    /// The first page (the list of sections, Quit under them) or a section's page.
    pub fn set_settings_root(&mut self, on: bool) {
        self.settings_root = on;
        self.ui().st().set_settings_root(on);
    }

    pub fn act_settings_nav(&mut self, a: Act) {
        let i = self.idx.max(0) as usize;
        let n = self.settings_sections.len();
        let footer = self.settings_footer();
        // The first page: the sections, then Quit. A section's page: its own pages.
        let len = if self.settings_root { n + footer.len() } else { self.section_pages().len() };
        match a {
            Act::Up if i > 0 => { audio::play(Sound::Move); self.focus_settings_nav(i - 1); }
            Act::Down if i + 1 < len => { audio::play(Sound::Move); self.focus_settings_nav(i + 1); }
            Act::Back if !self.settings_root => { audio::play(Sound::Back); self.leave_settings_section(); }
            Act::Back => self.back_soft(),
            Act::Confirm if self.settings_root && i >= n => {
                if let Some(&j) = footer.get(i - n) { self.settings_activate(j); }
            }
            Act::Confirm if self.settings_root => { audio::play(Sound::Select); self.enter_settings_section(); }
            Act::Confirm | Act::Right if !self.settings_root => {
                // A page with nothing to choose on it keeps the focus in the column.
                if let Some(&j) = self.section_rows().first() { audio::play(Sound::Select); self.focus_setting_row(j); }
            }
            _ => {}
        }
    }

    /// Into the section shown: its pages, in the left column; with one page only, its first row.
    fn enter_settings_section(&mut self) {
        self.set_settings_root(false);
        let pages = self.section_pages();
        match self.section_rows().first() {
            Some(&j) if pages.len() < 2 => self.focus_setting_row(j),
            _ => { let at = pages.iter().position(|p| *p == self.settings_page).unwrap_or(0); self.focus_settings_nav(at) }
        }
    }

    /// Back to the first page, on the section that was open.
    fn leave_settings_section(&mut self) {
        let section = self.settings_section;
        self.set_settings_root(true);
        self.focus_settings_nav(section);
    }

    pub fn act_settings_rows(&mut self, a: Act) {
        let rows = self.section_rows();
        let pos = rows.iter().position(|&j| j as i32 == self.idx);
        let kind = self.settings_rows.get(self.idx.max(0) as usize).map_or(0, |r| r.kind);
        let pages = self.section_pages();
        let page = pages.iter().position(|p| *p == self.settings_page).filter(|_| pages.len() > 1);
        match a {
            // Back goes to the section's pages, from there to the first page, and there closes
            // Settings; a section with one page has no column to stop at. Opened onto a row from
            // elsewhere (VPN settings on Downloads), Back goes straight back there.
            Act::Back if self.settings_direct => self.back_soft(),
            Act::Back => {
                audio::play(Sound::Back);
                match page { Some(at) => self.focus_settings_nav(at), None => self.leave_settings_section() }
            }
            Act::Up | Act::Down => {
                let next = match (pos, a) {
                    (Some(p), Act::Up) => p.checked_sub(1),
                    (Some(p), _) => Some(p + 1),
                    (None, _) => Some(0),
                };
                if let Some(&j) = next.and_then(|p| rows.get(p)) {
                    self.move_focus(Z_SETTINGS, j as i32);
                    self.scroll_settings();
                }
            }
            // Left and Right step a choice (its ‹ › show it); anywhere else Left goes back to the
            // section's pages. A switch changes with ✕ only (Left never turns one off by surprise).
            Act::Left | Act::Right if kind == 3 => self.settings_change(self.idx as usize, if a == Act::Left { -1 } else { 1 }),
            Act::Left => if let Some(at) = page { audio::play(Sound::Back); self.focus_settings_nav(at); },
            Act::Confirm => self.settings_activate(self.idx as usize),
            // □ on a place that was added, or a game folder: off the list.
            Act::Trailer => match self.settings_ids.get(self.idx.max(0) as usize).copied() {
                Some(SId::StoragePlace(n)) => self.storage_remove(n as usize),
                Some(SId::GameDir(n)) => self.game_dir_remove(n as usize),
                Some(SId::RemoteDevice(n)) => self.remote_remove(n as usize),
                _ => {}
            },
            _ => {}
        }
    }

    /// The section's title, its pages (the left column) and which one is shown.
    pub fn push_settings_nav(&mut self) {
        let ui = self.ui();
        let pages = self.section_pages();
        let list: Vec<SettingSection> = pages.iter().map(|&p| {
            let page = self.settings_pages[p];
            let (note, note_kind) = self.page_note(page);
            SettingSection { label: page_title(page).into(), note: note.into(), note_kind, icon: "".into() }
        }).collect();
        ui.st().set_settings_pages(model(list));
        ui.st().set_settings_page(self.settings_page as i32);
        ui.st().set_settings_page_at(pages.iter().position(|p| *p == self.settings_page).unwrap_or(0) as i32);
        ui.st().set_settings_title(self.settings_sections.get(self.settings_section).cloned().unwrap_or_default().label);
    }

    /// Open Settings with this row selected.
    pub fn open_setting(&mut self, id: SId) {
        self.open_settings();
        if let Some(i) = self.settings_ids.iter().position(|s| *s == id) {
            self.focus_setting_row(i);
            // Opened onto this row from elsewhere: Back returns there.
            self.settings_direct = true;
        }
    }

    pub fn push_settings(&mut self) {
        let footer: Vec<SettingData> = self.settings_footer().into_iter().map(|i| self.settings_rows[i].clone()).collect();
        self.push_settings_glass(true);
        let ui = self.ui();
        ui.st().set_settings(model(self.settings_rows.clone()));
        ui.st().set_settings_sections(model(self.settings_sections.clone()));
        ui.st().set_settings_footer(model(footer));
        ui.st().set_settings_version(self.version_line().into());
        ui.st().set_settings_about(self.settings_about);
        ui.st().set_edit_index(self.edit_index);
        self.push_settings_nav();
    }

    pub fn scroll_settings(&mut self) {
        // Estimated row heights matching app.slint (layout units). Text follows the text scale,
        // which on small windows is larger than the layout scale.
        let r = (self.scale.max(crate::present::TEXT_SCALE_MIN) * self.text_k() / self.scale).max(1.0);
        let (mut y, mut target) = (0.0, 0.0);
        for i in self.section_rows() {
            if i as i32 == self.idx {
                target = y;
            }
            let row = &self.settings_rows[i];
            // Hints wrap at about 80 characters (the column's width at 18 px), or about 46 beside
            // a long value (a folder takes up to half the row).
            // Text grows faster than the column on small windows (r), so fewer fit on a line.
            let per_line = (if row.kind == 1 || row.value.chars().count() > 24 { 46.0 } else { 80.0 } / r).max(10.0) as usize;
            let hint_lines = row.hint.chars().count().div_ceil(per_line) as f32;
            // A drive (its bar) and its legend's lines have heights of their own (storage.rs).
            if row.kind == 5 { y += 72.0 + 51.0 * r + 4.0; continue; }
            if row.kind == 6 { y += if row.hint.is_empty() { 62.0 } else { 46.0 + 42.0 * r } + 4.0; continue; }
            // A group's heading above the row (Remote play's Devices, Outside home…).
            if !row.group.is_empty() { y += 26.0 + 22.0 * r; }
            // A status card (remote_ui.rs): its title, a line or two, room around them.
            if row.kind == 7 { y += 64.0 + (34.0 + hint_lines * 22.0) * r + 10.0; continue; }
            // What the row is for shows under it while it's selected (one line, mostly).
            let help_lines = if i as i32 == self.idx { row.help.chars().count().div_ceil(per_line) as f32 } else { 0.0 };
            let lines = |n: f32| if n > 0.0 { 5.0 + n * 22.0 * r } else { 0.0 };
            let h = 32.0 + 29.0 * r + lines(hint_lines) + lines(help_lines) + if self.edit_index == i as i32 { 60.0 * r } else { 0.0 };
            y += f32::max(h, 80.0) + 4.0;
        }
        // The page About is at the end of (its card).
        if self.settings_page as i32 == self.settings_about { y += 130.0 + 3.0 * 22.0 * r; }
        // The rows' window: under the title, above the button hints (ui/screens/settings.slint).
        // A little room to spare at the end, as the heights are estimates.
        let (_, h) = self.logical_size();
        let view = h - 226.0;
        let max = (y + 24.0 - view).max(0.0);
        self.ui().st().set_settings_y(-(target - view * 0.35).clamp(0.0, max) * self.scale);
    }

    /// The language changed: everything already handed to the window is written again in it (the
    /// window's own texts switched by themselves). Panels that are closed build in it when opened;
    /// the clock, downloads, installs and the battery are rewritten by the tick anyway.
    pub fn relocalize(&mut self) {
        // Settings first (it's where the language is chosen): its rows, the sections' titles,
        // subtitles and notes, the version line, the title of the page that's open. The selection
        // stays on the Language row (same_row finds a row by its id once its name changed).
        self.refresh_settings();
        self.push_settings_nav();
        // Home's row and hero, the Library (sort names, genres, the list's date), the Game Hub.
        self.push_all();
        self.push_welcome();
        self.profile_page_push();
        self.push_downloads();
        self.push_ring();
        // The pop-ups, the Control Center's last notification, the list.
        self.push_notes();
        self.push_controller_status();
        // The games' descriptions and genres in the new language (Portuguese from the BR store),
        // fetched in the background for whatever isn't cached yet in it.
        self.start_enrich();
    }

    pub(crate) fn save_cfg(&mut self, f: impl FnOnce(&mut crate::config::Config)) {
        let mut c = self.cfg.lock().unwrap();
        f(&mut c);
        c.save();
    }

    pub fn refresh_settings(&mut self) {
        // Not while a row is being typed in: new rows would make its field again (and select its
        // text). Finishing the edit rebuilds them.
        if self.edit_index >= 0 { return; }
        // Rows come and go (the Wi-Fi list, devices found or paired): the selection stays on the
        // same row, not at the same place, or the next press would land on a stranger.
        let before: Vec<(SId, String)> = self.settings_ids.iter().zip(&self.settings_rows).map(|(id, r)| (*id, r.label.to_string())).collect();
        self.build_settings();
        self.push_settings();
        // The setup shows these same rows: a network found, a device paired, a note, all there too.
        if self.in_setup() {
            self.onboard_push();
        }
        if self.overlay != Overlay::Settings || self.zone != Z_SETTINGS {
            return;
        }
        let after: Vec<(SId, &str)> = self.settings_ids.iter().zip(&self.settings_rows).map(|(id, r)| (*id, r.label.as_str())).collect();
        // A row that's gone (a network once the list closes) leaves the selection on the nearest
        // row above it that's still there (Internet).
        let Some(i) = before.iter().take(self.idx as usize + 1).rev()
            .filter(|(id, _)| *id != SId::Header)
            .find_map(|(id, label)| same_row((*id, label), &after)) else { return };
        if i as i32 != self.idx {
            self.focus_setting_row(i);
        }
    }

    /// Select a row of Settings while it's open (e.g. Internet once a network is joined).
    pub fn select_setting(&mut self, id: SId) {
        if self.overlay != Overlay::Settings {
            return;
        }
        if let Some(i) = self.settings_ids.iter().position(|s| *s == id) {
            self.focus_setting_row(i);
        }
    }

    pub fn settings_change(&mut self, i: usize, dir: i32) {
        let Some(id) = self.settings_ids.get(i).copied() else { return };
        // Pressed again: what it said last time goes.
        self.forget_setting_note(i);
        if self.sound_change(id, dir) {
            return;
        }
        if self.remote_change(id, dir) || self.energy_change(id, dir) || self.about_change(id, dir) || self.mic_change(id, dir) || self.pad_change(id, dir)
            || self.picture_change(id, dir) {
            return;
        }
        // A switch clicks on or off; a choice ticks.
        let kind = self.settings_rows.get(i).map_or(0, |r| r.kind);
        let heard = if kind == 2 { if dir > 0 { Sound::ToggleOn } else { Sound::ToggleOff } } else { Sound::Move };
        if self.notify_change(id, dir) {
            audio::play(heard);
            return self.refresh_settings();
        }
        if self.theme_change(id, dir) {
            audio::play(Sound::Move);
            return self.refresh_settings();
        }
        match id {
            SId::Resolution => {
                let cur = { let c = self.cfg.lock().unwrap(); (c.width, c.height) };
                let pos = RESOLUTIONS.iter().position(|r| *r == cur).unwrap_or(2) as i32;
                let (w, h) = RESOLUTIONS[(pos + dir).rem_euclid(RESOLUTIONS.len() as i32) as usize];
                self.save_cfg(|c| {
                    c.width = w;
                    c.height = h;
                });
            }
            SId::PcPad => {
                let kinds = crate::pc_pads::KINDS;
                let cur = self.cfg.lock().unwrap().pc_pad.clone();
                let p = kinds.iter().position(|k| *k == cur).unwrap_or(0) as i32;
                let next = kinds[(p + dir).rem_euclid(kinds.len() as i32) as usize].to_string();
                self.save_cfg(|c| c.pc_pad = next);
            }
            SId::PerfHud => {
                let next = crate::perf_hud::step(&self.cfg.lock().unwrap().perf_hud, dir);
                self.set_perf_hud(next);
            }
            SId::FrameGen => {
                let next = crate::framegen::step(&self.cfg.lock().unwrap().framegen, dir);
                self.set_framegen(next);
            }
            SId::FrameGenQuality => {
                let now = self.cfg.lock().unwrap().framegen_quality == crate::framegen::QUALITIES[1];
                self.framegen_change(|c| c.framegen_quality = crate::framegen::QUALITIES[!now as usize].into());
            }
            SId::FrameGenPace => {
                let now = self.cfg.lock().unwrap().framegen_pace == crate::framegen::PACES[1];
                self.framegen_change(|c| c.framegen_pace = crate::framegen::PACES[!now as usize].into());
            }
            SId::ReplayLength => {
                let next = crate::overlay_ui::replay_step(self.cfg.lock().unwrap().replay_secs, dir);
                self.save_cfg(|c| c.replay_secs = next);
            }
            SId::GameGamescope => {
                if !crate::gamescope::installed() {
                    audio::play(Sound::Error);
                    return self.note_setting(SId::GameGamescope, &tr!("Gamescope isn't installed"), 2);
                }
                let on = dir > 0;
                self.save_cfg(|c| c.game_gamescope = on);
            }
            SId::Present => {
                let cur = self.cfg.lock().unwrap().present_mode.clone();
                let pos = PRESENT_MODES.iter().position(|(k, _)| *k == cur).unwrap_or(0) as i32;
                let next = PRESENT_MODES[(pos + dir).rem_euclid(PRESENT_MODES.len() as i32) as usize].0.to_string();
                self.save_cfg(|c| c.present_mode = next);
            }
            SId::AvatarColor => {
                // The accent's own colour first ("Same as accent"), then each colour.
                let names: Vec<&str> = std::iter::once("").chain(crate::theme::ACCENTS.iter().map(|(n, _)| *n)).collect();
                let cur = self.cfg.lock().unwrap().avatar_color.clone();
                let pos = names.iter().position(|n| *n == cur).unwrap_or(0) as i32;
                let next = names[(pos + dir).rem_euclid(names.len() as i32) as usize].to_string();
                self.save_cfg(|c| c.avatar_color = next);
                self.push_user();
            }
            SId::Language => {
                use crate::i18n::Lang;
                let pos = Lang::ALL.iter().position(|l| *l == crate::i18n::current()).unwrap_or(0) as i32;
                let next = Lang::ALL[(pos + dir).rem_euclid(Lang::ALL.len() as i32) as usize];
                self.save_cfg(|c| c.language = next.code().into());
                crate::i18n::set_lang(next);
                self.relocalize();
            }
            SId::Display => {
                let names: Vec<String> = std::iter::once(String::new()).chain(self.monitors.iter().map(|m| m.name.clone())).collect();
                let cur = self.cfg.lock().unwrap().monitor.clone();
                let pos = names.iter().position(|n| *n == cur).unwrap_or(0) as i32;
                let next = names[(pos + dir).rem_euclid(names.len() as i32) as usize].clone();
                self.save_cfg(|c| c.monitor = next.clone());
                self.move_to_monitor(&next);
            }
            SId::VpnOnly => {
                let on = dir > 0;
                let vpn = { let c = self.cfg.lock().unwrap(); on.then(|| c.vpn_interface.clone()) };
                if let Err(error) = self.downloads.set_vpn(vpn) {
                    self.note_setting(SId::VpnOnly, &tr!("Couldn't change it: {error}", error), 2);
                    return;
                }
                self.save_cfg(|c| c.vpn_only = on);
                self.push_downloads();
            }
            SId::UploadLimit => {
                let limits = crate::downloads::UPLOAD_LIMITS;
                let cur = self.cfg.lock().unwrap().upload_limit_mb;
                let p = limits.iter().position(|l| *l == cur).unwrap_or(3) as i32;
                let next = limits[(p + dir).rem_euclid(limits.len() as i32) as usize];
                if let Err(error) = self.downloads.set_upload_limit(next) {
                    self.note_setting(SId::UploadLimit, &tr!("Couldn't change it: {error}", error), 2);
                    return;
                }
                self.save_cfg(|c| c.upload_limit_mb = next);
            }
            SId::SeedCompleted => {
                let on = dir > 0;
                if let Err(error) = self.downloads.set_seed_after_download(on) {
                    self.note_setting(SId::SeedCompleted, &tr!("Couldn't change it: {error}", error), 2);
                    return;
                }
                self.save_cfg(|c| c.seed_after_download = on);
                self.push_downloads();
            }
            SId::TextSize => {
                let next = crate::theme::text_size_step(self.cfg.lock().unwrap().text_size, dir);
                self.save_cfg(|c| c.text_size = next);
                self.apply_access();
            }
            SId::StartWithPc => {
                if let Err(e) = crate::background::set_autostart(dir > 0) {
                    audio::play(Sound::Error);
                    return self.note_setting(SId::StartWithPc, &tr!("Couldn't change it: {error}", error = e), 2);
                }
            }
            SId::Fullscreen | SId::Amd | SId::ReturnOnExit | SId::AutoUpdate | SId::OverlayPause | SId::WineSdlPads | SId::ReduceMotion | SId::BigFocus | SId::KeepRunning
                | SId::HighContrast | SId::BoldText => {
                let on = dir > 0;
                self.save_cfg(|c| match id {
                    SId::KeepRunning => c.keep_running = on,
                    SId::ReduceMotion => c.reduce_motion = on,
                    SId::BigFocus => c.big_focus = on,
                    SId::HighContrast => c.high_contrast = on,
                    SId::BoldText => c.bold_text = on,
                    SId::WineSdlPads => c.wine_xinput_pads = on,
                    SId::OverlayPause => c.overlay_pause = on,
                    SId::Fullscreen => c.fullscreen = on,
                    SId::Amd => c.amd_cpu = on,
                    SId::ReturnOnExit => c.return_on_exit = on,
                    SId::AutoUpdate => (c.app_auto_update, c.kyty_auto_update, c.shad_auto_update) = (on, on, on),
                    _ => {}
                });
                if matches!(id, SId::ReduceMotion | SId::BigFocus | SId::HighContrast | SId::BoldText) { self.apply_access(); }
                if id == SId::AutoUpdate && on {
                    self.kyty_check(false);
                    self.shad_tick();
                }
            }
            _ => return,
        }
        audio::play(heard);
        self.refresh_settings();
    }

    pub fn settings_activate(&mut self, i: usize) {
        let Some(id) = self.settings_ids.get(i).copied() else { return };
        // Pressed again: what it said last time goes.
        self.forget_setting_note(i);
        if self.system_activate(id) {
            return;
        }
        if self.remote_activate(id, i) || self.energy_activate(id) || self.about_activate(id) || self.mic_activate(id) || self.pad_activate(id)
            || self.picture_activate(id) || self.hidden_activate(id) {
            return;
        }
        match id {
            SId::StoragePlace(n) => self.storage_use(n as usize),
            SId::StoragePart(n, k) => self.storage_part(n as usize, k as usize),
            SId::StorageAdd => self.open_folder_pick(crate::folder_pick::PickFor::Place),
            SId::GameDir(n) => self.game_dir_pressed(n as usize),
            SId::InstalledGames => self.open_games(None, None),
            SId::GameDirAdd => self.open_folder_pick(crate::folder_pick::PickFor::GameFolder),
            SId::InstallDir => self.open_folder_pick(crate::folder_pick::PickFor::Install),
            SId::DownloadDir => self.open_folder_pick(crate::folder_pick::PickFor::Download),
            SId::NotifPopups | SId::NotifSound | SId::NotifDesktop | SId::NotifCat(_) => {
                let on = self.settings_rows[i].on;
                self.settings_change(i, if on { -1 } else { 1 });
            }
            SId::NotifSecs | SId::NotifGames | SId::NotifDnd => self.settings_change(i, 1),
            SId::OverlayHelper => self.overlay_helper_pressed(),
            SId::Name => self.open_name_keys(),
            SId::Avatar => self.open_avatar_pick(),
            SId::SwitchUser => { audio::play(Sound::Select); self.switch_user(); }
            SId::RemoveUser => self.remove_user_pressed(),
            SId::RunSetup => { audio::play(Sound::Select); self.onboard_open(None); }
            SId::FrameGenReset => {
                audio::play(Sound::Select);
                self.framegen_change(crate::framegen::reset);
                self.note_setting(SId::FrameGenReset, &tr!("Back to how it came"), 1);
            }
            SId::Emulator | SId::Extra | SId::ThemeImage => {
                let cfg = self.cfg.lock().unwrap().clone();
                let text = match id {
                    SId::ThemeImage if cfg.theme_image.is_empty() => "~/Pictures/".into(),
                    SId::ThemeImage => cfg.theme_image,
                    SId::Emulator => cfg.emulator,
                    SId::Extra => cfg.extra_args,
                    _ => String::new(),
                };
                // Typed on the on-screen keyboard's card (a keyboard types straight in too).
                let r = &self.settings_rows[i];
                let (label, help) = (r.label.to_string(), r.help.to_string());
                self.text_card_open(id, &label, &help, text);
            }
            SId::Fullscreen | SId::Amd | SId::ReturnOnExit | SId::AutoUpdate | SId::SeedCompleted | SId::VpnOnly | SId::SoundMute
                | SId::OverlayPause | SId::WineSdlPads | SId::HomeMusic | SId::GameGamescope | SId::ReduceMotion | SId::BigFocus
                | SId::StartWithPc | SId::KeepRunning | SId::HighContrast | SId::BoldText => {
                let on = self.settings_rows[i].on;
                self.settings_change(i, if on { -1 } else { 1 });
            }
            SId::Resolution | SId::Present | SId::PcPad | SId::PerfHud | SId::FrameGen | SId::FrameGenQuality | SId::FrameGenPace | SId::ReplayLength | SId::UploadLimit | SId::Display | SId::Language | SId::AvatarColor | SId::ThemeWallpaper | SId::ThemeAccent | SId::SoundOut | SId::TextSize => self.settings_change(i, 1),
            // A press turns it up a step (◂ ▸ go both ways).
            SId::SoundVolume => self.settings_change(i, 1),
            // A press turns it up, and round to off after 10.
            SId::Sounds => self.settings_change(i, 2),
            SId::KytyUpdate => {
                audio::play(Sound::Select);
                if self.kyty.busy || self.kyty.checking {
                    return;
                }
                let managed = self.kyty_managed();
                if !managed {
                    self.kyty_switch_to_managed();
                } else if self.kyty_update_available() {
                    if let Some(rel) = self.kyty.latest.clone() {
                        self.kyty_install(rel, true);
                    }
                } else {
                    self.kyty_check(true);
                }
                self.refresh_settings();
            }
            SId::AppUpdate => {
                audio::play(Sound::Select);
                if self.upd.installed.is_some() {
                    self.power_ask(crate::os::power::Power::App);
                } else if self.upd.busy || self.upd.checking {
                    return;
                } else if self.app_update_available() {
                    if let Some(rel) = self.upd.latest.clone() {
                        self.app_update_install(rel);
                    }
                } else {
                    self.app_update_check(true);
                }
                self.refresh_settings();
            }
            SId::KytyRollback => {
                audio::play(Sound::Select);
                self.kyty_rollback();
                self.refresh_settings();
            }
            SId::ShadUpdate => {
                audio::play(Sound::Select);
                // Installs when shadPS4 isn't there yet, otherwise updates it if there's a newer release.
                self.shad_check(true);
            }
            SId::ShadRollback => {
                audio::play(Sound::Select);
                self.shad_rollback();
            }
            SId::Refresh => {
                audio::play(Sound::Select);
                self.start_sync(true);
                self.refresh_settings();
            }
            SId::Rescan => {
                audio::play(Sound::Select);
                self.rescan_library();
                let n = self.locals.len();
                let found = tr!("{n} game found" | "{n} games found" % n);
                self.note_setting(SId::Rescan, &found, 1);
                self.toast(&tr!("Game folders scanned"), &found, "folder", crate::toast::DONE);
            }
            SId::Quit => {
                crate::app::quit("Settings → Quit SwarmPlay");
            }
            SId::Downloads => self.open_downloads(None),
            SId::Vpn => {
                audio::play(Sound::Select);
                if !self.vpn_busy.is_empty() || !crate::vpn::nm_available() {
                    return;
                }
                let saved = crate::vpn::nm_saved();
                if let Some(v) = saved.iter().find(|v| v.active) {
                    let name = v.name.clone();
                    self.vpn_task(SId::Vpn, &tr!("Disconnecting…"), move || crate::vpn::nm_down(&name));
                } else if crate::vpn::active("").is_some() {
                    self.note_setting(SId::Vpn, &tr!("Connected by your VPN app: switch it off there"), 0);
                } else if let Some(v) = saved.first() {
                    let name = v.name.clone();
                    self.vpn_task(SId::Vpn, &tr!("Connecting…"), move || crate::vpn::nm_up(&name));
                } else {
                    self.vpn_add(i);
                }
            }
            SId::VpnAdd => {
                audio::play(Sound::Select);
                self.vpn_add(i);
            }
            SId::Share => self.share_results(),
            SId::Controls => self.open_controls(),
            SId::ThisPc => {
                audio::play(Sound::Select);
                self.pc_check();
                self.refresh_settings();
            }
            _ => {}
        }
    }

    pub fn settings_commit_text(&mut self, i: usize, text: String) {
        let Some(id) = self.settings_ids.get(i).copied() else { return };
        let t = text.trim().to_string();
        match id {
            SId::Emulator => {
                self.save_cfg(|c| c.emulator = t);
                // The row's hint says whether it's runnable (Found, or Nothing runnable at this path).
                self.kyty_refresh_version();
            }
            SId::Extra => self.save_cfg(|c| c.extra_args = t),
            // Its name; its password next (src/os/wifi_join.rs).
            SId::WifiHidden if t.is_empty() => {}
            SId::WifiHidden => self.wifi_join_hidden(&t),
            // Left as it opened: nothing chosen.
            SId::ThemeImage if t == "~/Pictures/" => {}
            SId::ThemeImage => self.theme_image_typed(&t),
            // Left as it opened: nothing chosen. A folder: not the file yet.
            SId::VpnAdd if t == "~/Downloads/" => {}
            SId::VpnAdd if util::expand_home(&t).is_dir() => {
                self.note_setting(SId::VpnAdd, &tr!("Type the file itself, like ~/Downloads/wg0.conf"), 0);
            }
            SId::VpnAdd if !t.is_empty() => {
                let file = util::expand_home(&t);
                self.vpn_task(SId::VpnAdd, &tr!("Adding…"), move || crate::vpn::nm_import(&file).map(|_| ()));
            }
            _ => {}
        }
    }

    /// "This PC": whether PS5 and PS4 games run here, the specs, and what holds it back.
    fn this_pc_row(&self) -> SettingData {
        use crate::pc::Verdict;
        use crate::platform::Platform;
        let mut r = row(4, &tr!("This PC"));
        let Some(specs) = self.pc.as_ref().map(|pc| pc.specs()).filter(|_| !self.pc_checking) else {
            (r.value, r.hint) = (tr!("Checking…").into(), tr!("Reads the processor, memory and graphics card").into());
            return r;
        };
        r.hint = specs.summary().into();
        let (ps5, ps4) = (self.pc_verdict(Platform::Ps5).cloned(), self.pc_verdict(Platform::Ps4).cloned());
        let (Some(ps5), Some(ps4)) = (ps5, ps4) else {
            (r.value, r.hint_kind) = (tr!("Check again").into(), 2);
            r.hint = tr!("{} · the graphics check didn't finish", r.hint).into();
            return r;
        };
        let lower = |v: &Verdict| v.headline().to_lowercase();
        r.value = if ps5 == ps4 {
            tr!("PS5 and PS4 games {}", lower(&ps5)).replace("games won't start", "games won't start here")
        } else {
            tr!("PS5: {} · PS4: {}", lower(&ps5), lower(&ps4))
        }
        .into();
        r.value_kind = if ps5 == Verdict::Good && ps4 == Verdict::Good { 1 } else if matches!((&ps5, &ps4), (Verdict::No(_), _) | (_, Verdict::No(_))) { 2 } else { 0 };
        // The first thing holding it back, in words (the parts themselves are the lines under it).
        r.hint = Default::default();
        r.help = tr!("Press to check again, after a new driver for example").into();
        if let Some((v, p)) = [(&ps5, Platform::Ps5), (&ps4, Platform::Ps4)].into_iter().find(|(v, _)| matches!(v, Verdict::No(_)))
            .or_else(|| [(&ps5, Platform::Ps5), (&ps4, Platform::Ps4)].into_iter().find(|(v, _)| matches!(v, Verdict::Slow(_))))
        {
            r.hint = crate::pc_ui::explain(v, p).into();
        }
        r
    }

    /// Add a VPN from a provider's file: the desktop's file dialog, or typing the path.
    fn vpn_add(&mut self, i: usize) {
        if !self.vpn_busy.is_empty() {
            return;
        }
        if !crate::vpn::has_file_dialog() {
            // Typed for Add a VPN from a file (pressed on Your VPN: that row, just below).
            let Some(i) = self.settings_ids.iter().position(|s| *s == SId::VpnAdd) else { return };
            self.focus_setting_row(i);
            self.text_card_open(SId::VpnAdd, &tr!("Add a VPN from a file"), &tr!("Type the path of a WireGuard .conf or OpenVPN .ovpn file"), "~/Downloads/".into());
            return;
        }
        // Said on the row pressed: Add a VPN, or Your VPN when there's none yet.
        let id = self.settings_ids.get(i).copied().unwrap_or(SId::VpnAdd);
        self.vpn_task(id, &tr!("Choose the file…"), || match crate::vpn::choose_file() {
            Ok(Some(file)) => crate::vpn::nm_import(&file).map(|_| ()),
            Ok(None) => Ok(()),
            Err(()) => Err(tr!("There's no file dialog on this PC")),
        });
    }

    /// Run a NetworkManager step off the UI thread. Done, the VPN rows show the new state; an
    /// error shows on row `id`.
    fn vpn_task(&mut self, id: SId, busy: &str, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.vpn_busy = busy.into();
        self.refresh_settings();
        std::thread::spawn(move || {
            let result = job();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |app| {
                    app.vpn_busy.clear();
                    if let Err(error) = result {
                        app.note_setting(id, &tr!("Didn't change: {error}", error), 2);
                        audio::play(Sound::Error);
                    }
                    if app.overlay == Overlay::Settings {
                        app.refresh_settings();
                    }
                })
            });
        });
    }

    /// Switch to another display. The UI scale is fixed per window at startup, so the
    /// launcher restarts itself on the new display (about a second).
    pub fn move_to_monitor(&mut self, name: &str) {
        let label = if name.is_empty() { tr!("the primary display") } else { name.to_string() };
        if !self.live.is_empty() {
            self.note_setting(SId::Display, &tr!("Moves to {label} after your game: the launcher can't restart while one is running", label), 0);
            return;
        }
        self.note_setting(SId::Display, &tr!("Moving to {label}: the launcher restarts there", label), 0);
        slint::Timer::single_shot(std::time::Duration::from_millis(600), || with_app(|app| app.app_restart()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_only_rows_and_the_sections_they_empty_go_on_windows() {
        let h = |label: &str| (SId::Header, row(0, label));
        let r = |id: SId| (id, row(2, "x"));
        let mut rows = vec![h("SCREEN"), r(SId::Fullscreen), r(SId::GameGamescope), r(SId::FrameGen), r(SId::FrameGenQuality), r(SId::FrameGenPace), r(SId::FrameGenReset), h("OVERLAY"), r(SId::OverlayHelper), r(SId::PerfHud),
            h(crate::remote_ui::SECTION), r(SId::RemotePlay), r(SId::RemoteDevice(0)), h("DOWNLOADS"), r(SId::VpnOnly), r(SId::SeedCompleted),
            h(""), r(SId::Quit)];
        hide_linux_only(&mut rows);
        let left: Vec<String> = rows.iter().map(|(id, d)| if *id == SId::Header { format!("[{}]", d.label) } else { format!("{id:?}") }).collect();
        assert_eq!(left, ["[SCREEN]", "Fullscreen", "[DOWNLOADS]", "SeedCompleted", "[]", "Quit"]);
    }

    #[test]
    fn selection_follows_its_row() {
        let rows = [(SId::Header, "SYSTEM"), (SId::Internet, "Internet"), (SId::BtPair, "Pair"),
            (SId::BtDevice(0), "DualSense"), (SId::BtDevice(1), "Xbox")];
        // The Wi-Fi list closed above it: still Pair, not whatever took its place.
        assert_eq!(same_row((SId::BtPair, "Pair"), &rows), Some(2));
        // A device that moved in the list is followed by its name.
        assert_eq!(same_row((SId::BtDevice(0), "Xbox"), &rows), Some(4));
        // A network row that's gone has no place.
        assert_eq!(same_row((SId::WifiNet(3), "Office"), &rows), None);
        // The language changed: a row's name is new, its id still finds it.
        assert_eq!(same_row((SId::Internet, "Internet (old name)"), &rows), Some(1));
    }

    #[test]
    fn progress_shows_from_the_version() {
        assert_eq!(from_version("Downloading SwarmPlay 1.30.0 · 45%", Some("1.30.0")), "1.30.0 · 45%");
        assert_eq!(from_version("Baixando o SwarmPlay 1.30.0 · 45%", Some("1.30.0")), "1.30.0 · 45%");
        assert_eq!(from_version("Installing SwarmPlay…", Some("1.30.0")), "Installing SwarmPlay…");
        assert_eq!(from_version("Checking", None), "Checking");
    }

    #[test]
    fn rows_land_on_a_consoles_pages_whatever_order_they_are_built_in() {
        let h = |label: &str| (SId::Header, row(0, label));
        let r = |id: SId| (id, row(2, "x"));
        let built = vec![h("GAMES"), r(SId::GameDir(0)), r(SId::ReturnOnExit), h("DOWNLOADS"), r(SId::Downloads), r(SId::VpnOnly), r(SId::SeedCompleted),
            h("ACCESSIBILITY"), r(SId::ReduceMotion), h(crate::remote_ui::SECTION), r(SId::RemotePlay), h("SYSTEM"), r(SId::Language), r(SId::AppUpdate),
            h("ADVANCED"), r(SId::Extra), h(""), r(SId::Quit)];
        let at: Vec<String> = arrange(built).iter().map(|(at, id, _)| format!("{} {id:?}", at.map_or("under".into(), |(s, p)| format!("{s}/{p}")))).collect();
        assert_eq!(at, ["ACCESSIBILITY/ ReduceMotion", "NETWORK/VPN VpnOnly", "SYSTEM/SOFTWARE AppUpdate", "SYSTEM/LANGUAGE Language",
            "SYSTEM/REMOTE PLAY RemotePlay", "DOWNLOADS/ Downloads", "DOWNLOADS/ SeedCompleted", "GAMES/FOLDERS GameDir(0)", "GAMES/PLAYING ReturnOnExit",
            "GAMES/EMULATOR Extra", "under Quit"]);
    }

    #[test]
    fn a_row_with_no_place_of_its_own_stays_beside_the_one_before_it() {
        // Frame generation's further rows are built after it: they belong on its page.
        let built = vec![(SId::Header, row(0, "SCREEN")), (SId::FrameGen, row(3, "a")), (SId::DownloadDir, row(3, "b")), (SId::Resolution, row(3, "c"))];
        let at: Vec<_> = arrange(built).into_iter().map(|(at, _, r)| (at.unwrap().1, r.label.to_string())).collect();
        assert_eq!(at, [("PS5 GAMES", "c".to_string()), ("FRAMES", "a".into()), ("FRAMES", "b".into())]);
    }

    #[test]
    fn every_section_and_page_has_a_title() {
        for key in SECTIONS { assert_ne!(section_title(key), key, "a title, not the key"); }
        for page in PAGES {
            assert!(SECTIONS.contains(&page.0), "{page:?} is in a section there is");
            assert_ne!(page_title(page), section_title(page.0), "{page:?} has a name of its own");
        }
        assert_eq!(page_title(("STORAGE", "")), "Storage", "a section's only page goes by its name");
    }

    #[test]
    fn old_section_names_still_lead_somewhere() {
        // Notifications saved by an older version name sections that were merged since.
        for (key, to) in [("UPDATES", ("SYSTEM", "SOFTWARE")), ("LAUNCHER", ("SYSTEM", "SOFTWARE")), ("ABOUT", ("SYSTEM", "PC")), ("PLAYING", ("CONTROLLERS", "GENERAL")),
            ("REMOTE PLAY", ("SYSTEM", "REMOTE PLAY")), ("ADVANCED", ("GAMES", "EMULATOR"))] {
            assert_eq!(place_of(key), to);
            assert!(PAGES.contains(&to), "{to:?} is a page there is");
        }
        for key in SECTIONS { assert_eq!(place_of(key), (key, "")); }
    }
}

/// Whether a note left on row `noted` (named `noted_label` then) belongs on row `id` (named
/// `label`): the same row, or in a list (a network, a device), the one of that name now.
fn note_row(noted: SId, noted_label: &str, id: SId, label: &str) -> bool {
    match (noted, id) {
        (SId::WifiNet(_), SId::WifiNet(_)) | (SId::BtFound(_), SId::BtFound(_)) | (SId::BtDevice(_), SId::BtDevice(_)) =>
            !noted_label.is_empty() && noted_label == label,
        _ => noted == id,
    }
}

/// Settings' sections, in a console's order (Network's pages depend on the system: its Internet page
/// is there where NetworkManager runs).
const SECTIONS: [&str; 13] = ["ACCESSIBILITY", "NETWORK", "USERS", "SYSTEM", "STORAGE", "DOWNLOADS", "SOUND", "SCREEN", "CONTROLLERS",
    "GAMES", "NOTIFICATIONS", "OVERLAY", "THEME"];

/// The pages of the sections that have more than one, in order. A section's only page has no name.
const PAGES: [(&str, &str); 26] = [
    ("NETWORK", "INTERNET"), ("NETWORK", "VPN"),
    ("USERS", "PROFILE"), ("USERS", "PLAYERS"),
    ("SYSTEM", "SOFTWARE"), ("SYSTEM", "LANGUAGE"), ("SYSTEM", "STARTUP"), ("SYSTEM", "POWER"), ("SYSTEM", crate::remote_ui::SECTION), ("SYSTEM", "PC"),
    ("SOUND", "VOLUME"), ("SOUND", "MICROPHONE"), ("SOUND", "EFFECTS"),
    ("SCREEN", "OUTPUT"), ("SCREEN", "PICTURE"), ("SCREEN", "PS5 GAMES"), ("SCREEN", "FRAMES"),
    ("CONTROLLERS", "GENERAL"), ("CONTROLLERS", "BLUETOOTH"),
    ("GAMES", "FOLDERS"), ("GAMES", "PLAYING"), ("GAMES", "EMULATOR"),
    ("NOTIFICATIONS", "POP-UPS"), ("NOTIFICATIONS", "KINDS"),
    ("OVERLAY", "PANEL"), ("OVERLAY", "CAPTURES"),
];

/// The page a row is on: a console's structure, in one table. None: a row that stays in the
/// section it was built under, on the page of the row before it.
fn place(id: SId) -> Option<(&'static str, &'static str)> {
    Some(match id {
        SId::InstallOs | SId::Internet | SId::WifiNet(_) | SId::WifiMore | SId::WifiRadio | SId::WifiHidden | SId::NetDetail(_) | SId::NetTest => ("NETWORK", "INTERNET"),
        SId::VpnOnly | SId::Vpn | SId::VpnAdd => ("NETWORK", "VPN"),
        SId::Name | SId::Avatar | SId::AvatarColor => ("USERS", "PROFILE"),
        SId::SwitchUser | SId::RemoveUser => ("USERS", "PLAYERS"),
        SId::AppUpdate | SId::KytyUpdate | SId::ShadUpdate | SId::AutoUpdate | SId::KytyRollback | SId::ShadRollback | SId::SystemUpdate => ("SYSTEM", "SOFTWARE"),
        SId::Language | SId::ClockFormat => ("SYSTEM", "LANGUAGE"),
        SId::ScreenAwake | SId::AwakeDownload | SId::SleepTimer | SId::PowerProfile | SId::ChargeLimit => ("SYSTEM", "POWER"),
        SId::StartWithPc | SId::KeepRunning | SId::RunSetup | SId::ResetSettings => ("SYSTEM", "STARTUP"),
        SId::RemotePlay | SId::RemoteFix | SId::RemotePair | SId::RemoteDevice(_) | SId::RemoteAway | SId::RemoteTailnet | SId::RemoteWake
            | SId::RemoteAdvanced | SId::RemoteAddress | SId::RemoteWeb | SId::RemoteRestart => ("SYSTEM", crate::remote_ui::SECTION),
        SId::ThisPc | SId::AboutLine(_) => ("SYSTEM", "PC"),
        SId::SoundVolume | SId::SoundMute | SId::SoundOut | SId::SoundTest => ("SOUND", "VOLUME"),
        SId::MicInput | SId::MicLevel | SId::MicMute => ("SOUND", "MICROPHONE"),
        SId::Sounds | SId::HomeMusic => ("SOUND", "EFFECTS"),
        SId::Display | SId::Fullscreen | SId::Brightness => ("SCREEN", "OUTPUT"),
        SId::GameGamescope | SId::GameVrr | SId::GameFps | SId::GameFilter | SId::GameSharp | SId::GameHdr => ("SCREEN", "PICTURE"),
        SId::Resolution | SId::Present => ("SCREEN", "PS5 GAMES"),
        SId::FrameGen | SId::FrameGenQuality | SId::FrameGenPace | SId::FrameGenReset => ("SCREEN", "FRAMES"),
        SId::Controls | SId::PcPad | SId::WineSdlPads | SId::PadBattery(_) | SId::PadTest | SId::PadRumble | SId::PsHold | SId::PadIcons => ("CONTROLLERS", "GENERAL"),
        SId::BtRadio | SId::BtPair | SId::BtFound(_) | SId::BtDevice(_) => ("CONTROLLERS", "BLUETOOTH"),
        SId::InstalledGames | SId::GameDir(_) | SId::GameDirAdd | SId::Rescan | SId::HiddenGames => ("GAMES", "FOLDERS"),
        SId::ReturnOnExit | SId::Share => ("GAMES", "PLAYING"),
        SId::Emulator | SId::Amd | SId::Extra => ("GAMES", "EMULATOR"),
        SId::NotifCat(_) => ("NOTIFICATIONS", "KINDS"),
        SId::NotifPopups | SId::NotifSecs | SId::NotifSound | SId::NotifGames | SId::NotifDesktop | SId::NotifDnd => ("NOTIFICATIONS", "POP-UPS"),
        SId::OverlayHelper | SId::OverlayPause | SId::PerfHud => ("OVERLAY", "PANEL"),
        SId::ReplayLength => ("OVERLAY", "CAPTURES"),
        SId::Downloads | SId::SeedCompleted | SId::UploadLimit | SId::Refresh => ("DOWNLOADS", ""),
        _ => return None,
    })
}

/// The rows, each with its page, in the order of SECTIONS and PAGES (as they were built within a
/// page); the headers they were built under go. No page: under the sections (Quit).
fn arrange(rows: Vec<(SId, SettingData)>) -> Vec<(Option<(&'static str, &'static str)>, SId, SettingData)> {
    let mut under: Option<&'static str> = None;
    let mut last = None;
    let mut out = Vec::new();
    for (id, r) in rows {
        if id == SId::Header {
            under = SECTIONS.iter().find(|s| **s == r.label.as_str()).copied();
            last = None;
            continue;
        }
        let at = place(id).or_else(|| under.map(|s| last.filter(|l: &(&str, &str)| l.0 == s).unwrap_or((s, ""))));
        last = at;
        out.push((at, id, r));
    }
    // Stable: a page's rows keep the order they were built in.
    out.sort_by_key(|(at, _, _)| match at {
        Some((s, p)) => (SECTIONS.iter().position(|x| x == s).unwrap_or(SECTIONS.len()), PAGES.iter().position(|x| x == &(*s, *p)).unwrap_or(0)),
        None => (usize::MAX, 0),
    });
    out
}

/// A section's title, from its key (the key stays English: it's what section_info, the icons and
/// deep links match on).
fn section_title(key: &str) -> String {
    match key {
        "NETWORK" => tr!("Network"),
        "GAMES" => tr!("Games"),
        "STORAGE" => tr!("Storage"),
        "DOWNLOADS" => tr!("Downloads"),
        "SCREEN" => tr!("Screen and video"),
        "SOUND" => tr!("Sound"),
        "CONTROLLERS" => tr!("Controllers"),
        "OVERLAY" => tr!("Captures and overlay"),
        "NOTIFICATIONS" => tr!("Notifications"),
        "THEME" => tr!("Theme"),
        "ACCESSIBILITY" => tr!("Accessibility"),
        "USERS" => tr!("Users"),
        "SYSTEM" => tr!("System"),
        other => other.to_string(),
    }
}

/// A page's name in the left column; a section's only page goes by the section's.
fn page_title((section, page): (&str, &str)) -> String {
    match page {
        "INTERNET" => tr!("Internet"),
        "VPN" => tr!("VPN"),
        "PROFILE" => tr!("Profile"),
        "PLAYERS" => tr!("Who plays here"),
        "SOFTWARE" => tr!("Software and updates"),
        "LANGUAGE" => tr!("Language"),
        "STARTUP" => tr!("Start-up"),
        crate::remote_ui::SECTION => tr!("Remote play"),
        "PC" => tr!("About"),
        "POWER" => tr!("Power saving"),
        "MICROPHONE" => tr!("Microphone"),
        "PICTURE" => tr!("Game picture"),
        "VOLUME" => tr!("Volume and output"),
        "EFFECTS" => tr!("SwarmPlay's sounds"),
        "OUTPUT" => tr!("Video output"),
        "PS5 GAMES" => tr!("PS5 games"),
        "FRAMES" => tr!("Frame generation"),
        "GENERAL" => tr!("General"),
        "BLUETOOTH" => tr!("Bluetooth"),
        "FOLDERS" => tr!("Your games"),
        "PLAYING" => tr!("Playing"),
        "EMULATOR" => tr!("PS5 emulator"),
        "POP-UPS" => tr!("Pop-ups"),
        "KINDS" => tr!("What lets you know"),
        "PANEL" => tr!("In-game overlay"),
        "CAPTURES" => tr!("Captures"),
        _ => section_title(section),
    }
}

/// Where a key leads now: a section, one of its pages, or a name an older version saved in a
/// notification ("UPDATES", or Remote play when it was a section of its own).
fn place_of(key: &str) -> (&str, &str) {
    match key {
        "UPDATES" | "LAUNCHER" => ("SYSTEM", "SOFTWARE"),
        "ABOUT" => ("SYSTEM", "PC"),
        "PLAYING" => ("CONTROLLERS", "GENERAL"),
        "ADVANCED" => ("GAMES", "EMULATOR"),
        crate::remote_ui::SECTION => ("SYSTEM", crate::remote_ui::SECTION),
        other => (other, ""),
    }
}

/// Do not disturb is on now.
fn cfg_dnd(app: &App) -> bool {
    app.cfg.lock().unwrap().notify_dnd_until > crate::util::now_secs()
}

impl App {
    /// Settings → Notifications.
    fn notify_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        use crate::toast::{CATS, DND};
        let mut rows = Vec::new();
        let mut r = row(2, &tr!("Pop-up notifications"));
        r.on = cfg.notify_popups;
        r.help = tr!("Small cards at the top right · the Control Center keeps them all").into();
        rows.push((SId::NotifPopups, r));
        let mut r = row(3, &tr!("Show them for"));
        r.value = crate::toast::duration_label(cfg.notify_secs).into();
        rows.push((SId::NotifSecs, r));
        let mut r = row(2, &tr!("Play a sound"));
        r.on = cfg.notify_sound;
        rows.push((SId::NotifSound, r));
        let mut r = row(3, &tr!("During games"));
        r.value = crate::toast::during_games_label(&cfg.notify_games).into();
        r.help = tr!("Important ones: failures, a game ready to play, a low battery").into();
        rows.push((SId::NotifGames, r));
        let mut r = row(2, &tr!("When SwarmPlay is in the background"));
        r.on = cfg.notify_desktop;
        r.help = tr!("As your desktop's notifications, with Open to go there").into();
        rows.push((SId::NotifDesktop, r));
        let mut r = row(3, &tr!("Do not disturb"));
        let now = crate::util::now_secs();
        r.value = if cfg.notify_dnd_until <= now { crate::toast::dnd_label(DND[0]).into() }
            else if cfg.notify_dnd_until >= f64::MAX / 2.0 { crate::toast::dnd_label(DND[3]).into() }
            else { tr!("Until {}", crate::util::fmt_clock_at(cfg.notify_dnd_until)).into() };
        r.help = tr!("Nothing pops up but the important ones · the list keeps everything").into();
        rows.push((SId::NotifDnd, r));
        for (i, (_, name)) in CATS.iter().enumerate() {
            let mut r = row(2, &crate::toast::cat_label(name));
            r.on = !cfg.notify_off.iter().any(|o| o == name);
            r.help = tr!("Off: this kind stops popping up · the list still keeps them").into();
            rows.push((SId::NotifCat(i as u8), r));
        }
        rows
    }

    /// Left/right (or a press) on a Notifications row. False: not one.
    fn notify_change(&mut self, id: SId, dir: i32) -> bool {
        use crate::toast::{CATS, DND, DURATIONS, DURING_GAMES};
        let on = dir > 0;
        let step = |list: &[&str], cur: &str| -> String {
            let p = list.iter().position(|x| *x == cur).unwrap_or(0) as i32;
            list[(p + dir).rem_euclid(list.len() as i32) as usize].to_string()
        };
        match id {
            SId::NotifPopups => self.save_cfg(|c| c.notify_popups = on),
            SId::NotifSound => self.save_cfg(|c| c.notify_sound = on),
            SId::NotifDesktop => self.save_cfg(|c| c.notify_desktop = on),
            SId::NotifSecs => self.save_cfg(|c| {
                let p = DURATIONS.iter().position(|d| *d == c.notify_secs).unwrap_or(1) as i32;
                c.notify_secs = DURATIONS[(p + dir).rem_euclid(DURATIONS.len() as i32) as usize];
            }),
            SId::NotifGames => { let cur = self.cfg.lock().unwrap().notify_games.clone(); let next = step(&DURING_GAMES, &cur); self.save_cfg(|c| c.notify_games = next); }
            SId::NotifDnd => {
                let now = crate::util::now_secs();
                let cur = { let u = self.cfg.lock().unwrap().notify_dnd_until; if u <= now { 0 } else if u >= f64::MAX / 2.0 { 3 } else if u - now <= 3600.0 { 1 } else { 2 } };
                let next = (cur + dir).rem_euclid(DND.len() as i32);
                let until = match next {
                    0 => 0.0,
                    1 => now + 3600.0,
                    // Until tomorrow, 8:00 local.
                    2 => { let tm = crate::util::local_time(); let since_midnight = (tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec) as f64; now - since_midnight + 86400.0 + 8.0 * 3600.0 }
                    _ => f64::MAX,
                };
                self.save_cfg(|c| c.notify_dnd_until = until);
            }
            SId::NotifCat(i) => {
                let name = CATS[i as usize].1.to_string();
                self.save_cfg(|c| { c.notify_off.retain(|o| *o != name); if !on { c.notify_off.push(name); } });
            }
            _ => return false,
        }
        true
    }
}


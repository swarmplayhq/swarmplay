//! User settings, stored in ~/.config/swarmplay/config.json (same format as v1).

use crate::util::{atomic_write, config_dir, expand_home};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub emulator: String,
    pub game_dirs: Vec<String>,
    pub download_dir: String,
    pub install_dir: String,
    /// Continue sharing completed downloads until stopped or the launcher exits.
    pub seed_after_download: bool,
    /// Torrent upload limit in MB/s (src/downloads.rs `UPLOAD_LIMITS`); 0: unlimited.
    pub upload_limit_mb: u32,
    pub library_compact: bool,
    pub fullscreen: bool,
    pub width: u32,
    pub height: u32,
    pub present_mode: String,
    pub amd_cpu: bool,
    pub extra_args: String,
    /// Before the volume bar: sounds on or off, and 1 Low, 2 Medium, 3 High. Read only when
    /// `sounds_volume` isn't set (`ui_volume`).
    pub sounds: bool,
    pub sounds_level: u8,
    /// Settings → Sound → System sounds: 0 (off) to 10.
    pub sounds_volume: Option<u8>,
    /// Calm music on Home and in the setup (src/music.rs).
    pub home_music: bool,
    /// The music and the system sounds are apart, as on a console. In a settings file from before
    /// (it hasn't this), sounds off meant no music either (`music_as_heard`).
    pub music_apart: bool,
    pub return_on_exit: bool,
    /// Settings → System → Keep running when closed: the window's close button hides it and
    /// SwarmPlay goes on in the background (src/background.rs).
    pub keep_running: bool,
    /// Output name (e.g. "DP-2"); empty = primary display.
    pub monitor: String,
    /// Keep the launcher-managed KytyPS5 on the latest official build.
    pub kyty_auto_update: bool,
    /// Install shadPS4 in the background and keep it on the latest official release.
    pub shad_auto_update: bool,
    /// Install new SwarmPlay releases automatically (applied on the next start).
    pub app_auto_update: bool,
    /// Download (and seed) only through a VPN; stop when it isn't connected.
    pub vpn_only: bool,
    /// The VPN's network interface to use ("" = any connected VPN).
    pub vpn_interface: String,
    /// Remote play (src/remote.rs): Sunshine runs, with SwarmPlay in its apps.
    pub remote_play: bool,
    /// The login SwarmPlay gave Sunshine's web page ("" until it set one).
    pub remote_user: String,
    pub remote_pass: String,
    /// Remote play away from home, through Tailscale (src/tailnet.rs).
    pub remote_away: bool,
    /// Library searches that found something, newest first (shown before typing on the
    /// on-screen keyboard).
    pub recent_searches: Vec<String>,
    /// The Library's sort (an index into app::SORTS) and status filter ("All", "Installed",
    /// "Playable"), as last chosen.
    pub library_sort: usize,
    pub library_status: String,
    /// Settings → Theme (src/theme.rs): the wallpaper, the picture for "Your image" and the
    /// accent colour, by name.
    pub theme_wallpaper: String,
    pub theme_image: String,
    pub theme_accent: String,
    /// Settings → Storage's other places (folders on other drives); see src/storage.rs.
    pub storage: Vec<String>,
    /// The drives those folders (and the game folders) are on, by their filesystem's UUID and
    /// where each was mounted: one mounted somewhere else since takes its folders along
    /// (storage::follow_drives).
    pub drives: Vec<KnownDrive>,
    /// The in-game overlay (src/overlay_ui.rs): notifications over games, and pausing the game
    /// while the panel is up.
    pub overlay_toasts: bool,
    pub overlay_pause: bool,
    /// Settings → Accessibility → Reduce motion: screens and highlights appear in place (Motion.k = 0).
    pub reduce_motion: bool,
    /// Settings → Accessibility → Text size, in percent of the usual (100, 115 or 130): S.t.
    pub text_size: u32,
    /// Settings → Accessibility → Bigger focus highlight: a thicker ring and a stronger glow.
    pub big_focus: bool,
    /// Settings → Accessibility → High contrast and Bold text (ui/theme.slint).
    pub high_contrast: bool,
    pub bold_text: bool,
    /// Settings → System → Power saving (src/os/power_ui.rs): the screen stays on while someone plays
    /// (a controller doesn't count as activity for the desktop), the PC stays awake while it downloads.
    pub screen_awake: bool,
    pub awake_download: bool,
    /// The clock: "Automatic" (the language's), "12" or "24" (src/i18n.rs clock).
    pub clock_format: String,
    /// Settings → Controllers (src/pad_ui.rs): a slight rumble as the highlight moves, and how long
    /// the PS button is held to go Home, in milliseconds.
    pub pad_rumble: bool,
    pub ps_hold_ms: u32,
    /// The buttons shown (src/pad_kind.rs): "Automatic" (the controller in hand's), "PlayStation" or "Xbox".
    pub pad_icons: String,
    /// Settings → Screen and video → Game picture (src/picture.rs): Gamescope's own options. fps 0:
    /// no limit; the filter "Linear", "FSR", "NIS", "Integer" or "Pixel"; sharpness 0 to 20 (20 sharpest).
    pub game_vrr: bool,
    pub game_fps: u32,
    pub game_filter: String,
    pub game_sharp: u32,
    pub game_hdr: bool,
    /// Games hidden from Home and the Game Library, by game key, and what one game has of its own
    /// over the settings above (src/game_settings.rs).
    pub hidden_games: Vec<String>,
    /// The one playing's games to download later, oldest first (src/wishlist.rs).
    pub wishlist: Vec<crate::wishlist::Wish>,
    pub per_game: std::collections::BTreeMap<String, crate::game_settings::GameOverrides>,
    /// The performance overlay over games (src/perf_hud.rs): "Off", "Simple", "Detailed", "Full".
    pub perf_hud: String,
    /// Games play inside a Gamescope of their own (src/gamescope.rs), where the overlay is
    /// Gamescope's and the game's picture can be captured; on by default where it's installed.
    pub game_gamescope: bool,
    /// Frame generation (src/framegen.rs): "Off", "2x", "3x", "4x"; "Performance" or "Quality"; and
    /// "Free" (never slowing the game) or "Even".
    pub framegen: String,
    pub framegen_quality: String,
    pub framegen_pace: String,
    /// How much of the game Gamescope's capture keeps for "Save recent gameplay", in seconds (0: none).
    pub replay_secs: u32,
    /// Windows games get every controller through SDL, as XInput ones (src/wine_pads.rs); off,
    /// Sony controllers reach them natively. A new name: the old `wine_sdl_pads` was on by default
    /// and broke games made for PlayStation controllers, so it isn't carried over.
    pub wine_xinput_pads: bool,
    /// The controller native PC games see when they could see it twice (src/pc_pads.rs):
    /// "Automatic", "PlayStation" or "Xbox".
    pub pc_pad: String,
    /// Settings → Notifications (src/toast.rs): pop-ups at all, how long they stay, their sound,
    /// during games ("All", "Important only", "None"), desktop notifications in the background,
    /// Do not disturb until (Unix seconds), kinds turned off (by name), the catalog digest's day.
    pub notify_popups: bool,
    pub notify_secs: u32,
    pub notify_sound: bool,
    pub notify_games: String,
    pub notify_desktop: bool,
    pub notify_dnd_until: f64,
    pub notify_off: Vec<String>,
    /// The Control Center's icons as the player put them, and the hidden ones (src/control_center.rs).
    /// Empty: as they come.
    pub cc_order: Vec<String>,
    pub cc_hidden: Vec<String>,
    pub last_digest_day: i64,
    /// The interface's language (src/i18n.rs): "en", "pt_BR", or empty for the system's.
    pub language: String,
    /// The first-run setup (src/onboard.rs) was gone through. A settings file from before it
    /// existed counts as set up: someone who already uses the launcher never sees it by surprise.
    pub setup_done: bool,
    /// The name on the avatar and the start screen (empty: nobody has said yet, see `shown_name`).
    pub user_name: String,
    /// The avatar's colour, one of theme::ACCENTS' names (empty: the accent colour).
    pub avatar_color: String,
    /// The avatar's picture (a square PNG made by src/avatar.rs; empty: the initial on its colour).
    pub avatar_image: String,
    /// Who uses this launcher (the start screen asks who's playing). The fields above that a
    /// profile has (name, avatar, theme, language) are the one playing now's; `profiles` keeps
    /// everyone's, the one playing's brought up to date on every save.
    pub profiles: Vec<Profile>,
    /// Which of `profiles` is playing.
    pub profile: usize,
}

/// Someone who plays here: their name, avatar, theme and language, and (by `id`) their own play
/// history (src/sessions.rs), as a console's. The games installed, downloads and the rest of the
/// settings are everyone's.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Profile {
    /// Never changes, whoever comes or goes: their play time is kept under it.
    pub id: String,
    pub user_name: String,
    pub avatar_color: String,
    pub avatar_image: String,
    pub theme_wallpaper: String,
    pub theme_image: String,
    pub theme_accent: String,
    pub language: String,
    pub wishlist: Vec<crate::wishlist::Wish>,
}

/// A drive SwarmPlay keeps folders on: its filesystem's UUID, and where it was last mounted.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct KnownDrive {
    pub uuid: String,
    pub mount: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            emulator: String::new(),
            game_dirs: vec!["~/Games/SwarmPlay".into()],
            download_dir: "~/Downloads/SwarmPlay".into(),
            install_dir: "~/Games/SwarmPlay".into(),
            seed_after_download: true,
            upload_limit_mb: crate::downloads::UPLOAD_DEFAULT_MB,
            library_compact: false,
            fullscreen: true,
            width: 1920,
            height: 1080,
            present_mode: "Mailbox".into(),
            amd_cpu: false,
            extra_args: String::new(),
            sounds: true,
            sounds_level: 2,
            sounds_volume: None,
            home_music: true,
            music_apart: true,
            return_on_exit: true,
            keep_running: true,
            monitor: String::new(),
            kyty_auto_update: true,
            shad_auto_update: true,
            app_auto_update: true,
            vpn_only: false,
            vpn_interface: String::new(),
            remote_play: false,
            remote_user: String::new(),
            remote_pass: String::new(),
            remote_away: false,
            recent_searches: Vec::new(),
            library_sort: 0,
            library_status: "All".into(),
            theme_wallpaper: "Game art".into(),
            theme_image: String::new(),
            theme_accent: "Blue".into(),
            storage: Vec::new(),
            drives: Vec::new(),
            overlay_toasts: true,
            overlay_pause: false,
            reduce_motion: false,
            text_size: 100,
            big_focus: false,
            high_contrast: false,
            bold_text: false,
            screen_awake: true,
            awake_download: true,
            clock_format: "Automatic".into(),
            pad_rumble: false,
            ps_hold_ms: 600,
            pad_icons: "Automatic".into(),
            game_vrr: false,
            game_fps: 0,
            game_filter: "Linear".into(),
            game_sharp: 10,
            game_hdr: false,
            hidden_games: Vec::new(),
            wishlist: Vec::new(),
            per_game: Default::default(),
            perf_hud: "Off".into(),
            game_gamescope: true,
            framegen: "Off".into(),
            framegen_quality: "Performance".into(),
            framegen_pace: "Free".into(),
            replay_secs: 60,
            wine_xinput_pads: false,
            pc_pad: "Automatic".into(),
            notify_popups: true,
            notify_secs: 6,
            notify_sound: true,
            notify_games: "Important only".into(),
            notify_desktop: true,
            notify_dnd_until: 0.0,
            notify_off: Vec::new(),
            cc_order: Vec::new(),
            cc_hidden: Vec::new(),
            last_digest_day: 0,
            language: String::new(),
            setup_done: false,
            user_name: String::new(),
            avatar_color: String::new(),
            avatar_image: String::new(),
            profiles: Vec::new(),
            profile: 0,
        }
    }
}

pub const RESOLUTIONS: [(u32, u32); 5] = [(1280, 720), (1600, 900), (1920, 1080), (2560, 1440), (3840, 2160)];
pub const PRESENT_MODES: [(&str, &str); 3] =
    [("Mailbox", "Low latency"), ("Fifo", "V-Sync"), ("Immediate", "Uncapped")];

/// A present mode (the config's key, PRESENT_MODES' first column) as Settings shows it; an
/// unknown one, as it is.
pub fn present_label(key: &str) -> String {
    present_text(key).unwrap_or_else(|| key.to_string())
}

fn present_text(key: &str) -> Option<String> {
    Some(match key {
        "Mailbox" => tr::tr!("Frame sync" => "Low latency"),
        "Fifo" => tr::tr!("Frame sync" => "V-Sync"),
        "Immediate" => tr::tr!("Frame sync" => "Uncapped"),
        _ => return None,
    })
}

/// The name someone goes by. The system account's name only stands in for a player set up before
/// the setup asked for one (`setup_done`, nothing chosen), who has been seeing it all along; a new
/// player is never called something they didn't type.
pub fn shown_name(chosen: &str, setup_done: bool, system: impl FnOnce() -> String) -> String {
    match chosen.trim() {
        "" if setup_done => system(),
        chosen => chosen.to_string(),
    }
}

/// A settings file written before the first-run setup existed (it has no `setup_done`).
fn from_before_setup(json: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(json).is_ok_and(|v| v.get("setup_done").is_none())
}

/// A settings file written while turning the system sounds off silenced the music too.
fn from_before_music_apart(json: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(json).is_ok_and(|v| v.get("music_apart").is_none())
}

impl Config {
    /// From when the sounds' volume held the music too: someone who had them off heard no music,
    /// and still doesn't until they ask for it.
    fn music_as_heard(&mut self) {
        if self.ui_volume() == 0 { self.home_music = false; }
    }

    /// The music's level: the system sounds', or the usual one while those are off.
    pub fn music_volume(&self) -> u8 {
        match self.ui_volume() { 0 => 7, v => v }
    }

    /// The system sounds' volume, 0–10: as set, or as the old Off/Low/Medium/High said.
    pub fn ui_volume(&self) -> u8 {
        self.sounds_volume.map(|v| v.min(crate::audio::MAX_VOLUME)).unwrap_or(if !self.sounds { 0 } else {
            match self.sounds_level { 1 => 4, 3 => 10, _ => 7 }
        })
    }

    pub fn set_ui_volume(&mut self, v: u8) {
        let v = v.min(crate::audio::MAX_VOLUME);
        self.sounds_volume = Some(v);
        self.sounds = v > 0;
    }

    pub fn path() -> PathBuf {
        config_dir().join("config.json")
    }

    pub fn load() -> Config {
        let bytes = std::fs::read(Self::path()).ok();
        let mut cfg: Config = bytes.as_deref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
        if bytes.as_deref().is_some_and(from_before_setup) {
            cfg.setup_done = true;
        }
        if bytes.as_deref().is_some_and(from_before_music_apart) {
            cfg.music_as_heard();
        }
        // Every settings file has its first profile (made from the fields when it's older).
        cfg.keep_profile();
        cfg.one_update_switch();
        cfg.dedup_game_dirs();
        if cfg.emulator.is_empty() || !cfg.emulator_path().is_file() {
            let managed = crate::kyty::managed_emulator();
            if managed.is_file() {
                cfg.emulator = managed.to_string_lossy().into_owned();
            } else if let Some(found) = detect_emulator() {
                cfg.emulator = found.to_string_lossy().into_owned();
            }
        }
        cfg
    }

    /// The same game folder written two ways (~/Games and /home/me/Games, or with a trailing
    /// /) is one: scanned once and shown once.
    pub(crate) fn dedup_game_dirs(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.game_dirs.retain(|d| !d.trim().is_empty() && seen.insert(expand_home(d.trim().trim_end_matches('/'))));
    }

    /// Settings has one "Update automatically" switch for the launcher, KytyPS5 and shadPS4.
    /// Older settings files set them separately (and have no shadPS4 entry, which defaults to
    /// on): if any was turned off, all are off, so the switch shows what actually happens.
    fn one_update_switch(&mut self) {
        let all = self.app_auto_update && self.kyty_auto_update && self.shad_auto_update;
        (self.app_auto_update, self.kyty_auto_update, self.shad_auto_update) = (all, all, all);
    }

    pub fn save(&self) {
        let mut this = self.clone();
        this.keep_profile();
        if let Ok(json) = serde_json::to_vec_pretty(&this) {
            if let Err(e) = atomic_write(&Self::path(), &json) {
                crate::log!("could not save config: {e}");
            }
        }
    }

    /// The one playing, as the fields hold them now.
    pub fn profile_now(&self) -> Profile {
        Profile {
            id: self.profiles.get(self.profile).map(|p| p.id.clone()).unwrap_or_default(),
            user_name: self.user_name.clone(),
            avatar_color: self.avatar_color.clone(),
            avatar_image: self.avatar_image.clone(),
            theme_wallpaper: self.theme_wallpaper.clone(),
            theme_image: self.theme_image.clone(),
            theme_accent: self.theme_accent.clone(),
            language: self.language.clone(),
            wishlist: self.wishlist.clone(),
        }
    }

    /// The one playing's entry in `profiles` as the fields hold it (the first profile is made here
    /// from a settings file older than profiles).
    pub fn keep_profile(&mut self) {
        if self.profiles.is_empty() {
            self.profile = 0;
            self.profiles.push(Profile::default());
        }
        self.profile = self.profile.min(self.profiles.len() - 1);
        let now = self.profile_now();
        self.profiles[self.profile] = now;
        // Profiles from before ids: "p0", "p1"… by their place, the same on every start until saved.
        for i in 0..self.profiles.len() {
            if self.profiles[i].id.is_empty() {
                let id = (i..).map(|n| format!("p{n}")).find(|id| !self.profiles.iter().any(|p| p.id == *id)).unwrap_or_default();
                self.profiles[i].id = id;
            }
        }
    }

    /// The one playing's id (their play history's key).
    pub fn profile_id(&self) -> String {
        self.profiles.get(self.profile).map(|p| p.id.clone()).unwrap_or_default()
    }

    /// Someone else plays now: their name, avatar, theme and language in the fields.
    pub fn use_profile(&mut self, i: usize) {
        self.keep_profile();
        let Some(p) = self.profiles.get(i).cloned() else { return };
        self.profile = i;
        self.user_name = p.user_name;
        self.avatar_color = p.avatar_color;
        self.avatar_image = p.avatar_image;
        self.theme_wallpaper = p.theme_wallpaper;
        self.theme_image = p.theme_image;
        self.theme_accent = p.theme_accent;
        self.language = p.language;
        self.wishlist = p.wishlist;
    }

    /// A new profile, with the one playing's theme and language to start from; it plays now.
    pub fn add_profile(&mut self, name: &str) -> usize {
        self.keep_profile();
        let id = (self.profiles.len()..).map(|n| format!("p{n}")).find(|id| !self.profiles.iter().any(|p| p.id == *id)).unwrap_or_default();
        let p = Profile { id, user_name: name.to_string(), avatar_color: String::new(), avatar_image: String::new(), wishlist: Vec::new(), ..self.profile_now() };
        self.profiles.push(p);
        let i = self.profiles.len() - 1;
        self.use_profile(i);
        i
    }

    /// Someone leaves (never the last one); the first profile plays then.
    pub fn remove_profile(&mut self, i: usize) {
        self.keep_profile();
        if self.profiles.len() < 2 || i >= self.profiles.len() {
            return;
        }
        self.profiles.remove(i);
        self.profile = usize::MAX;
        self.use_first();
    }

    fn use_first(&mut self) {
        let p = self.profiles[0].clone();
        self.profile = 0;
        self.user_name = p.user_name;
        self.avatar_color = p.avatar_color;
        self.avatar_image = p.avatar_image;
        self.theme_wallpaper = p.theme_wallpaper;
        self.theme_image = p.theme_image;
        self.theme_accent = p.theme_accent;
        self.language = p.language;
        self.wishlist = p.wishlist;
    }

    /// "Download only through a VPN": `Some(preferred interface)` ("" = any connected VPN).
    pub fn download_vpn(&self) -> Option<String> {
        self.vpn_only.then(|| self.vpn_interface.clone())
    }

    pub fn emulator_path(&self) -> PathBuf {
        expand_home(self.emulator.trim())
    }

    pub fn emulator_ok(&self) -> bool {
        let p = self.emulator_path();
        std::fs::metadata(&p).map(|m| m.is_file() && is_executable(&m)).unwrap_or(false)
    }

    pub fn game_dir_paths(&self) -> Vec<PathBuf> {
        self.game_dirs.iter().filter(|d| !d.trim().is_empty()).map(|d| expand_home(d.trim())).collect()
    }
}

fn is_executable(m: &std::fs::Metadata) -> bool {
    use crate::sys::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(test)]
mod tests {

    #[test]
    fn profiles_keep_their_own_name_theme_and_language() {
        let mut c = Config { user_name: "Ana".into(), theme_accent: "Teal".into(), language: "pt_BR".into(), ..Default::default() };
        c.keep_profile();
        assert_eq!(c.profiles.len(), 1);
        let bia = c.add_profile("Bia");
        assert_eq!((bia, c.user_name.as_str(), c.theme_accent.as_str()), (1, "Bia", "Teal"), "a new one starts from the theme in use");
        c.theme_accent = "Pink".into();
        c.language = "en".into();
        c.use_profile(0);
        assert_eq!((c.user_name.as_str(), c.theme_accent.as_str(), c.language.as_str()), ("Ana", "Teal", "pt_BR"));
        c.use_profile(1);
        assert_eq!((c.user_name.as_str(), c.theme_accent.as_str(), c.language.as_str()), ("Bia", "Pink", "en"));
        c.remove_profile(1);
        assert_eq!((c.profiles.len(), c.profile, c.user_name.as_str()), (1, 0, "Ana"));
        c.remove_profile(0);
        assert_eq!(c.profiles.len(), 1, "never the last one");
    }

    #[test]
    fn every_profile_has_a_wishlist_of_its_own() {
        let hades = crate::wishlist::Wish { topic: 7, name: "Hades".into(), console: "PC".into() };
        let mut c = Config { wishlist: vec![hades.clone()], ..Default::default() };
        c.add_profile("Bia");
        assert!(c.wishlist.is_empty(), "a new one starts empty");
        c.use_profile(0);
        assert_eq!(c.wishlist, [hades]);
        c.use_profile(1);
        c.remove_profile(1);
        assert_eq!(c.wishlist.len(), 1, "back to the first one's");
    }

    #[test]
    fn every_profile_keeps_one_id_whoever_comes_or_goes() {
        let mut c: Config = serde_json::from_slice(br#"{"user_name": "Bia", "profiles": [{"user_name": "Ana"}, {"user_name": "Bia"}], "profile": 1}"#).unwrap();
        c.keep_profile();
        assert_eq!(c.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["p0", "p1"], "older files: by their place");
        assert_eq!(c.profile_id(), "p1");
        c.add_profile("Caio");
        assert_eq!(c.profile_id(), "p2");
        c.use_profile(0);
        c.remove_profile(0);
        assert_eq!(c.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["p1", "p2"]);
        c.add_profile("Duda");
        assert_eq!(c.profile_id(), "p3", "never one that was someone else's still here");
        c.use_profile(0);
        assert_eq!((c.profile_id().as_str(), c.user_name.as_str()), ("p1", "Bia"));
    }

    #[test]
    fn a_new_player_is_never_called_by_the_accounts_name() {
        let system = || "system".to_string();
        let new = Config::default();
        assert_eq!(shown_name(&new.user_name, new.setup_done, system), "", "nothing until they say");
        assert_eq!(shown_name(" Ana ", false, system), "Ana");
        assert_eq!(shown_name("Ana", true, system), "Ana");
    }

    #[test]
    fn a_name_just_said_is_the_one_on_the_start_screen() {
        let mut c = Config::default();
        c.keep_profile();
        c.user_name = "Ana".into();
        c.setup_done = true;
        c.keep_profile();
        assert_eq!(shown_name(&c.profiles[0].user_name, c.setup_done, || "system".into()), "Ana");
    }

    #[test]
    fn someone_set_up_without_a_name_keeps_the_one_they_have_been_seeing() {
        assert_eq!(shown_name("", true, || "system".into()), "system");
        assert_eq!(shown_name("  ", true, || "system".into()), "system");
    }

    #[test]
    fn a_settings_file_from_before_the_setup_counts_as_set_up() {
        assert!(from_before_setup(br#"{"fullscreen": true}"#));
        assert!(!from_before_setup(br#"{"setup_done": false}"#));
        assert!(!from_before_setup(b"not json"));
        let old: Config = serde_json::from_slice(br#"{"fullscreen": true}"#).unwrap();
        assert!(old.user_name.is_empty() && old.avatar_color.is_empty());
    }

    use super::*;

    #[test]
    fn every_present_mode_has_a_label() {
        for (key, label) in PRESENT_MODES { assert_eq!(present_text(key).as_deref(), Some(label)); }
        assert_eq!(present_label("Other"), "Other");
    }

    #[test]
    fn the_old_sdl_controllers_switch_isnt_carried_over() {
        let old: Config = serde_json::from_str(r#"{"wine_sdl_pads": true}"#).unwrap();
        assert!(!old.wine_xinput_pads, "Sony controllers natively, whatever the old switch said");
    }

    #[test]
    fn an_older_config_reads_with_the_system_language() {
        let old: Config = serde_json::from_str(r#"{"fullscreen": false}"#).unwrap();
        assert_eq!(old.language, "", "no language saved: the system's");
    }

    #[test]
    fn a_game_folder_written_two_ways_is_kept_once() {
        let home = expand_home("~").to_string_lossy().into_owned();
        let mut cfg = Config { game_dirs: vec!["~/Games/SwarmPlay".into(), format!("{home}/Games/SwarmPlay/"), "".into(), "/mnt/ssd/Games".into()], ..Default::default() };
        cfg.dedup_game_dirs();
        assert_eq!(cfg.game_dirs, vec!["~/Games/SwarmPlay".to_string(), "/mnt/ssd/Games".into()]);
    }

    #[test]
    fn an_older_update_opt_out_turns_every_automatic_update_off() {
        let mut old: Config = serde_json::from_str(r#"{"kyty_auto_update": false, "app_auto_update": false}"#).unwrap();
        assert!(old.shad_auto_update, "a missing shadPS4 entry defaults to on");
        old.one_update_switch();
        assert!(!old.app_auto_update && !old.kyty_auto_update && !old.shad_auto_update);
        let mut partial: Config = serde_json::from_str(r#"{"app_auto_update": false}"#).unwrap();
        partial.one_update_switch();
        assert!(!partial.kyty_auto_update && !partial.shad_auto_update);
        let mut fresh = Config::default();
        fresh.one_update_switch();
        assert!(fresh.app_auto_update && fresh.kyty_auto_update && fresh.shad_auto_update);
    }

    #[test]
    fn the_old_sound_levels_become_the_volume_bar() {
        let vol = |json: &str| serde_json::from_str::<Config>(json).unwrap().ui_volume();
        assert_eq!(vol(r#"{"sounds":false,"sounds_level":3}"#), 0);
        assert_eq!(vol(r#"{"sounds_level":1}"#), 4);
        assert_eq!(vol(r#"{}"#), 7);
        assert_eq!(vol(r#"{"sounds_level":3}"#), 10);
        assert_eq!(vol(r#"{"sounds":false,"sounds_volume":5}"#), 5);
        let mut c = Config::default();
        c.set_ui_volume(0);
        assert!(!c.sounds && c.ui_volume() == 0);
        c.set_ui_volume(99);
        assert_eq!(c.ui_volume(), 10);
        assert!(Config::default().home_music);
    }

    #[test]
    fn someone_who_had_every_sound_off_hears_no_music_all_at_once() {
        let read = |json: &str| { let mut c: Config = serde_json::from_str(json).unwrap(); if from_before_music_apart(json.as_bytes()) { c.music_as_heard(); } c };
        assert!(!read(r#"{"sounds_volume":0,"home_music":true}"#).home_music);
        assert!(!read(r#"{"sounds":false}"#).home_music);
        assert!(read(r#"{"sounds_volume":4}"#).home_music, "sounds on: as it was");
        // Since then it's their own choice.
        let c = read(r#"{"sounds_volume":0,"home_music":true,"music_apart":true}"#);
        assert!(c.home_music);
        assert_eq!((c.music_volume(), read(r#"{"sounds_volume":4}"#).music_volume()), (7, 4));
        assert!(!from_before_music_apart(&serde_json::to_vec(&Config::default()).unwrap()));
    }

    #[test]
    fn keep_running_when_closed_is_on_even_for_settings_from_before_it() {
        assert!(Config::default().keep_running);
        assert!(serde_json::from_str::<Config>(r#"{"home_music":true}"#).unwrap().keep_running);
        assert!(!serde_json::from_str::<Config>(r#"{"keep_running":false}"#).unwrap().keep_running);
    }

    #[test]
    fn seeding_defaults_on_for_old_configs_and_preserves_explicit_opt_out() {
        let old: Config = serde_json::from_str(r#"{"sounds":false}"#).unwrap();
        assert!(old.seed_after_download);
        let opted_out: Config = serde_json::from_str(r#"{"seed_after_download":false}"#).unwrap();
        assert!(!opted_out.seed_after_download);
        let restored: Config = serde_json::from_slice(&serde_json::to_vec(&opted_out).unwrap()).unwrap();
        assert!(!restored.seed_after_download);
    }

    #[test]
    fn the_library_view_starts_as_before_and_is_kept_once_chosen() {
        let old: Config = serde_json::from_str(r#"{"sounds":false}"#).unwrap();
        assert_eq!((old.library_sort, old.library_status.as_str()), (0, "All"));
        let mut chosen = old;
        chosen.library_sort = 7;
        chosen.library_status = "Playable".into();
        let restored: Config = serde_json::from_slice(&serde_json::to_vec(&chosen).unwrap()).unwrap();
        assert_eq!((restored.library_sort, restored.library_status.as_str()), (7, "Playable"));
    }
}

/// Look for kyty_emulator in PATH and a few common build locations.
pub fn detect_emulator() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join("kyty_emulator")));
    }
    let home = expand_home("~");
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let mut roots = vec![home.clone(), home.join("projects"), home.join("Games"), home.join("Applications"), home.join("src")];
    if let Some(d) = &exe_dir {
        roots.extend(d.ancestors().take(4).map(|p| p.to_path_buf()));
    }
    for root in roots {
        for sub in ["KytyPS5", "kyty", "Kyty"] {
            for build in ["_Build/release-linux", "_Build/linux/install", "_Build/linux", "build", ""] {
                candidates.push(root.join(sub).join(build).join("kyty_emulator"));
            }
        }
        // One level deeper, e.g. ~/projects/PS5/KytyPS5
        if let Ok(rd) = std::fs::read_dir(&root) {
            for e in rd.flatten().take(200) {
                let p = e.path();
                if p.is_dir() {
                    for build in ["KytyPS5/_Build/release-linux", "KytyPS5/_Build/linux/install"] {
                        candidates.push(p.join(build).join("kyty_emulator"));
                    }
                }
            }
        }
    }
    candidates.into_iter().find(|p| std::fs::metadata(p).map(|m| m.is_file() && is_executable(&m)).unwrap_or(false))
}

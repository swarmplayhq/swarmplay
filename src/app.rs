//! Application state, navigation and event handling. All of it lives on the UI thread;
//! background threads hand results back through `slint::invoke_from_event_loop`.

use crate::sys::libc;
use tr::tr;
use crate::audio::{self, Sound};
use crate::catalog::{self, CatalogFile, Game};
use crate::config::Config;
use crate::display::Monitor;
use crate::gamepad::Pad;
use crate::images;
use crate::library::LocalGame;
use crate::psn::{self, Info};
use crate::sessions::{Session, Sessions};
use crate::util::{self, norm};
use crate::AppWindow;
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// Focus zones (mirrors `Zone` in ui/theme.slint).
pub const Z_TABS: i32 = 0;
/// How many of the latest captures the Media row shows (the gallery holds them all).
pub const MEDIA_ROW: usize = 12;
pub const Z_TOP: i32 = 1;
pub const Z_ROW: i32 = 2;
pub const Z_ACTIONS: i32 = 3;
pub const Z_SEARCH: i32 = 4;
pub const Z_SORT: i32 = 5;
pub const Z_CHIPS: i32 = 6;
pub const Z_GRID: i32 = 7;
pub const Z_HUB: i32 = 8;
pub const Z_SHOTS: i32 = 9;
pub const Z_DESC: i32 = 10;
pub const Z_SETTINGS: i32 = 11;
pub const Z_MENU: i32 = 12;
pub const Z_DOWNLOADS: i32 = 13;
pub const Z_RELEASES: i32 = 14;
pub const Z_HUB_DETAILS: i32 = 15;
pub const Z_SORT_PICKER: i32 = 16;
pub const Z_DENSITY: i32 = 17;
pub const Z_TRAILER: i32 = 18;
pub const Z_CONTROLS: i32 = 19;
pub const Z_OS_INSTALL: i32 = 20;
pub const Z_WIFI_JOIN: i32 = 21;
pub const Z_POWER: i32 = 22;
pub const Z_SEARCH_KEYS: i32 = 23;
pub const Z_VERSIONS: i32 = 24;
pub const Z_SETUP: i32 = 25;
/// Settings' left column: its sections, and Quit under them.
pub const Z_SETTINGS_NAV: i32 = 26;
pub const Z_CONTROL_CENTER: i32 = 27;
/// The Game Hub's cards peeking at the bottom of Home (present.rs, peek_cards).
pub const Z_HOME_PEEK: i32 = 28;
pub const Z_WELCOME: i32 = 29;
pub const Z_NOTES: i32 = 30;
pub const Z_PICK: i32 = 31;
/// The first-run setup's rows, then its buttons (src/onboard.rs).
pub const Z_ONBOARD: i32 = 32;
/// The grid of avatars (src/avatar.rs).
pub const Z_AVATAR: i32 = 33;
/// Who's playing, on the start screen (src/profiles.rs).
pub const Z_PROFILES: i32 = 34;
/// The installed games' list (src/games.rs).
pub const Z_GAMES: i32 = 35;
/// The Game Library's covers (src/game_library.rs).
pub const Z_LIBRARY: i32 = 36;
/// The Store's Discover: the featured game, then its rows (src/store.rs).
pub const Z_DISCOVER: i32 = 37;
/// The lines of Sort and filter (src/store.rs).
pub const Z_FILTERS: i32 = 38;
/// The profile card's lines (src/profile_card.rs).
pub const Z_PROFILE_CARD: i32 = 39;
/// Remote play's card (src/remote_ui.rs).
pub const Z_REMOTE: i32 = 40;
pub const Z_MEDIA: i32 = 41;
/// Your profile page's buttons, games and edit rows (src/profile_page.rs).
pub const Z_PROFILE_PAGE: i32 = 42;
/// The Game Hub's Activity cards (play time, captures, the game's files).
pub const Z_HUB_ACTIVITY: i32 = 43;
/// The Game Hub's Compatibility.
pub const Z_HUB_COMPAT: i32 = 60;
/// The Game Library's Sort and filter button, over its covers (src/game_library.rs).
pub const Z_LIB_SORT: i32 = 50;
/// The lines of the Game Library's Sort and filter (src/game_library.rs).
pub const Z_LIB_FILTERS: i32 = 51;
/// One game's settings; the hidden games (src/game_settings.rs).
pub const Z_GAME_SETTINGS: i32 = 60;
pub const Z_HIDDEN_GAMES: i32 = 61;
pub const Z_PAD_TEST: i32 = 62;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Overlay {
    None = 0,
    Hub = 1,
    Settings = 2,
    Viewer = 3,
    Launch = 4,
    Menu = 5,
    Downloads = 7, // 6 is reserved by the startup splash.
    Sort = 8,
    Trailer = 9,
    Controls = 10,
    /// Install SwarmPlayOS from the USB stick (os/install.rs).
    OsInstall = 11,
    /// The password for a Wi-Fi network (os/wifi_join.rs).
    WifiJoin = 12,
    /// "Restart now?" / "Shut down now?" (os/power.rs).
    Power = 13,
    /// The Library's search on a controller (search_keys.rs).
    SearchKeys = 14,
    /// Download & install: the files to get and where they go (setup_ui.rs).
    Setup = 15,
    /// Guide's panel: the running game, downloads, quick ways around (control_center.rs).
    ControlCenter = 16,
    /// The list of notifications (src/toast.rs).
    Notifications = 17,
    /// A drive, then a folder on it (src/folder_pick.rs).
    Folders = 18,
    /// The first-run setup (src/onboard.rs).
    Onboard = 19,
    /// Choosing an avatar (src/avatar.rs).
    Avatar = 20,
    /// Installed games: delete, move to another drive (src/games.rs).
    Games = 21,
    /// Your games, apart from the catalog (src/game_library.rs).
    GameLibrary = 22,
    /// Browse's Sort and filter panel (src/store.rs).
    Filters = 23,
    /// Who's playing, from the avatar at the top (src/profile_card.rs).
    ProfileCard = 24,
    /// Remote play's card: a device's PIN, or Tailscale's sign-in (src/remote_ui.rs).
    Remote = 25,
    /// Screenshots and recordings (src/media.rs).
    Media = 26,
    /// Your profile page (src/profile_page.rs).
    Profile = 27,
    /// The Game Library's Sort and filter panel (src/game_library.rs).
    LibFilters = 30,
    /// Trying a controller's buttons (src/pad_ui.rs).
    PadTest = 40,
    /// One game's own settings, and the hidden games (src/game_settings.rs).
    GameSettings = 33,
    HiddenGames = 34,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Trailer,
    Search,
    Options,
    Settings,
    TabPrev,
    TabNext,
    PageUp,
    PageDown,
    First,
    Last,
}

pub const GENRES: [(&str, &str); 16] = [
    ("Action", r"(?i)action|hack|slash|beat.?.?em|brawler|souls"),
    ("Adventure", r"(?i)adventure|narrative|exploration|open.world|story"),
    ("RPG", r"(?i)rpg|role"),
    ("Shooter", r"(?i)shoot|fps|gun"),
    ("Horror", r"(?i)horror"),
    ("Survival", r"(?i)survival"),
    ("Racing", r"(?i)racing|driving|kart|motor"),
    ("Sports", r"(?i)sport|football|soccer|basketball|golf|tennis|wrestling|boxing|skate|baseball|hockey|cricket|ufc"),
    ("Fighting", r"(?i)fight|martial"),
    ("Platformer", r"(?i)platform|metroidvania"),
    ("Puzzle", r"(?i)puzzle"),
    ("Simulation", r"(?i)simulat|management|farming|sandbox|builder|life"),
    ("Strategy", r"(?i)strateg|tactic|tower|4x"),
    ("Stealth", r"(?i)stealth"),
    ("Family", r"(?i)party|family|casual|kids|music|rhythm"),
    ("VR", r"(?i)\bvr\b|virtual reality"),
];


pub const SORTS: [&str; 8] = ["Newest uploads", "Name (A–Z)", "Release date", "Top rated", "Size (largest)", "Size (smallest)", "Compatibility", "Most seeders"];
/// Status filters the Library remembers.
const STATUS_FILTERS: [&str; 3] = ["All", "Installed", "Playable"];

/// A sort's name in the interface's language (`SORTS` keeps the English, which is what's saved).
pub fn sort_label(i: usize) -> String {
    match i {
        0 => tr!("Newest uploads"),
        1 => tr!("Name (A–Z)"),
        2 => tr!("Release date"),
        3 => tr!("Top rated"),
        4 => tr!("Size (largest)"),
        5 => tr!("Size (smallest)"),
        6 => tr!("Compatibility"),
        7 => tr!("Most seeders"),
        _ => SORTS.get(i).map(|s| s.to_string()).unwrap_or_default(),
    }
}

/// A Library filter chip's name (a status, a console, a genre) in the interface's language. The
/// filters themselves are kept by their English names (`GENRES`, `STATUS_FILTERS`, the config).
pub fn filter_label(key: &str) -> String {
    match key {
        "All" => tr!("All"),
        "Installed" => tr!("Installed"),
        "Playable" => tr!("Playable"),
        "All genres" => tr!("All genres"),
        "Action" => tr!("Action"),
        "Adventure" => tr!("Adventure"),
        "RPG" => tr!("RPG"),
        "Shooter" => tr!("Shooter"),
        "Horror" => tr!("Horror"),
        "Survival" => tr!("Survival"),
        "Racing" => tr!("Racing"),
        "Sports" => tr!("Sports"),
        "Fighting" => tr!("Fighting"),
        "Platformer" => tr!("Platformer"),
        "Puzzle" => tr!("Puzzle"),
        "Simulation" => tr!("Simulation"),
        "Strategy" => tr!("Strategy"),
        "Stealth" => tr!("Stealth"),
        "Family" => tr!("Family"),
        "VR" => tr!("VR"),
        "Other" => tr!("Other"),
        key => match key.strip_suffix(" games only") {
            Some(console) => tr!("{} games only", console),
            None => key.to_string(),
        },
    }
}

/// A catalog game plus derived data.
pub struct GameV {
    pub g: Game,
    pub info: Option<Info>,
    pub name: String,
    pub buckets: Vec<&'static str>,
    pub search: crate::search::Doc,
    pub rel_day: i64,
    pub is_new: bool,
    pub local: Option<usize>,
    /// Its version, if it can be read (game_groups::parse_version), and as the catalog writes it.
    pub version: Option<crate::game_groups::Version>,
    pub version_shown: Option<String>,
    /// The release with the newest version of the game on the same platform, when that's newer
    /// than this one's: downloading this would be an old version.
    pub newer: Option<usize>,
    /// A newer version of the game on the same platform can be downloaded (someone shares it):
    /// this one isn't offered first.
    pub outdated: bool,
    /// It's the newest version of its line, with older ones beside it, and can be downloaded:
    /// the release picker says "newest version".
    pub newest: bool,
}

pub struct LocalV {
    pub l: LocalGame,
    pub info: Option<Info>,
    pub cat: Option<usize>,
    pub name: String,
    /// Its version, read once (game_groups::parse_version).
    pub version: Option<crate::game_groups::Version>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowItem {
    Local(usize),
    #[allow(dead_code)] // catalog games no longer appear on the Games tab
    Cat(usize),
    All,
    /// Home's first tile: SwarmPlay's Welcome, with its widgets (src/welcome.rs).
    Welcome,
    /// A repack on a drive, ready to install (src/repack_ui.rs): `repacks`' index.
    Repack(usize),
    /// The Games row's first tile, as on a console: the Store (src/store.rs).
    Store,
    /// The Media row's first tile: the Media gallery (src/media.rs).
    Gallery,
    /// A recent screenshot or recording on the Media row: `media_recent`'s index.
    Capture(usize),
    /// A game downloading, on the Games row as on a console (its bar along the tile): the
    /// catalog release's index.
    Download(usize),
}

impl RowItem {
    /// A game's tile (not the Library's or the Welcome).
    pub fn is_game(self) -> bool { matches!(self, Self::Local(_) | Self::Cat(_)) }
}

/// What the game hub / options menu is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Target {
    pub game: Option<usize>,
    pub local: Option<usize>,
}

/// See App::catalog_anchor.
pub struct CatalogAnchor {
    hub: Option<(Option<i64>, Option<usize>)>,
    menu: Option<(Option<i64>, Option<usize>)>,
    grid: Option<i64>,
    grid_index: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct ActionDef {
    pub id: &'static str,
    pub label: String,
    pub icon: &'static str,
    pub primary: bool,
    pub danger: bool,
    pub round: bool,
}

pub struct App {
    pub ui: slint::Weak<AppWindow>,
    pub cfg: Arc<Mutex<Config>>,
    pub games: Vec<GameV>,
    pub groups: crate::game_groups::Groups,
    /// Games the Library shows before a search (see `browsable`); the rest come up when searched for.
    pub library_total: usize,
    pub locals: Vec<LocalV>,
    pub library: Arc<Mutex<Vec<LocalGame>>>,
    pub art: psn::Shared,
    pub sessions: Sessions,
    pub downloads: crate::downloads::Manager,
    pub installer: crate::installer::Manager,
    pub install_pending: Option<String>,
    /// Settings → Storage's watch (src/storage.rs): when it last looked, and what the game
    /// folders looked like then (None: not yet).
    pub storage_watched: f64,
    pub games_sig: Option<Vec<(std::path::PathBuf, i64)>>,
    pub install_states: HashMap<String, crate::installer::State>,
    /// Installs that couldn't start by themselves (why), until the player retries.
    pub install_failures: HashMap<String, String>,
    /// Windows: seeds let go of for an install (its files can't be open for writing meanwhile),
    /// sharing again when it ends.
    pub seed_released: HashSet<String>,
    /// Folders chosen on the Download & install panel (download key, download, install): the
    /// defaults from now on once that download really starts (one that couldn't keeps them).
    pub chosen_dirs: Option<(String, String, String)>,
    /// The same, for a download that couldn't start with them: its panel opens with them again.
    pub tried_dirs: Option<(String, String, String)>,
    /// "Delete the game and its download": the game goes once its download is really gone
    /// (download key, name, where it was set to install).
    pub pending_uninstall: Option<(String, String, Option<std::path::PathBuf>)>,
    pub download_states: HashMap<String, crate::downloads::State>,
    pub download_model: Rc<VecModel<crate::DownloadData>>,
    /// The Download & install panel, while it's open.
    pub setup: Option<crate::setup_ui::Setup>,
    pub setup_model: Rc<VecModel<crate::SetupFile>>,
    /// The Downloads page: the selected download (by key), its filter, which button has focus
    /// (-1: the shelf), how far the shelf is scrolled, and recent speeds for each download.
    pub dl_sel: Option<String>,
    pub dl_filter: usize,
    pub dl_btn: i32,
    pub dl_speeds: HashMap<String, std::collections::VecDeque<f32>>,
    /// The art the Downloads page asked for, so it's redrawn when that arrives.
    pub dl_keys: HashSet<String>,
    /// The Delete dialog: which download, its choices (ids), the one with focus.
    pub dl_delete: Option<(String, Vec<&'static str>)>,
    pub dl_delete_sel: usize,
    /// Blurred copies of art for the glass drawn over it (present::frosted), by image key.
    /// Least recently used first.
    pub frost: Vec<(String, slint::Image)>,
    pub frost_pending: HashSet<String>,
    /// Art whose blur couldn't be made: never tried again.
    pub frost_failed: HashSet<String>,
    pub live: Vec<Session>,
    pub images: images::Store,
    pub monitors: Vec<Monitor>,
    /// Design-canvas → window scale (see present.rs update_scale).
    pub scale: f32,

    pub view: i32,
    /// Home's tab, as a console's top left: 0 Games, 1 Media.
    pub home_tab: i32,
    /// The Media row's captures, newest first; and the Games row's tile to come back to.
    pub media_recent: Vec<String>,
    pub games_pick: Option<RowItem>,
    pub overlay: Overlay,
    pub zone: i32,
    pub idx: i32,
    pub stack: Vec<(Overlay, i32, i32)>,

    pub row: Vec<RowItem>,
    pub sel: usize,
    pub hero_actions: Vec<ActionDef>,
    /// How many Game Hub cards peek at the bottom of Home (0: none for this tile).
    pub home_peek: usize,
    pub bg_key: String,
    pub bg_show_b: bool,

    pub filtered: Vec<usize>,
    /// Nothing matched the search as typed: what it searched for instead.
    pub search_note: String,
    /// Every game's match for the search, from the last `apply_filter`.
    pub hits: crate::search::Hits,
    pub genre: String,
    pub status_filter: String,
    pub genre_list: Vec<(String, usize)>,
    pub sort: usize,
    pub query: String,
    pub search_editing: bool,
    pub cols: usize,
    pub card_w: f32,
    pub row_h: f32,
    pub grid_window: (usize, usize),
    pub grid_model: Rc<VecModel<crate::CardRow>>,
    pub tile_model: Rc<VecModel<crate::TileData>>,

    pub hub: Option<Target>,
    pub hub_actions: Vec<ActionDef>,
    pub hub_shots: Vec<String>,
    /// The Game Hub's Activity cards, in order ("playtime", "captures", "files"); and the latest
    /// capture of its game (the Captures card opens it).
    pub hub_activity: Vec<&'static str>,
    pub hub_capture: Option<String>,
    /// What the Hub's cards read from disk (src/hub_page.rs).
    pub hub_view: crate::hub_page::HubView,
    /// What the screenshot viewer pages through: the Game Hub's screenshots (URLs) or the Media
    /// gallery's (files, src/storage.rs), and the strip's picture keys.
    pub viewer_shots: Vec<String>,
    pub viewer_strip_keys: Vec<String>,
    /// Home: the screenshot on the Hub's Trailers & screenshots card, and which settling of the
    /// background art may start its slow drift (present.rs).
    pub peek_shot_key: String,
    pub viewer_i: usize,
    pub menu_target: Option<Target>,
    pub menu_actions: Vec<ActionDef>,

    pub settings_rows: Vec<crate::SettingData>,
    pub edit_index: i32,

    /// What a Settings row just did ("6 games found", "Couldn't connect"), shown in place of its
    /// hint until Settings closes; kind: 0 dim, 1 good, 2 bad. See `note_setting`.
    /// Notes on Settings rows: (text, kind, the row's name when noted, so a Wi-Fi network or a
    /// device keeps its note as the list around it changes).
    pub setting_notes: HashMap<crate::settings::SId, (String, i32, String)>,
    /// Something about one game (it crashed, it couldn't start), under its buttons on Home and in
    /// its Game Hub, by `game_key`, until it's played again; true: a problem. See `note_game`.
    pub game_notes: HashMap<String, (String, bool)>,
    /// What was just pressed for the game on screen did (key, text, a problem): over its lasting
    /// note, and gone once another game is shown. See `note_game_brief`.
    pub brief_note: Option<(String, String, bool)>,
    /// A press on a Library card being carried out (its game's key; true once something was
    /// said about it): see `library_press`.
    pub library_press: Option<(String, bool)>,
    /// The game last pressed for on a Library card whose result comes later (Play, Trailer, a
    /// rating), with nothing said yet (its key): what's said about it then (a crash, a trailer
    /// that couldn't play, the rating saved) opens its Hub too, while its card is the one focused.
    pub library_waiting: Option<String>,
    /// Games started from their download's row (download key → game key): while Downloads is
    /// open, what's said about a game is said on its row too (it can't start, PS4 support is
    /// being fetched first).
    pub played_from: HashMap<String, String>,
    /// A note on the running game's pill in the top bar (Resume couldn't switch to it), and
    /// when: it gives the clock its place back after a few seconds.
    pub running_note: (String, f64),
    /// A line for the Home screen's status that stays until the launcher restarts (SwarmPlayOS was
    /// installed: restart without the USB stick), shown whenever nothing else is.
    pub sticky_status: String,
    /// The game whose trailer is playing (`game_key`), for a note if it fails partway.
    trailer_key: String,
    /// What pressing something on a download just did, on its row, by download key: (text, a
    /// problem). See `note_download`.
    pub dl_notes: HashMap<String, (String, bool)>,
    /// What happened to a download whose row is gone, at the foot of the Downloads page until
    /// the next press there.
    pub dl_page_note: String,
    pub status: String,
    pub status_busy: bool,
    pub catalog_updated: f64,
    pub syncing: bool,
    pub enriching: bool,
    /// New artwork and names arrived while the Library was on screen: applied once it isn't, as
    /// they regroup releases and the cards and count would jump under the player.
    pub art_pending: bool,
    pub pad_hints: bool,
    /// Its window was minimized for the game's to be in front (src/background.rs `tuck_away`).
    pub tucked: bool,
    /// The screen's refresh rate as the last game started.
    pub game_screen_hz: std::cell::Cell<u32>,
    /// The running game's process and the frame limit its Gamescope was last told (0: none).
    pub ov_limit: std::cell::Cell<Option<(u32, u32)>>,
    pub clock: String,
    /// Updates the trailer player's progress and controls while it is open.
    pub trailer_timer: Option<slint::Timer>,
    pub trailer_controls_until: f64,
    pub genre_res: Vec<(&'static str, regex::Regex)>,

    // Keys of images currently on screen, so a finished load updates only what shows it.
    pub tile_keys: Vec<String>,
    /// Cover key → the cards (by index) showing it, for the rows currently in the grid model.
    pub grid_keys: std::collections::HashMap<String, Vec<usize>>,
    pub grid_scroll: f32,
    pub grid_trim: slint::Timer,
    pub hero_logo_key: String,
    pub hub_keys: std::collections::HashSet<String>,
    pub viewer_key: String,
    pub launch_keys: Vec<String>,
    pub launch_local: Option<usize>,
    pub bg_pending: Option<String>,
    pub bg_standin: Option<String>,
    pub bg_timer: slint::Timer,
    /// When the art last changed, and the wait before the next may (src/present.rs bg_wait).
    pub bg_flipped: Option<std::time::Instant>,
    pub bg_settle: slint::Timer,
    pub rest_timer: slint::Timer,
    pub hero_flip: bool,
    pub row_flip: bool,
    pub settings_ids: Vec<crate::settings::SId>,
    /// Settings' sections (its first page), and the one open.
    pub settings_sections: Vec<crate::SettingSection>,
    pub settings_section: usize,
    /// Every section's pages (section, page: src/settings.rs PAGES), and the one shown.
    pub settings_pages: Vec<(&'static str, &'static str)>,
    pub settings_page: usize,
    /// Settings was opened onto a row from elsewhere, and the player hasn't moved to the sections.
    pub settings_direct: bool,
    /// Settings shows its first page, the list of sections (a section's page otherwise).
    pub settings_root: bool,
    /// Each section's header (GAMES, DOWNLOADS…): what its notes are worked out from.
    pub settings_headers: Vec<&'static str>,
    /// The page that ends with About, or -1.
    pub settings_about: i32,
    /// Downloads and installs going on at the last look, and those that finished since (with
    /// Downloads closed): the ring says they're ready until Downloads is opened.
    pub ring_busy: HashSet<String>,
    pub ring_done: Vec<String>,
    /// Downloads that stopped or couldn't install, already seen on the Downloads page: the top
    /// bar's ring stops asking for them.
    pub ring_seen: HashSet<String>,
    /// The download the ring is about, when it's about one.
    pub ring_key: Option<String>,
    /// Repacks on the drives, ready to install, and the one installing (src/repack_ui.rs); those
    /// already announced, and whether the first look (at start: announces nothing) is still to come.
    pub repacks: Vec<crate::repack_ui::RepackV>,
    pub repack_job: Option<crate::repack_ui::RepackJob>,
    pub repack_told: HashSet<std::path::PathBuf>,
    pub boot_first_scan: bool,
    /// The install card's drives (where, and its button's words) and the repack it's for.
    pub power_choices: Vec<(std::path::PathBuf, String)>,
    pub power_repack: usize,
    /// The card's drives are for a finished download (its key and name): Install on another drive.
    pub power_install: Option<(String, String)>,
    /// What the island last opened to say about downloads, and its opening (a newer one's timer
    /// closes it, not an older one's).
    pub ring_shown: String,
    pub ring_open_seq: u64,
    /// A VPN connect, disconnect or import in progress ("Connecting…"), shown in Settings.
    pub vpn_busy: String,
    /// The VPNs last shown in Settings, to refresh it when one connects or drops.
    pub vpn_seen: String,
    /// Settings → Remote play and its card (src/remote_ui.rs).
    pub remote: crate::remote_ui::Remote,
    pub catalog_timer: slint::Timer,
    /// A download failed for lack of network; retried once it's back (see net_watch_start).
    pub net_down: bool,
    net_checking: bool,
    net_watch: slint::Timer,
    net_retry: NetRetry,
    /// Settings → SYSTEM on SwarmPlayOS.
    pub sys: crate::os::system_ui::SysUi,
    pub osi: crate::os::install::OsInstall,
    /// On the SwarmPlayOS USB stick the launcher's own start (first run?, catalog stale?) waits for
    /// "Try SwarmPlayOS" (os/install.rs).
    pub held_start: Option<(bool, bool)>,
    pub wj: crate::os::wifi_join::WifiJoin,
    pub sk: crate::search_keys::SearchKeys,
    /// The laptop's battery as last read.
    pub battery: Option<crate::battery::Battery>,
    battery_read: f64,
    /// When the Welcome's widgets were last read (src/welcome.rs).
    pub welcome_read: f64,
    /// Notifications (src/toast.rs): the list, the cards showing (id, since), and what the
    /// watchers remember (when they last looked, controllers, a low battery told, the day little
    /// room was told, downloads' last progress, downloads waiting for the VPN).
    pub notes: crate::toast::Store,
    /// The drive and folder picker, while it's open (src/folder_pick.rs).
    pub pick: Option<crate::folder_pick::Pick>,
    /// Installed games (src/games.rs): the list, what's picked, a move under way.
    pub games_view: crate::games::GamesView,
    pub game_page: crate::game_settings::GamePage,
    /// Downloads' More menu is open for this download (its actions run on it, src/download_ui.rs).
    pub menu_download: Option<String>,
    /// The Game Library (src/game_library.rs): its tab and covers.
    pub lib_view: crate::game_library::LibView,
    /// Your profile page (src/profile_page.rs): its games and edit rows.
    pub profile_view: crate::profile_page::ProfileView,
    /// The Store (src/store.rs): 0 Discover, 1 Browse, 2 the wishlist; Discover's rows, art keys, featured game.
    pub store_tab: i32,
    /// Where the other of Browse and the wishlist is scrolled to (they share the grid).
    pub other_scroll: f32,
    /// The wishlist (src/wishlist.rs): its cards, newest first, and every release that counts as wanted.
    pub wishes: Vec<usize>,
    pub wished: std::collections::HashSet<usize>,
    pub discover: Vec<(String, Vec<usize>)>,
    pub discover_keys: Vec<String>,
    pub discover_hero: Option<usize>,
    /// Discover's carousel of featured games (src/store.rs).
    pub carousel: crate::store::Carousel,
    /// The first-run setup, while it's open (src/onboard.rs).
    pub ob: Option<crate::onboard::Onboard>,
    /// The grid of avatars, while it's open (src/avatar.rs).
    pub avatar_pick: Option<crate::avatar::AvatarPick>,
    /// Remove this user was pressed once (when): a second press soon after removes them.
    pub remove_armed: Option<f64>,
    /// The setup comes before the start screen: a new install, or SWARMPLAY_ONBOARD=1.
    pub needs_setup: bool,
    pub popups: Vec<(u64, f64)>,
    /// The stack's cards on screen (src/toast.rs keeps it in step with `popups`, so a card
    /// arriving or leaving moves alone), and the ones on their way out.
    pub toast_model: Rc<VecModel<crate::ToastData>>,
    pub popups_leaving: Vec<u64>,
    /// Leaving a layer, a game's art over the screen (src/flow.rs).
    pub flow: crate::flow::Flow,
    /// The Control Center's own: its open card, an icon being moved (src/control_center.rs).
    pub cc: crate::control_center::Cc,
    /// Pop-ups that came while the start screen was up: they show once Home is in (src/toast.rs).
    pub popups_held: Vec<u64>,
    /// How many recent searches show under Browse's field (src/search_keys.rs).
    pub recents_shown: usize,
    /// Something was downloading or installing as the Control Center opened: it has a card for it.
    pub cc_downloading: bool,
    pub cc_net: Option<crate::os::net::Network>,
    /// F1 is down (which press): let go soon it's the Control Center, held it's Home.
    pub f1_held: Option<u64>,
    pub f1_seq: u64,
    pub watch_at: f64,
    pub pads_seen: Vec<String>,
    pub pad_low_told: bool,
    /// Settings → Controllers, the test screen, and what a held direction did last (src/pad_ui.rs).
    pub pad: crate::pad_ui::State,
    pub low_space_day: i64,
    pub dl_moved: HashMap<String, (u64, f64, bool)>,
    /// A faster Wi-Fi network in range while downloads are slow, when it was last looked for, and
    /// whether a notification said so (once a run). See `wifi_watch`.
    pub faster_wifi: Option<crate::os::net::Wifi>,
    pub wifi_looked: f64,
    pub wifi_told: bool,
    /// Its line at the top of Downloads has the focus.
    pub dl_wifi: bool,
    pub vpn_told: std::collections::HashSet<String>,
    /// Bumps with every notification (a newer one's timers win).
    pub toast_seq: u64,
    /// Settings → Sound's volume, mute and outputs, as last read (src/sound.rs).
    pub sound: crate::sound::State,
    pub sound_polling: bool,
    pub sound_polled: f64,
    /// The music for what's on screen, and since when (src/sound.rs `music_update`).
    pub music_for: Option<(audio::Theme, std::time::Instant)>,
    /// The in-game overlay (src/overlay_ui.rs): its window, whether the panel is up, the item
    /// chosen, the game it's over, paused or not, and whether it can show here.
    pub ov: Option<crate::OverlayWindow>,
    /// A notification's own little window, in the corner (the panel's window is full screen).
    pub ov_note: Option<crate::OverlayWindow>,
    pub ov_open: bool,
    pub ov_idx: i32,
    /// What it shows: its items, the card open on it, the Create menu's captures.
    pub ov_panel: crate::overlay_ui::Panel,
    /// The panel shows the Create menu (Share), not the whole panel (PS).
    pub ov_create_menu: bool,
    /// A recording going on (src/media.rs).
    pub recording: Option<crate::media::Recording>,
    /// The Media gallery page (src/media.rs).
    pub media_view: crate::media::MediaView,
    pub ov_game: Option<u32>,
    /// The game's processes stopped under the panel (Settings → Playing → Pause).
    pub ov_paused: Vec<u32>,
    pub ov_helper: crate::overlay::Helper,
    /// The overlay's helper in the running game's Gamescope (src/overlay_host.rs).
    pub ov_host: Option<crate::overlay_host::Host>,
    /// The Gamescope session the helper was started for (once each).
    pub gs_started: Option<u32>,
    /// Games whose Gamescope didn't start them since SwarmPlay started: they play without it.
    pub gs_skip: std::collections::HashSet<String>,
    /// The notification over the game in Gamescope, and whether it shows.
    pub ov_toast_now: crate::overlay_host::Toast,
    pub ov_toast_shown: bool,
    pub power: crate::os::power::PowerAsk,
    /// The sleep timer, and the profile, charge limit and brightness as last read (src/os/power_ui.rs).
    pub energy: crate::os::power_ui::Energy,
    /// This PC's processor, memory and graphics (read in the background at start).
    pub pc: Option<crate::pc::Reading>,
    pub pc_checking: bool,
    pub boot: crate::boot::Boot,
    pub intro: crate::intro::Intro,
    pub kyty: crate::kyty_ui::KytyUi,
    pub shad: crate::shad_ui::ShadUi,
    pub warming: bool,
    pub upd: crate::update::AppUpdate,
    pub compat: crate::compat::Db,
    pub compat_checked: f64,
    /// Your own results from this PC, shared with KytyPS5 in batches.
    pub my_results: crate::results::Results,
    /// Saved logs of games that just crashed, by game ID, waiting to go with their rating.
    pub crash_logs: HashMap<String, std::path::PathBuf>,
    /// Library: show one console's games (None: every console).
    pub platform_filter: Option<crate::platform::Platform>,
    /// The Library catalog has games for more than one console (shows badges and a console chip).
    pub mixed_consoles: bool,
    /// The platforms the catalog has, when there are several: each gets a "… games only" chip,
    /// the last status chips, in this order.
    pub consoles: Vec<crate::platform::Platform>,
    /// The status filters lead `genre_list`: All, Installed, Playable (on Linux) and, with
    /// more than one console, "PS5 games only" and "PS4 games only". Genres follow.
    pub status_count: usize,
    /// The window is hidden: SwarmPlay runs in the background (src/background.rs).
    pub hidden: bool,
    /// "SwarmPlay is still running" was said this run.
    pub told_hidden: bool,
    /// The display the window goes on and whether it's windowed: put back each time it's shown.
    pub window_place: (Option<Monitor>, bool),
    /// The icon in the desktop's top bar (src/tray.rs), and what its menu last said.
    pub tray: Option<crate::tray::Handle>,
    pub tray_key: String,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// A note's text on one line (an error can carry line breaks).
pub fn one_line(text: &str) -> String { text.split_whitespace().collect::<Vec<_>>().join(" ") }

/// Run `f` with the app. If the app is busy (re-entrant callback), retry on the next loop turn.
pub fn with_app(f: impl FnOnce(&mut App) + 'static) {
    let f = RefCell::new(Some(f));
    let done = APP.with(|a| match a.try_borrow_mut() {
        Ok(mut guard) => {
            if let (Some(app), Some(f)) = (guard.as_mut(), f.borrow_mut().take()) {
                f(app);
            }
            true
        }
        Err(_) => false,
    });
    if !done {
        if let Some(f) = f.into_inner() {
            slint::Timer::single_shot(Duration::ZERO, move || with_app(f));
        }
    }
}

/// Same, for callbacks that must return a value synchronously.
fn with_app_ret<R: Default>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f).unwrap_or_default(),
        Err(_) => R::default(),
    })
}

fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

// ====================================================================== quitting

/// Ctrl+Q or Ctrl+W: the usual desktop keys to close a window.
fn is_quit_key(text: &str, ctrl: bool) -> bool {
    ctrl && matches!(text, "q" | "Q" | "w" | "W")
}

/// Whether a key or button may close the launcher. On SwarmPlayOS the launcher is the whole screen:
/// closing it leaves a black TV with no way back, so nothing in it may (Settings has Restart and
/// Shut down instead). A signal from the system still ends it (see `watch_exit_signals`).
fn may_quit(on_os: bool) -> bool {
    !on_os
}

/// Close the launcher, saying `why` in the log so a closed launcher is never a mystery.
/// Returns false (and logs that) on SwarmPlayOS, where it stays open.
pub fn quit(why: &str) -> bool {
    if !may_quit(crate::os::system::on_os()) {
        crate::log!("not quitting ({why}): on SwarmPlayOS the launcher is the whole screen");
        return false;
    }
    crate::log!("quitting: {why}");
    slint::quit_event_loop().ok();
    true
}

/// The write end of the pipe the exit-signal handler writes to, and who sent the last signal.
#[cfg(unix)]
static EXIT_SIGNAL_PIPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
#[cfg(unix)]
static EXIT_SIGNAL_FROM: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn on_exit_signal(sig: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    // Only what's safe in a signal handler: remember the sender, write one byte.
    use std::sync::atomic::Ordering::Relaxed;
    unsafe {
        if !info.is_null() {
            EXIT_SIGNAL_FROM.store((*info).si_pid(), Relaxed);
        }
        let byte = sig as u8;
        libc::write(EXIT_SIGNAL_PIPE.load(Relaxed), &byte as *const u8 as *const libc::c_void, 1);
    }
}

/// A launcher ended by a signal (`pkill`, the session ending) used to vanish without a word in
/// the log. SIGTERM, SIGINT and SIGHUP now go to a handler that hands them to a thread of their
/// own, which logs the signal and who sent it, then closes the launcher the usual way (downloads
/// and installs stop cleanly). A second signal, or a launcher that hasn't closed 5 s later, ends
/// it at once. A handler rather than blocking the signals: a blocked signal stays blocked in every
/// program the launcher starts (games, emulators, the USB stick's installer), which then can't be
/// stopped (the installer hung at 96% in a VM), while a handler is reset in them.
#[cfg(unix)]
pub fn watch_exit_signals() {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::sync::atomic::Ordering::Relaxed;
    unsafe {
        let mut fds = [0 as libc::c_int; 2];
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return;
        }
        EXIT_SIGNAL_PIPE.store(fds[1], Relaxed);
        let mut reader = std::fs::File::from_raw_fd(fds[0]);
        std::thread::spawn(move || {
            let mut asked = false;
            let mut byte = [0u8; 1];
            while reader.read_exact(&mut byte).is_ok() {
                let sig = byte[0] as libc::c_int;
                let pid = EXIT_SIGNAL_FROM.load(Relaxed);
                // Its command line, on one log line (`bash -c` scripts span several).
                let sender: String = std::fs::read(format!("/proc/{pid}/cmdline"))
                    .map(|c| String::from_utf8_lossy(&c).chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect())
                    .unwrap_or_default();
                let sender = sender.trim();
                let name = match sig { libc::SIGTERM => "SIGTERM", libc::SIGINT => "SIGINT", _ => "SIGHUP" };
                crate::log!("quitting: {name} from process {pid} ({sender})");
                if asked {
                    std::process::exit(128 + sig);
                }
                asked = true;
                let _ = slint::invoke_from_event_loop(|| { slint::quit_event_loop().ok(); });
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(5));
                    crate::log!("the launcher didn't close in 5 s after {name}: ending it now");
                    std::process::exit(128 + sig);
                });
            }
        });
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_exit_signal as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(sig, &action, std::ptr::null_mut());
        }
    }
}

/// Windows has no signals: a launcher run from a console gets Ctrl+C, Ctrl+Break and the console
/// closing as events instead, and they close it the usual way (as SIGTERM does on Unix). The
/// handler runs on a thread of its own; returning from it on a console close ends the process, so
/// it waits up to 5 s for the launcher to close first. A second Ctrl+C ends it at once.
#[cfg(windows)]
pub fn watch_exit_signals() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT};
    static ASKED: AtomicBool = AtomicBool::new(false);
    unsafe extern "system" fn on_ctrl(event: u32) -> windows_sys::core::BOOL {
        let name = match event { CTRL_C_EVENT => "Ctrl+C", CTRL_BREAK_EVENT => "Ctrl+Break", CTRL_CLOSE_EVENT => "the console closing", _ => return 0 };
        crate::log!("quitting: {name}");
        if ASKED.swap(true, Relaxed) { std::process::exit(130); }
        let _ = slint::invoke_from_event_loop(|| { slint::quit_event_loop().ok(); });
        if event == CTRL_CLOSE_EVENT { std::thread::sleep(Duration::from_secs(5)); }
        1
    }
    unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1); }
}

// ====================================================================== startup

pub fn run(ui: AppWindow, monitors: Vec<Monitor>, target_monitor: Option<Monitor>, windowed: bool, background: bool) {
    let cfg = Arc::new(Mutex::new(Config::load()));
    // Folders on a drive mounted somewhere else since go along with it, before anything is looked
    // for in them (src/storage.rs).
    { let mut c = cfg.lock().unwrap(); if crate::storage::follow_drives(&mut c, &crate::storage::mounted_drives(), std::path::Path::exists) { c.save(); } }
    // Before anything is written for the window: every text from here on is in this language.
    crate::i18n::set_lang(crate::i18n::Lang::from_config(&cfg.lock().unwrap().language));
    crate::i18n::set_clock(&cfg.lock().unwrap().clock_format);
    audio::init();
    audio::set_volume(cfg.lock().unwrap().ui_volume());

    // Which drives are out, before the downloads load (they say so too); then every game.
    crate::away::look(&cfg.lock().unwrap().drives, &crate::storage::mounted_drives());
    let library = Arc::new(Mutex::new(crate::away::library(&cfg.lock().unwrap())));
    let art = psn::Store::load();
    let sessions = Sessions::start(library.clone(), cfg.clone(), || post(|app| app.on_sessions()));
    std::thread::spawn(images::trim_thumbs);
    std::thread::spawn(crate::update::after_start);
    let pool = images::Pool::new(4, 16, Arc::new(|key, buf| post(move |app| app.on_image(key, buf))));

    let genre_res = GENRES.iter().map(|(n, re)| (*n, regex::Regex::new(re).unwrap())).collect();
    let catalog = CatalogFile::load();
    let mut app = App {
        ui: ui.as_weak(),
        cfg: cfg.clone(),
        games: Vec::new(),
        groups: Default::default(),
        library_total: 0,
        locals: Vec::new(),
        library,
        art,
        sessions,
        downloads: { let c = cfg.lock().unwrap(); crate::downloads::Manager::load(c.seed_after_download, c.download_vpn(), c.upload_limit_mb, &crate::storage::download_bases(&c)) },
        installer: crate::installer::Manager::load(),
        install_pending: None,
        storage_watched: 0.0,
        games_sig: None,
        install_states: HashMap::new(),
        install_failures: HashMap::new(),
        seed_released: HashSet::new(),
        chosen_dirs: None,
        tried_dirs: None,
        pending_uninstall: None,
        download_states: HashMap::new(),
        download_model: Rc::new(VecModel::default()),
        setup: None,
        setup_model: Rc::new(VecModel::default()),
        dl_sel: None,
        dl_filter: 0,
        dl_btn: -1,
        dl_speeds: HashMap::new(),
        dl_keys: HashSet::new(),
        frost: Vec::new(),
        frost_pending: HashSet::new(),
        frost_failed: HashSet::new(),
        dl_delete: None,
        dl_delete_sel: 0,
        live: Vec::new(),
        images: images::Store::new(pool, 200),
        monitors,
        scale: 1.0,
        view: 0,
        overlay: Overlay::None,
        zone: Z_ROW,
        idx: 0,
        stack: Vec::new(),
        row: Vec::new(),
        sel: 0,
        hero_actions: Vec::new(),
        home_peek: 0,
        bg_key: String::new(),
        bg_show_b: false,
        filtered: Vec::new(),
        search_note: String::new(),
        hits: Default::default(),
        genre: "All".into(),
        status_filter: { let c = cfg.lock().unwrap(); STATUS_FILTERS.iter().find(|s| **s == c.library_status).unwrap_or(&"All").to_string() },
        genre_list: Vec::new(),
        sort: cfg.lock().unwrap().library_sort.min(SORTS.len() - 1),
        query: String::new(),
        search_editing: false,
        cols: 7,
        card_w: 214.0,
        row_h: 380.0,
        grid_window: (0, 0),
        grid_model: Rc::new(VecModel::default()),
        tile_model: Rc::new(VecModel::default()),
        hub: None,
        hub_actions: Vec::new(),
        hub_shots: Vec::new(),
        hub_activity: Vec::new(),
        hub_capture: None,
        hub_view: Default::default(),
        viewer_shots: Vec::new(),
        viewer_strip_keys: Vec::new(),
        peek_shot_key: String::new(),
        viewer_i: 0,
        menu_target: None,
        menu_actions: Vec::new(),
        settings_rows: Vec::new(),
        edit_index: -1,
        setting_notes: HashMap::new(),
        game_notes: HashMap::new(),
        brief_note: None,
        played_from: HashMap::new(),
        library_press: None,
        library_waiting: None,
        running_note: (String::new(), 0.0),
        sticky_status: String::new(),
        trailer_key: String::new(),
        dl_notes: HashMap::new(),
        dl_page_note: String::new(),
        status: String::new(),
        status_busy: false,
        catalog_updated: catalog.updated,
        syncing: false,
        enriching: false,
        art_pending: false,
        pad_hints: false,
        tucked: false,
        game_screen_hz: Default::default(),
        ov_limit: Default::default(),
        clock: String::new(),
        trailer_timer: None,
        trailer_controls_until: 0.0,
        genre_res,
        tile_keys: Vec::new(),
        grid_keys: Default::default(),
        grid_scroll: 0.0,
        grid_trim: slint::Timer::default(),
        hero_logo_key: String::new(),
        hub_keys: Default::default(),
        viewer_key: String::new(),
        launch_keys: Vec::new(),
        launch_local: None,
        bg_pending: None,
        bg_standin: None,
        bg_timer: slint::Timer::default(),
        bg_flipped: None,
        bg_settle: slint::Timer::default(),
        rest_timer: slint::Timer::default(),
        hero_flip: false,
        row_flip: false,
        settings_ids: Vec::new(),
        settings_sections: Vec::new(),
        settings_section: 0,
        settings_pages: Vec::new(),
        settings_page: 0,
        settings_direct: false,
        settings_root: true,
        settings_headers: Vec::new(),
        settings_about: -1,
        ring_seen: HashSet::new(),
        ring_busy: HashSet::new(),
        ring_done: Vec::new(),
        ring_key: None,
        repacks: Vec::new(),
        repack_job: None,
        repack_told: HashSet::new(),
        boot_first_scan: true,
        power_choices: Vec::new(),
        power_repack: 0,
        power_install: None,
        ring_shown: String::new(),
        ring_open_seq: 0,
        vpn_busy: String::new(),
        vpn_seen: String::new(),
        remote: Default::default(),
        catalog_timer: slint::Timer::default(),
        net_down: false,
        net_checking: false,
        net_watch: slint::Timer::default(),
        net_retry: NetRetry::default(),
        sys: Default::default(),
        osi: Default::default(),
        held_start: None,
        wj: Default::default(),
        sk: Default::default(),
        battery: None,
        battery_read: 0.0,
        welcome_read: 0.0,
        notes: crate::toast::Store::load(),
        pick: None,
        games_view: Default::default(),
        game_page: Default::default(),
        menu_download: None,
        lib_view: Default::default(),
        profile_view: Default::default(),
        store_tab: 0,
        other_scroll: 0.0,
        wishes: Vec::new(),
        wished: Default::default(),
        home_tab: 0,
        media_recent: Vec::new(),
        games_pick: None,
        discover: Vec::new(),
        discover_keys: Vec::new(),
        discover_hero: None,
        carousel: Default::default(),
        ob: None,
        avatar_pick: None,
        remove_armed: None,
        needs_setup: false,
        popups: Vec::new(),
        toast_model: Rc::new(VecModel::default()),
        popups_leaving: Vec::new(),
        flow: Default::default(),
        cc: Default::default(),
        popups_held: Vec::new(),
        recents_shown: 0,
        cc_downloading: false,
        cc_net: None,
        f1_held: None,
        f1_seq: 0,
        watch_at: 0.0,
        pads_seen: Vec::new(),
        pad_low_told: false,
        pad: Default::default(),
        low_space_day: 0,
        dl_moved: HashMap::new(),
        faster_wifi: None,
        wifi_looked: 0.0,
        wifi_told: false,
        dl_wifi: false,
        vpn_told: Default::default(),
        toast_seq: 0,
        sound: Default::default(),
        sound_polling: false,
        sound_polled: 0.0,
        music_for: None,
        ov: None,
        ov_note: None,
        ov_open: false,
        ov_idx: 0,
        ov_panel: Default::default(),
        ov_create_menu: false,
        recording: None,
        media_view: Default::default(),
        ov_game: None,
        ov_paused: Vec::new(),
        ov_helper: crate::overlay::Helper::Unsupported,
        ov_host: None,
        gs_started: None,
        gs_skip: Default::default(),
        ov_toast_now: Default::default(),
        ov_toast_shown: false,
        power: Default::default(),
        energy: Default::default(),
        pc: None,
        pc_checking: false,
        boot: Default::default(),
        intro: Default::default(),
        kyty: Default::default(),
        shad: Default::default(),
        warming: false,
        upd: Default::default(),
        compat: crate::compat::with_mine(crate::compat::load().0, &crate::results::load()),
        my_results: crate::results::load(),
        crash_logs: HashMap::new(),
        platform_filter: None,
        mixed_consoles: false,
        consoles: Vec::new(),
        status_count: 4,
        compat_checked: 0.0,
        hidden: false,
        told_hidden: false,
        window_place: (target_monitor.clone(), windowed),
        tray: None,
        tray_key: String::new(),
    };
    // Deletes that were still going when the launcher last closed.
    {
        let c = cfg.lock().unwrap();
        let mut dirs = vec![util::expand_home(&c.download_dir), util::expand_home(&c.install_dir)];
        dirs.extend(app.downloads.snapshot().iter().filter_map(|job| job.folder.parent().map(|p| p.to_path_buf())));
        dirs.extend(app.installer.snapshot().iter().filter_map(|r| r.path.as_ref()?.parent().map(|p| p.to_path_buf())));
        util::finish_deletes(dirs);
    }
    ui.st().set_grid_rows(ModelRc::from(app.grid_model.clone()));
    ui.st().set_tiles(ModelRc::from(app.tile_model.clone()));
    ui.st().set_downloads(ModelRc::from(app.download_model.clone()));
    ui.st().set_toasts(ModelRc::from(app.toast_model.clone()));
    ui.st().set_setup_files(ModelRc::from(app.setup_model.clone()));
    app.set_catalog(catalog.games.clone());
    app.relayout();
    app.push_all();
    let stale = catalog.stale();
    let first_run = catalog.games.is_empty() || !Config::path().exists();
    // A new install (no settings file yet, or one written before the setup was done) goes
    // through the setup first; SWARMPLAY_ONBOARD=1 shows it anyway (screenshots, trying it).
    app.needs_setup = !cfg.lock().unwrap().setup_done || std::env::var_os("SWARMPLAY_ONBOARD").is_some_and(|v| v == "1" || v == "all");
    if !Config::path().exists() {
        cfg.lock().unwrap().save(); // remember detected defaults
    }
    app.resume_after_restart();
    app.repack_scan();
    // Started with the computer (`--background`): no window until the PS button, unless there's
    // something to do first (the first-run setup, the USB stick's welcome) or no desktop to hide
    // it from (SwarmPlayOS).
    let background = background && !app.needs_setup && !crate::os::system::on_os() && !crate::os::system::on_usb();
    APP.with(|a| *a.borrow_mut() = Some(app));
    with_app(move |app| {
        app.pad_kind_begin();
        if background { app.start_hidden(); } else { app.intro_begin(); }
        // From the SwarmPlayOS USB stick: first the choice to try SwarmPlayOS or install it. The launcher
        // sets itself up (catalog, artwork, emulators) only when it's tried.
        if crate::os::system::on_usb() {
            app.held_start = Some((first_run, stale));
            app.os_install_welcome();
        } else {
            app.start_launcher(first_run, stale);
        }
    });

    wire_callbacks(&ui);
    // (The sound too: whether there's a microphone, before the Control Center first opens.)
    with_app(|app| { app.apply_theme(); app.ov_check_helper(); app.sound_poll(); });
    // What a capture left behind when SwarmPlay last closed during a game.
    // And what the installed Gamescope takes, for Settings → Game picture.
    std::thread::spawn(|| {
        crate::gamescope::sweep();
        crate::gamescope::probe();
        post(|app| if app.overlay == Overlay::Settings { app.refresh_settings() });
    });
    crate::ipc::listen(|command| post(move |app| match { crate::log!("command: {command}"); command.as_str() } {
        "overlay" => app.ov_ps(true),
        "home" => app.ov_home(),
        c if c == crate::ipc::SHOW => app.show_window(true),
        "record" => app.ov_record(),
        c if c == crate::ipc::REMOTE_END => app.stream_end(true),
        c if c.starts_with(crate::ipc::REMOTE_START) => app.stream_begin(c[crate::ipc::REMOTE_START.len()..].trim()),
        _ => app.ov_capture(),
    }));
    crate::gamepad::spawn(|p| post(move |app| app.on_pad_press(p)), || post(|app| app.pad_test_live()));
    // The launcher in front of the game again, or behind it (src/flow.rs).
    {
        use slint::winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor};
        ui.window().on_winit_window_event(|_, e| {
            // (Later: it can arrive while the launcher is busy with something else.)
            if let WindowEvent::Focused(on) = e { let on = *on; slint::Timer::single_shot(Duration::ZERO, move || with_app(move |app| app.window_focus(on))); }
            EventResult::Propagate
        });
    }

    // Clock + session timers: one cheap tick per second (only changed text is pushed).
    let tick = slint::Timer::default();
    tick.start(slint::TimerMode::Repeated, Duration::from_secs(1), || with_app(|app| app.tick()));
    // The network and Bluetooth too, so Settings has their pages from the first time it opens.
    with_app(|app| { app.tick(); app.sys_poll(); });
    // Under Gamescope (SwarmPlayOS) the launcher's window is only shown once it's tagged.
    for ms in [300, 1000, 3000] {
        slint::Timer::single_shot(Duration::from_millis(ms), || { std::thread::spawn(crate::sessions::claim_screen); });
    }

    // The window's close button (or Alt+F4): into the background while Keep running when closed
    // is on, else it quits like Ctrl+Q; never on SwarmPlayOS (src/background.rs).
    ui.window().on_close_requested(|| {
        if with_app_ret(|app| app.close_requested()) { slint::CloseRequestResponse::HideWindow } else { slint::CloseRequestResponse::KeepWindowShown }
    });
    // The icon in the top bar, on a desktop (src/tray.rs).
    if !crate::os::system::on_os() {
        with_app(|app| crate::tray::start(app.tray_line()));
    }
    if !background {
        ui.show().expect("could not open window");
        // SwarmPlayOS's session waits for this line to know something is on screen, whichever screen comes
        // first (its watchdog starts the launcher again otherwise; docs/SWARMPLAYOS.md).
        crate::log!("window shown");
        crate::display::place_window(&ui, target_monitor.as_ref(), windowed);
    }
    // Until quit_event_loop (src/app.rs `quit`): a hidden window doesn't end it.
    slint::run_event_loop_until_quit().expect("event loop failed");
    drop(tick);
    with_app(|app| {
        // A lookup the panel was showing is forgotten as if it were closed.
        if app.setup.is_some() { app.setup_closed(); }
        app.installer.shutdown();
        app.downloads.shutdown();
        crate::trailer::close();
        // The top bar icon goes with it.
        if let Some(t) = app.tray.take() { t.shutdown(); }
    });
}

impl App {
    /// Every 10 s: the battery next to the clock, and a notice when it runs low.
    fn battery_tick(&mut self) {
        let now = util::now_secs();
        if now - self.battery_read < 10.0 {
            return;
        }
        self.battery_read = now;
        let battery = crate::battery::read();
        if battery != self.battery {
            let ui = self.ui();
            ui.st().set_battery_shown(battery.is_some());
            if let Some(b) = battery {
                ui.st().set_battery_percent(b.percent as i32);
                ui.st().set_battery_plugged(b.plugged);
            }
            self.battery = battery;
        }
    }

    /// The launcher's own start: the start screen (with its first-run setup), the catalog, the
    /// emulators, its own update check.
    pub fn start_launcher(&mut self, first_run: bool, stale: bool) {
        if self.needs_setup {
            // The catalog and the emulators come in while the setup is gone through; the start
            // screen comes at its end (onboard_finish).
            self.needs_setup = false;
            self.start_background(stale);
            return self.onboard_open(Some(first_run));
        }
        self.boot_start(first_run);
        self.start_background(stale);
    }

    /// What runs behind the start screen (or the setup): the emulators, the launcher's update
    /// check, compatibility, the network watch, the catalog.
    fn start_background(&mut self, stale: bool) {
        self.kyty_start();
        self.shad_start();
        self.app_update_start();
        self.compat_start();
        self.net_watch_start();
        self.pc_check();
        if stale {
            self.start_sync(false);
        } else {
            self.start_enrich();
            self.check_published();
        }
        // New releases are published daily; a launcher left open for days still picks them up.
        // SWARMPLAY_CATALOG_INTERVAL (seconds): for testing reloads while something is open.
        let every = std::env::var("SWARMPLAY_CATALOG_INTERVAL").ok().and_then(|s| s.parse::<f64>().ok()).filter(|s| *s >= 1.0)
            .unwrap_or(3600.0);
        self.catalog_timer.start(slint::TimerMode::Repeated, Duration::from_secs_f64(every),
            || with_app(|app| app.check_published()));
    }
}

impl App {
    /// The name on the avatar and the start screen: the one chosen in the setup (or Settings).
    /// Empty while a new player hasn't said (config::shown_name).
    pub fn player_name(&self) -> String {
        let c = self.cfg.lock().unwrap();
        crate::config::shown_name(&c.user_name, c.setup_done, user_name)
    }

    /// The avatar everywhere (top bar, start screen, setup): its letter, colour and the name.
    pub fn push_user(&self) {
        let name = self.player_name();
        let color = self.cfg.lock().unwrap().avatar_color.clone();
        let ui = self.ui();
        ui.st().set_user_initial(user_initial(&name).into());
        ui.st().set_user_name(name.into());
        let picture = crate::avatar::load(&self.cfg.lock().unwrap().avatar_image);
        ui.st().set_user_has_picture(picture.is_some());
        ui.st().set_user_picture(picture.unwrap_or_default());
        // No colour of its own: the accent's (Theme.accent, set by apply_theme).
        ui.st().set_user_color(crate::theme::accent_color(&color).unwrap_or_else(|| ui.global::<crate::Theme>().get_accent()));
    }

    /// The setup is open, or under what it opened (the folder picker, a Wi-Fi password…).
    pub fn in_setup(&self) -> bool {
        self.overlay == Overlay::Onboard || self.stack.iter().any(|s| s.0 == Overlay::Onboard)
    }
}

/// What closing it sounds like: a panel over the screen (a menu, the Control Center) slides
/// away; a page goes back.
pub fn closing_sound(ov: Overlay) -> Sound {
    match ov {
        Overlay::Menu | Overlay::ControlCenter | Overlay::Notifications | Overlay::Filters | Overlay::LibFilters | Overlay::Sort
            | Overlay::ProfileCard | Overlay::Avatar | Overlay::Power | Overlay::SearchKeys => Sound::Close,
        _ => Sound::Back,
    }
}

/// Who's signed in to the system: the first name of their real name when it has one, else the
/// login. Only for players set up before the setup asked for a name (config::shown_name).
pub fn user_name() -> String {
    let gecos = std::fs::read_to_string("/etc/passwd").ok().and_then(|passwd| {
        let uid = unsafe { libc::getuid() }.to_string();
        passwd.lines().map(|l| l.split(':').collect::<Vec<_>>())
            .find(|f| f.len() > 4 && f[2] == uid)
            .map(|f| f[4].split(',').next().unwrap_or_default().trim().to_string())
    });
    let name = gecos.filter(|n| !n.is_empty()).or_else(|| std::env::var("USER").ok()).unwrap_or_default();
    // Windows has no /etc/passwd and calls the login USERNAME.
    #[cfg(windows)]
    let name = if name.is_empty() { std::env::var("USERNAME").unwrap_or_default() } else { name };
    name.split_whitespace().next().unwrap_or_default().to_string()
}

/// The avatar's letter: the name's first.
pub fn user_initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

fn wire_callbacks(ui: &AppWindow) {
    ui.st().on_key(|text, ctrl, alt, repeat| with_app_ret(|app| app.on_key(&text, ctrl, alt, repeat)));
    ui.st().on_key_up(|text| with_app(move |app| if text == SharedString::from(Key::F1) { app.f1_up() }));
    ui.st().on_click(|zone, idx| with_app(move |app| app.on_click(zone, idx)));
    ui.st().set_on_os(crate::os::system::on_os());
    ui.st().on_hover(|zone, idx| with_app(move |app| app.on_hover(zone, idx)));
    ui.st().on_row_wheel(|d| {
        with_app(move |app| {
            if d.abs() >= 1.0 {
                app.select_tile(app.sel as i64 + if d > 0.0 { 1 } else { -1 });
            }
        })
    });
    // The wheel over Home scrolls it like a page: down to the Game Hub's cards, then into the
    // Hub; up back to the game. One step per gesture (a touchpad sends a stream of small ones).
    let last_step = std::rc::Rc::new(std::cell::Cell::new(None::<std::time::Instant>));
    ui.st().on_home_wheel(move |dy| {
        if dy.abs() < 1.0 || last_step.get().is_some_and(|t| t.elapsed() < Duration::from_millis(350)) {
            return;
        }
        last_step.set(Some(std::time::Instant::now()));
        with_app(move |app| app.home_wheel(dy))
    });
    ui.st().on_hub_wheel(|dy| with_app(move |app| app.hub_wheel(dy)));
    // The gallery's arrows and thumbnails (a thumbnail: how far from the one shown).
    ui.st().on_viewer_step(|d| with_app(move |app| {
        if app.overlay != Overlay::Viewer { return; }
        if d != 0 { app.viewer_go(d); }
    }));
    ui.st().on_toast_click(|id| with_app(move |app| app.popup_clicked(id as u64)));
    ui.st().on_grid_scrolled(|| with_app(|app| app.push_grid_window()));
    ui.st().on_grid_wheel(|dy| with_app(move |app| app.grid_wheel(dy)));
    ui.st().on_resized(|| with_app(|app| {
        app.update_scale();
        app.relayout();
        app.push_all();
        app.push_shifts();
        app.set_grid_scroll(app.grid_scroll, 0);
        if app.view == 1 && app.zone == Z_GRID { app.ensure_grid_visible(); }
        if app.overlay == Overlay::Settings {
            app.scroll_settings();
        }
    }));
    ui.st().on_search_edited(|t| with_app(move |app| app.on_search(t.to_string())));
    ui.st().on_search_done(|_| with_app(|app| {
        app.stop_search_edit();
        app.remember_search();
        if !app.filtered.is_empty() {
            app.set_focus(Z_GRID, 0);
            app.ensure_grid_visible();
        }
        audio::play(Sound::Select);
    }));
    ui.st().on_edit_done(|t, _| with_app(move |app| app.finish_edit(Some(t.to_string()))));
    ui.st().on_download_confirm(|| with_app(|app| app.confirm_download()));
    ui.st().on_download_action(|key, action| with_app(move |app| app.download_action(&key, &action)));
    ui.st().on_trailer_action(|action| with_app(move |app| app.trailer_action(&action)));
    ui.st().on_download_close(|| with_app(|app| app.back_soft()));
    ui.st().on_download_select(|i| with_app(move |app| app.select_download(i as usize, true)));
    ui.st().on_download_delete_choose(|i| with_app(move |app| app.delete_choose(i)));
    ui.st().on_download_filter_clicked(|i| with_app(move |app| app.filter_downloads(i as usize)));
    ui.st().on_setup_toggle(|i| with_app(move |app| app.setup_toggle(i)));
    ui.st().on_setup_go(|| with_app(|app| app.setup_go()));
    ui.st().on_setup_cancel(|| with_app(|app| app.back_soft()));
    ui.st().on_setup_change(|i| with_app(move |app| app.setup_change(i)));
    ui.st().on_setup_edit_done(|| with_app(|app| app.setup_edit_done()));
    ui.st().on_setup_edit_left(|which| with_app(move |app| app.setup_edit_left(which)));
    // A field being typed in is cancelled first, as Esc does.
    ui.st().on_settings_back(|| with_app(|app| if app.overlay == Overlay::Settings {
        if app.edit_index >= 0 { app.finish_edit(None); } else { app.act(Act::Back) }
    }));
    ui.st().on_intro_skip(|| with_app(|app| app.intro_skip()));
    ui.st().on_hub_release(|delta| with_app(move |app| app.cycle_hub_release(delta)));
    ui.st().on_genres_scroll(|delta| with_app(move |app| app.scroll_genres(delta)));
}

// ====================================================================== data

impl App {
    pub fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("window gone")
    }

    pub fn art_for_game(&self, g: &Game) -> Option<Info> {
        let store = self.art.lock().unwrap();
        let sony = std::iter::once(&g.title_id).chain(g.title_ids.iter())
            .filter_map(|id| store.get(id)).find(|info| !info.master.is_empty())
            .or_else(|| store.get(&g.title_id));
        pick_art(g.platform, g.steam.as_ref(), sony)
    }

    fn display_name(site: &str, info: Option<&Info>) -> String {
        static SUFFIX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)\s+(PS4\s*(&|and)\s*)?PS5$").unwrap());
        let Some(n) = info.map(|i| i.name.as_str()).filter(|n| !n.is_empty()) else { return site.to_string() };
        if n.chars().any(|c| matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af)) {
            return site.to_string();
        }
        let cleaned: String = n.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
        let cleaned = SUFFIX.replace(cleaned.trim(), "").split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() { site.to_string() } else { cleaned }
    }

    /// Japan-region store entries come back in Japanese; drop those text fields so the
    /// English site data is used instead (artwork is kept).
    fn sanitize(info: Option<Info>) -> Option<Info> {
        let cjk = |s: &str| s.chars().any(|c| matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af));
        info.map(|mut i| {
            if i.genres.iter().any(|g| cjk(g)) {
                i.genres.clear();
            }
            if cjk(&i.short) {
                i.short.clear();
            }
            if cjk(&i.long) {
                i.long.clear();
            }
            if cjk(&i.publisher) {
                i.publisher.clear();
            }
            i
        })
    }

    pub fn set_catalog(&mut self, games: Vec<Game>) {
        // Reads the artwork as it is now: nothing left waiting.
        self.art_pending = false;
        let downloaded: HashSet<i64> = self.downloads.snapshot().iter().map(|job| job.topic).collect();
        let games: Vec<Game> = games.into_iter().filter(|g| listed(g, &downloaded)).collect();
        let today = (util::now_secs() / 86400.0) as i64;
        let mut out = Vec::with_capacity(games.len());
        for g in games {
            let info = Self::sanitize(self.art_for_game(&g));
            let name = Self::display_name(&g.name, info.as_ref());
            let (buckets, search) = self.genre_tags(&g, info.as_ref(), &name);
            let (version, version_shown) = crate::game_groups::read_version(&g.version).unzip();
            let rel = util::parse_long_date(&g.release).or_else(|| info.as_ref().and_then(|i| util::parse_iso_date(&i.release)));
            let added = util::parse_iso_date(&g.date).map(|(y, m, d)| util::days_from_civil(y, m, d));
            out.push(GameV {
                search,
                name,
                buckets,
                rel_day: rel.map(|(y, m, d)| util::days_from_civil(y, m, d)).unwrap_or(0),
                is_new: added.is_some_and(|added| (0..14).contains(&(today - added))),
                local: None,
                version,
                version_shown,
                newer: None,
                outdated: false,
                newest: false,
                info,
                g,
            });
        }
        borrow_art(&mut out);
        self.games = out;
        // Discover's shelves too: worked out again on the next push.
        self.discover_forget();
        // The Library's list pointed into the old catalog.
        self.filtered.clear();
        let years: Vec<Option<i32>> = (0..self.games.len()).map(|i| self.release_year(i)).collect();
        self.groups = crate::game_groups::Groups::with_years(self.games.iter().zip(years).map(|(game, year)| (&game.g, game.name.as_str(), year)));
        mark_newer_versions(&mut self.games, &self.groups.members);
        borrow_group_art(&mut self.games, &self.groups);
        // A release that got its genres from another: its genre filters and search see them.
        for i in share_group_details(&mut self.games, &self.groups.members) {
            let (buckets, search) = self.genre_tags(&self.games[i].g, self.games[i].info.as_ref(), &self.games[i].name);
            (self.games[i].buckets, self.games[i].search) = (buckets, search);
        }
        self.refresh_locals();
    }

    /// A release's genre buckets (the Library's genre filters) and what search finds it by.
    fn genre_tags(&self, g: &Game, info: Option<&Info>, name: &str) -> (Vec<&'static str>, crate::search::Doc) {
        let genre_text = g.genres.iter().chain(info.iter().flat_map(|i| i.genres.iter())).cloned().collect::<Vec<_>>().join(" | ");
        let mut buckets: Vec<&'static str> = self.genre_res.iter().filter(|(_, re)| re.is_match(&genre_text)).map(|(n, _)| *n).collect();
        if buckets.is_empty() {
            buckets.push("Other");
        }
        let publisher = info.map(|i| i.publisher.as_str()).unwrap_or_default();
        let search = crate::search::Doc::new(name, &g.name,
            &format!("{} {} {} {} {}", g.title_ids.join(" "), g.title_id, publisher, g.region, g.version),
            // The genre filters by their names in the interface's language too ("corrida").
            &format!("{genre_text} {} {}", buckets.join(" "), buckets.iter().map(|b| filter_label(b)).collect::<Vec<_>>().join(" ")));
        (buckets, search)
    }

    /// Rebuild installed games and link them to catalog entries.
    pub fn refresh_locals(&mut self) {
        let hub_id = self.hub.and_then(|t| t.local).and_then(|i| self.locals.get(i)).map(|l| l.l.id.clone());
        let menu_id = self.menu_target.and_then(|t| t.local).and_then(|i| self.locals.get(i)).map(|l| l.l.id.clone());
        let libs = self.library.lock().unwrap().clone();
        let index = CatalogIndex::new(self.games.iter().map(|g| (&g.g, g.name.as_str())));
        let mut locals = Vec::new();
        let store = self.art.lock().unwrap();
        for l in libs {
            let cat = index.find(&l);
            // Its own store details, with what they lack from its catalog release's.
            let info = match (Self::sanitize(store.get(&l.title_id).cloned()), cat.and_then(|c| self.games[c].info.as_ref())) {
                (Some(mut own), Some(release)) => {
                    let _ = fill_details(&mut own, false, false, &[release]);
                    Some(own)
                }
                (own, release) => own.or_else(|| release.cloned()),
            };
            let name = Self::display_name(&l.name, info.as_ref());
            let version = crate::game_groups::parse_version(&l.version);
            locals.push(LocalV { l, info, cat, name, version });
        }
        drop(store);
        for g in &mut self.games {
            g.local = None;
        }
        // The ones on a drive that's out first, so a copy that can be played is the one linked.
        let (out, here): (Vec<_>, Vec<_>) = locals.iter().enumerate().partition(|(_, l)| l.l.away.is_some());
        for (i, l) in out.into_iter().chain(here) {
            if let Some(c) = l.cat {
                self.games[c].local = Some(i);
            }
            // An installed title can match multiple release topics, including aliases.
            if !l.l.title_id.is_empty() {
                for game in &mut self.games {
                    if game.g.title_id == l.l.title_id || game.g.title_ids.contains(&l.l.title_id) {
                        game.local = Some(i);
                    }
                }
            }
        }
        self.locals = locals;
        for (target, previous_id) in [(&mut self.hub, hub_id), (&mut self.menu_target, menu_id)] {
            if let Some(target) = target {
                target.local = target.game.and_then(|i| self.games.get(i)).and_then(|g| g.local)
                    .or_else(|| previous_id.as_ref().and_then(|id| self.locals.iter().position(|l| &l.l.id == id)));
            }
        }
        self.wish_prune();
        self.build_row();
        self.build_genres();
        // An install, an uninstall or a folder change can re-pick and re-sort cards: the focused
        // card stays the one focused. (In a reload the list is new: set_catalog's callers do it.)
        let anchor = self.catalog_anchor();
        self.apply_filter();
        if !self.boot.active {
            self.keep_grid_focus(&anchor);
        }
        self.repack_relink();
    }

    fn playtime_key(l: &LocalGame) -> String {
        if l.title_id.is_empty() { l.path.to_string_lossy().into_owned() } else { l.title_id.clone() }
    }

    pub fn playtime(&self, l: &LocalGame) -> crate::sessions::PlayStats {
        self.sessions.playtime(&Self::playtime_key(l))
    }

    pub fn build_row(&mut self) {
        if self.home_tab == 1 {
            return self.build_media_row();
        }
        let prev = self.row.get(self.sel).copied();
        let mut locals = self.shown_locals();
        locals.sort_by(|a, b| {
            let (pa, pb) = (self.playtime(&self.locals[*a].l).last, self.playtime(&self.locals[*b].l).last);
            // Two copies of a game: the one that can be played, not the one on a drive that's out.
            pb.partial_cmp(&pa).unwrap_or(std::cmp::Ordering::Equal).then_with(|| self.locals[*a].l.away.is_some().cmp(&self.locals[*b].l.away.is_some()))
                .then_with(|| self.locals[*a].name.cmp(&self.locals[*b].name))
        });
        let mut seen = std::collections::HashSet::new();
        let row: Vec<RowItem> = locals.into_iter().filter(|i| {
            let local = &self.locals[*i];
            // A game's catalog card spans platforms; an installed PS4 and PC copy are two tiles.
            let key = if let Some(catalog) = local.cat {
                format!("group:{:?}:{}", self.groups.releases(catalog).first(), local.l.platform.label())
            } else if !local.l.title_id.is_empty() { format!("id:{}", local.l.title_id) }
            else {
                // The PC and the PS5 version of a game are two games.
                let name = norm(&local.name);
                if name.is_empty() { format!("path:{}", local.l.path.display()) } else { format!("name:{}:{name}", local.l.platform.label()) }
            };
            seen.insert(key)
        }).map(RowItem::Local).collect();
        // Games tab = your installed games only; the whole catalog is the Store. With games, as on
        // a console, the Store comes first, then the Welcome, and the Game Library last (every
        // game of yours, src/game_library.rs); Home opens on the last game played.
        let first = prev.is_none();
        // Repacks waiting on a drive come right after the Welcome, as a disc just put in would.
        let repacks: Vec<RowItem> = (0..self.repacks.len()).map(RowItem::Repack).collect();
        // Then the games on their way (not done, not stopped), newest first, as a console's row.
        let downloading = self.home_downloads();
        let lead = [RowItem::Store, RowItem::Welcome];
        // Every game hidden is still games: the Store and the Library stay in reach.
        self.row = if self.locals.is_empty() && repacks.is_empty() && downloading.is_empty() { row }
            else { lead.into_iter().chain(repacks).chain(downloading).chain(row).chain(std::iter::once(RowItem::All)).collect() };
        self.sel = prev.and_then(|p| self.row.iter().position(|r| *r == p))
            .unwrap_or(if first && self.row.len() > lead.len() { lead.len() } else { self.sel.min(self.row.len().saturating_sub(1)) });
    }

    /// The downloads the Games row shows: on their way (not finished or stopped), of a catalog
    /// release that isn't installed yet, newest first.
    pub fn home_downloads(&self) -> Vec<RowItem> {
        let mut jobs = self.downloads.snapshot();
        jobs.retain(|j| !matches!(j.state, crate::downloads::State::Complete | crate::downloads::State::Failed));
        jobs.sort_by_key(|j| std::cmp::Reverse(j.added));
        let mut seen = std::collections::HashSet::new();
        jobs.iter().filter_map(|j| self.games.iter().position(|g| g.g.id == j.topic))
            .filter(|g| self.games[*g].local.is_none() && seen.insert(*g))
            .map(RowItem::Download).collect()
    }

    /// The download of a release on the Games row (its newest).
    pub fn home_download_job(&self, g: usize) -> Option<crate::downloads::Job> {
        let topic = self.games.get(g)?.g.id;
        self.downloads.snapshot().into_iter().filter(|j| j.topic == topic).max_by_key(|j| j.added)
    }

    /// The Media row: the gallery, then the latest captures (newest first).
    pub fn build_media_row(&mut self) {
        let prev = self.row.get(self.sel).copied();
        self.media_recent = crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()])
            .into_iter().take(MEDIA_ROW).map(|p| p.to_string_lossy().into_owned()).collect();
        self.row = std::iter::once(RowItem::Gallery).chain((0..self.media_recent.len()).map(RowItem::Capture)).collect();
        self.sel = prev.and_then(|p| self.row.iter().position(|r| *r == p)).unwrap_or(0).min(self.row.len() - 1);
    }

    /// Games or Media, at the top left of Home (from the Store: back to Home first).
    pub fn switch_home_tab(&mut self, tab: i32, focus: bool) {
        if self.view != 0 {
            self.switch_view(0, false);
        }
        if tab != self.home_tab {
            audio::play(Sound::Tab);
            if self.home_tab == 0 {
                self.games_pick = self.row.get(self.sel).copied();
            }
            self.home_tab = tab;
            self.ui().st().set_home_tab(tab);
            self.row.clear();
            self.build_row();
            if tab == 0 {
                if let Some(i) = self.games_pick.and_then(|p| self.row.iter().position(|r| *r == p)) { self.sel = i; }
            }
            self.row_flip = true;
            self.hero_flip = true;
            self.push_row();
            self.push_hero();
            self.show_row_background(self.sel);
            self.prefetch_neighbors();
        }
        if focus {
            self.set_focus(self.home_zone(), 0);
        }
    }

    /// Whether each game's card shows in the Library before a search: it has a picture, or it's
    /// yours (installed or downloading). A card with only a name looks broken among covers, so
    /// those games come up only when searched for.
    pub fn browsable(&self) -> Vec<bool> {
        let downloading: std::collections::HashSet<i64> = self.downloads.snapshot().iter().map(|job| job.topic).collect();
        self.groups.members.iter().map(|members| members.iter().any(|i| {
            let game = &self.games[*i];
            game.local.is_some() || downloading.contains(&game.g.id) || self.has_card_art(*i)
        })).collect()
    }

    pub fn build_genres(&mut self) {
        let shown = self.browsable();
        let members: Vec<&Vec<usize>> = self.groups.members.iter().zip(&shown).filter(|(_, shown)| **shown).map(|(m, _)| m).collect();
        self.library_total = members.len();
        let mut counts: HashMap<&'static str, usize> = HashMap::new();
        for members in &members {
            let buckets: std::collections::HashSet<_> = members.iter().flat_map(|i| self.games[*i].buckets.iter().copied()).collect();
            for b in buckets {
                *counts.entry(b).or_default() += 1;
            }
        }
        let mut list: Vec<(String, usize)> = vec![("All".into(), members.len())];
        let installed = members.iter().filter(|members| members.iter().any(|i| self.games[*i].local.is_some())).count();
        list.push(("Installed".into(), installed));
        let playable = members.iter().filter(|members| members.iter().any(|i| self.playable(&self.games[*i]))).count();
        list.push(("Playable".into(), playable));
        use crate::platform::Platform;
        self.consoles = [Platform::Ps5, Platform::Ps4, Platform::Pc].into_iter()
            .filter(|p| self.games.iter().any(|g| g.g.platform == *p)).collect();
        self.mixed_consoles = self.consoles.len() > 1;
        if !self.mixed_consoles {
            self.consoles.clear();
            self.platform_filter = None;
        } else {
            for p in self.consoles.clone() {
                let n = members.iter().filter(|m| m.iter().any(|i| self.games[*i].g.platform == p)).count();
                list.push((format!("{} games only", p.label()), n));
            }
        }
        self.status_count = list.len();
        list.push(("All genres".into(), members.len()));
        let mut rest: Vec<(&str, usize)> = counts.into_iter().collect();
        rest.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        list.extend(rest.into_iter().map(|(n, c)| (n.to_string(), c)));
        if !list.iter().any(|(n, _)| *n == self.genre) {
            self.genre = "All".into();
        }
        self.genre_list = list;
    }

    /// Every game's match for the search (search.rs); before one, every game matches. The
    /// Library keeps the last in `hits`.
    pub fn search_hits(&self) -> crate::search::Hits {
        crate::search::run(&crate::search::Query::new(&self.query), self.games.iter().map(|g| &g.search))
    }

    pub fn searching(&self) -> bool {
        !crate::search::Query::new(&self.query).is_empty()
    }

    pub fn apply_filter(&mut self) {
        self.wish_refresh();
        // The wishlist is a list of its own, whatever Browse searches and filters.
        if self.store_tab == crate::wishlist::TAB {
            self.filtered = self.wishes.clone();
            self.search_note.clear();
            return;
        }
        let query = crate::search::Query::new(&self.query);
        let hits = self.search_hits();
        let genre = self.genre.as_str();
        let matches = |i: usize| {
                let g = &self.games[i];
                (genre == "All" || g.buckets.contains(&genre))
                    && self.matches_status(i)
                    && hits.scores[i].is_some()
            };
        // Each card shows its best release among those the filters let through (versions.rs).
        let rank = |i: usize| self.release_rank(i);
        // Before a search, only games with a picture or yours; a search finds every game.
        let shown = if query.is_empty() { self.browsable() } else { vec![true; self.groups.members.len()] };
        // How well each game shown matches: its best release.
        let mut matched = HashMap::new();
        let mut list: Vec<usize> = self.groups.members.iter().zip(shown).filter(|(_, shown)| *shown).filter_map(|(members, _)| {
            let shown = members.iter().copied().filter(|i| matches(*i)).max_by_key(|i| rank(*i))?;
            matched.insert(shown, members.iter().filter(|i| matches(**i)).filter_map(|i| hits.scores[*i]).max().unwrap_or(0));
            Some(shown)
        }).collect();
        let gs = &self.games;
        let score = |i: usize| gs[i].info.as_ref().and_then(|x| x.rating.as_ref()).map(|r| (r.score, r.total)).unwrap_or((-1.0, 0));
        match self.sort {
            // By the name the card shows (a game on several platforms: its plainest name).
            1 => list.sort_by_cached_key(|i| self.game_title(*i).to_lowercase()),
            2 => list.sort_by(|a, b| gs[*b].rel_day.cmp(&gs[*a].rel_day)),
            3 => list.sort_by(|a, b| score(*b).partial_cmp(&score(*a)).unwrap_or(std::cmp::Ordering::Equal)),
            4 => list.sort_by(|a, b| gs[*b].g.size_gb.unwrap_or(-1.0).partial_cmp(&gs[*a].g.size_gb.unwrap_or(-1.0)).unwrap_or(std::cmp::Ordering::Equal)),
            5 => list.sort_by(|a, b| gs[*a].g.size_gb.unwrap_or(1e9).partial_cmp(&gs[*b].g.size_gb.unwrap_or(1e9)).unwrap_or(std::cmp::Ordering::Equal)),
            6 => {
                // Linux results best first, then results from other OSes, untested last; ties: the
                // most shared first (quickest to download), then by name.
                let rank = |i: usize| self.game_compat(&gs[i]).map(|e| e.status as u8 + if e.on_linux { 0 } else { 4 }).unwrap_or(9);
                list.sort_by_cached_key(|i| (rank(*i), std::cmp::Reverse(gs[*i].g.seeders), self.game_title(*i).to_lowercase()))
            }
            7 => {
                // Most people sharing first (unknown counts last); ties: better compatibility, then name.
                let rank = |i: usize| self.game_compat(&gs[i]).map(|e| e.status as u8 + if e.on_linux { 0 } else { 4 }).unwrap_or(9);
                list.sort_by_cached_key(|i| (std::cmp::Reverse(gs[*i].g.seeders), rank(*i), self.game_title(*i).to_lowercase()))
            }
            _ => {
                let newest = |i: usize| self.groups.releases(i).iter().map(|index| gs[*index].g.id).max().unwrap_or(gs[i].g.id);
                list.sort_by(|a, b| newest(*b).cmp(&newest(*a)));
            }
        }
        // A search shows the best matches first; the chosen sort orders equal matches.
        if !query.is_empty() {
            list.sort_by_key(|i| std::cmp::Reverse(matched.get(i).copied().unwrap_or(0)));
        }
        self.search_note = match list.first() {
            Some(&top) if hits.near => tr!("Showing results for “{}”", query.corrected(&self.games[top].search)),
            _ => String::new(),
        };
        self.filtered = list;
        self.hits = hits;
    }

    // ------------------------------------------------------------------ background jobs

    /// Downloads that failed because the network wasn't up yet (on SwarmPlayOS the launcher
    /// starts with the PC, often before the network) are retried as soon as it is, instead of
    /// waiting hours for the next scheduled check.
    pub fn net_watch_start(&mut self) {
        self.net_watch.start(slint::TimerMode::Repeated, Duration::from_secs(20), || {
            with_app(|app| {
                if !app.net_retry.due(crate::util::now_secs(), app.net_down) || app.net_checking {
                    return;
                }
                app.net_checking = true;
                std::thread::spawn(|| {
                    let up = crate::util::network_up();
                    post(move |app| {
                        app.net_checking = false;
                        if !up {
                            app.net_retry.offline();
                        } else if app.net_down {
                            app.net_down = false;
                            app.net_retry.retrying(crate::util::now_secs());
                            app.network_back();
                        }
                    });
                });
            })
        });
    }

    fn network_back(&mut self) {
        crate::log!("network is up: retrying the downloads that failed");
        // Covers that failed offline load again when the catalog reload below redraws the Library.
        self.images.clear_failures();
        let (auto, missing) = { let c = self.cfg.lock().unwrap(); (c.kyty_auto_update, !c.emulator_ok()) };
        if auto && missing {
            // Back on the welcome screen's list, if it's still up.
            if self.boot.active && self.boot.kyty_needed {
                self.boot.waiting_kyty = true;
                self.boot.f_kyty = 0.0;
                self.boot_render();
            }
            self.kyty.force_install = true;
        }
        self.kyty_check(false);
        self.shad_tick();
        self.start_sync(false);
    }

    /// What's open or focused, by topic ID, so a catalog reload can find it again.
    pub fn catalog_anchor(&self) -> CatalogAnchor {
        let id = |t: Option<Target>| t.map(|t| (t.game.and_then(|g| self.games.get(g)).map(|g| g.g.id), t.local));
        // The Library card in focus: now, or saved under an overlay to return to.
        let grid = if self.view == 1 && self.zone == Z_GRID && self.overlay == Overlay::None { Some(self.idx) }
            else { self.stack.iter().find(|(_, zone, _)| *zone == Z_GRID).map(|(_, _, idx)| *idx) };
        CatalogAnchor {
            hub: id(self.hub),
            menu: id(self.menu_target),
            grid: grid.and_then(|i| self.filtered.get(i as usize)).and_then(|g| self.games.get(*g)).map(|g| g.g.id),
            grid_index: grid,
        }
    }

    /// After a reload: point the Hub and the Options menu at the same games again, or close them
    /// if their game is gone (and isn't installed).
    fn restore_targets(&mut self, anchor: &CatalogAnchor) {
        let find = |app: &App, t: Option<(Option<i64>, Option<usize>)>| t.map(|(id, local)| Target {
            game: id.and_then(|id| app.games.iter().position(|g| g.g.id == id)),
            local: local.filter(|l| *l < app.locals.len()),
        });
        self.hub = find(self, anchor.hub);
        self.menu_target = find(self, anchor.menu);
        let gone = |t: Option<Target>| t.is_some_and(|t| t.game.is_none() && t.local.is_none());
        if gone(self.hub) || gone(self.menu_target) {
            self.hub = None;
            self.menu_target = None;
            while self.overlay != Overlay::None && self.overlay != Overlay::Settings && self.overlay != Overlay::Downloads {
                self.back();
            }
            // Settings and Downloads stay open, but a Hub or menu waiting under them would come
            // back pointing at nothing (a Download button that does nothing): drop them, so Back
            // returns to what was under them.
            self.stack.retain(|(overlay, _, _)| !matches!(overlay, Overlay::Hub | Overlay::Menu));
        }
    }

    /// After the list changed behind the Library (a reload; the PC's specs, the compatibility
    /// list or a result arriving re-pick cards' releases and re-sort them), called after it's
    /// drawn again: the same Library card focused,
    /// or the nearest one if it's gone. Also the card saved under an open card, so Back comes
    /// to it, in view either way; and the backdrop follows when the card shows another release.
    pub fn keep_grid_focus(&mut self, anchor: &CatalogAnchor) {
        let Some(old) = anchor.grid_index else { return };
        if self.filtered.is_empty() {
            // Nothing to focus: the filters, as push_grid does with an empty Library.
            if let Some(saved) = self.stack.iter_mut().find(|(_, zone, _)| *zone == Z_GRID) {
                (saved.1, saved.2) = (Z_SEARCH, 0);
            }
            return;
        }
        let found = anchor.grid.and_then(|id| self.filtered.iter().position(|g| self.games[*g].g.id == id)
            .or_else(|| self.filtered.iter().position(|g| self.groups.releases(*g).iter().any(|m| self.games[*m].g.id == id))));
        let pos = found.unwrap_or_else(|| (old.max(0) as usize).min(self.filtered.len().saturating_sub(1)));
        // The scroll belongs to the old list: the card in view, and the list not scrolled past
        // its end; unchanged when both hold already (a refresh doesn't move the grid under you).
        let y = self.grid_scroll_to_show(pos);
        if (y - self.grid_scroll).abs() > 0.5 {
            self.set_grid_scroll(y, 0);
        }
        if self.view == 1 && self.zone == Z_GRID && self.overlay == Overlay::None {
            self.set_focus(Z_GRID, pos as i32);
            // Another release on its card, or another game where it was: the backdrop follows.
            if anchor.grid.is_some() && self.filtered.get(pos).is_some_and(|&g| Some(self.games[g].g.id) != anchor.grid) {
                self.focus_card_changed();
            }
        } else if let Some(saved) = self.stack.iter_mut().find(|(_, zone, _)| *zone == Z_GRID) {
            saved.2 = pos as i32;
        }
    }

    /// Fetch the published catalog and reload. `by_hand` (Settings) always reports back; the
    /// automatic checks only speak up when there are new releases.
    /// Sync when a newer catalog is published (a small check; see catalog::published_changed).
    pub fn check_published(&mut self) {
        if self.syncing {
            return;
        }
        std::thread::spawn(|| {
            match catalog::published_changed() {
                Ok(true) => post(|app| app.start_sync(false)),
                Ok(false) => {}
                Err(error) => crate::log!("Published catalog not checked: {error}"),
            }
        });
    }

    pub fn start_sync(&mut self, by_hand: bool) {
        if self.syncing {
            return;
        }
        self.syncing = true;
        let known: HashSet<i64> = self.games.iter().map(|g| g.g.id).collect();
        self.set_status(&tr!("Checking for new releases…"), true);
        std::thread::spawn(move || {
            let res = catalog::sync(&|p| post(move |app| app.set_status(&p, true)));
            post(move |app| {
                app.syncing = false;
                match res {
                    Ok((file, offline)) => {
                        if offline {
                            app.net_down = true;
                        }
                        let first = known.is_empty();
                        let new = file.games.iter().filter(|g| !known.contains(&g.id)).count();
                        app.catalog_updated = file.updated;
                        // Games are held by position; a reload adds and removes some, so what's
                        // open or focused is found again by topic ID.
                        let anchor = app.catalog_anchor();
                        app.set_catalog(file.games);
                        app.restore_targets(&anchor);
                        app.push_all();
                        app.keep_grid_focus(&anchor);
                        // Asked for in Settings: the answer shows on that row.
                        if !first && by_hand {
                            let what = if new > 0 { tr!("{n} new release" | "{n} new releases" % new) } else { tr!("No new releases") };
                            let (games, releases) = (app.library_total, app.games.len());
                            let games = tr!("{n} game" | "{n} games" % games);
                            let releases = tr!("{n} release" | "{n} releases" % releases);
                            app.note_setting(crate::settings::SId::Refresh, &format!("{what} · {games} · {releases}"), 1);
                        }
                        app.set_status("", false);
                        app.boot_catalog_done();
                        app.start_enrich();
                    }
                    Err(e) => {
                        app.set_status("", false);
                        // At start the welcome screen says so; asked for, the Settings row.
                        if by_hand {
                            app.note_setting(crate::settings::SId::Refresh, &tr!("Couldn't refresh it: {e}", e), 2);
                        }
                        if app.boot.active {
                            // Offline: don't hold the welcome screen for the catalog or artwork.
                            app.boot.waiting_art = false;
                            app.boot.cat_failed = true;
                            app.boot.text_main = tr!("Catalog reload failed · keeping the offline snapshot");
                            app.boot_catalog_done();
                        }
                        app.start_enrich();
                    }
                }
            });
        });
    }

    pub fn start_enrich(&mut self) {
        if self.enriching {
            return;
        }
        let titles: Vec<(String, &'static str)> = self
            .games
            .iter()
            .flat_map(|g| {
                let region = psn::region_from_label(&g.g.region);
                std::iter::once(&g.g.title_id).chain(g.g.title_ids.iter()).map(move |id| (id.clone(), region))
            })
            .chain(self.locals.iter().map(|l| (l.l.title_id.clone(), psn::region_from_content_id(&l.l.content_id))))
            .collect();
        let store = self.art.clone();
        self.enriching = true;
        std::thread::spawn(move || {
            let last = Mutex::new(std::time::Instant::now() - Duration::from_secs(1));
            // Games Sony has no art for get Steam's from the catalog (the daily update looks it up).
            let changed = psn::enrich(&store, titles, &|p| {
                let mut l = last.lock().unwrap();
                if l.elapsed() > Duration::from_millis(120) {
                    *l = std::time::Instant::now();
                    post(move |app| app.set_status(&p, true));
                }
            });
            post(move |app| {
                app.enriching = false;
                app.set_status("", false);
                if changed {
                    app.images.clear_failures();
                    if app.view == 1 && !app.boot.active {
                        app.art_pending = true;
                    } else {
                        app.apply_art();
                    }
                }
                app.boot_art_done();
            });
        });
    }

    /// Take in the artwork and names that arrived: they can regroup releases into fewer cards, so
    /// whatever is open or focused is found again by topic ID.
    pub fn apply_art(&mut self) {
        let anchor = self.catalog_anchor();
        let games: Vec<Game> = self.games.iter().map(|g| g.g.clone()).collect();
        self.set_catalog(games);
        self.restore_targets(&anchor);
        if !self.boot.active {
            self.push_all();
            self.keep_grid_focus(&anchor);
        }
    }

    /// Download every Library cover into the disk cache (skips cached ones instantly).
    /// Download artwork before it's needed, in two stages:
    /// 1. what the first screens show — the Home row's tiles, backgrounds and logos, and every
    ///    Library cover (the welcome screen waits for this);
    /// 2. every other game's Game Hub background and logo, newest first, in the background.
    /// Sony's image server takes ~1 s per image, so anything fetched on demand is visibly slow.
    pub fn warm_covers(&mut self) {
        if self.warming {
            return;
        }
        let url = |r: Option<crate::present::ImgReq>| match r.map(|r| r.src) {
            Some(images::Src::Url(u)) => Some(u),
            _ => None,
        };
        let mut first: Vec<String> = Vec::new();
        for i in 0..self.row.len() {
            first.extend(url(self.tile_req(self.row[i])));
            first.extend(url(self.hero_bg_url(i)));
            if self.row[i].is_game() {
                let info = self.target_info(self.row_target(i));
                first.extend(url(info.as_ref().and_then(|x| crate::present::req_url(&x.logo, 960, 0.0))));
            }
        }
        // The square art the Store shows; the Game Hub's stand-in cover (`cover_req`) is asked for there.
        first.extend((0..self.games.len()).filter_map(|gi| url(self.square_req(gi, self.card_w))));
        let mut rest: Vec<String> = Vec::new();
        // Screenshots of the games on the Home row (the ones most likely to be opened).
        for i in 0..self.row.len() {
            if self.row[i].is_game() {
                if let Some(info) = self.target_info(self.row_target(i)) {
                    rest.extend(info.shots.iter().take(8).filter_map(|u| url(crate::present::req_url(u, 480, 0.0))));
                }
            }
        }
        let mut order: Vec<usize> = (0..self.games.len()).collect();
        order.sort_by(|a, b| self.games[*b].g.date.cmp(&self.games[*a].g.date));
        for gi in order {
            let t = Target { game: Some(gi), local: self.games[gi].local };
            rest.extend(url(self.target_bg_url(t)));
            let info = self.games[gi].info.as_ref();
            rest.extend(url(info.and_then(|x| crate::present::req_url(&x.logo, 960, 0.0))));
        }
        let seen: std::collections::HashSet<String> = first.iter().cloned().collect();
        rest.retain(|u| !seen.contains(u));
        self.warming = true;
        std::thread::spawn(move || {
            let throttle = |f: &dyn Fn(usize, usize), done: usize, total: usize, last: &Mutex<std::time::Instant>| {
                let mut l = last.lock().unwrap();
                if l.elapsed() > Duration::from_millis(150) || done == total {
                    *l = std::time::Instant::now();
                    f(done, total);
                }
            };
            let last = Mutex::new(std::time::Instant::now() - Duration::from_secs(1));
            images::warm(first, 24, &|done, total| {
                throttle(&|d, t| post(move |app| app.boot_covers(d, t)), done, total, &last)
            });
            post(|app| app.boot_covers_done());
            // Stage 2: quietly, with fewer connections so on-demand images still get through.
            let last = Mutex::new(std::time::Instant::now() - Duration::from_secs(1));
            images::warm(rest, 10, &|done, total| {
                throttle(&|d, t| post(move |app| {
                    if !app.boot.active && !app.syncing && !app.enriching && !app.kyty.busy && !app.upd.busy {
                        // Raw progress: words::status says it in the interface's language.
                        app.set_status(&format!("Downloading game art {d}/{t}"), true);
                    }
                }), done, total, &last)
            });
            post(|app| {
                app.warming = false;
                if app.status.starts_with("Downloading game art") {
                    app.set_status("", false);
                }
            });
        });
    }

    // ------------------------------------------------------------------ KytyPS5 compatibility

    /// Which console a game is for: the installed copy's, else its catalog title ID / tag.
    pub fn target_platform(&self, t: Target) -> crate::platform::Platform {
        if let Some(l) = t.local {
            return self.locals[l].l.platform;
        }
        t.game.map(|g| self.games[g].g.platform).unwrap_or_default()
    }

    /// A PC game that runs through Proton or Wine: a Wine-packed release, or an installed .exe.
    pub fn pc_windows(&self, t: Target) -> bool {
        let installed = t.local.and_then(|l| self.locals[l].l.pc.as_ref()).is_some_and(|m| m.kind == crate::pcgame::Kind::Windows);
        installed || t.game.is_some_and(|g| self.games[g].g.wine)
    }

    fn local_platform(&self, game_id: &str) -> crate::platform::Platform {
        self.locals.iter().find(|l| l.l.id == game_id).map(|l| l.l.platform).unwrap_or_default()
    }

    pub fn game_compat(&self, g: &GameV) -> Option<&crate::compat::Entry> {
        (!g.g.title_id.is_empty()).then(|| self.compat.get(&g.g.title_id)).flatten()
    }

    pub fn target_compat(&self, t: Target) -> Option<&crate::compat::Entry> {
        let tid = t.local.map(|l| self.locals[l].l.title_id.clone()).filter(|s| !s.is_empty())
            .or_else(|| t.game.map(|g| self.games[g].g.title_id.clone()))?;
        self.compat.get(&tid.to_uppercase())
    }

    /// Will it play here, from the emulator's results and this PC's verdict. `None` for PC
    /// games, which have no emulator list (their Hub shows ProtonDB or "Native game").
    pub fn outlook(&self, t: Target) -> Option<crate::compat::Outlook> {
        let platform = self.target_platform(t);
        (platform != crate::platform::Platform::Pc)
            .then(|| crate::compat::Outlook::of(self.target_compat(t), self.pc_verdict(platform)))
    }

    /// How many releases of the game there are for release `index`'s platform (`release_order`'s
    /// length, without sorting them).
    pub fn release_count(&self, index: usize) -> usize {
        self.platform_releases(index).count()
    }

    /// The game's releases for release `index`'s platform.
    pub(crate) fn platform_releases(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let platform = self.games[index].g.platform;
        self.groups.releases(index).iter().copied().filter(move |&i| self.games[i].g.platform == platform)
    }

    /// A game's releases for the same platform, oldest version first, so "Version 3 of 3" is
    /// the newest one. (Other platforms are the Game Hub's "Play it on" row.)
    pub fn release_order(&self, index: usize) -> Vec<usize> {
        let mut members: Vec<usize> = self.platform_releases(index).collect();
        // By version (of the kind most of the platform's releases have), then by when they were
        // uploaded: one key for every release, so the order is the same whichever is shown.
        let kind = crate::game_groups::main_kind(members.iter().filter_map(|&i| self.games[i].version.as_ref()));
        let key = |i: usize| (self.games[i].version.as_ref().filter(|v| Some(v.kind()) == kind), self.games[i].g.id);
        members.sort_by(|&a, &b| key(a).cmp(&key(b)));
        members
    }

    /// Refresh the community list in the background (at start and every 6 hours).
    pub fn compat_start(&mut self) {
        let (_, age) = crate::compat::load();
        if age > crate::compat::REFRESH || self.compat.is_empty() {
            self.compat_fetch();
        }
        let t = slint::Timer::default();
        t.start(slint::TimerMode::Repeated, Duration::from_secs(30 * 60), || {
            with_app(|app| {
                if util::now_secs() - app.compat_checked > crate::compat::REFRESH {
                    app.compat_fetch();
                }
            })
        });
        std::mem::forget(t);
    }

    /// "How far did it get?": saves your result on this PC. `after_play` adds "Not now".
    pub fn open_rating(&mut self, l: usize, after_play: bool) {
        if self.locals[l].l.title_id.is_empty() {
            let id = self.locals[l].l.id.clone();
            return self.note_game_brief(&id, &tr!("Can't rate this game: its folder has no title ID"), true);
        }
        let mk = |id: &'static str, label: &str, icon: &'static str| ActionDef { id, label: label.into(), icon, primary: false, danger: false, round: false };
        let mut items = vec![
            mk("rate_ingame", &tr!("In game: reaches gameplay"), "play"),
            mk("rate_menu", &tr!("Main menu, but not gameplay"), "grid"),
            mk("rate_logo", &tr!("Intro logos, then stops"), "film"),
            mk("rate_noboot", &tr!("Doesn't start"), "stop"),
        ];
        if after_play {
            items.push(mk("rate_skip", &tr!("Not now"), ""));
        }
        let name = self.locals[l].name.clone();
        self.menu_target = Some(Target { game: self.locals[l].cat, local: Some(l) });
        self.menu_actions = items;
        audio::play(Sound::Open);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        self.push_menu(&tr!("How far did {name} get?", name));
    }

    /// Save a rating (`None`: skipped) with the KytyPS5 build it was played on.
    fn rate(&mut self, l: usize, status: Option<crate::compat::Status>) {
        let (tid, name) = (self.locals[l].l.title_id.clone(), self.locals[l].name.clone());
        // The log that goes with this result: the saved crash log if the game just crashed,
        // otherwise a copy of its latest log (the next launch would overwrite the original).
        let log = match self.crash_logs.remove(&self.locals[l].l.id) {
            Some(saved) => Some(saved),
            None if status.is_some() => crate::results::save_log(&util::cache_dir().join("logs").join(format!("{tid}.log")), &tid, false),
            None => None,
        }.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let (emulator, platform) = (self.cfg.lock().unwrap().emulator_path(), self.locals[l].l.platform);
        std::thread::spawn(move || {
            let kyty = emulator_version(platform, &emulator);
            post(move |app| {
                let Some(status) = status else {
                    app.my_results.skip(&tid, &kyty);
                    app.my_results.save();
                    return;
                };
                app.my_results.rate(&tid, &name, status, &kyty, util::now_secs(), &log);
                app.my_results.save();
                app.compat = crate::compat::with_mine(std::mem::take(&mut app.compat), &app.my_results);
                app.build_genres();
                let anchor = app.catalog_anchor();
                app.apply_filter();
                app.push_all();
                app.keep_grid_focus(&anchor);
                if app.overlay == Overlay::Hub {
                    app.push_hub();
                }
                if let Some(l) = app.locals.iter().position(|g| g.l.title_id == tid) {
                    let id = app.locals[l].l.id.clone();
                    let emulator = crate::platform::Platform::of_title_id(&tid).unwrap_or_default().emulator();
                    let note = if cfg!(windows) {
                        tr!("Rated: {} on Windows · it goes to {emulator} when you share your ratings in Settings", status.label(), emulator)
                    } else {
                        tr!("Rated: {} on Linux · it goes to {emulator} when you share your ratings in Settings", status.label(), emulator)
                    };
                    app.note_game_brief(&id, &note, false);
                }
            });
        });
    }

    /// After a game closes, ask how far it got, unless it was rated or skipped on this build.
    fn ask_rating(&mut self, game_id: &str) {
        let Some(l) = self.locals.iter().position(|g| g.l.id == game_id) else { return };
        let tid = self.locals[l].l.title_id.clone();
        let (emulator, platform) = (self.cfg.lock().unwrap().emulator_path(), self.locals[l].l.platform);
        let id = game_id.to_string();
        std::thread::spawn(move || {
            let kyty = emulator_version(platform, &emulator);
            post(move |app| {
                let free = matches!(app.overlay, Overlay::None | Overlay::Hub) && app.live.is_empty() && !app.boot.active;
                if free && app.my_results.should_ask(&tid, &kyty) {
                    if let Some(l) = app.locals.iter().position(|g| g.l.id == id) {
                        app.open_rating(l, true);
                    }
                }
            });
        });
    }

    /// Open the pre-filled KytyPS5 report for every result not shared yet (up to a batch).
    pub fn share_results(&mut self) {
        let batch: Vec<(String, crate::results::MyResult)> = self.my_results.unshared().into_iter()
            .take(crate::results::BATCH).map(|(k, v)| (k.clone(), v.clone())).collect();
        if batch.is_empty() {
            return self.note_setting(crate::settings::SId::Share, &tr!("Nothing new to share: rate a game from its Options menu after playing it"), 0);
        }
        let now = util::now_secs();
        // The logs to attach, gathered in one folder named after each game, opened next to the forms.
        let folder = util::data_dir().join("share");
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::create_dir_all(&folder);
        let mut reports = Vec::new();
        for (tid, r) in &batch {
            let saved = Some(std::path::PathBuf::from(&r.log)).filter(|p| p.is_file()).unwrap_or_else(|| util::cache_dir().join("logs").join(format!("{tid}.log")));
            let log = std::fs::read(&saved).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            if !log.is_empty() {
                let name: String = r.name.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
                let _ = std::fs::write(folder.join(format!("{tid} {}.log", name.trim())), &log);
            }
            if let (Some(status), Some(saved)) = (r.status(), self.my_results.games.get_mut(tid)) {
                saved.shared = now;
                let game_version = self.locals.iter().find(|g| &g.l.title_id == tid).map(|g| g.l.version.clone()).unwrap_or_default();
                reports.push((r.name.clone(), tid.clone(), r.kyty.clone(), game_version, status, log));
            }
        }
        self.my_results.save();
        // Building the links reads system details: do it, and open the tabs, off the UI thread.
        std::thread::spawn(move || {
            for (i, (name, tid, kyty, game_version, status, log)) in reports.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(800));
                }
                open_url(&crate::compat::report_url_for(name, tid, kyty, game_version, *status, log));
            }
        });
        if std::fs::read_dir(&folder).is_ok_and(|mut d| d.next().is_some()) {
            open_url(&folder.to_string_lossy());
        }
        let n = batch.len();
        let left = self.my_results.unshared().len();
        let mut note = tr!("Opened {n} report in your browser: check it, drag in its log from the folder that opened (named after the game), and submit."
            | "Opened {n} reports in your browser: check each one, drag in its log from the folder that opened (named after the game), and submit." % n);
        if left > 0 {
            note.push(' ');
            note.push_str(&tr!("{n} more next time." | "{n} more next time." % left));
        }
        if batch.iter().any(|(tid, _)| crate::platform::Platform::of_title_id(tid) == Some(crate::platform::Platform::Ps4)) {
            note.push(' ');
            note.push_str(&tr!("shadPS4 only accepts reports for games dumped from a copy you own, unmodified."));
        }
        self.note_setting(crate::settings::SId::Share, &note, 1);
    }

    fn compat_fetch(&mut self) {
        self.compat_checked = util::now_secs();
        std::thread::spawn(|| {
            let res = crate::compat::fetch();
            post(move |app| match res {
                Ok(db) => {
                    let db = crate::compat::with_mine(db, &app.my_results);
                    let changed = db.len() != app.compat.len()
                        || db.iter().any(|(k, v)| app.compat.get(k).map(|o| o.status != v.status).unwrap_or(true));
                    app.compat = db;
                    if changed {
                        app.build_genres();
                        let anchor = app.catalog_anchor();
                        app.apply_filter();
                        if !app.boot.active {
                            app.push_all();
                            app.keep_grid_focus(&anchor);
                        }
                    }
                }
                Err(e) => crate::log!("compatibility list refresh failed: {e}"),
            });
        });
    }

    pub fn rescan_library(&mut self) {
        let cfg = self.cfg.lock().unwrap().clone();
        *self.library.lock().unwrap() = crate::away::library(&cfg);
        self.refresh_locals();
        self.push_all();
        self.repack_scan();
    }

    // ------------------------------------------------------------------ events

    pub fn on_image(&mut self, key: String, buf: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>) {
        self.images.insert(key.clone(), buf);
        self.refresh_images(&key);
    }

    pub fn on_sessions(&mut self) {
        let before: Vec<u32> = self.live.iter().map(|s| s.pid).collect();
        self.live = self.sessions.live();
        let after: Vec<u32> = self.live.iter().map(|s| s.pid).collect();
        let mut over = None;
        for e in self.sessions.take_ended() {
            // Its Gamescope couldn't start it: again, without Gamescope (it stays without for this
            // game until SwarmPlay starts again).
            if e.gamescope_failed {
                crate::log!("gamescope didn't start {}: playing it without Gamescope (log: {})", e.name, e.log.display());
                self.gs_skip.insert(e.game_id.clone());
                if let Some(l) = self.locals.iter().position(|l| l.l.id == e.game_id) {
                    self.toast(&tr!("Playing without Gamescope"), &tr!("Gamescope couldn't start {}", e.name), "alert", crate::toast::INFO);
                    self.launch(l);
                }
                continue;
            }
            over = Some(e.game_id.clone());
            let crashed = e.exit_code.filter(|c| *c != 0 && !e.stopped);
            // Exited cleanly but almost at once: most likely it couldn't start.
            let failed_to_start = crashed.is_none() && e.played < 5.0 && !e.stopped;
            if crashed.is_some() || failed_to_start {
                // Keep the log: the next launch of this game would overwrite it. It goes to KytyPS5
                // with this game's rating, so they can see what went wrong.
                let tid = self.locals.iter().find(|l| l.l.id == e.game_id).map(|l| l.l.title_id.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| e.game_id.clone());
                let saved = (!e.log.as_os_str().is_empty()).then(|| crate::results::save_log(&e.log, &tid, true)).flatten();
                if let Some(saved) = &saved {
                    self.crash_logs.insert(e.game_id.clone(), saved.clone());
                }
                let platform = self.local_platform(&e.game_id);
                let pc = platform == crate::platform::Platform::Pc;
                let emulator = platform.emulator();
                // On the game itself, so it doesn't need its name; one line in the Game Hub.
                let what = match crashed {
                    Some(code) => {
                        crate::log!("{} crashed (exit {code}), log: {}", e.name, e.log.display());
                        let log = e.log.to_string_lossy().into_owned();
                        self.notify(crate::toast::Cat::Games, crate::toast::FAILED, "alert", &tr!("{} closed", e.name), &tr!("It exited with code {code} · open its log", code),
                            if log.is_empty() { crate::toast::Action::None } else { crate::toast::Action::File(log) }, &format!("crash:{}", e.game_id), true);
                        audio::play(Sound::Error);
                        if pc { tr!("Stopped unexpectedly · the game exited with code {code}", code) }
                        else { tr!("Stopped unexpectedly · {emulator} exited with code {code}", emulator, code) }
                    }
                    None if pc => tr!("Closed right after starting · it may need something this PC doesn't have (Wine, a library)"),
                    None => tr!("Closed right after starting · {emulator} may not support it yet", emulator),
                };
                let more = if saved.is_some() && !pc { format!(" · {}", tr!("log in Options")) } else { String::new() };
                self.note_game(&e.game_id, &format!("{what}{more}"), true);
            } else {
                // Closed normally: "Closing…" goes (Home shows when it was last played).
                self.game_notes.remove(&e.game_id);
            }
            // Ratings go to the emulators' community lists: not for PC games.
            if self.local_platform(&e.game_id) != crate::platform::Platform::Pc {
                self.ask_rating(&e.game_id);
            }
        }
        if before != after {
            // Play ⇄ Resume/Stop changes the buttons; keep focus on the first one.
            if self.zone == Z_ACTIONS || self.zone == Z_HUB {
                self.set_focus(self.zone, 0);
            }
            if self.zone == Z_TOP && self.live.is_empty() && self.idx < 2 {
                let first = self.top_items()[0];
                self.set_focus(Z_TOP, first);
            }
            self.build_row();
            self.push_row();
            self.push_hero();
            if self.overlay == Overlay::Hub {
                self.push_hub();
            }
            // The last game ended: Home on its tile, if it was what was on screen (src/flow.rs).
            if self.live.is_empty() { self.untuck(); }
            if let Some(id) = over.filter(|_| self.live.is_empty()) { self.game_over(&id); }
            self.stop_ask_check();
            if self.overlay == Overlay::ControlCenter { self.cc_push(); }
            // A game ended: its hours on your page.
            self.profile_page_push();
            self.tick();
            if self.live.is_empty() {
                self.kyty_games_closed();
                self.shad_games_closed();
                // The window was closed while playing: back on screen as the game ends, as
                // "Return to SwarmPlay when a game closes" says (not when the PC is going off).
                let back = self.cfg.lock().unwrap().return_on_exit;
                if back && self.hidden && !self.power.busy {
                    self.show_window(false);
                }
            }
        }
    }

    pub fn tick(&mut self) {
        self.flow_tick();
        self.settle_chosen_dirs();
        self.remote_tick();
        self.settle_pending_uninstall();
        self.storage_watch();
        self.games_tick();
        self.lib_tick();
        // The Store's carousel turns only where it's seen.
        if !self.hidden { self.discover_tick(); }
        self.tray_push();
        self.record_check();
        self.gs_tick();
        if self.recording.is_some() && self.ov_open { self.ov_push(); }
        self.energy_tick();
        self.push_installs();
        self.auto_install();
        self.push_downloads();
        self.push_ring();
        if self.overlay == Overlay::Settings && self.edit_index < 0 && self.vpn_seen != crate::settings::vpn_signature() {
            self.refresh_settings();
        }
        if self.overlay == Overlay::Settings { self.refresh_settings_notes(); }
        if self.overlay == Overlay::Settings {
            self.sys_poll();
            self.sound_poll();
        }
        let tm = util::local_time();
        let (h, m) = (tm.tm_hour, tm.tm_min);
        let clock = crate::i18n::clock(h as u32, m as u32);
        let ui = self.ui();
        ui.st().set_settings_dot(self.updates_need_you());
        self.push_update();
        if clock != self.clock {
            ui.st().set_clock(clock.clone().into());
            self.clock = clock;
        }
        self.battery_tick();
        self.pad_tick();
        self.music_update();
        self.welcome_tick();
        self.notes_tick();
        self.notify_watch();
        self.cc_tick();
        // The panel over the game: its clock, play time and downloads as they go.
        // (The game over with the panel open: it goes too, there's nothing under it.)
        if self.ov_open && self.ov_game.is_some() && self.live.is_empty() { self.ov_close(false); }
        if self.ov_open { self.ov_push(); }
        let running = match self.live.first() {
            Some(s) => crate::RunningData { active: true, name: self.session_name(s).into(), time: util::fmt_clock(util::now_secs() - s.since).into(), note: if util::now_secs() - self.running_note.1 < 8.0 { self.running_note.0.clone().into() } else { Default::default() } },
            None => { self.running_note.0.clear(); crate::RunningData::default() }
        };
        if running.active || ui.st().get_running().active {
            ui.st().set_running(running);
            // The kicker / row label show the live session time too.
            if self.view == 0 && self.overlay == Overlay::None && self.current_session().is_some() {
                self.push_row_text();
                self.push_hero_kicker();
            }
        }
    }

    /// A controller is what's being used: its buttons in the hints.
    fn pad_in_hand(&mut self) {
        if self.pad_hints { return; }
        self.pad_hints = true;
        self.ui().st().set_pad_hints(true);
        // Settings names keyboard shortcuts only to keyboard players.
        if self.overlay == Overlay::Settings { self.refresh_settings(); }
    }

    pub fn on_pad(&mut self, p: Pad) {
        // Hidden in the background: only the PS button, which brings SwarmPlay up; a game it
        // started keeps its own (src/background.rs).
        if self.hidden && !self.ov_open {
            match crate::background::hidden_pad(p, !self.live.is_empty()) {
                crate::background::Hidden::Show => return self.show_window(true),
                crate::background::Hidden::Ignore => return,
                crate::background::Hidden::AsInGame => {}
            }
        }
        // PS and Share are SwarmPlay's wherever they're pressed, and the panel over a game takes them
        // all: from then on the hints are a controller's.
        if self.ov_open || matches!(p, Pad::Ps | Pad::PsHold | Pad::Share | Pad::ShareHold | Pad::ShareDouble) { self.pad_in_hand(); }
        // PS: in a game, the overlay over it (src/overlay_ui.rs); else the Control Center. Held:
        // Home. Share: in a game the Create menu, held a screenshot; else the Media gallery.
        match p {
            Pad::Ps => return self.ov_ps(false),
            Pad::PsHold => return self.hold_home(),
            Pad::Share if self.ov_open || self.in_game() => return self.ov_create(),
            Pad::ShareHold if self.ov_open || self.in_game() => return self.ov_capture(),
            // Twice, as a console's: the last minutes of play, saved.
            Pad::ShareDouble if self.ov_open || self.in_game() => return self.ov_save_recent(),
            Pad::Share | Pad::ShareDouble if self.overlay == Overlay::None || self.overlay == Overlay::ControlCenter => return self.open_media(),
            _ => {}
        }
        // The panel over the game has the controller.
        if self.ov_open {
            let a = match p {
                Pad::Up => Act::Up, Pad::Down => Act::Down, Pad::Left => Act::Left, Pad::Right => Act::Right,
                Pad::Confirm => Act::Confirm, Pad::Back => Act::Back, Pad::Square => Act::Trailer, _ => return,
            };
            return self.ov_act(a);
        }
        if !self.window_focused() {
            return;
        }
        self.pad_in_hand();
        let act = match p {
            Pad::Up => Act::Up,
            Pad::Down => Act::Down,
            Pad::Left => Act::Left,
            Pad::Right => Act::Right,
            Pad::Confirm => Act::Confirm,
            Pad::Back => Act::Back,
            Pad::Square => Act::Trailer,
            Pad::Triangle => Act::Search,
            Pad::Options => Act::Options,
            Pad::L1 => Act::TabPrev,
            Pad::R1 => Act::TabNext,
            Pad::L2 => Act::PageUp,
            Pad::R2 => Act::PageDown,
            Pad::Ps | Pad::PsHold | Pad::PsDouble | Pad::Share | Pad::ShareHold | Pad::ShareDouble => return,
        };
        if self.search_editing || self.edit_index >= 0 {
            // Controller input ends text editing.
            if self.search_editing {
                self.stop_search_edit();
            } else {
                self.finish_edit(None);
            }
            if act == Act::Back {
                return;
            }
        }
        if self.overlay == Overlay::Downloads && self.ui().st().get_download_editing() {
            self.ui().invoke_focus_root();
            if act == Act::Confirm { return; }
        }
        if self.overlay == Overlay::Setup && self.ui().st().get_setup_editing() {
            self.setup_edit_done();
            if act == Act::Confirm || act == Act::Back { return; }
        }
        self.act(act);
    }

    pub fn on_key(&mut self, text: &str, ctrl: bool, alt: bool, repeat: bool) -> bool {
        // Hidden in the background: keys are the desktop's.
        if self.hidden { return false; }
        self.held_on(repeat);
        if self.pad_hints && crate::pad_kind::forced().is_none() {
            self.pad_hints = false;
            self.ui().st().set_pad_hints(false);
            if self.overlay == Overlay::Settings { self.refresh_settings(); }
        }
        let k = |key: Key| SharedString::from(key) == text;
        let dir = if k(Key::UpArrow) {
            Some(Act::Up)
        } else if k(Key::DownArrow) {
            Some(Act::Down)
        } else if k(Key::LeftArrow) {
            Some(Act::Left)
        } else if k(Key::RightArrow) {
            Some(Act::Right)
        } else {
            None
        };

        // (A page on its way out types nothing: the press is `act`'s, for what's under it.)
        let typing = !self.leaving();
        if typing && self.overlay == Overlay::WifiJoin {
            return self.wifi_join_key(text, ctrl, alt);
        }
        if typing && self.overlay == Overlay::SearchKeys {
            return self.search_keys_key(text, ctrl, alt);
        }
        // A real keyboard on the setup's name page just types.
        if self.overlay == Overlay::Onboard && !ctrl && !alt && self.onboard_key(text) {
            return true;
        }
        if typing && self.overlay == Overlay::Remote && !ctrl && !alt && self.remote_key(text) {
            return true;
        }
        // Text editing: the TextInput handles typing; we get what it doesn't use.
        if self.overlay == Overlay::Downloads && self.ui().st().get_download_consent()
            && !self.ui().st().get_download_editing() && !ctrl && !alt && k(Key::Tab) {
            self.ui().st().set_download_focus_path(true);
            return true;
        }
        // Typing a folder on the Download & install panel: Enter and Esc finish it.
        if self.overlay == Overlay::Setup && self.ui().st().get_setup_editing() {
            if k(Key::Escape) {
                self.setup_edit_done();
                return true;
            }
            return false;
        }
        if self.overlay == Overlay::Downloads && self.ui().st().get_download_consent() && self.ui().st().get_download_editing() {
            if k(Key::Escape) {
                self.act_downloads(Act::Back);
                return true;
            }
            return false;
        }
        // The Control Center and Downloads open over the search too.
        if self.search_editing && (k(Key::F1) || ctrl && text == "d") { self.stop_search_edit(); }
        if self.search_editing {
            if k(Key::Escape) {
                self.stop_search_edit();
                return true;
            }
            if let Some(d) = dir {
                // Down from the empty field: the recent searches under it.
                let recents = d == Act::Down && self.recents_shown > 0;
                self.stop_search_edit();
                if recents { self.move_focus(Z_SEARCH, crate::search_keys::RECENT_IDX); } else { self.act(d); }
                return true;
            }
            return false;
        }
        if self.edit_index >= 0 {
            if k(Key::Escape) {
                self.finish_edit(None);
                return true;
            }
            if matches!(dir, Some(Act::Up | Act::Down)) {
                let cur = self.ui().st().get_edit_text().to_string();
                self.finish_edit(Some(cur));
                self.act(dir.unwrap());
                return true;
            }
            return false;
        }
        if is_quit_key(text, ctrl) {
            // Not on SwarmPlayOS (see `quit`): there a Ctrl held a moment too long while typing
            // "w" would leave a black TV. Ctrl+W closes the window as its close button does (into
            // the background while Keep running when closed is on); Ctrl+Q quits.
            if text.eq_ignore_ascii_case("w") { self.close_window_key(); } else { quit(&format!("Ctrl+{} pressed", text.to_uppercase())); }
            return true;
        }
        if ctrl && text == "d" && !self.boot.active && !self.in_setup() {
            self.open_downloads(None);
            return true;
        }
        // F1, as Guide: tapped, the Control Center (as it's let go); held, Home.
        if k(Key::F1) {
            if !repeat { self.f1_down(); }
            return true;
        }
        if ctrl || alt {
            return false;
        }
        if let Some(d) = dir {
            self.act(d);
            return true;
        }
        let act = if text == "\n" || text == "\r" || k(Key::Return) || text == " " {
            if repeat {
                return true;
            }
            Act::Confirm
        } else if k(Key::Escape) || k(Key::Backspace) {
            Act::Back
        } else if k(Key::PageUp) {
            Act::PageUp
        } else if k(Key::PageDown) {
            Act::PageDown
        } else if k(Key::Home) {
            Act::First
        } else if k(Key::End) {
            Act::Last
        } else if k(Key::Menu) || text == "o" || text == "O" {
            Act::Options
        } else if text == "t" || text == "T" {
            Act::Trailer
        } else if text == "/" {
            Act::Search
        } else if matches!(self.overlay, Overlay::Downloads | Overlay::GameLibrary | Overlay::Media | Overlay::Profile) && (text == "q" || text == "Q") {
            Act::TabPrev
        } else if matches!(self.overlay, Overlay::Downloads | Overlay::GameLibrary | Overlay::Media | Overlay::Profile) && (text == "e" || text == "E") {
            Act::TabNext
        } else if (text == "s" || text == "S") && self.overlay == Overlay::None && self.view == 0 {
            Act::Settings
        } else if k(Key::Tab) {
            Act::TabNext
        } else if self.overlay == Overlay::None && self.view == 1 && text.chars().count() == 1 && text.chars().all(|c| c.is_alphanumeric()) {
            // Type-to-search in the library. The letter goes after what's there, and typing carries
            // on after it: focusing the field selects everything, so the cursor moves to the end
            // (otherwise "wolverine" came out as "olverinew").
            let q = format!("{}{}", self.query, text);
            self.ui().st().set_query(q.clone().into());
            self.on_search(q);
            self.start_search_edit();
            self.ui().invoke_search_cursor_to_end();
            return true;
        } else if (text == "f" || text == "s") && self.overlay == Overlay::None {
            Act::Search
        } else {
            return false;
        };
        self.act(act);
        true
    }

    /// The mouse moved onto something: where the controller's highlight follows it.
    pub fn on_hover(&mut self, zone: i32, idx: i32) {
        if zone == Z_OS_INSTALL && self.overlay == Overlay::OsInstall {
            self.hover_os_install(idx);
        }
        if zone == Z_ONBOARD && self.overlay == Overlay::Onboard {
            self.hover_onboard(idx);
        }
        if zone == Z_AVATAR && self.overlay == Overlay::Avatar && idx >= 0 && idx != self.idx {
            self.move_focus(Z_AVATAR, idx);
        }
    }

    pub fn on_click(&mut self, zone: i32, mut idx: i32) {
        if self.intro.covering() {
            return self.intro_skip();
        }
        if self.boot.active && !self.in_setup() {
            if !self.boot.first && !self.boot.pressed {
                return self.boot_press(true);
            }
            if !self.boot.first {
                return if zone == Z_PROFILES { self.click_boot_profile(idx) } else {};
            }
            return self.boot_confirm();
        }
        // On a page that's going, or on the art of a game: not on what's under it.
        if self.leaving() || self.uncover_pressed() { return; }
        if self.search_editing && zone != Z_SEARCH {
            self.stop_search_edit();
        }
        if self.edit_index >= 0 && !(zone == Z_SETTINGS && idx == self.edit_index) {
            // The rows held still while it was typed in: the one clicked can move once they're
            // rebuilt (a network left the list), and is followed there.
            let clicked = if zone == Z_SETTINGS { self.settings_row(idx) } else { None };
            let cur = self.ui().st().get_edit_text().to_string();
            self.finish_edit(Some(cur));
            if let Some(row) = clicked {
                let Some(now) = self.settings_row_now(&row) else { return };
                idx = now as i32;
            }
        }
        if zone == Z_SETTINGS_NAV && self.overlay == Overlay::Settings && idx >= 0 {
            // On the first page a section opens; in a section, one of its pages shows its rows.
            audio::play(Sound::Move);
            let enter = self.settings_root;
            self.focus_settings_nav(idx as usize);
            if enter { self.act(Act::Confirm); }
            return;
        }
        if zone == Z_WIFI_JOIN && self.overlay == Overlay::WifiJoin {
            return self.click_wifi_join(idx);
        }
        if zone == Z_SEARCH_KEYS && self.overlay == Overlay::SearchKeys {
            return self.click_search_keys(idx);
        }
        if zone == Z_POWER && self.overlay == Overlay::Power {
            return self.click_power(idx);
        }
        if zone == Z_REMOTE && self.overlay == Overlay::Remote {
            return self.click_remote(idx);
        }
        if zone == Z_PAD_TEST && self.overlay == Overlay::PadTest {
            return self.click_pad_test(idx);
        }
        if zone == Z_PICK && self.overlay == Overlay::Folders {
            return self.click_folder_pick(idx);
        }
        if zone == Z_GAMES && self.overlay == Overlay::Games {
            return self.click_games(idx);
        }
        if zone == Z_GAME_SETTINGS && self.overlay == Overlay::GameSettings { return self.click_game_settings(idx); }
        if zone == Z_HIDDEN_GAMES && self.overlay == Overlay::HiddenGames { return self.click_hidden_games(idx); }
        if zone == Z_PROFILE_CARD && self.overlay == Overlay::ProfileCard {
            return self.click_profile_card(idx);
        }
        if zone == Z_PROFILE_PAGE && self.overlay == Overlay::Profile {
            return self.click_profile_page(idx);
        }
        if zone == Z_FILTERS && self.overlay == Overlay::Filters {
            return self.click_filters(idx);
        }
        if (zone == Z_LIBRARY || zone == Z_LIB_SORT) && self.overlay == Overlay::GameLibrary {
            return self.click_game_library(zone, idx);
        }
        if zone == Z_LIB_FILTERS && self.overlay == Overlay::LibFilters {
            return self.click_lib_filters(idx);
        }
        if zone == Z_MEDIA && self.overlay == Overlay::Media {
            return self.click_media(idx);
        }
        // The viewer's ▶ on a recording of the gallery.
        if zone == Z_SHOTS && idx == -2 && self.overlay == Overlay::Viewer {
            return self.play_capture();
        }
        // The Store's tabs (-2 Discover, -3 Browse, -4 the wishlist), and Discover's covers.
        if zone == Z_DISCOVER && self.overlay == Overlay::None {
            return if idx < 0 { self.store_switch(-idx - 2) } else { self.click_discover(idx) };
        }
        if zone == Z_ONBOARD && self.overlay == Overlay::Onboard {
            return self.click_onboard(idx);
        }
        if zone == Z_AVATAR && self.overlay == Overlay::Avatar {
            return self.click_avatar_pick(idx);
        }
        if zone == Z_OS_INSTALL && self.overlay == Overlay::OsInstall {
            if idx < 0 {
                self.act_os_install(Act::Back);
            } else {
                self.click_os_install(idx);
            }
            return;
        }
        if zone == Z_CONTROL_CENTER && self.overlay == Overlay::ControlCenter {
            return self.click_control_center(idx);
        }
        // Clicks on an overlay backdrop close it.
        if idx < 0 {
            self.back_soft();
            return;
        }
        if zone == Z_CONTROLS && self.overlay == Overlay::Controls {
            self.ui().st().set_controls_ps4(idx == 1);
            return;
        }
        if zone == Z_ROW && self.overlay == Overlay::None {
            if self.zone == Z_ROW && self.sel == idx as usize {
                self.activate_row();
            } else {
                self.set_focus(self.home_zone(), 0);
                self.select_tile(idx as i64);
            }
            return;
        }
        if zone == Z_SEARCH && idx >= crate::search_keys::RECENT_IDX {
            return self.pick_recent((idx - crate::search_keys::RECENT_IDX) as usize);
        }
        if zone == Z_SEARCH && idx == 2 {
            self.set_focus(Z_SEARCH, 2);
            return self.grid_nothing_pressed();
        }
        if zone == Z_SEARCH && idx == 0 {
            self.set_focus(Z_SEARCH, 0);
            self.open_search();
            return;
        }
        self.set_focus(zone, idx);
        if zone == Z_GRID {
            self.ensure_grid_visible();
        }
        self.act(Act::Confirm);
    }

    pub fn on_search(&mut self, q: String) {
        if q == self.query {
            return;
        }
        self.query = q;
        self.apply_filter();
        self.set_grid_scroll(0.0, 0);
        self.push_grid();
        self.push_genres();
        self.push_recents();
    }

    pub fn start_search_edit(&mut self) {
        // Searching is Browse's.
        self.show_store_tab(1);
        if self.view != 1 {
            self.switch_view(1, false);
        }
        self.search_editing = true;
        self.set_focus(Z_SEARCH, 0);
        self.ui().invoke_focus_search();
    }

    pub fn stop_search_edit(&mut self) {
        self.search_editing = false;
        self.push_recents();
        self.ui().invoke_focus_root();
    }

    // ------------------------------------------------------------------ navigation

    /// Where selection rests on the Home screen: the tile row, or its buttons when there are no tiles.
    pub fn home_zone(&self) -> i32 {
        if self.row.is_empty() { Z_ACTIONS } else { Z_ROW }
    }

    pub fn set_focus(&mut self, zone: i32, idx: i32) {
        // The wishlist has no search field: its page's button when it's empty, else the tabs above.
        let (zone, idx) = match zone {
            Z_SEARCH if self.store_tab == crate::wishlist::TAB && idx < 2 => if self.wish_button() { (Z_SEARCH, 2) } else { (Z_TABS, 0) },
            _ => (zone, idx),
        };
        self.zone = zone;
        self.idx = idx;
        let ui = self.ui();
        ui.st().set_zone(zone);
        ui.st().set_idx(idx);
        if zone == Z_SEARCH || self.recents_shown > 0 { self.push_recents(); }
    }

    pub fn move_focus(&mut self, zone: i32, idx: i32) {
        self.set_focus(zone, idx);
        // A card in Browse's grid is heard from its column.
        let pan = if zone == Z_GRID && idx >= 0 { audio::pan_of(idx as usize % self.cols.max(1), self.cols) } else { 0.0 };
        audio::play_at(Sound::Move, pan);
    }

    /// The top bar's buttons: 0–1 a running game's Resume and Stop, 3 Settings, 4 Downloads, 7 a new
    /// SwarmPlay (src/update.rs `push_update`). (2 was
    /// a search button, which only led to the Library's own search: △ or / still gets there.)
    fn top_items(&self) -> Vec<i32> {
        // As they stand, like a console's: the running game's Resume and Stop, the island (only
        // while something's happening; otherwise Downloads is in the Control Center), Search,
        // Settings, then you.
        let mut items = if self.live.is_empty() { vec![] } else { vec![0, 1] };
        // The island, left of Search: a new SwarmPlay, then what's downloading.
        if self.ui().st().get_upd_kind() > 0 { items.push(7); }
        if self.ui().st().get_ring_kind() > 0 { items.push(4); }
        items.push(5);
        items.extend([3, 6]);
        items
    }

    pub fn act(&mut self, a: Act) {
        // The start-up logo: any button skips it, and lands on nothing underneath.
        if self.intro.covering() {
            return self.intro_skip();
        }
        // A page on its way out: nothing lands on it, and what's pressed is done once it has gone.
        if self.leaving() { return self.press_later(crate::flow::Press::Act(a)); }
        // The game's art still over the screen: a press takes it away.
        if self.uncover_pressed() { return; }
        let before = (audio::asked(), self.overlay, self.zone, self.idx);
        self.act_route(a);
        // A move that went nowhere and said nothing: the end of the list, heard as a soft bump
        // (as a console's menus do). Not on the start screen's "press a button", nor over a game
        // starting or a trailer.
        let edge = matches!(a, Act::Up | Act::Down | Act::Left | Act::Right)
            && before == (audio::asked(), self.overlay, self.zone, self.idx)
            && !(self.boot.active && self.boot.first && !self.in_setup())
            && !matches!(self.overlay, Overlay::Launch | Overlay::Trailer);
        if edge {
            self.bump();
        }
        if audio::recording() && audio::asked() == before.0 && !edge {
            crate::log!("sound: none for {a:?} in {:?} (zone {}, item {}), now {:?}", before.1, before.2, before.3, self.overlay);
        }
    }

    fn act_route(&mut self, a: Act) {
        if self.boot.active && !self.in_setup() {
            // Every start after the first asks who's playing (src/profiles.rs).
            if !self.boot.first {
                if !self.boot.pressed {
                    return self.boot_press(true);
                }
                return self.act_boot_profiles(a);
            }
            if a == Act::Confirm && (self.boot.first || self.boot.ready) {
                self.boot_confirm();
            }
            return;
        }
        match self.overlay {
            Overlay::Launch => {
                if a == Act::Back {
                    self.hide_launch_splash();
                }
            }
            Overlay::Viewer => self.act_viewer(a),
            Overlay::Trailer => self.act_trailer(a),
            Overlay::Controls => match a {
                Act::Back | Act::Confirm => self.back_soft(),
                Act::Left | Act::Right => {
                    let ui = self.ui();
                    ui.st().set_controls_ps4(!ui.st().get_controls_ps4());
                    audio::play(Sound::Move);
                }
                _ => {}
            },
            Overlay::Menu => self.act_menu(a),
            Overlay::PadTest => self.act_pad_test(a),
            Overlay::OsInstall => self.act_os_install(a),
            Overlay::WifiJoin => self.act_wifi_join(a),
            Overlay::SearchKeys => self.act_search_keys(a),
            Overlay::Power => self.act_power(a),
            Overlay::Remote => self.act_remote(a),
            Overlay::ControlCenter => self.act_control_center(a),
            Overlay::Notifications => self.act_notifications(a),
            Overlay::Folders => self.act_folder_pick(a),
            Overlay::Games => self.act_games(a),
            Overlay::GameSettings => self.act_game_settings(a),
            Overlay::HiddenGames => self.act_hidden_games(a),
            Overlay::GameLibrary => self.act_game_library(a),
            Overlay::Media => self.act_media(a),
            Overlay::Filters => self.act_filters(a),
            Overlay::LibFilters => self.act_lib_filters(a),
            Overlay::ProfileCard => self.act_profile_card(a),
            Overlay::Profile => self.act_profile_page(a),
            Overlay::Onboard => self.act_onboard(a),
            Overlay::Avatar => self.act_avatar_pick(a),
            Overlay::Settings if self.zone == Z_SETTINGS_NAV => self.act_settings_nav(a),
            Overlay::Settings => self.act_settings_rows(a),
            Overlay::Hub => self.act_hub(a),
            Overlay::Downloads => self.act_downloads(a),
            Overlay::Setup => self.act_setup(a),
            Overlay::Sort => self.act_sort_picker(a),
            Overlay::None => self.act_main(a),
        }
    }

    fn act_main(&mut self, a: Act) {
        match a {
            // ○ deep in Browse's grid: back to its top at once, then to the search (no climbing
            // every row to get there), as a console's long lists do.
            Act::Back if self.view == 1 && self.zone == Z_GRID && self.idx as usize >= self.cols => {
                audio::play(Sound::Back);
                self.move_focus(Z_GRID, 0);
                self.set_grid_scroll(0.0, 260);
                self.focus_card_changed();
                return;
            }
            Act::Back if self.zone == Z_SEARCH && self.idx >= crate::search_keys::RECENT_IDX => { audio::play(Sound::Back); return self.set_focus(Z_SEARCH, 0); }
            Act::Back if self.view == 1 && self.zone == Z_GRID => { audio::play(Sound::Back); return self.move_focus(Z_SEARCH, 0); }
            Act::Back => return self.back(),
            Act::Search => return self.open_search(),
            Act::Settings => return self.open_settings(),
            // Home ← Discover ↔ Browse ↔ the wishlist (src/store.rs).
            Act::TabPrev | Act::TabNext => return self.store_tab_key(a == Act::TabNext),
            Act::Trailer => {
                if let Some(t) = self.focused_target() {
                    self.library_press(t, "trailer", |app| app.play_trailer(t));
                }
                return;
            }
            Act::Options => {
                match self.focused_target() {
                    Some(t) => self.open_menu(t),
                    // Nothing it could act on: the bump of a list's end.
                    None => audio::play(Sound::Boundary),
                }
                return;
            }
            _ => {}
        }
        match self.zone {
            // Games (0) and Media (1), as a console's top left.
            Z_TABS => match a {
                Act::Left if self.idx > 0 => self.move_focus(Z_TABS, self.idx - 1),
                Act::Right if self.idx < 1 => self.move_focus(Z_TABS, self.idx + 1),
                Act::Right => self.move_focus(Z_TOP, self.top_items()[0]),
                Act::Down => {
                    if self.view == 0 { self.move_focus(self.home_zone(), 0) } else { self.store_enter() }
                }
                Act::Confirm => self.switch_home_tab(self.idx, true),
                _ => {}
            },
            Z_TOP => {
                let items = self.top_items();
                let pos = items.iter().position(|i| *i == self.idx).unwrap_or(0);
                match a {
                    Act::Left if pos > 0 => self.move_focus(Z_TOP, items[pos - 1]),
                    Act::Left => self.move_focus(Z_TABS, 1),
                    Act::Right if pos + 1 < items.len() => self.move_focus(Z_TOP, items[pos + 1]),
                    Act::Down => {
                        if self.view == 0 { self.move_focus(self.home_zone(), 0) } else { self.store_enter() }
                    }
                    Act::Confirm => match self.idx {
                        0 => self.resume_game(None),
                        1 => self.stop_ask(None),
                        // The ring's download (what stopped, or what's going) is the one shown.
                        4 => { let key = self.ring_key.clone(); self.open_downloads(key.as_deref()) }
                        5 => self.open_search(),
                        // You: the profile card, as on a console (the Control Center is on Guide/F1).
                        6 => self.open_profile_card(),
                        7 => self.update_pressed(),
                        _ => self.open_settings(),
                    },
                    _ => {}
                }
            }
            Z_WELCOME => self.act_welcome(a),
            Z_DISCOVER => self.act_discover(a),
            Z_HOME_PEEK => match a {
                Act::Left if self.idx > 0 => self.move_focus(Z_HOME_PEEK, self.idx - 1),
                Act::Right if (self.idx as usize) + 1 < self.home_peek => self.move_focus(Z_HOME_PEEK, self.idx + 1),
                Act::Up => self.move_focus(Z_ACTIONS, 0),
                // Down scrolls on into the Game Hub, as Enter opens it: at the card's section.
                Act::Confirm | Act::Down => {
                    let t = self.row_target(self.sel);
                    self.open_hub_at(t, self.idx);
                }
                _ => {}
            },
            Z_ROW => match a {
                Act::Left => self.select_tile(self.sel as i64 - 1),
                Act::Right => self.select_tile(self.sel as i64 + 1),
                Act::First | Act::PageUp => self.select_tile(0),
                Act::Last | Act::PageDown => self.select_tile(self.row.len() as i64 - 1),
                Act::Up => self.move_focus(Z_TABS, self.home_tab),
                Act::Down if self.row.get(self.sel) == Some(&RowItem::Welcome) => self.move_focus(Z_WELCOME, 0),
                Act::Down if !self.hero_actions.is_empty() => self.move_focus(Z_ACTIONS, 0),
                Act::Confirm => self.activate_row(),
                _ => {}
            },
            Z_ACTIONS => match a {
                Act::Left if self.idx > 0 => self.move_focus(Z_ACTIONS, self.idx - 1),
                Act::Right if (self.idx as usize) + 1 < self.hero_actions.len() => self.move_focus(Z_ACTIONS, self.idx + 1),
                Act::Up if self.row.is_empty() => self.move_focus(Z_TABS, self.home_tab),
                Act::Up => self.move_focus(self.home_zone(), 0),
                Act::Down if self.home_peek > 0 => self.move_focus(Z_HOME_PEEK, 0),
                Act::Confirm => {
                    if let Some(act) = self.hero_actions.get(self.idx as usize).map(|a| a.id) {
                        let t = self.row_target(self.sel);
                        self.run_action(act, t);
                    }
                }
                _ => {}
            },
            // Browse's header: the search (0) and Sort and filter (1); the chips moved into its panel.
            Z_SEARCH if self.idx >= crate::search_keys::RECENT_IDX => self.act_recents(a),
            Z_SEARCH => match a {
                // Nothing found: the page's button (2), under the field.
                Act::Down if self.filtered.is_empty() && self.idx < 2 && !self.ui().st().get_grid_empty_button().is_empty() => self.move_focus(Z_SEARCH, 2),
                Act::Up if self.idx == 2 && self.store_tab == crate::wishlist::TAB => self.move_focus(Z_TABS, 0),
                Act::Up if self.idx == 2 => self.move_focus(Z_SEARCH, 0),
                Act::Confirm if self.idx == 2 => self.grid_nothing_pressed(),
                Act::Right if self.idx == 0 => self.move_focus(Z_SEARCH, 1),
                Act::Left if self.idx == 1 => self.move_focus(Z_SEARCH, 0),
                Act::Up => self.move_focus(Z_TABS, 0),
                Act::Down if !self.filtered.is_empty() => {
                    let first = self.first_visible_card();
                    self.move_focus(Z_GRID, first as i32);
                    self.focus_card_changed();
                }
                Act::Confirm if self.idx == 1 => self.open_filters(),
                Act::Confirm => self.open_search(),
                _ => {}
            },
            Z_SORT => match a {
                Act::Left => self.move_focus(Z_SEARCH, 0),
                Act::PageUp => self.cycle_sort(-1),
                Act::PageDown => self.cycle_sort(1),
                Act::Up => self.move_focus(Z_TABS, 0),
                Act::Down => self.focus_status(),
                Act::Confirm => self.open_sort_picker(),
                Act::Right => self.move_focus(Z_DENSITY, 0),
                _ => {}
            },
            Z_DENSITY => match a {
                Act::Left if self.idx > 0 => self.move_focus(Z_DENSITY, 0),
                Act::Left => self.move_focus(Z_SORT, 0),
                Act::Right => self.move_focus(Z_DENSITY, 1),
                Act::Up => self.move_focus(Z_TABS, 0),
                Act::Down => self.focus_status(),
                Act::Confirm => self.set_library_density(self.idx == 1),
                _ => {}
            },
            Z_CHIPS => { let n: i32 = self.status_count as i32; match a {
                Act::Left if self.idx > if self.idx < n { 0 } else { n } => {
                    self.move_focus(Z_CHIPS, self.idx - 1);
                    self.push_genres();
                }
                Act::Right if (self.idx as usize) + 1 < if self.idx < n { n as usize } else { self.genre_list.len() } => {
                    self.move_focus(Z_CHIPS, self.idx + 1);
                    self.push_genres();
                }
                Act::Up if self.idx >= n => self.focus_status(),
                Act::Up => self.move_focus(Z_SEARCH, 0),
                Act::Down if self.idx < n => self.focus_chip(),
                Act::Down if !self.filtered.is_empty() => {
                    let first = self.first_visible_card();
                    self.move_focus(Z_GRID, first as i32);
                    self.focus_card_changed();
                }
                Act::Confirm => {
                    if let Some((g, _)) = self.genre_list.get(self.idx as usize).cloned() {
                        let i = self.idx as usize;
                        let chosen = if i == 0 { self.status_filter == "All" && self.platform_filter.is_none() }
                            else if i < n as usize { self.console_chip(i).is_none() && self.status_filter == g }
                            else { self.genre == g || (i == n as usize && self.genre == "All") };
                        // The chip that's already chosen: "All" (or "All genres") takes you to the
                        // games; any other one goes back to All, like pressing a toggle again.
                        if chosen && (i == 0 || i == n as usize) {
                            if !self.filtered.is_empty() {
                                let first = self.first_visible_card();
                                self.move_focus(Z_GRID, first as i32);
                                self.focus_card_changed();
                            }
                            return;
                        }
                        let g = if chosen { if i < n as usize { "All".to_string() } else { "All genres".to_string() } } else { g };
                        if let Some(p) = self.console_chip(self.idx as usize) {
                            // A console chip toggles: press it again to see every console.
                            self.platform_filter = if self.platform_filter == Some(p) { None } else { Some(p) };
                        } else if self.idx == 0 {
                            // "All" means everything: no status filter and every console.
                            self.status_filter = g;
                            self.platform_filter = None;
                        }
                        else if self.idx < n { self.status_filter = g; }
                        else { self.genre = if g == "All genres" { "All".into() } else { g }; }
                        self.remember_library_view();
                        self.apply_filter();
                        self.set_grid_scroll(0.0, 0);
                        self.push_library();
                        audio::play(Sound::Select);
                    }
                }
                _ => {}
            }},
            Z_GRID => self.act_grid(a),
            _ => {}
        }
    }

    /// Up from the grid: Browse's header (the chips are in Sort and filter now).
    fn focus_chip(&mut self) {
        self.move_focus(Z_SEARCH, 0);
    }


    fn focus_status(&mut self) {
        self.move_focus(Z_SEARCH, 0);
    }


    /// The platform a status-row chip stands for ("PS5 games only", "PC games only"…).
    pub fn console_chip(&self, i: usize) -> Option<crate::platform::Platform> {
        let first = self.status_count.checked_sub(self.consoles.len())?;
        if i < first || i >= self.status_count {
            return None;
        }
        self.consoles.get(i - first).copied()
    }

    /// The game is for the console the Library shows (any, unless one is chosen).
    pub fn platform_ok(&self, game: &GameV) -> bool {
        self.platform_filter.is_none_or(|p| game.g.platform == p)
    }

    pub fn matches_status(&self, index: usize) -> bool {
        let game = &self.games[index];
        self.platform_ok(game) && self.status_filter_ok(game)
    }

    /// The status filter alone (Installed, Playable, …), whatever the console.
    pub fn status_filter_ok(&self, game: &GameV) -> bool {
        self.status_filter == "All" || (self.status_filter == "Installed" && game.local.is_some())
            || (self.status_filter == "Playable" && self.playable(game))
    }

    /// Whether "Playable" lists it: a console game the emulators' lists say plays on Linux, or any
    /// PC game (no emulator: those lists don't cover them, and hiding them all would be wrong).
    pub fn playable(&self, game: &GameV) -> bool {
        game.g.platform == crate::platform::Platform::Pc || self.game_compat(game).is_some_and(|entry| entry.in_game())
    }

    /// Keep the Library's sort and status filter for the next start.
    pub fn remember_library_view(&self) {
        let mut c = self.cfg.lock().unwrap();
        let status = if STATUS_FILTERS.contains(&self.status_filter.as_str()) { self.status_filter.clone() } else { "All".into() };
        if c.library_sort != self.sort || c.library_status != status {
            c.library_sort = self.sort;
            c.library_status = status;
            c.save();
        }
    }

    pub fn open_sort_picker(&mut self) {
        if self.overlay != Overlay::None || self.view != 1 { return; }
        audio::play(Sound::Open);
        self.push_overlay(Overlay::Sort, Z_SORT_PICKER, self.sort as i32);
    }

    fn act_sort_picker(&mut self, action: Act) {
        match action {
            Act::Back => self.back(),
            Act::Up => self.move_focus(Z_SORT_PICKER, (self.idx - 1).rem_euclid(SORTS.len() as i32)),
            Act::Down => self.move_focus(Z_SORT_PICKER, (self.idx + 1).rem_euclid(SORTS.len() as i32)),
            Act::First => self.move_focus(Z_SORT_PICKER, 0),
            Act::Last => self.move_focus(Z_SORT_PICKER, SORTS.len() as i32 - 1),
            Act::Confirm if (0..SORTS.len() as i32).contains(&self.idx) => {
                self.sort = self.idx as usize;
                self.remember_library_view();
                self.back();
                self.apply_filter();
                self.set_grid_scroll(0.0, 0);
                self.push_library();
                audio::play(Sound::Select);
            }
            _ => {}
        }
    }

    pub fn set_library_density(&mut self, compact: bool) {
        if self.cfg.lock().unwrap().library_compact == compact { return; }
        let anchor = if self.zone == Z_GRID { self.idx.max(0) as usize } else { self.first_visible_card() };
        { let mut cfg = self.cfg.lock().unwrap(); cfg.library_compact = compact; cfg.save(); }
        self.relayout();
        self.push_library();
        self.set_grid_scroll((anchor / self.cols) as f32 * self.row_h, 0);
    }

    pub fn scroll_genres(&mut self, delta: i32) {
        if self.overlay != Overlay::None || self.view != 1 { return; }
        let i = if self.zone == Z_CHIPS && self.idx >= self.status_count as i32 { self.idx } else {
            self.genre_list.iter().enumerate().skip(self.status_count).find(|(_, (g, _))| *g == self.genre).map(|(i, _)| i).unwrap_or(self.status_count) as i32
        };
        let last = self.genre_list.len().saturating_sub(1).max(3) as i32;
        self.set_focus(Z_CHIPS, (i + delta).clamp(3, last));
        self.push_genres();
    }

    fn act_grid(&mut self, a: Act) {
        let n = self.filtered.len() as i64;
        if n == 0 {
            if a == Act::Up {
                self.focus_chip();
            }
            return;
        }
        let cols = self.cols as i64;
        let i = self.idx as i64;
        let page = ((self.logical_size().1 - crate::library_layout::TOP) / self.row_h).floor().max(1.0) as i64 * cols;
        let j = match a {
            Act::Left => i - 1,
            Act::Right => i + 1,
            Act::Up if i < cols => return self.focus_chip(),
            Act::Up => i - cols,
            Act::Down if i + cols >= n => {
                if i / cols < (n - 1) / cols { n - 1 } else { return }
            }
            Act::Down => i + cols,
            Act::PageUp => (i - page).max(i % cols),
            Act::PageDown => (i + page).min(n - 1),
            Act::First => 0,
            Act::Last => n - 1,
            Act::Confirm => {
                if let Some(&gi) = self.filtered.get(i as usize) {
                    audio::play(Sound::Select);
                    // Found by searching: that search is one to offer again.
                    self.remember_search();
                    let local = self.games[gi].local;
                    self.open_hub(Target { game: Some(gi), local });
                }
                return;
            }
            _ => return,
        };
        if j < 0 || j >= n || j == i {
            return;
        }
        self.move_focus(Z_GRID, j as i32);
        self.ensure_grid_visible();
        self.focus_card_changed();
    }

    fn act_hub(&mut self, a: Act) {
        match a {
            Act::Back => return self.back_soft(),
            Act::Trailer => {
                if let Some(t) = self.hub {
                    self.play_trailer(t);
                }
                return;
            }
            Act::Options => {
                if let Some(t) = self.hub {
                    self.open_menu(t);
                }
                return;
            }
            Act::PageUp if self.zone != Z_DESC && self.zone != Z_HUB => return self.hub_page(-1),
            Act::PageDown if self.zone != Z_DESC => return self.hub_page(1),
            _ => {}
        }
        let shots = self.hub_shot_count();
        match (self.zone, a) {
            // A Hub scrolled into from Home: Up from its top scrolls back to the cards.
            (Z_HUB, Act::Up) if self.ui().st().get_hub_scrolled() && self.stack.len() == 1 => self.back_soft(),
            (Z_HUB, Act::Left) if self.idx > 0 => self.move_focus(Z_HUB, self.idx - 1),
            (Z_HUB, Act::Right) if (self.idx as usize) + 1 < self.hub_actions.len() => self.move_focus(Z_HUB, self.idx + 1),
            (Z_HUB_ACTIVITY, Act::Left) if self.idx > 0 => self.move_focus(Z_HUB_ACTIVITY, self.idx - 1),
            (Z_HUB_ACTIVITY, Act::Right) if (self.idx as usize) + 1 < self.hub_activity.len() => self.move_focus(Z_HUB_ACTIVITY, self.idx + 1),
            (Z_HUB_ACTIVITY, Act::Up) => {
                self.hub_step(-1);
                self.scroll_hub();
            }
            (Z_HUB_ACTIVITY, Act::Confirm) => self.hub_activity_pressed(),
            (Z_HUB | Z_HUB_ACTIVITY | Z_HUB_COMPAT | Z_VERSIONS | Z_RELEASES, Act::Down) => {
                self.hub_step(1);
                self.scroll_hub();
            }
            (Z_HUB_COMPAT, Act::Confirm) => self.hub_open_details(),
            (Z_VERSIONS, Act::Left) if self.idx > 0 => self.move_focus(Z_VERSIONS, self.idx - 1),
            (Z_VERSIONS, Act::Right) if (self.idx as usize) + 1 < self.hub_version_count() => self.move_focus(Z_VERSIONS, self.idx + 1),
            (Z_VERSIONS, Act::Confirm) => self.switch_version(self.idx as usize),
            (Z_HUB_COMPAT | Z_VERSIONS | Z_RELEASES, Act::Up) => {
                self.hub_step(-1);
                self.scroll_hub();
            }
            (Z_RELEASES, Act::Left) => self.cycle_hub_release(-1),
            (Z_RELEASES, Act::Right | Act::Confirm) => self.cycle_hub_release(1),
            (Z_HUB_DETAILS, Act::Confirm) => {
                let ui = self.ui(); ui.st().set_hub_details_open(!ui.st().get_hub_details_open());
            }
            (Z_HUB_DETAILS, Act::Up) => {
                self.hub_step(-1);
                self.scroll_hub();
            }
            (Z_HUB_DETAILS, Act::Down) => {
                self.move_focus(Z_DESC, 0);
                self.scroll_hub();
            }
            (Z_HUB, Act::Confirm) => {
                if let (Some(act), Some(t)) = (self.hub_actions.get(self.idx as usize).map(|a| a.id), self.hub) {
                    self.run_action(act, t);
                }
            }
            (Z_SHOTS, Act::Left) if self.idx > 0 => {
                self.move_focus(Z_SHOTS, self.idx - 1);
                self.scroll_shots();
            }
            (Z_SHOTS, Act::Right) if self.idx + 1 < shots => {
                self.move_focus(Z_SHOTS, self.idx + 1);
                self.scroll_shots();
            }
            (Z_SHOTS, Act::Up) => {
                self.hub_step(-1);
                self.scroll_hub();
            }
            (Z_SHOTS, Act::Down) => {
                self.hub_step(1);
                self.scroll_hub();
            }
            // The trailer's card comes before the screenshots.
            (Z_SHOTS, Act::Confirm) => match self.idx - self.hub_trailer_cards() {
                i if i < 0 => if let Some(t) = self.hub { self.play_trailer(t); },
                i => self.open_viewer(i as usize),
            },
            (Z_DESC, Act::Up | Act::PageUp) => {
                if self.idx > 0 {
                    self.idx -= 1;
                } else {
                    self.move_focus(Z_HUB_DETAILS, 0);
                }
                self.scroll_hub();
            }
            (Z_DESC, Act::Down | Act::PageDown) => {
                self.idx += 1;
                self.scroll_hub();
            }
            _ => {}
        }
    }

    fn act_viewer(&mut self, a: Act) {
        match a {
            Act::Left => self.viewer_go(-1),
            Act::Right => self.viewer_go(1),
            // The gallery's: ✕ plays a recording, □ deletes (asked first).
            Act::Confirm if self.media_view.viewing && self.viewer_shots.get(self.viewer_i).is_some_and(|p| crate::media::is_video(p)) => self.play_capture(),
            Act::Trailer if self.media_view.viewing => self.viewer_delete(),
            Act::Options if self.media_view.viewing => self.viewer_menu(),
            Act::Back | Act::Confirm => self.back_soft(),
            _ => {}
        }
    }

    fn act_menu(&mut self, a: Act) {
        let n = self.menu_actions.len() as i32;
        match a {
            Act::Up if self.idx > 0 => self.move_focus(Z_MENU, self.idx - 1),
            Act::Down if self.idx + 1 < n => self.move_focus(Z_MENU, self.idx + 1),
            Act::Back | Act::Options => { self.menu_download = None; self.back_soft() }
            Act::Confirm => {
                let act = self.menu_actions.get(self.idx as usize).map(|a| a.id);
                let t = self.menu_target;
                let download = self.menu_download.take();
                // The menu goes, then what was chosen on it.
                self.leave_for(move |app| {
                    let Some(act) = act else { return };
                    match (download, t) {
                        // Downloads' More menu: on the download it was opened for (src/download_ui.rs).
                        (Some(key), _) => app.download_action(&key, act),
                        // A capture's (src/media.rs).
                        _ if act.starts_with("media_") => app.media_choice(act),
                        // A network's or a device's (src/os/system_ui.rs).
                        _ if act.starts_with("sys_") => app.sys_menu_choice(act),
                        (None, Some(t)) => app.library_press(t, act, |app| app.run_action(act, t)),
                        // The Power card's (it's about no game).
                        (None, None) => app.power_choice(act),
                    }
                });
            }
            _ => {}
        }
    }

    pub fn back(&mut self) {
        if self.overlay == Overlay::Trailer {
            crate::trailer::close();
            self.trailer_timer = None;
            self.ui().st().set_trailer_frame(slint::Image::default());
        }
        if self.overlay != Overlay::None {
            if self.overlay == Overlay::Downloads {
                self.install_pending = None;
                self.dl_page_note.clear();
                self.ui().st().set_download_consent(false);
                self.ui().invoke_focus_root();
            }
            if self.overlay == Overlay::Setup {
                self.setup_closed();
            }
            if self.overlay == Overlay::Remote {
                self.remote_card_closed();
            }
            if self.overlay == Overlay::PadTest {
                self.pad_test_closed();
            }
            // (A soft close played it when Back was pressed.)
            if self.ui().st().get_closing() == 0 { audio::play(closing_sound(self.overlay)); }
            if self.overlay == Overlay::Settings && self.edit_index >= 0 {
                self.finish_edit(None);
            }
            if self.overlay == Overlay::Settings {
                self.setting_notes.clear();
            }
            // What was pressed in a Game Hub over the Library was said there (the Library has no
            // notes to keep it).
            if self.overlay == Overlay::Hub && self.view == 1 {
                let key = self.hub.map(|t| self.game_key(t));
                if self.brief_note.as_ref().is_some_and(|(k, _, _)| Some(k) == key.as_ref()) { self.brief_note = None; }
            }
            let (ov, zone, idx) = self.stack.pop().unwrap_or((Overlay::None, if self.view == 0 { Z_ROW } else { Z_GRID }, 0));
            let from = std::mem::replace(&mut self.overlay, ov);
            if from == Overlay::Hub { self.ui().st().set_hub_scrolled(false); }
            self.push_layers();
            self.set_focus(zone, idx);
            if ov == Overlay::None {
                self.hub = None;
                self.push_hero();
                self.push_row();
                if self.view == 0 {
                    self.show_row_background(self.sel);
                } else {
                    self.focus_card_changed();
                }
            } else if ov == Overlay::Hub {
                self.push_hub();
            } else if ov == Overlay::Media {
                // Back from the viewer, on the capture it was on.
                self.media_push();
            } else if ov == Overlay::Onboard {
                // Back from what it opened (the folder picker, a Wi-Fi password, the name's keyboard).
                self.onboard_push();
            } else if ov == Overlay::Profile {
                // Back from the avatar's or the name's page, or a game's menu.
                self.profile_page_push();
            } else if ov == Overlay::Settings && matches!(from, Overlay::ControlCenter | Overlay::HiddenGames) {
                // Its volume, or how many are hidden, may have changed there.
                self.refresh_settings();
            }
            self.music_update();
            return;
        }
        if self.view == 1 {
            if !self.query.is_empty() && self.zone == Z_SEARCH {
                self.ui().st().set_query("".into());
                self.on_search(String::new());
                return;
            }
            self.switch_view(0, true);
            audio::play(Sound::Back);
            return;
        }
        if self.zone != Z_ROW {
            self.move_focus(self.home_zone(), 0);
        } else if self.sel != 0 {
            self.select_tile(0);
        }
    }

    pub fn push_overlay(&mut self, ov: Overlay, zone: i32, idx: i32) {
        self.stack.push((self.overlay, self.zone, self.idx));
        self.overlay = ov;
        self.push_layers();
        self.set_focus(zone, idx);
        self.music_update();
    }

    pub fn switch_view(&mut self, v: i32, focus: bool) {
        if self.view != v {
            audio::play(Sound::Tab);
            // What was just pressed on the other tab isn't news on this one.
            self.brief_note = None;
            self.library_waiting = None;
        }
        self.show_view(v, focus);
    }

    /// The same without a word (`switch_view` is what a press does).
    pub(crate) fn show_view(&mut self, v: i32, focus: bool) {
        self.view = v;
        let ui = self.ui();
        ui.st().set_view(v);
        ui.st().set_bg_dim(v == 1);
        // The glass shows the art only where it isn't dimmed.
        self.bg_changed();
        if v == 1 {
            self.push_library();
            if self.store_tab == 0 { self.refresh_discover(); }
            if focus && self.store_tab == 0 {
                self.set_focus(Z_DISCOVER, 0);
            } else if focus {
                if self.filtered.is_empty() {
                    self.set_focus(Z_SEARCH, 0);
                } else {
                    let first = self.first_visible_card();
                    self.set_focus(Z_GRID, first as i32);
                    self.focus_card_changed();
                }
            }
        } else {
            if self.art_pending {
                self.apply_art();
            }
            self.show_row_background(self.sel);
            if focus {
                self.set_focus(self.home_zone(), 0);
            }
        }
    }

    pub fn select_tile(&mut self, i: i64) {
        if self.row.is_empty() {
            return;
        }
        let i = i.clamp(0, self.row.len() as i64 - 1) as usize;
        if i == self.sel {
            return;
        }
        self.sel = i;
        audio::play(Sound::Tile);
        self.music_update();
        self.ui().st().set_sel(i as i32);
        self.row_flip = true;
        self.push_row_text();
        self.hero_flip = true;
        self.push_hero();
        // Its art a beat later: running along the row doesn't light up every game on the way.
        self.bg_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(110), || with_app(|app| {
            if app.view == 0 { app.show_row_background(app.sel); }
        }));
        self.prefetch_neighbors();
        self.schedule_rest_prefetch();
    }

    pub fn row_target(&self, i: usize) -> Target {
        match self.row.get(i) {
            Some(RowItem::Local(l)) => Target { game: self.locals[*l].cat, local: Some(*l) },
            Some(RowItem::Cat(g)) => Target { game: Some(*g), local: self.games[*g].local },
            // Its catalog release (for its art); never a game to play.
            Some(RowItem::Repack(r)) => Target { game: self.repacks.get(*r).and_then(|v| v.cat), local: None },
            Some(RowItem::Download(g)) => Target { game: Some(*g), local: self.games[*g].local },
            _ => Target { game: None, local: None },
        }
    }

    fn focused_target(&self) -> Option<Target> {
        let t = match (self.view, self.zone) {
            (0, Z_ROW | Z_ACTIONS) => self.row_target(self.sel),
            (1, Z_GRID) => {
                let g = *self.filtered.get(self.idx as usize)?;
                Target { game: Some(g), local: self.games[g].local }
            }
            // Discover's covers too, and its featured game.
            (1, Z_DISCOVER) => {
                let g = self.discover_at((self.idx / 100) as usize, (self.idx % 100) as usize)?;
                Target { game: Some(g), local: self.games[g].local }
            }
            _ => return None,
        };
        (t.game.is_some() || t.local.is_some()).then_some(t)
    }

    fn activate_row(&mut self) {
        match self.row.get(self.sel).copied() {
            // Your games (the catalog is the Library tab).
            Some(RowItem::All) => self.open_game_library(),
            Some(RowItem::Welcome) => self.move_focus(Z_WELCOME, 0),
            Some(RowItem::Store) => self.switch_view(1, true),
            Some(RowItem::Download(g)) => { let key = self.home_download_job(g).map(|j| j.key); self.open_downloads(key.as_deref()); }
            Some(RowItem::Gallery) => self.open_media(),
            Some(RowItem::Capture(i)) => { let at = self.media_recent.get(i).cloned(); self.open_gallery_at(at.as_deref()); }
            Some(RowItem::Local(l)) => {
                if self.session_for_local(l).is_some() {
                    let key = self.locals[l].l.id.clone();
                    self.resume_game(Some(&key));
                } else {
                    self.launch(l);
                }
            }
            Some(RowItem::Cat(g)) => {
                audio::play(Sound::Select);
                self.open_hub(Target { game: Some(g), local: self.games[g].local });
            }
            // Installing: its button is Cancel install, on purpose (not a ✕ pressed by habit).
            Some(RowItem::Repack(r)) if self.repack_progress(r) < 0.0 => self.repack_ask(r),
            Some(RowItem::Repack(_)) => self.set_focus(Z_ACTIONS, 0),
            None => {}
        }
    }

    pub fn session_for_local(&self, l: usize) -> Option<&Session> {
        let lv = &self.locals[l];
        self.live.iter().find(|s| s.game_id == lv.l.id || (!lv.l.title_id.is_empty() && s.title_id == lv.l.title_id))
    }

    pub fn current_session(&self) -> Option<&Session> {
        match self.row.get(self.sel) {
            Some(RowItem::Local(l)) => self.session_for_local(*l),
            Some(RowItem::Cat(g)) => self.games[*g].local.and_then(|l| self.session_for_local(l)),
            _ => None,
        }
    }

    // ------------------------------------------------------------------ actions

    pub fn actions_for(&self, t: Target, in_hub: bool) -> Vec<ActionDef> {
        let mut a = Vec::new();
        let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
        let info = self.target_info(t);
        if let Some(l) = t.local {
            if self.session_for_local(l).is_some() {
                a.push(mk("resume", &tr!("Resume"), "play", true));
                a.push(ActionDef { danger: true, ..mk("stop", &tr!("Stop"), "stop", false) });
            } else if let Some(drive) = &self.locals[l].l.away {
                a.push(mk("connect", &tr!("Connect {}", drive), "disk", true));
            } else {
                a.push(mk("play", &tr!("Play"), "play", true));
            }
        }
        // An installed game's Hub is the cards at the bottom of Home (Down): its other button is
        // a round "···" for the Options menu, as on a console.
        // In the Hub too: Play and "···", as a console's game page (the store page is in that menu).
        if t.local.is_some() {
            a.push(ActionDef { round: true, ..mk("options", &tr!("Options"), "more", false) });
        } else if !in_hub && t.game.is_some() {
            a.push(mk("hub", &tr!("View Game"), "info", true));
        }
        let pkg = t.game.is_some_and(|g| self.games[g].g.is_pkg());
        if t.local.is_none() && pkg && self.download_for_target(t).is_none() {
            a.push(mk("pkg_info", &tr!("PKG release"), "info", false));
        } else if t.local.is_none() && t.game.is_some_and(|g| !self.games[g].g.magnet.is_empty()) {
            let job = self.download_for_target(t);
            let installing = job.as_ref().is_some_and(|job| self.installer.snapshot().iter().any(|record| record.key == job.key && record.state.active()));
            // A game that doesn't start (or can't on this PC) can still be downloaded, but it
            // isn't offered as the obvious next step.
            let discouraged = job.is_none() && self.outlook(t).is_some_and(|o| o.discourages_download());
            let (id, label) = if installing { ("download", tr!("Installing…")) }
                // Finished and not installed, and not about to install by itself (never set to, or
                // its install was cancelled or failed).
                else if job.as_ref().is_some_and(|job| job.state == crate::downloads::State::Complete && {
                    let record = self.installer.snapshot().into_iter().find(|record| record.key == job.key);
                    record.map_or(job.install_to.is_none(), |record| record.state != crate::installer::State::Installed)
                }) { ("install", tr!("Install")) }
                else if job.is_some() { ("download", tr!("View download")) }
                else if discouraged { ("download", tr!("Download anyway")) }
                else { ("download", tr!("Download")) };
            a.push(mk(id, &label, "download", a.is_empty() && !discouraged));
        }
        let anyway = tr!("Download anyway");
        let discouraged = a.iter().any(|x| x.label == anyway);
        if crate::trailer::available() && info.as_ref().is_some_and(|i| !i.video.is_empty()) {
            // Ahead of "Download anyway", so the Hub doesn't open with the download selected.
            let at = if discouraged { a.iter().position(|x| x.id == "download").unwrap_or(a.len()) } else { a.len() };
            a.insert(at, mk("trailer", &tr!("Trailer"), "film", false));
        }
        if in_hub { a.extend(self.wish_action(t)); }
        // Its store page: Steam for PC games, the PlayStation Store for console ones. (The forum
        // topic said nothing the Game Hub doesn't.)
        if in_hub && t.local.is_none() && info.as_ref().is_some_and(|i| !i.store.is_empty()) {
            let label = if self.target_platform(t) == crate::platform::Platform::Pc { tr!("Steam page") } else { "PlayStation Store".to_string() };
            a.push(ActionDef { round: true, ..mk("store", &label, "bag", false) });
        }
        if !a.iter().any(|x| x.primary) && !discouraged {
            if let Some(f) = a.first_mut() {
                f.primary = true;
            }
        }
        a
    }

    /// The store details of what the page shows: the installed copy's, unless the page shows a
    /// release of the game that isn't installed (the release picker), then that one's.
    pub fn target_info(&self, t: Target) -> Option<Info> {
        let installed = || t.local.and_then(|l| self.locals[l].info.clone());
        let release = || t.game.and_then(|g| self.games[g].info.clone());
        match (t.local, t.game) {
            // A release that isn't installed (installed ones are linked to their copy).
            (Some(_), Some(g)) if self.games[g].local.is_none() => release().or_else(installed),
            _ => installed().or_else(release),
        }
    }

    pub fn run_action(&mut self, id: &str, t: Target) {
        // Information, Move, Delete (src/games.rs).
        if self.game_care_action(id, t) || self.game_settings_action(id, t) { return; }
        match id {
            "away_forget" => if let Some(id) = t.local.map(|l| self.locals[l].l.id.clone()) { self.away_forget(&id); },
            "play" | "connect" => {
                if let Some(l) = t.local {
                    self.launch(l);
                }
            }
            "repack_install" => { if let Some(r) = self.row_repack(self.sel) { self.repack_ask(r); } }
            "repack_cancel" => self.repack_cancel(),
            "resume" => {
                let key = self.game_key(t);
                self.resume_game(Some(&key));
            }
            "stop" => self.stop_ask(t.local),
            "hub" => {
                audio::play(Sound::Select);
                self.open_hub(t);
            }
            "options" => self.open_menu(t),
            "trailer" => self.play_trailer(t),
            "download" => self.prepare_download(t),
            "wish" => self.wish_toggle(t),
            "pkg_info" => {
                let others = t.game.map(|g| self.platform_releases(g).filter(|&i| !self.games[i].g.is_pkg()).count()).unwrap_or(0);
                let tip = if others > 0 { tr!("This game has another release that isn't a PKG: switch to it with the release selector.") } else { tr!("Look for a release of this game that is a folder, an archive or an exFAT image.") };
                let key = self.game_key(t);
                self.note_game_brief(&key, &format!("{} {tip}", tr!("A PKG package: PS5 games install from extracted releases only.")), false);
            }
            "install" => {
                if let Some(job) = self.download_for_target(t) { self.install_download(&job.key); }
            }
            "store" => {
                if let Some(i) = self.target_info(t).filter(|i| !i.store.is_empty()) {
                    open_url(&i.store);
                }
            }
            "log" => {
                if let Some(l) = t.local {
                    let lg = &self.locals[l].l;
                    let p = util::cache_dir().join("logs").join(format!("{}.log", if lg.title_id.is_empty() { &lg.id } else { &lg.title_id }));
                    if p.is_file() {
                        open_url(&p.to_string_lossy());
                    } else {
                        let id = lg.id.clone();
                        self.note_game_brief(&id, &tr!("No log yet: play the game once to make one"), true);
                    }
                }
            }
            "settings" => self.open_settings(),
            // Straight to the row that adds it, not the top of Settings.
            "add_folder" => self.open_setting(crate::settings::SId::GameDirAdd),
            "library" => self.switch_view(1, true),
            "gallery" => self.open_media(),
            "capture" => if let Some(RowItem::Capture(i)) = self.row.get(self.sel).copied() {
                let at = self.media_recent.get(i).cloned();
                self.open_gallery_at(at.as_deref());
            },
            "game_library" => self.open_game_library(),
            "rate" => {
                if let Some(l) = t.local {
                    self.open_rating(l, false);
                }
            }
            "rate_ingame" | "rate_menu" | "rate_logo" | "rate_noboot" | "rate_skip" => {
                if let Some(l) = t.local {
                    use crate::compat::Status;
                    let status = match id {
                        "rate_ingame" => Some(Status::InGame),
                        "rate_menu" => Some(Status::MainMenu),
                        "rate_logo" => Some(Status::Logo),
                        "rate_noboot" => Some(Status::DoesntBoot),
                        _ => None,
                    };
                    self.rate(l, status);
                }
            }
            "compat" => {
                let platform = self.target_platform(t);
                if platform == crate::platform::Platform::Pc {
                    let appid = t.game.and_then(|g| self.games[g].g.steam.as_ref()).map(|s| s.appid);
                    open_url(&appid.map(|a| format!("https://www.protondb.com/app/{a}")).unwrap_or_else(|| crate::compat::list_page(platform).into()));
                } else {
                    open_url(crate::compat::list_page(platform));
                }
            }
            "start_with" => {
                let Some(l) = t.local else { return };
                let game = self.locals[l].l.clone();
                match crate::pcgame::rotate_launch(&game.path) {
                    Ok(m) => {
                        let path = crate::pcgame::short_path(&m.launch, &m.alternatives.last().cloned().unwrap_or_default());
                        self.rescan_library();
                        self.note_game_brief(&game.id, &tr!("Play now starts {path}", path), false);
                    }
                    Err(e) => self.note_game_brief(&game.id, &tr!("Couldn't change it: {e}", e), true),
                }
            }
            _ => {}
        }
    }

    pub fn launch(&mut self, l: usize) {
        let game = self.locals[l].l.clone();
        // On a drive that's out (or that just went, not noticed yet).
        if game.away.is_some() || !game.path.is_dir() && crate::away::drive_of(&game.path).is_some() { return self.away_press(&game.id); }
        // Being copied to another drive: its folder here goes once the copy is whole (src/games.rs).
        if let Some(m) = self.games_view.moving.as_ref().filter(|m| m.from == game.path) {
            let drive = m.drive.clone();
            audio::play(Sound::Error);
            return self.note_game_brief(&game.id, &tr!("It's moving to {}: wait for it, or cancel the move", drive), true);
        }
        if let Some(s) = self.live.first() {
            let name = self.session_name(s);
            self.note_game_brief(&game.id, &tr!("{name} is running: stop it first, or Resume it from Home", name), true);
            audio::play(Sound::Error);
            return;
        }
        // A note from the last time (it crashed, it couldn't start) is old news now.
        self.game_notes.remove(&game.id);
        if self.brief_note.as_ref().is_some_and(|(k, _, _)| *k == game.id) { self.brief_note = None; }
        // PS4 games run on shadPS4, which is installed the first time one is played.
        if game.platform == crate::platform::Platform::Ps4 && !crate::shad::installed() {
            self.shad_install_then_launch(game.id.clone());
            return;
        }
        // Its trophies chime with SwarmPlay's sound (where System sounds are on). shadPS4 for
        // Windows keeps its folder elsewhere: its own sound there.
        if cfg!(unix) && game.platform == crate::platform::Platform::Ps4 && self.cfg.lock().unwrap().ui_volume() > 0 {
            crate::trophies::own_sound(&crate::trophies::user_dir());
        }
        let screen = self.game_screen(&game.id);
        crate::framegen::set_screen_hz(self.screen_hz());
        match self.sessions.launch(&game, screen) {
            Ok(()) => {
                audio::play(Sound::Launch);
                self.live = self.sessions.live();
                self.music_update();
                self.show_launch_splash(l);
                self.build_row();
                self.push_row();
                self.push_hero();
                if self.overlay == Overlay::Hub {
                    self.push_hub();
                }
            }
            Err(e) => {
                audio::play(Sound::Error);
                self.note_game(&game.id, &tr!("Couldn't start it: {e}", e), true);
            }
        }
    }

    pub fn stop_game(&mut self, local: Option<usize>) {
        let s = match local {
            Some(l) => self.session_for_local(l).cloned(),
            None => self.live.first().cloned(),
        };
        if let Some(s) = s { self.stop_session(s.pid); }
    }

    pub(crate) fn stop_session(&mut self, pid: u32) {
        if let Some(s) = self.live.iter().find(|s| s.pid == pid).cloned() {
            audio::play(Sound::Back);
            let platform = self.local_platform(&s.game_id);
            let what = if platform == crate::platform::Platform::Pc { tr!("Closing it…") }
                else { tr!("Closing it and saving {}'s caches…", platform.emulator()) };
            self.note_game(&s.game_id, &what, false);
            self.sessions.stop(s.pid);
        }
    }

    /// Back to the running game. If its window can't be found: said on its pill in the top bar
    /// (for a few seconds) and, pressed on the game (`key`), under its buttons too.
    pub fn resume_game(&mut self, key: Option<&str>) {
        // On Wayland desktops the helper does it (xdotool can't).
        if matches!(crate::overlay::desktop(), crate::overlay::Desktop::Gnome | crate::overlay::Desktop::Kde) && self.ov_helper == crate::overlay::Helper::Ready {
            if let Some(pid) = self.live.first().map(|s| s.pid) {
                std::thread::spawn(move || { crate::overlay::focus_game(pid); });
                audio::play(Sound::Select);
                self.running_note.0.clear();
                return self.cover_for_resume();
            }
        }
        if self.sessions.resume() || self.tuck_away() {
            audio::play(Sound::Select);
            self.running_note.0.clear();
            return self.cover_for_resume();
        }
        audio::play(Sound::Error);
        self.running_note = (tr!("Couldn't switch to it"), util::now_secs());
        if let Some(key) = key {
            self.note_game_brief(key, &tr!("Couldn't switch to it: its window wasn't found (Resume needs xdotool)"), true);
        }
    }

    /// Play a game's official trailer inside the launcher.
    pub fn play_trailer(&mut self, t: Target) {
        let Some(url) = self.target_info(t).map(|i| i.video.clone()).filter(|v| !v.is_empty()) else { return };
        if !crate::trailer::available() {
            return;
        }
        let key = self.game_key(t);
        if let Err(e) = self.play_video(&url, &target_name(self, t), &key) {
            self.note_game_brief(&key, &tr!("Can't play the trailer: {e}", e), true);
        }
    }

    /// A video (a trailer's address, a recording's file) in the trailer player; `key`: the game
    /// it's about, for a note if it fails partway.
    pub fn play_video(&mut self, url: &str, title: &str, key: &str) -> Result<(), String> {
        let weak = self.ui().as_weak();
        crate::trailer::open(url, move |frame| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                // A frame can arrive just after the player closed: ignore it then.
                if let Some(ui) = weak.upgrade().filter(|ui| ui.st().get_overlay() == Overlay::Trailer as i32) {
                    ui.st().set_trailer_frame(slint::Image::from_rgba8(frame));
                }
            });
        })?;
        audio::play(Sound::Select);
        self.trailer_key = key.to_string();
        let ui = self.ui();
        ui.st().set_trailer_title(title.into());
        ui.st().set_trailer_progress(0.0);
        ui.st().set_trailer_time("".into());
        ui.st().set_trailer_paused(false);
        ui.st().set_trailer_loading(true);
        ui.st().set_trailer_frame(slint::Image::default());
        self.show_trailer_controls();
        self.push_overlay(Overlay::Trailer, Z_TRAILER, 0);
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(250), || with_app(|app| app.trailer_tick()));
        self.trailer_timer = Some(timer);
        Ok(())
    }

    fn show_trailer_controls(&mut self) {
        self.trailer_controls_until = util::now_secs() + 3.0;
        self.ui().st().set_trailer_controls(true);
    }

    /// The trailer ended without a word to say: a Library card no longer waits for one.
    fn trailer_over(&mut self) {
        if self.library_waiting.as_ref() == Some(&self.trailer_key) { self.library_waiting = None; }
    }

    fn trailer_tick(&mut self) {
        let Some(status) = crate::trailer::poll() else {
            if self.overlay == Overlay::Trailer { self.back(); }
            self.trailer_over();
            return;
        };
        if let Some(ended) = status.ended {
            if self.overlay == Overlay::Trailer { self.back(); }
            match ended {
                Err(e) if self.trailer_key.is_empty() => self.toast(&tr!("Can't play the recording"), &e, "alert", crate::toast::FAILED),
                Err(e) => {
                    let key = self.trailer_key.clone();
                    self.note_game_brief(&key, &tr!("Can't play the trailer: {e}", e), true);
                }
                Ok(_) => self.trailer_over(),
            }
            return;
        }
        let ui = self.ui();
        let clock = |s: f64| { let s = s.max(0.0) as u64; format!("{}:{:02}", s / 60, s % 60) };
        ui.st().set_trailer_progress(if status.duration > 0.0 { (status.position / status.duration) as f32 } else { 0.0 });
        ui.st().set_trailer_time(if status.duration > 0.0 { format!("{} / {}", clock(status.position), clock(status.duration)) } else { String::new() }.into());
        ui.st().set_trailer_paused(status.paused);
        ui.st().set_trailer_loading(status.loading);
        // Controls stay up while paused or loading, and fade a few seconds after the last input.
        ui.st().set_trailer_controls(status.paused || status.loading || util::now_secs() < self.trailer_controls_until);
    }

    fn act_trailer(&mut self, a: Act) {
        match a {
            Act::Confirm => crate::trailer::toggle_pause(),
            Act::Left => crate::trailer::seek(-10.0, false),
            Act::Right => crate::trailer::seek(10.0, false),
            Act::Back | Act::Trailer => {
                self.back_soft();
                return self.trailer_over();
            }
            _ => {}
        }
        self.show_trailer_controls();
        self.trailer_tick();
    }

    /// Mouse input on the trailer player.
    pub fn trailer_action(&mut self, action: &str) {
        if self.overlay != Overlay::Trailer {
            return;
        }
        match action {
            "toggle" => crate::trailer::toggle_pause(),
            "close" => return self.back_soft(),
            _ => {
                if let Some(fraction) = action.strip_prefix("seek:").and_then(|f| f.parse::<f64>().ok()) {
                    if let Some(status) = crate::trailer::poll().filter(|s| s.duration > 0.0) {
                        crate::trailer::seek(fraction.clamp(0.0, 1.0) * status.duration, true);
                    }
                }
            }
        }
        self.show_trailer_controls();
        self.trailer_tick();
    }

    /// One wheel step over Home (`dy` < 0: down), as Down or Up from the hero's buttons and
    /// the Hub's cards; elsewhere on Home (the tile row) it does nothing.
    pub fn home_wheel(&mut self, dy: f32) {
        if self.view != 0 || self.overlay != Overlay::None || !matches!(self.zone, Z_ACTIONS | Z_HOME_PEEK) {
            return;
        }
        self.act(if dy < 0.0 { Act::Down } else { Act::Up });
    }

    /// The Game Hub, opened at one of the cards peeking under Home: 0 its top (compatibility),
    /// 1 the releases, 2 the screenshots, 3 the technical details (opened).
    pub fn open_hub_at(&mut self, t: Target, card: i32) {
        audio::play(Sound::Select);
        self.open_hub(t);
        // It rises from under Home, as the page scrolling on (ui/app.slint).
        self.ui().st().set_hub_scrolled(true);
        match card {
            1 if self.hub_version_count() > 0 || self.hub.and_then(|t| t.game).is_some_and(|i| self.release_count(i) > 1) => self.hub_step(1),
            2 if self.hub_shot_count() > 0 => { self.set_focus(Z_SHOTS, 0); self.prefetch_viewer(); }
            1..=3 => {
                self.set_focus(Z_HUB_DETAILS, 0);
                // Opened, as pressing it in the Hub does (Down then reads on, as there).
                if card == 3 { self.ui().st().set_hub_details_open(true); }
            }
            _ => return,
        }
        // The page is laid out on the next frame: its sections say where they are then. It
        // comes in only once it's there (no jump to the section in view).
        self.ui().st().set_hub_ready(false);
        slint::Timer::single_shot(Duration::from_millis(70), || with_app(|app| {
            app.ui().st().set_hub_glide(0);
            app.scroll_hub();
            app.ui().st().set_hub_ready(true);
        }));
    }

    pub fn open_hub(&mut self, t: Target) {
        // Its notes show here from now on.
        self.library_waiting = None;
        self.ui().st().set_hub_details_open(false);
        self.ui().st().set_hub_scrolled(false);
        self.ui().st().set_hub_ready(true);
        self.ui().st().set_hub_glide(0);
        if *crate::images::DEBUG {
            let ui = self.ui();
            slint::Timer::single_shot(Duration::from_millis(1500), move || {
                with_app(|app| {
                    let ui = app.ui();
                    crate::log!("hub content-h {} col-h {} view-h {}", ui.st().get_hub_content_h(), ui.st().get_hub_col_h(), ui.st().get_hub_view_h());
                })
            });
            let _ = ui;
        }
        if *crate::images::DEBUG {
            crate::log!("t={:>6} open hub", crate::images::START.elapsed().as_millis());
        }
        self.hub = Some(t);
        self.hub_actions = self.actions_for(t, true);
        self.hub_shots = self.target_info(t).map(|i| i.shots.clone()).unwrap_or_default();
        self.ui().st().set_hub_y(0.0);
        self.ui().st().set_shots_x(0.0);
        if self.overlay == Overlay::Hub {
            self.set_focus(Z_HUB, 0);
        } else {
            self.push_overlay(Overlay::Hub, Z_HUB, 0);
        }
        // The hub uses the game's hub art as its background.
        let (bg, cover) = (self.target_bg_url(t), self.cover_req(t));
        self.want_background_or(bg, cover);
        self.push_hub();
    }

    pub fn cycle_hub_release(&mut self, delta: i32) {
        if self.overlay != Overlay::Hub { return; }
        let Some(t) = self.hub else { return; };
        let Some(current) = t.game else { return; };
        let members = self.release_order(current);
        if members.len() < 2 { return; }
        let position = members.iter().position(|i| *i == current).unwrap_or(0) as i32;
        let next = members[(position + delta).rem_euclid(members.len() as i32) as usize];
        self.open_hub(Target { game: Some(next), local: self.games[next].local.or(t.local) });
        self.set_focus(Z_RELEASES, 0);
        self.scroll_hub(); // the page stays where the choice is made: opening it went to the top
    }

    fn open_viewer(&mut self, i: usize) {
        if self.hub_shots.is_empty() {
            return;
        }
        self.viewer_shots = self.hub_shots.clone();
        self.media_view.viewing = false;
        self.media_view.shown = None;
        self.viewer_i = i;
        audio::play(Sound::Select);
        self.push_overlay(Overlay::Viewer, Z_SHOTS, i as i32);
        self.push_viewer();
    }

    pub fn open_menu(&mut self, t: Target) {
        self.menu_download = None;
        let mut items: Vec<ActionDef> = Vec::new();
        let mk = |id: &'static str, label: &str, icon: &'static str| ActionDef { id, label: label.into(), icon, primary: false, danger: false, round: false };
        for a in self.actions_for(t, true) {
            let label = match a.id {
                "store" if self.target_platform(t) != crate::platform::Platform::Pc => tr!("PlayStation Store page"),
                "trailer" => tr!("Watch trailer"),
                _ => a.label.clone(),
            };
            items.push(ActionDef { label, ..a });
        }
        if self.overlay != Overlay::Hub {
            items.insert(items.iter().position(|a| a.id == "trailer").unwrap_or(items.len()).min(if t.local.is_some() { 1 } else { 0 }), mk("hub", &tr!("Game Hub"), "info"));
        }
        let pc = self.target_platform(t) == crate::platform::Platform::Pc;
        if let Some(l) = t.local {
            // Where it is and how big, on SwarmPlay's own list (no file manager).
            if self.locals[l].l.away.is_none() { items.push(mk("info", &tr!("Information"), "info")); }
            items.extend(self.game_settings_items(t));
            items.push(mk("log", &if pc { tr!("View game log") } else { tr!("View emulator log") }, "log"));
            if pc {
                // When the launcher picked the wrong thing to start: the next candidate.
                if let Some(m) = self.locals[l].l.pc.as_ref().filter(|m| !m.alternatives.is_empty() && self.locals[l].l.away.is_none()) {
                    items.push(mk("start_with", &tr!("Start with {}", crate::pcgame::short_path(&m.alternatives[0], &m.launch)), "play"));
                }
            } else {
                items.push(mk("rate", &tr!("Rate how it runs"), "star"));
            }
        }
        let compat = match self.target_platform(t) {
            crate::platform::Platform::Ps4 => tr!("shadPS4 compatibility list"),
            crate::platform::Platform::Ps5 => tr!("KytyPS5 compatibility list"),
            crate::platform::Platform::Pc => tr!("ProtonDB page"),
        };
        items.push(mk("compat", &compat, "web"));
        // Move to another drive and Delete, last before Settings (a console's Options menu).
        items.extend(self.game_care_items(t, false));
        items.push(mk("settings", &tr!("Settings"), "gear"));
        let title = t.local.map(|l| self.locals[l].name.clone()).or_else(|| t.game.map(|g| self.games[g].name.clone())).unwrap_or_default();
        self.menu_target = Some(t);
        self.menu_actions = items;
        audio::play(Sound::Menu);
        // From Home's ··· (or Options there) it rises beside the button.
        let beside = self.overlay == Overlay::None && self.view == 0 && self.zone == Z_ACTIONS;
        self.ui().st().set_menu_anchor(i32::from(beside));
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        self.push_menu(&title);
    }

    /// "Starting…" splash that stays up until the game's window actually appears (or the game
    /// exits), instead of for a fixed time while KytyPS5 is still booting in the background.
    /// Which controller games will get: shown when a game starts and on the controls screen.
    pub fn push_controller_status(&mut self) {
        let ui = self.ui();
        ui.st().set_launch_keyboard(crate::gamepad::connected().is_empty());
        ui.st().set_launch_controller(crate::gamepad::status().into());
    }

    /// Settings → Controls: the keyboard layout games use without a controller.
    pub fn open_controls(&mut self) {
        self.push_controller_status();
        audio::play(Sound::Select);
        self.push_overlay(Overlay::Controls, Z_CONTROLS, 0);
    }

    fn show_launch_splash(&mut self, l: usize) {
        self.push_launch(l);
        let platform = self.locals[l].l.platform;
        self.ui().st().set_launch_sub(if platform == crate::platform::Platform::Pc { tr!("Starting…").into() } else { tr!("Starting with {}…", platform.emulator()).into() });
        self.ui().st().set_launch_ps4(platform == crate::platform::Platform::Ps4);
        self.push_controller_status();
        self.launch_from_here(l);
        self.push_overlay(Overlay::Launch, self.zone, self.idx);
        let id = self.locals[l].l.id.clone();
        let Some(pid) = self.session_for_local(l).map(|s| s.pid) else {
            slint::Timer::single_shot(Duration::from_millis(2000), || with_app(|app| app.hide_launch_splash()));
            return;
        };
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let mut noted = false;
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let el = start.elapsed();
                let gone = !std::path::Path::new(&format!("/proc/{pid}")).exists();
                let shown = el > Duration::from_millis(1200) && ((crate::background::on_wayland() && crate::flow::LEFT.load(std::sync::atomic::Ordering::Relaxed)) || !crate::sessions::windows_of_pid(pid).is_empty());
                if gone || shown || el > Duration::from_secs(90) {
                    // A moment more once the window exists, so the game's first frame is ready.
                    if shown {
                        std::thread::sleep(Duration::from_millis(400));
                        // On a desktop the window manager already brought it up; Gamescope needs telling.
                        crate::sessions::activate_pid_window(pid);
                        // In front by then: the art, still behind it, isn't seen going.
                        std::thread::sleep(Duration::from_millis(600));
                    }
                    post(move |app| app.launch_done(&id, shown));
                    return;
                }
                if !noted && el > Duration::from_secs(8) {
                    noted = true;
                    post(|app| app.ui().st().set_launch_sub(tr!("Still starting… a game's first launch can take a while").into()));
                }
            }
        });
    }

    // ------------------------------------------------------------------ settings

    pub fn open_settings(&mut self) {
        audio::play(Sound::Select);
        self.sys_poll();
        // The first section, with the sections in focus.
        (self.settings_section, self.settings_page) = (0, 0);
        self.set_settings_root(true);
        // The volume as it is now (it can change from elsewhere).
        self.sound_polled = 0.0;
        self.sound_poll();
        self.ov_check_helper();
        self.settings_direct = false;
        self.build_settings();
        // No glass from the last time it was open (other art) until this art's is ready.
        self.ui().st().set_settings_has_glass(false);
        self.ui().st().set_settings_y(0.0);
        // Already open under what's shown (Settings → Network → VPN): back to it, not
        // a second one on top (the first would come back in the second's state).
        while self.overlay != Overlay::Settings && self.stack.iter().any(|(overlay, _, _)| *overlay == Overlay::Settings) {
            self.back();
        }
        if self.overlay == Overlay::Settings { self.set_focus(Z_SETTINGS_NAV, 0); }
        else { self.push_overlay(Overlay::Settings, Z_SETTINGS_NAV, 0); }
        self.push_settings();
    }

    pub fn finish_edit(&mut self, text: Option<String>) {
        let i = self.edit_index;
        if i < 0 {
            return;
        }
        self.edit_index = -1;
        let ui = self.ui();
        ui.st().set_edit_index(-1);
        ui.invoke_focus_root();
        if let Some(t) = text {
            self.settings_commit_text(i as usize, t);
        }
        // Rows that changed while it was typed in (a Wi-Fi scan) keep the selection on its row.
        self.refresh_settings();
    }

    // ------------------------------------------------------------------ notes / status

    /// What a Settings row just did, in place of its hint until Settings closes. Results that
    /// arrive with Settings closed wait for the next time it's open.
    pub fn note_setting(&mut self, id: crate::settings::SId, text: &str, kind: i32) {
        let label = self.settings_ids.iter().position(|s| *s == id).and_then(|i| self.settings_rows.get(i)).map(|r| r.label.to_string()).unwrap_or_default();
        self.note_setting_named(id, &label, text, kind);
    }

    /// The same, for a row in a list that can change while its result is awaited (a network, a
    /// device): shown on the row of that name, wherever it is by then.
    pub fn note_setting_named(&mut self, id: crate::settings::SId, label: &str, text: &str, kind: i32) {
        self.setting_notes.insert(id, (one_line(text), kind, label.to_string()));
        if self.overlay == Overlay::Settings || self.stack.iter().any(|s| s.0 == Overlay::Settings) || self.in_setup() {
            self.refresh_settings();
        }
    }

    /// Something about one game under its buttons on Home and in its Game Hub, until it's
    /// played again or another note replaces it. `warn`: a problem (amber, with ⚠).
    pub fn note_game(&mut self, key: &str, text: &str, warn: bool) {
        self.game_notes.insert(key.to_string(), (one_line(text), warn));
        if self.brief_note.as_ref().is_some_and(|(k, _, _)| k == key) { self.brief_note = None; }
        self.push_game_notes();
        self.game_note_on_download(key, None);
        self.game_note_in_library(key);
    }

    /// A note about what was just pressed for a game (a trailer that can't play, a rating saved):
    /// shown over its lasting note (a crash's reason, which comes back), gone once another game
    /// is shown.
    pub fn note_game_brief(&mut self, key: &str, text: &str, warn: bool) {
        self.brief_note = Some((key.to_string(), one_line(text), warn));
        self.push_game_notes();
        self.game_note_on_download(key, Some((text, warn)));
        self.game_note_in_library(key);
    }

    /// Do `f`, action `act` pressed for `t` (from its Library card or the Options menu over it).
    /// A Library card has no room for notes: if `f` says something about that game (it can't
    /// start, PS4 support comes first, which file Play starts now), its Game Hub opens after,
    /// with the note under its buttons; not for Stop ("Closing it…" is what was asked for).
    /// Pressed anywhere else, nothing changes.
    fn library_press(&mut self, t: Target, act: &str, f: impl FnOnce(&mut App)) {
        let on_card = self.view == 1 && self.overlay == Overlay::None && self.zone == Z_GRID && act != "stop";
        self.library_press = on_card.then(|| (self.game_key(t), false));
        self.library_waiting = None;
        f(self);
        match self.library_press.take() {
            // Found again by its key: `f` may have looked through the games again.
            Some((key, true)) if self.overlay == Overlay::None => {
                if let Some(t) = self.target_for_key(&key) { self.open_hub(t); }
            }
            Some((key, false)) if matches!(act, "play" | "connect" | "trailer") || act.starts_with("rate_") && act != "rate_skip" => {
                self.library_waiting = Some(key);
            }
            _ => {}
        }
    }

    /// The game with `game_key` `key`, where it is now.
    fn target_for_key(&self, key: &str) -> Option<Target> {
        if let Some(id) = key.strip_prefix("catalog:") {
            let g = self.games.iter().position(|g| g.g.id.to_string() == id)?;
            return Some(Target { game: Some(g), local: self.games[g].local });
        }
        let l = self.locals.iter().position(|l| l.l.id == key)?;
        Some(Target { game: self.locals[l].cat, local: Some(l) })
    }

    /// See `library_press`.
    fn game_note_in_library(&mut self, key: &str) {
        if let Some((k, said)) = self.library_press.as_mut() {
            if k == key { *said = true; }
            return;
        }
        if self.library_waiting.as_deref() != Some(key) { return; }
        self.library_waiting = None;
        // It closed while the splash of its start from the card was up: the splash goes, for
        // the Hub.
        let from_card = self.stack.last().is_some_and(|(overlay, zone, _)| *overlay == Overlay::None && *zone == Z_GRID);
        if self.overlay == Overlay::Launch && from_card && self.live.is_empty() { self.hide_launch_splash(); }
        let on_card = self.view == 1 && self.overlay == Overlay::None && self.zone == Z_GRID;
        if let Some(t) = self.focused_target().filter(|t| on_card && self.game_key(*t) == key) {
            self.open_hub(t);
        }
    }

    /// See `played_from`. `keep`: what a press did, which stays on the row until the next press
    /// there; lasting notes are read from the game each time (they go when it starts, from
    /// anywhere).
    fn game_note_on_download(&mut self, key: &str, keep: Option<(&str, bool)>) {
        let rows: Vec<String> = self.played_from.iter().filter(|(_, game)| *game == key).map(|(row, _)| row.clone()).collect();
        if rows.is_empty() { return; }
        if self.overlay == Overlay::Downloads || self.stack.iter().any(|s| s.0 == Overlay::Downloads) {
            if let Some((text, warn)) = keep {
                for row in rows { self.dl_notes.insert(row, (one_line(text), warn)); }
            }
            self.push_downloads();
        } else {
            self.played_from.retain(|_, game| game != key);
        }
    }

    fn push_game_notes(&mut self) {
        self.push_hero();
        if self.hub.is_some() {
            self.push_hub();
        }
    }

    /// A brief note only for the game shown now.
    pub fn keep_brief_notes_for(&mut self, key: &str) {
        if self.brief_note.as_ref().is_some_and(|(k, _, _)| k != key) { self.brief_note = None; }
    }

    /// The note under a game's buttons: what was just pressed, else what lasts.
    pub fn game_note(&self, key: &str) -> Option<(String, bool)> {
        match &self.brief_note {
            Some((k, text, warn)) if k == key => Some((text.clone(), *warn)),
            _ => self.game_notes.get(key).cloned(),
        }
    }

    /// A game's key for its notes: an installed game's folder id, else its catalog id.
    pub fn game_key(&self, t: Target) -> String {
        t.local.map(|l| self.locals[l].l.id.clone()).or_else(|| t.game.map(|g| format!("catalog:{}", self.games[g].g.id))).unwrap_or_default()
    }

    pub fn set_status(&mut self, text: &str, busy: bool) {
        self.boot_status(text);
        // Nothing else to say: the line that stays (if any).
        let sticky = self.sticky_status.clone();
        let text = if text.is_empty() { sticky.as_str() } else { text };
        if self.status != text || self.status_busy != busy {
            self.status = text.to_string();
            self.status_busy = busy;
            let ui = self.ui();
            // The welcome screen reads the raw progress; the Home screen's line says what it's for.
            ui.st().set_status(crate::words::status(text).into());
            ui.st().set_status_busy(busy);
        }
    }
}

pub fn open_url(url: &str) {
    #[cfg(windows)]
    crate::util::shell_open(std::ffi::OsStr::new(url));
    #[cfg(unix)]
    let _ = std::process::Command::new("xdg-open")
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub fn target_name(app: &App, t: Target) -> String {
    t.local.map(|l| app.locals[l].name.clone()).or_else(|| t.game.map(|g| app.games[g].name.clone())).unwrap_or_default()
}

pub fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}


/// The emulator build a game runs on, recorded with its rating: KytyPS5's for PS5 games,
/// shadPS4's release for PS4 games. Can take a moment for a custom KytyPS5: call off the UI thread.
fn emulator_version(platform: crate::platform::Platform, kyty: &std::path::Path) -> String {
    match platform {
        crate::platform::Platform::Ps4 => crate::shad::pretty(&crate::shad::load_state().installed),
        crate::platform::Platform::Ps5 => crate::kyty::version_for(kyty),
        crate::platform::Platform::Pc => String::new(),
    }
}

/// Whether the Library lists a release: not one the launcher can't install (a PS5 PKG package,
/// or a release whose file list says so), except one you're downloading or have downloaded.
fn listed(g: &Game, downloaded: &HashSet<i64>) -> bool {
    !(g.is_pkg() || g.unsupported.is_some()) || downloaded.contains(&g.id)
}

/// Finds the catalog release an installed game is: a PC game by the topic it was installed from,
/// a PlayStation game by title ID, else by name, on the same platform only (a PC and a PS5
/// game of the same name are different games).
pub(crate) struct CatalogIndex {
    by_topic: HashMap<i64, usize>,
    by_tid: HashMap<String, usize>,
    by_name: HashMap<(crate::platform::Platform, String), usize>,
}

impl CatalogIndex {
    /// `games`: each release with its display name.
    pub(crate) fn new<'a>(games: impl Iterator<Item = (&'a crate::catalog::Game, &'a str)>) -> Self {
        let mut index = Self { by_topic: HashMap::new(), by_tid: HashMap::new(), by_name: HashMap::new() };
        for (i, (g, display)) in games.enumerate() {
            index.by_topic.insert(g.id, i);
            for id in std::iter::once(&g.title_id).chain(g.title_ids.iter()).filter(|id| !id.is_empty()) {
                index.by_tid.entry(id.clone()).or_insert(i);
            }
            index.by_name.entry((g.platform, norm(display))).or_insert(i);
            index.by_name.entry((g.platform, norm(&g.name))).or_insert(i);
        }
        index
    }

    pub(crate) fn find(&self, l: &LocalGame) -> Option<usize> {
        let topic = l.pc.as_ref().map(|m| m.topic).filter(|t| *t > 0);
        topic.and_then(|t| self.by_topic.get(&t).copied())
            .or_else(|| (!l.title_id.is_empty()).then(|| self.by_tid.get(&l.title_id).copied()).flatten())
            .or_else(|| self.by_name.get(&(l.platform, norm(&l.name))).copied())
    }
}

#[cfg(test)]
mod quit_tests {
    use super::*;

    #[test]
    fn only_ctrl_q_and_ctrl_w_are_quit_keys() {
        assert!(is_quit_key("q", true) && is_quit_key("w", true) && is_quit_key("Q", true));
        // Typing "wolverine" in the search box, or Ctrl+A to select it, is not quitting.
        assert!(!is_quit_key("w", false) && !is_quit_key("q", false));
        assert!(!is_quit_key("a", true) && !is_quit_key("\u{11}", true));
    }

    #[test]
    fn nothing_quits_on_swarmplayos() {
        assert!(!may_quit(true));
        assert!(may_quit(false));
    }
}

#[cfg(test)]
mod catalog_index_tests {
    use super::*;
    use crate::platform::Platform;

    #[test]
    fn ps5_pkg_releases_are_not_listed_unless_downloaded() {
        let release = |id: i64, title: &str, platform: Platform| crate::catalog::Game { id, title: title.into(), platform, ..Default::default() };
        let none = HashSet::new();
        assert!(!listed(&release(1, "[PS5] Diablo II: Resurrected [EUR / v01.039.000 / Retail / FPKG] [35.21 GB]", Platform::Ps5), &none));
        assert!(listed(&release(2, "[PS5] Stray [EUR / folder]", Platform::Ps5), &none));
        assert!(listed(&release(3, "[PS4] Firewatch [EUR / PKG]", Platform::Ps4), &none), "PS4 PKGs install");
        assert!(listed(&release(1, "[PS5] Diablo II: Resurrected [FPKG]", Platform::Ps5), &HashSet::from([1])), "already downloaded");
        let deb = crate::catalog::Game { unsupported: Some("it's a Debian package (.deb)".into()), ..release(4, "Some Game [Native]", Platform::Pc) };
        assert!(!listed(&deb, &none));
        assert!(listed(&deb, &HashSet::from([4])), "already downloaded");
    }

    #[test]
    fn installed_games_match_releases_of_their_own_platform() {
        let release = |id: i64, name: &str, platform: Platform| crate::catalog::Game { id, name: name.into(), platform, ..Default::default() };
        let games = [release(1, "Hollow Knight", Platform::Ps5), release(2, "Hollow Knight", Platform::Pc), release(3, "Celeste", Platform::Ps5)];
        let index = CatalogIndex::new(games.iter().map(|g| (g, g.name.as_str())));
        let local = |name: &str, platform: Platform| LocalGame { name: name.into(), platform, ..Default::default() };
        assert_eq!(index.find(&local("Hollow Knight", Platform::Pc)), Some(1));
        assert_eq!(index.find(&local("Hollow Knight", Platform::Ps5)), Some(0));
        assert_eq!(index.find(&local("Celeste", Platform::Pc)), None, "no PC release of it: not the PS5 one");
    }
}

/// When to retry downloads that failed for lack of network. A network that answers GitHub's name
/// but not its downloads mustn't be retried every 20 s: 20 s, 40 s, 80 s … up to 30 min while
/// retries keep failing. Once the network is seen down, or downloads have worked for 5 minutes
/// since the last retry, the next outage is a new one, retried after 20 s again.
#[derive(Default)]
pub struct NetRetry {
    retries: u32,
    next: f64,
    last: f64,
}

impl NetRetry {
    /// Called every 20 s: whether to check the network now (`down`: a download failed for lack of it).
    pub fn due(&mut self, now: f64, down: bool) -> bool {
        if !down && self.retries > 0 && now - self.last >= 300.0 {
            *self = Self::default();
        }
        down && now >= self.next
    }
    /// The network is down (not just the downloads failing).
    pub fn offline(&mut self) {
        *self = Self::default();
    }
    /// It's up: the failed downloads are being retried now.
    pub fn retrying(&mut self, now: f64) {
        self.next = now + (20.0 * 2f64.powi(self.retries.min(7) as i32)).min(1800.0);
        self.retries += 1;
        self.last = now;
    }
}

/// Which artwork a game shows. PC games: Steam's (from the catalog). PlayStation games: Sony's, by
/// title ID; a release without one (new releases from the daily refresh) or one Sony has no art
/// for gets Steam's, when the daily update found the game there, keeping whatever Sony does know
/// (rating, store page). Nothing at all: the Library shows a placeholder with the game's name.
pub fn pick_art(platform: crate::platform::Platform, steam: Option<&crate::catalog::Steam>, sony: Option<&Info>) -> Option<Info> {
    if platform == crate::platform::Platform::Pc {
        return steam.map(|steam| steam.info());
    }
    if sony.is_some_and(|i| !i.master.is_empty()) {
        return sony.cloned();
    }
    match (steam, sony) {
        (Some(steam), Some(s)) => {
            let mut m = steam.info();
            m.rating = s.rating.clone();
            m.age = s.age.clone();
            if !s.store.is_empty() {
                m.store = s.store.clone();
            }
            Some(m)
        }
        (Some(steam), None) => Some(steam.info()),
        (None, sony) => sony.cloned(),
    }
}

#[cfg(test)]
mod net_retry_tests {
    use super::NetRetry;

    #[test]
    fn retries_back_off_while_failing_and_start_over_after_working() {
        let mut n = NetRetry::default();
        assert!(!n.due(0.0, false));
        assert!(n.due(0.0, true));
        // Up, but the retried downloads keep failing: 20 s, 40 s, 80 s.
        n.retrying(0.0);
        assert!(!n.due(19.0, true) && n.due(20.0, true));
        n.retrying(20.0);
        assert!(!n.due(59.0, true) && n.due(60.0, true));
        n.retrying(60.0);
        assert!(!n.due(139.0, true));
        // The last retry worked; ten minutes later the network drops: retried in 20 s, not 160.
        for t in (160..=660).step_by(20) {
            assert!(!n.due(t as f64, false));
        }
        assert!(n.due(680.0, true));
        // Seen down: back to the start too.
        n.retrying(680.0);
        n.offline();
        assert!(n.due(700.0, true));
    }
}

/// Releases with no artwork at all (a new upload whose details aren't read yet, a PS4 game packed
/// for PC) show another release's of the same game, from any console. Only the pictures: the text
/// may be about another edition.
pub fn borrow_art(games: &mut [GameV]) {
    let has_art = has_official_art;
    let mut donors = HashMap::<String, usize>::new();
    for (i, g) in games.iter().enumerate() {
        if !has_art(g) && g.g.cover.is_empty() {
            continue;
        }
        for key in [crate::game_groups::art_key(&g.name), crate::game_groups::art_key(&g.g.name)] {
            if key.is_empty() {
                continue;
            }
            // Official art beats a forum cover.
            let better = donors.get(&key).is_none_or(|&d| !has_art(&games[d]) && has_art(g));
            if better {
                donors.insert(key, i);
            }
        }
    }
    for i in 0..games.len() {
        if games[i].info.is_some() || !games[i].g.cover.is_empty() {
            continue;
        }
        let Some(&d) = [&games[i].name, &games[i].g.name].iter().find_map(|n| donors.get(&crate::game_groups::art_key(n))) else { continue };
        lend_art(games, d, i);
    }
}

fn has_official_art(g: &GameV) -> bool {
    g.info.as_ref().is_some_and(|i| !i.portrait.is_empty() || !i.master.is_empty())
}

/// Release `to` shows `from`'s pictures.
fn lend_art(games: &mut [GameV], from: usize, to: usize) {
    let (donor, platform) = (&games[from], games[to].g.platform);
    let info = donor.info.as_ref().filter(|_| has_official_art(donor)).map(|i| Info {
        source: i.source.clone(), master: i.master.clone(), hub: i.hub.clone(), logo: i.logo.clone(), portrait: i.portrait.clone(),
        bg: i.bg.clone(), banner: i.banner.clone(), ..Default::default()
    });
    // PS4 box art has a blue "PS4" band, cut only from PS4 cards.
    let cover = (info.is_none() && (donor.g.platform != crate::platform::Platform::Ps4 || platform == crate::platform::Platform::Ps4))
        .then(|| donor.g.cover.clone());
    match (games[to].info.as_mut(), info) {
        // Its own store details stay; only the pictures come from the other release.
        (Some(own), Some(art)) => {
            (own.source, own.master, own.hub, own.logo, own.portrait, own.bg, own.banner) =
                (art.source, art.master, art.hub, art.logo, art.portrait, art.bg, art.banner);
        }
        (own, art) => if own.is_none() { games[to].info = art; },
    }
    if let Some(cover) = cover {
        games[to].g.cover = cover;
    }
}

/// What says two releases on a card are the same game, not a bundle or another title sharing
/// it: their names without edition notes (store name and site name; any one in common).
fn same_game_keys(g: &GameV) -> [String; 2] {
    [crate::game_groups::art_key(&g.name), crate::game_groups::art_key(&g.g.name)]
}

fn same_game(a: &[String; 2], b: &[String; 2]) -> bool {
    a.iter().any(|key| !key.is_empty() && b.contains(key))
}

/// What says which version line a release is on, worked out once per group: the same game and
/// edition (a Gold Edition or a Director's Cut carries its own content and numbers its own
/// patches; only bracketed notes don't count) on the same platform, both PC games native or both
/// through Wine (a Linux port numbers its own), a console game's same region (title ID, else
/// the region written), never a PKG (it can't be installed).
struct LineKey {
    /// The catalog's name, which says which edition a release is: the store's is often the
    /// base game's for every edition ("Far Cry 5" for the Gold Edition too).
    edition: String,
    ids: Vec<String>,
    /// The regions written, however spelled ("EUR (Europe)" and "PAL" are EU, "USA / EUR" is
    /// US and EU); none for "Region Free" or none written.
    regions: Vec<&'static str>,
    pkg: bool,
}

impl LineKey {
    fn of(g: &GameV) -> LineKey {
        let region = g.g.region.to_uppercase().replace("NTSC-J", "JP").replace("NTSC-U", "US");
        let mut regions: Vec<&'static str> = if region.contains("FREE") { Vec::new() } else {
            region.split(|c: char| !c.is_ascii_alphabetic()).filter_map(|w| Some(match w {
                "US" | "USA" | "UAS" | "AMERICA" => "US",
                "EU" | "EUR" | "EURO" | "EUROPE" | "PAL" => "EU",
                "JP" | "JPN" | "JAP" | "JAPAN" => "JP",
                "AS" | "ASIA" => "AS",
                "KR" | "KOR" | "KOREA" => "KR",
                "HK" | "CN" | "CHN" | "CHINA" => "CN",
                "UK" | "GB" => "UK",
                "RU" | "RUS" => "RU",
                "AU" => "AU",
                _ => return None,
            })).collect()
        };
        regions.dedup();
        LineKey { edition: edition(&g.g.name), ids: g.g.valid_title_ids(), regions, pkg: g.g.is_pkg() }
    }
}

/// A catalog name's edition: without notes in brackets, versions or backports ("Barotrauma
/// 1.0.21.0", "Game v2", "Astroneer + BP 5.05"; a title's own number stays: "Kingdom Hearts HD
/// 1.5 ReMIX"), and without a repeat of the name or a language beside it ("Patapon Remastered /
/// EN / v1.01" is Patapon Remastered).
fn edition(name: &str) -> String {
    static VERSION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:\+\s*)?\b(?:bp|backport)\s*\d+\.\d+|\bv\.?\d+(?:\.\d+)*\b|\b(?:build|update|patch)\s*#?\d+\b|\b\d+(?:\.\d+){2,}\b|\b\d+\.\d+\s*$").unwrap()
    });
    let name = crate::game_groups::strip_notes(name);
    let mut parts: Vec<String> = Vec::new();
    for (n, part) in VERSION.replace_all(&name, " ").split('/').enumerate() {
        let part = part.trim();
        let key = norm(part);
        // "Dex" is a game; "EN" after it is its language.
        let language = n > 0 && part.len() <= 3 && part.chars().all(|c| c.is_ascii_alphabetic());
        if !key.is_empty() && !language && !parts.contains(&key) {
            parts.push(key);
        }
    }
    parts.join(" ")
}

fn one_version_line(a: (&GameV, &LineKey), b: (&GameV, &LineKey)) -> bool {
    let ((a, ka), (b, kb)) = (a, b);
    let same_region = a.g.platform == crate::platform::Platform::Pc || if !ka.ids.is_empty() && !kb.ids.is_empty() {
        ka.ids.iter().any(|id| kb.ids.contains(id))
    } else {
        ka.regions.is_empty() || kb.regions.is_empty() || ka.regions.iter().any(|r| kb.regions.contains(r))
    };
    a.g.platform == b.g.platform && a.g.wine == b.g.wine && !ka.pkg && !kb.pkg
        && same_region && !ka.edition.is_empty() && ka.edition == kb.edition
}

/// Each release with a newer version of its game on its version line points at the newest one
/// someone shares, else the newest (`GameV::newer`), and is `outdated` when a newer one can be
/// downloaded; the newest that can be downloaded is `newest`. Versions are compared only with
/// their own kind (numbers with numbers, builds with builds, update counts with counts); a
/// release whose version can't be read, or whose newer ones can't be downloaded at all, is
/// never called older.
pub fn mark_newer_versions(games: &mut [GameV], groups: &[Vec<usize>]) {
    use crate::words::Availability;
    use std::cmp::Ordering::{Equal, Greater};
    for members in groups.iter().filter(|m| m.len() > 1) {
        let keys: Vec<LineKey> = members.iter().map(|&m| LineKey::of(&games[m])).collect();
        let downloadable = |p: usize| !games[p].g.magnet.is_empty();
        let marks: Vec<(usize, Option<usize>, bool, bool)> = (0..members.len()).filter_map(|k| {
            let i = members[k];
            let mine = games[i].version.as_ref().filter(|_| !keys[k].pkg)?;
            let line: Vec<usize> = (0..members.len()).filter(|&d| one_version_line((&games[members[d]], &keys[d]), (&games[i], &keys[k])))
                .map(|d| members[d]).collect();
            let compare = |p: usize| games[p].version.as_ref().and_then(|v| v.compare(mine));
            let newer: Vec<usize> = line.iter().copied().filter(|&p| downloadable(p) && compare(p) == Some(Greater)).collect();
            let newest = |p: &usize| (games[*p].version.as_ref(), games[*p].g.id);
            let shared = newer.iter().copied().filter(|&p| Availability::of(games[p].g.seeders) != Availability::None).max_by_key(newest);
            let named = shared.or_else(|| newer.iter().copied().max_by_key(newest));
            // The newest of a line that has older ones too: nothing above it, downloadable or not.
            let top = downloadable(i) && !line.iter().any(|&p| compare(p) == Some(Greater))
                && line.iter().any(|&p| compare(p).is_some_and(|o| o != Equal));
            Some((i, named, shared.is_some(), top))
        }).collect();
        for (i, newer, outdated, newest) in marks {
            (games[i].newer, games[i].outdated, games[i].newest) = (newer, outdated, newest);
        }
    }
}

/// A release's page says what its own details lack from the same game's other releases: its
/// versions for other platforms, by the same name without edition notes, not a bundle or
/// another title it's grouped with. Same platform first. Its store page, release date, region
/// and publisher stay its own, and nothing goes over its own catalog text or genres. Returns the
/// releases that got genres, whose filters and search need them too.
pub fn share_group_details(games: &mut [GameV], groups: &[Vec<usize>]) -> Vec<usize> {
    let mut got_genres = Vec::new();
    for members in groups.iter().filter(|m| m.len() > 1) {
        let keys: Vec<[String; 2]> = members.iter().map(|&m| same_game_keys(&games[m])).collect();
        // Worked out from the details as loaded, then filled in, so the order doesn't matter.
        let filled: Vec<(usize, Info)> = members.iter().enumerate().filter_map(|(k, &i)| {
            if games[i].info.as_ref().is_some_and(|info| !lacks_details(info, &games[i].g)) {
                return None;
            }
            let mut donors: Vec<usize> = (0..members.len())
                .filter(|&d| d != k && games[members[d]].info.is_some() && same_game(&keys[d], &keys[k]))
                .collect();
            donors.sort_by_key(|&d| games[members[d]].g.platform != games[i].g.platform);
            let donors: Vec<&Info> = donors.iter().filter_map(|&d| games[members[d]].info.as_ref()).collect();
            if donors.is_empty() {
                return None;
            }
            let g = &games[i].g;
            let mut info = games[i].info.clone().unwrap_or_default();
            // A release without details gets some only when there were some to lend.
            let filled = fill_details(&mut info, !g.description.is_empty() || !g.excerpt.is_empty(), !g.genres.is_empty(), &donors);
            filled.then_some((i, info))
        }).collect();
        for (i, info) in filled {
            if games[i].info.as_ref().is_none_or(|own| own.genres.is_empty()) && !info.genres.is_empty() {
                got_genres.push(i);
            }
            games[i].info = Some(info);
        }
    }
    got_genres
}

/// Fill what `info` lacks from `others` (other releases of the same game, the first to have
/// each detail lending it). The About comes whole from one release (its long text with its short
/// one, unless there's an own), never over the release's own catalog text (`own_text`); genres
/// never over its own (`own_genres`); a trailer with its poster. Store page, release date,
/// region, publisher and pictures (see `borrow_group_art`) aren't touched. True when anything
/// was filled.
pub fn fill_details(info: &mut Info, own_text: bool, own_genres: bool, others: &[&Info]) -> bool {
    let mut filled = false;
    if !own_text && info.long.is_empty() {
        if let Some(o) = others.iter().find(|o| !o.long.is_empty()) {
            info.long = o.long.clone();
            if info.short.is_empty() {
                info.short = o.short.clone();
            }
            filled = true;
        } else if info.short.is_empty() {
            if let Some(o) = others.iter().find(|o| !o.short.is_empty()) {
                info.short = o.short.clone();
                filled = true;
            }
        }
    }
    if !own_genres && info.genres.is_empty() {
        if let Some(o) = others.iter().find(|o| !o.genres.is_empty()) {
            info.genres = o.genres.clone();
            filled = true;
        }
    }
    if info.rating.is_none() {
        info.rating = others.iter().find_map(|o| o.rating.clone());
        filled |= info.rating.is_some();
    }
    if info.age.is_none() {
        info.age = others.iter().find_map(|o| o.age.clone());
        filled |= info.age.is_some();
    }
    if info.players.is_none() {
        info.players = others.iter().find_map(|o| o.players.clone());
        filled |= info.players.is_some();
    }
    if info.shots.is_empty() {
        if let Some(o) = others.iter().find(|o| !o.shots.is_empty()) {
            info.shots = o.shots.clone();
            filled = true;
        }
    }
    if info.video.is_empty() {
        if let Some(o) = others.iter().find(|o| !o.video.is_empty()) {
            (info.video, info.poster) = (o.video.clone(), o.poster.clone());
            filled = true;
        }
    }
    filled
}

/// Whether `fill_details` could add anything to a release's details (cheap: no copy).
fn lacks_details(info: &Info, g: &Game) -> bool {
    let own_text = !g.description.is_empty() || !g.excerpt.is_empty();
    (!own_text && info.long.is_empty()) || (g.genres.is_empty() && info.genres.is_empty()) || info.rating.is_none()
        || info.age.is_none() || info.players.is_none() || info.shots.is_empty() || info.video.is_empty()
}

/// A release without official pictures shows another of its game's (by another name: "Hades +
/// Original Soundtrack Bundle" on PC is Hades): official art beats a forum cover, which often
/// doesn't load; a forum cover is only lent to a release with no picture at all.
pub fn borrow_group_art(games: &mut [GameV], groups: &crate::game_groups::Groups) {
    for members in &groups.members {
        // A portrait (the card's shape) first, then any official art, then a forum cover.
        let portrait = |g: &GameV| g.info.as_ref().is_some_and(|i| !i.portrait.is_empty());
        let Some(donor) = members.iter().copied().filter(|&i| has_official_art(&games[i]) || !games[i].g.cover.is_empty())
            .max_by_key(|&i| (portrait(&games[i]), has_official_art(&games[i]), std::cmp::Reverse(i))) else { continue };
        let official = has_official_art(&games[donor]);
        for &i in members {
            if !has_official_art(&games[i]) && (official || games[i].g.cover.is_empty()) {
                lend_art(games, donor, i);
            }
        }
    }
}

#[cfg(test)]
mod art_tests {
    use super::*;
    use crate::platform::Platform;

    #[test]
    fn playstation_art_comes_from_sony_then_steam_pc_art_from_steam() {
        let steam = crate::catalog::Steam { appid: 686060, name: "Mewgenics".into(), assets: crate::catalog::SteamAssets {
            portrait: Some("https://steam/686060/library_600x900_2x.jpg".into()), ..Default::default() }, ..Default::default() };
        let sony = Info { name: "Stray".into(), master: "https://sony/master.png".into(), portrait: "https://sony/portrait.png".into(), ..Default::default() };
        let sony_bare = Info { name: "Mewgenics".into(), store: "https://store.playstation.com/x".into(),
            rating: Some(crate::psn::Rating { score: 4.5, total: 10 }), ..Default::default() };
        // Sony's art wins for PlayStation games.
        assert_eq!(pick_art(Platform::Ps5, Some(&steam), Some(&sony)).unwrap().portrait, "https://sony/portrait.png");
        // No Sony art: Steam's, with Sony's rating and store page kept.
        let mixed = pick_art(Platform::Ps5, Some(&steam), Some(&sony_bare)).unwrap();
        assert_eq!((mixed.portrait.as_str(), mixed.store.as_str()), ("https://steam/686060/library_600x900_2x.jpg", "https://store.playstation.com/x"));
        assert!(mixed.rating.is_some());
        assert_eq!(pick_art(Platform::Ps4, Some(&steam), None).unwrap().source.as_deref(), Some("steam"));
        // Neither: nothing (the Library shows the name instead).
        assert!(pick_art(Platform::Ps5, None, None).is_none());
        // PC games: Steam only, even if a title ID happened to match something.
        assert_eq!(pick_art(Platform::Pc, Some(&steam), Some(&sony)).unwrap().source.as_deref(), Some("steam"));
        assert!(pick_art(Platform::Pc, None, Some(&sony)).is_none());
    }

    #[test]
    fn releases_without_art_borrow_another_releases_pictures() {
        let game = |name: &str, platform: Platform, cover: &str, info: Option<Info>| GameV {
            g: Game { name: name.into(), platform, cover: cover.into(), ..Default::default() }, info, name: name.into(),
            buckets: vec![], search: Default::default(), rel_day: 0, is_new: false, local: None, version: None, version_shown: None, newer: None, outdated: false, newest: false,
        };
        let sony = Info { master: "https://sony/bb.png".into(), short: "About Bloodborne.".into(), ..Default::default() };
        let mut games = vec![
            game("Bloodborne Game of the Year Edition (Complete Edition)", Platform::Ps4, "https://forum/bb-ps4.png", Some(sony)),
            game("Bloodborne: Game of the Year", Platform::Pc, "", None),
            game("Toy Story 3", Platform::Ps4, "https://forum/ts3-ps4.png", None),
            game("Toy Story 3", Platform::Pc, "", None),
            game("Hollow Knight", Platform::Pc, "https://forum/hk.jpg", None),
            game("Hollow Knight", Platform::Ps5, "", None),
            game("Unknown Game", Platform::Ps5, "", None),
        ];
        borrow_art(&mut games);
        let bb = games[1].info.as_ref().unwrap();
        assert_eq!((bb.master.as_str(), bb.short.as_str()), ("https://sony/bb.png", ""), "pictures only");
        assert_eq!(games[3].g.cover, "", "a PS4 band never lands on a PC card");
        assert_eq!(games[5].g.cover, "https://forum/hk.jpg");
        assert!(games[6].info.is_none() && games[6].g.cover.is_empty());
    }
    #[test]
    fn a_games_details_are_shared_by_its_versions_only() {
        let game = |name: &str, platform: Platform, info: Option<Info>| GameV {
            g: Game { name: name.into(), platform, ..Default::default() }, info, name: name.into(),
            buckets: vec![], search: Default::default(), rel_day: 0, is_new: false, local: None, version: None, version_shown: None, newer: None, outdated: false, newest: false,
        };
        let ps4 = Info { long: "About Ghost.".into(), short: "Ghost.".into(), rating: Some(crate::psn::Rating { score: 4.6, total: 330 }),
            shots: vec!["ps4.jpg".into()], video: "ps4.mp4".into(), poster: "ps4-poster.jpg".into(), store: "https://store/ps4".into(),
            release: "2021".into(), publisher: "Sony Interactive Entertainment".into(), ..Default::default() };
        let pc = Info { store: "https://steam/pc".into(), release: "2024".into(), publisher: "PlayStation Publishing".into(), ..Default::default() };
        let ps5 = Info { shots: vec!["ps5.jpg".into()], ..Default::default() };
        let mut games = vec![
            game("Ghost of Tsushima", Platform::Ps4, Some(ps4)),
            game("Ghost of Tsushima DIRECTOR'S CUT", Platform::Pc, Some(pc)),
            game("Ghost of Tsushima: Director's Cut", Platform::Ps5, Some(ps5)),
            game("Ghost of Tsushima: Legends Soundtrack Collection", Platform::Pc, None),
            game("Ghost of Tsushima", Platform::Pc, Some(Info { long: "About it on PC.".into(), ..Default::default() })),
        ];
        // The soundtrack shares the card (say by title ID) but is no version of the game.
        assert_eq!(share_group_details(&mut games, &[vec![0, 1, 2, 3, 4]]), Vec::<usize>::new(), "no genres to share here");
        let pc = games[1].info.as_ref().unwrap();
        // Another PC release's About first; what no PC release has comes from the PS4's.
        assert_eq!((pc.long.as_str(), pc.rating.as_ref().map(|r| r.total)), ("About it on PC.", Some(330)));
        assert_eq!((pc.video.as_str(), pc.poster.as_str()), ("ps4.mp4", "ps4-poster.jpg"), "a trailer comes with its poster");
        // Its own store page, release date and publisher.
        assert_eq!((pc.store.as_str(), pc.release.as_str(), pc.publisher.as_str()), ("https://steam/pc", "2024", "PlayStation Publishing"));
        // A release's own screenshots stay its own.
        assert_eq!(games[2].info.as_ref().unwrap().shots, ["ps5.jpg"]);
        assert!(games[3].info.is_none(), "another title on the card lends nothing");
        // Nothing to lend: a release without details stays without.
        let mut bare = vec![game("Hades", Platform::Ps5, Some(Info { portrait: "art.jpg".into(), ..Default::default() })), game("Hades", Platform::Pc, None)];
        share_group_details(&mut bare, &[vec![0, 1]]);
        assert!(bare[1].info.is_none());
        // A release that gets genres is told, so its genre filters and search can have them.
        let mut games = vec![
            game("Hades", Platform::Ps5, Some(Info { genres: vec!["Action".into()], ..Default::default() })),
            game("Hades", Platform::Pc, None),
        ];
        assert_eq!(share_group_details(&mut games, &[vec![0, 1]]), [1]);
    }

    #[test]
    fn editions_and_regions_however_written() {
        assert_eq!(edition("Patapon Remastered / EN / v1.01"), edition("Patapon Remastered"));
        assert_eq!(edition("Star Wars Jedi: Survivor/Star Wars Jedi: Survivor"), edition("Star Wars Jedi: Survivor"));
        assert_ne!(edition("Far Cry 5 / Gold Edition"), edition("Far Cry 5"));
        assert_eq!((edition("Barotrauma 1.0.21.0"), edition("Astroneer + BP 5.05"), edition("Dex")), (edition("Barotrauma 1.7.7.0"), edition("Astroneer"), "dex".into()));
        assert_eq!((edition("Game v2"), edition("Factorio Build 12345"), edition("Game 1.05")), (edition("Game v3"), edition("Factorio"), edition("Game")));
        assert_ne!(edition("Kingdom Hearts HD 1.5 ReMIX"), edition("Kingdom Hearts HD 2.5 ReMIX"));
        let regions = |region: &str| {
            let mut g = GameV { g: Game { region: region.into(), ..Default::default() }, info: None, name: String::new(),
                buckets: vec![], search: Default::default(), rel_day: 0, is_new: false, local: None,
                version: None, version_shown: None, newer: None, outdated: false, newest: false };
            g.g.name = "Game".into();
            LineKey::of(&g).regions
        };
        assert_eq!((regions("EUR (Europe)"), regions("PAL"), regions("USA / EUR")), (vec!["EU"], vec!["EU"], vec!["US", "EU"]));
        assert_eq!((regions("Region free USA edition"), regions("USA (Adapted for EUR languages)")), (vec![], vec!["US", "EU"]));
        assert_eq!((regions("NTSC-J"), regions("NTSC-U"), regions("NTSC")), (vec!["JP"], vec!["US"], vec![]));
    }

    #[test]
    fn an_older_version_points_at_the_newest() {
        let game = |id: i64, platform: Platform, version: &str| GameV {
            g: Game { id, name: "Far Cry 5".into(), platform, version: version.into(), magnet: "magnet:?xt=test".into(), ..Default::default() },
            info: None, name: "Far Cry 5".into(),
            buckets: vec![], search: Default::default(), rel_day: 0, is_new: false, local: None,
            version: crate::game_groups::parse_version(version), version_shown: crate::game_groups::read_version(version).map(|(_, s)| s), newer: None, outdated: false, newest: false,
        };
        let mut games = vec![
            game(1, Platform::Ps4, "1.19"), game(2, Platform::Ps4, "1.12 (dated 01.02.2019)"), game(3, Platform::Ps4, "N/A"),
            game(4, Platform::Pc, "1.0.6"), game(5, Platform::Pc, "Build 25734961"),
        ];
        mark_newer_versions(&mut games, &[vec![0, 1, 2, 3, 4]]);
        let newer: Vec<Option<usize>> = games.iter().map(|g| g.newer).collect();
        // 1.12 is older than 1.19 on PS4; no version can't be called older; PC's own versions
        // aren't comparable with each other (a version and a build) nor with PS4's.
        assert_eq!(newer, [None, Some(0), None, None, None]);
        assert!(games[1].outdated, "1.19 is shared (no count is no zero)");
        // Another title on the card (a sequel, a bundle) isn't an older version of this one; a
        // newer version nobody shares is named but doesn't push this one down; a PKG isn't compared.
        let named = |name: &str, version: &str, seeders: Option<u64>, title: &str| {
            let mut g = game(9, Platform::Ps4, version);
            (g.name, g.g.name, g.g.seeders, g.g.title) = (name.into(), name.into(), seeders, title.into());
            g
        };
        let mut games = vec![
            named("Alan Wake", "1.05", Some(5), ""), named("Alan Wake 2", "1.07", Some(5), ""),
            named("Far Cry 5", "1.12", Some(5), ""), named("Far Cry 5", "1.19", Some(0), ""),
            named("Astro Bot", "1.0", Some(5), ""), named("Astro Bot", "1.5", Some(5), "[PS5] Astro Bot [FPKG]"),
        ];
        for g in games.iter_mut().skip(4) {
            g.g.platform = Platform::Ps5;
        }
        mark_newer_versions(&mut games, &[vec![0, 1], vec![2, 3], vec![4, 5]]);
        assert_eq!(games.iter().map(|g| (g.newer, g.outdated)).collect::<Vec<_>>(),
            [(None, false), (None, false), (Some(3), false), (None, false), (None, false), (None, false)]);
        // The newest someone shares is the one named; a native port and a Windows build of a PC
        // game number their own versions.
        let mut games = vec![
            named("Hades", "1.12", Some(5), ""), named("Hades", "1.15", Some(5), ""), named("Hades", "1.19", Some(0), ""),
            named("Hades", "1.2.76", Some(5), ""), named("Hades", "1.3.0", Some(5), ""),
        ];
        for (i, g) in games.iter_mut().enumerate().skip(3) {
            (g.g.platform, g.g.wine) = (Platform::Pc, i == 4);
        }
        mark_newer_versions(&mut games, &[vec![0, 1, 2, 3, 4]]);
        assert_eq!(games.iter().map(|g| (g.newer, g.outdated)).collect::<Vec<_>>(),
            [(Some(1), true), (Some(2), false), (None, false), (None, false), (None, false)]);
        // A newer one with nothing to download it from doesn't count; update counts compare
        // among themselves even where numbered versions are most.
        let mut games = vec![named("Hades", "1.12", Some(5), ""), named("Hades", "1.19", Some(5), ""),
            named("Hades", "Update 8", Some(5), ""), named("Hades", "Update 10", Some(5), ""), named("Hades", "1.05", Some(5), "")];
        games[1].g.magnet.clear();
        mark_newer_versions(&mut games, &[vec![0, 1, 2, 3, 4]]);
        assert_eq!(games.iter().map(|g| g.newer).collect::<Vec<_>>(), [None, None, Some(3), None, Some(0)]);
        // A console game's regions number their own patches: USA 1.12 isn't older than JP 1.19,
        // but another USA upload of 1.15 is newer.
        let mut games = vec![named("Hades", "1.12", Some(5), ""), named("Hades", "1.19", Some(5), ""), named("Hades", "1.15", Some(5), "")];
        (games[0].g.title_id, games[1].g.title_id, games[2].g.title_id) = ("CUSA00001".into(), "CUSA10001".into(), "CUSA00001".into());
        mark_newer_versions(&mut games, &[vec![0, 1, 2]]);
        assert_eq!(games.iter().map(|g| g.newer).collect::<Vec<_>>(), [Some(2), None, None]);
        // The newest of a line is said to be so: twins both, a copy with nothing to download it
        // from not, nor a release with nothing older beside it.
        let mut games = vec![named("Hades", "1.12", Some(5), ""), named("Hades", "1.19", Some(5), ""),
            named("Hades", "1.19", Some(5), ""), named("Hades", "1.19", Some(5), "")];
        games[3].g.magnet.clear();
        mark_newer_versions(&mut games, &[vec![0, 1, 2, 3]]);
        assert_eq!(games.iter().map(|g| g.newest).collect::<Vec<_>>(), [false, true, true, false]);
        let mut alone = vec![named("Hades", "1.19", Some(5), ""), named("Hades", "1.19", Some(5), "")];
        mark_newer_versions(&mut alone, &[vec![0, 1]]);
        assert!(alone.iter().all(|g| !g.newest));
        // A Gold Edition (with its DLC) isn't an older Far Cry 5; regions written without title
        // IDs are apart; a higher version nobody can download keeps "newest" from the one below.
        let mut gold = named("Far Cry 5", "1.12", Some(5), "");
        // Steam calls the Gold Edition "Far Cry 5" too.
        gold.g.name = "Far Cry 5: Gold Edition".into();
        let mut games = vec![named("Far Cry 5", "1.19", Some(5), ""), gold,
            named("Hades", "1.12", Some(5), ""), named("Hades", "1.19", Some(5), ""),
            named("Doom", "1.05", Some(5), ""), named("Doom", "1.12", Some(5), ""), named("Doom", "1.19", Some(5), "")];
        (games[2].g.region, games[3].g.region) = ("USA".into(), "JPN".into());
        games[6].g.magnet.clear();
        mark_newer_versions(&mut games, &[vec![0, 1], vec![2, 3], vec![4, 5, 6]]);
        assert_eq!(games.iter().map(|g| (g.newer, g.newest)).collect::<Vec<_>>(),
            [(None, false), (None, false), (None, false), (None, false), (Some(5), false), (None, false), (None, false)]);
    }

    #[test]
    fn a_releases_own_text_and_genres_are_never_replaced() {
        let other = Info { long: "Their About.".into(), short: "Theirs.".into(), genres: vec!["RPG".into()], ..Default::default() };
        let mut own = Info::default();
        assert!(!fill_details(&mut own, true, true, &[&other]));
        assert!(own.long.is_empty() && own.short.is_empty() && own.genres.is_empty(), "the catalog's own text and genres show instead");
        // The About is one release's: a short line alone listed first doesn't come with another's long text.
        let blurb = Info { short: "Bundle blurb.".into(), ..Default::default() };
        let full = Info { short: "Ghost.".into(), long: "About Ghost.".into(), ..Default::default() };
        let mut own = Info::default();
        fill_details(&mut own, false, false, &[&blurb, &full]);
        assert_eq!((own.short.as_str(), own.long.as_str()), ("Ghost.", "About Ghost."));
        // Its own short line stays with the long text it lacked.
        let mut own = Info { short: "Mine.".into(), ..Default::default() };
        fill_details(&mut own, false, false, &[&other]);
        assert_eq!((own.long.as_str(), own.short.as_str(), own.genres.len()), ("Their About.", "Mine.", 1));
    }
}

//! The Media gallery: the screenshots (Pictures/SwarmPlay/<game>/) and the recordings
//! (Videos/SwarmPlay/<game>/) taken in games, newest first, in SwarmPlay's own viewer. A recording
//! shows as a still taken from it (made once, in the cache) and plays in the trailer player, or in
//! the desktop's own player without libmpv. The page has them under the date they were taken
//! (`lay_out`), Options for one (`media_menu`), and several can be chosen to delete at once.
//!
//! Recording: the Record card on the in-game panel, or Share held down, starts and stops it
//! (src/overlay.rs does the recording on each desktop).

use crate::sys::libc;
use crate::app::*;
use crate::audio::{self, Sound};
use crate::util;
use slint::{Model, VecModel};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use tr::tr;

const PICTURES: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const VIDEOS: [&str; 3] = ["webm", "mp4", "mkv"];
/// How many the gallery holds at most (the newest).
const MOST: usize = 500;

/// Where screenshots go: Pictures/SwarmPlay.
pub fn pictures_dir() -> PathBuf {
    user_dir("XDG_PICTURES_DIR", "PICTURES", "~/Pictures").join("SwarmPlay")
}

/// Where recordings go: Videos/SwarmPlay.
pub fn videos_dir() -> PathBuf {
    user_dir("XDG_VIDEOS_DIR", "VIDEOS", "~/Videos").join("SwarmPlay")
}

/// Windows: the Pictures / Videos folder Explorer shows (it may be moved, to OneDrive or another
/// drive), else the English name under the profile.
#[cfg(windows)]
fn user_dir(_var: &str, key: &str, fallback: &str) -> PathBuf {
    use windows_sys::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Pictures, FOLDERID_Videos};
    let id = if key == "PICTURES" { &FOLDERID_Pictures } else { &FOLDERID_Videos };
    let mut path = std::ptr::null_mut();
    let found = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut path) } >= 0 && !path.is_null();
    let dir = found.then(|| unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(path, len)))
    });
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(path.cast()) };
    dir.unwrap_or_else(|| util::expand_home(fallback))
}

/// The user's Pictures / Videos folder: the environment's, else user-dirs.dirs (the folder in the
/// person's language, "Imagens"), else the English name.
#[cfg(unix)]
fn user_dir(var: &str, key: &str, fallback: &str) -> PathBuf {
    if let Some(p) = std::env::var_os(var) { return PathBuf::from(p); }
    let dirs = std::fs::read_to_string(util::expand_home("~/.config/user-dirs.dirs")).unwrap_or_default();
    from_user_dirs(&dirs, key).map(|p| util::expand_home(&p)).unwrap_or_else(|| util::expand_home(fallback))
}

/// `XDG_PICTURES_DIR="$HOME/Imagens"` → `~/Imagens`.
#[cfg_attr(not(unix), allow(dead_code))]
fn from_user_dirs(text: &str, key: &str) -> Option<String> {
    let want = format!("XDG_{key}_DIR=");
    let line = text.lines().map(str::trim).find(|l| l.starts_with(&want))?;
    let v = line[want.len()..].trim().trim_matches('"');
    let v = v.strip_prefix("$HOME").map(|rest| format!("~{rest}")).unwrap_or_else(|| v.to_string());
    (v != "~" && v != "~/" && !v.is_empty()).then_some(v)
}

fn ext_in(p: &Path, list: &[&str]) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| list.contains(&x.to_ascii_lowercase().as_str()))
}

pub fn is_video(p: &str) -> bool {
    ext_in(Path::new(p), &VIDEOS)
}

/// Every screenshot and recording under `roots` (their game folders included), newest first.
pub fn list(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    for root in roots {
        // The folder itself and one level down (a folder per game).
        let mut todo = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = todo.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    if depth == 0 { todo.push((p, 1)); }
                } else if ft.is_file() && (ext_in(&p, &PICTURES) || ext_in(&p, &VIDEOS)) {
                    if let Ok(t) = e.metadata().and_then(|m| m.modified()) { found.push((t, p)); }
                }
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().take(MOST).map(|(_, p)| p).collect()
}

/// The game a capture is from: its folder's name, unless it's straight in SwarmPlay's folder.
pub fn game_of(p: &Path) -> Option<String> {
    let parent = p.parent()?;
    let name = parent.file_name()?.to_string_lossy().into_owned();
    (name != "SwarmPlay").then_some(name)
}

/// "God of War · Nov 26, 2026 22:03" under the picture.
pub fn caption(p: &Path) -> String {
    let when = std::fs::metadata(p).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| {
            let t = d.as_secs() as libc::time_t;
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            unsafe { libc::localtime_r(&t, &mut tm) };
            format!("{} {}", crate::i18n::date(tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32), crate::i18n::clock(tm.tm_hour as u32, tm.tm_min as u32))
        })
        .unwrap_or_default();
    match game_of(p) {
        Some(g) if !when.is_empty() => format!("{g} · {when}"),
        Some(g) => g,
        None => when,
    }
}

/// Where a recording's still is kept (made by `make_stills`).
pub fn still_of(video: &Path) -> PathBuf {
    let stamp = std::fs::metadata(video).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    util::cache_dir().join("media-stills").join(format!("{}.png", util::sha1_hex(&format!("{}#{stamp}", video.display()))))
}

/// How long a recording runs, in seconds, as found when its still was made.
pub fn length_of(video: &Path) -> Option<u64> {
    std::fs::read_to_string(still_of(video).with_extension("txt")).ok()?.trim().parse::<f64>().ok().map(|s| s.round() as u64)
}

/// "1:05", "12:40", "1:02:03".
pub fn fmt_length(secs: u64) -> String {
    if secs >= 3600 { format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) } else { format!("{}:{:02}", secs / 60, secs % 60) }
}

/// A still (and the length) of each recording that has none yet, in the background
/// (ffmpegthumbnailer, else ffmpeg; ffprobe for the length); `done` runs on the UI thread once
/// any was made.
pub fn make_stills(videos: Vec<PathBuf>, done: impl FnOnce(&mut App) + Send + 'static) {
    let todo: Vec<(PathBuf, PathBuf)> = videos.into_iter().map(|v| { let s = still_of(&v); (v, s) }).filter(|(_, s)| !s.is_file()).collect();
    if todo.is_empty() { return; }
    std::thread::Builder::new().name("media-stills".into()).spawn(move || {
        use std::process::{Command, Stdio};
        let mut made = false;
        for (video, still) in todo {
            if let Some(dir) = still.parent() { let _ = std::fs::create_dir_all(dir); }
            let (v, s) = (video.to_string_lossy(), still.to_string_lossy());
            let quiet = |c: &mut Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            let ok = quiet(Command::new("ffmpegthumbnailer").args(["-i", &v, "-o", &s, "-s", "1280", "-t", "10%", "-c", "png"]))
                || quiet(Command::new("ffmpeg").args(["-y", "-loglevel", "error", "-ss", "1", "-i", &v, "-frames:v", "1", "-vf", "scale=1280:-2", &s]));
            let length = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1", &v])
                .stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|l| l.parse::<f64>().is_ok());
            if let Some(l) = length { let _ = std::fs::write(still.with_extension("txt"), l); }
            made |= ok && still.is_file();
        }
        if made { let _ = slint::invoke_from_event_loop(move || with_app(done)); }
    }).ok();
}

/// A file name for a capture taken now: "2026-11-29 21.04.33".
pub fn stamp_now() -> String {
    let tm = util::local_time();
    format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

/// A game's name as a folder name.
pub fn folder_for(game: &str) -> String {
    game.chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' }).collect::<String>().trim().to_string()
}

/// A recording going on: since when, of which game.
pub struct Recording {
    pub since: f64,
    pub game: String,
}

/// Tiles per row on the gallery page (ui/screens/media.slint's too).
pub const COLS: usize = 5;
/// Rows L2 and R2 go by: what a screen shows.
const PAGE: usize = 3;
/// Pictures are asked for this many rows either side of the chosen one, the rest as it gets near.
const NEAR: usize = 6;

/// What the page says about a capture, read once with its folder.
#[derive(Clone, Default, PartialEq, Debug)]
struct About {
    game: String,
    /// "10:03 PM" today and yesterday, "Nov 22" before.
    when: String,
    /// The heading it goes under: "Today", "Yesterday", "Nov 2026".
    date: String,
    length: String,
}

/// Where a capture is on the page: its row and column, and how many dates' headings are above it.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place { row: usize, col: usize, heads: usize }

/// The captures laid out, `COLS` to a row, each date (as many of them as `dates` says, in order)
/// starting a row of its own.
fn lay_out(dates: &[usize]) -> Vec<Place> {
    let mut at = Vec::new();
    let mut row = 0;
    for (d, n) in dates.iter().enumerate() {
        at.extend((0..*n).map(|i| Place { row: row + i / COLS, col: i % COLS, heads: d + 1 }));
        row += n.div_ceil(COLS);
    }
    at
}

/// Where the focus goes from `i`: along a row; up and down to the same column, or the last one of a
/// shorter row; L2 and R2 a screen at a time. None: it's at the edge.
fn step(at: &[Place], i: usize, a: Act) -> Option<usize> {
    let here = at.get(i)?;
    let rows = at.last()?.row;
    let on = |row: usize| at.iter().rposition(|p| p.row == row && p.col <= here.col);
    let to = match a {
        Act::Left if here.col > 0 => Some(i - 1),
        Act::Right => at.get(i + 1).filter(|n| n.row == here.row).map(|_| i + 1),
        Act::Up if here.row > 0 => on(here.row - 1),
        Act::Down if here.row < rows => on(here.row + 1),
        Act::PageUp => on(here.row.saturating_sub(PAGE)),
        Act::PageDown => on((here.row + PAGE).min(rows)),
        Act::First => Some(0),
        Act::Last => Some(at.len() - 1),
        _ => None,
    };
    to.filter(|to| *to != i)
}

fn local(t: SystemTime) -> Option<libc::tm> {
    let t = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    Some(tm)
}

/// The heading a day goes under and how its captures say when, next to `today` and `yesterday`
/// (each a year and a day of it).
fn dated(tm: &libc::tm, today: (i32, i32), yesterday: (i32, i32)) -> (String, String) {
    let day = (tm.tm_year, tm.tm_yday);
    let clock = || crate::i18n::clock(tm.tm_hour as u32, tm.tm_min as u32);
    if day == today { return (tr!("Today"), clock()); }
    if day == yesterday { return (tr!("Yesterday"), clock()); }
    let month = crate::i18n::month(tm.tm_mon as u32 + 1);
    (tr!("{month} {year}", month = month, year = tm.tm_year + 1900), tr!("{month} {day}", month = month, day = tm.tm_mday))
}

fn about(p: &Path) -> About {
    let day = |t: SystemTime| local(t).map_or((0, 0), |t| (t.tm_year, t.tm_yday));
    let now = SystemTime::now();
    let taken = std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(local);
    let (date, when) = taken.map(|tm| dated(&tm, day(now), day(now - Duration::from_secs(86400)))).unwrap_or_default();
    let length = if ext_in(p, &VIDEOS) { length_of(p).map(fmt_length).unwrap_or_default() } else { String::new() };
    About { game: game_of(p).unwrap_or_else(|| "SwarmPlay".into()), when, date, length }
}

/// A file as the `file://` address other programs are given it by.
#[cfg_attr(not(unix), allow(dead_code))]
fn uri_of(p: &Path) -> String {
    let mut s = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { s.push(b as char) } else { s.push_str(&format!("%{b:02X}")) }
    }
    s
}

/// The desktop's file manager on the capture, chosen in its folder; where it can't choose one, the folder.
fn show_in_folder(p: PathBuf) {
    std::thread::spawn(move || {
        #[cfg(unix)]
        {
            use std::process::{Command, Stdio};
            let shown = Command::new("dbus-send").args(["--session", "--print-reply", "--reply-timeout=4000", "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems", &format!("array:string:{}", uri_of(&p)), "string:"])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            if !shown { if let Some(dir) = p.parent() { let _ = Command::new("xdg-open").arg(dir).spawn(); } }
        }
        #[cfg(windows)]
        if let Some(dir) = p.parent() { crate::util::shell_open(dir.as_os_str()); }
    });
}

/// The Media gallery page: what's on it, and which filter.
#[derive(Default)]
pub struct MediaView {
    /// 0 All, 1 Screenshots, 2 Video clips.
    pub tab: i32,
    /// Everything found, newest first.
    pub all: Vec<String>,
    /// What the tab shows.
    pub items: Vec<String>,
    about: HashMap<String, About>,
    places: Vec<Place>,
    /// The tiles' image keys, to put pictures in as they arrive.
    keys: Vec<String>,
    /// The tiles on the page, changed in place (a list made anew would fade in again at each step).
    tiles: Rc<VecModel<crate::CaptureTile>>,
    /// Choosing several to delete, and those chosen.
    picking: bool,
    picked: HashSet<String>,
    /// What the delete card asks about.
    doomed: Vec<String>,
    /// The viewer is showing the gallery's (□ deletes, ✕ plays a recording), not a Game Hub's.
    pub viewing: bool,
    /// The viewer: its strip (in place too), the capture on its front layer, and which way the next comes from.
    pub strip: Rc<VecModel<crate::Shot>>,
    pub shown: Option<String>,
    pub dir: i32,
}

/// `rows` in `model`: only what differs is touched.
pub fn settle<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() { model.remove(model.row_count() - 1); }
    for (i, r) in rows.into_iter().enumerate() {
        match model.row_data(i) { Some(old) if old == r => {} Some(_) => model.set_row_data(i, r), None => model.push(r) }
    }
}

impl App {
    /// The Media gallery page, as a console's: every capture, newest first, in a grid.
    pub fn open_media(&mut self) {
        self.media_open(None);
    }

    /// The gallery, then `at` full screen when it's in it. False when there's nothing yet.
    pub fn open_gallery_at(&mut self, at: Option<&str>) -> bool {
        self.media_open(at);
        at.is_some_and(|a| self.media_view.items.iter().any(|s| s == a)) || (at.is_none() && !self.media_view.items.is_empty())
    }

    fn media_open(&mut self, at: Option<&str>) {
        if self.overlay != Overlay::Media {
            // Over whatever is open, as the Library's page (a viewer of it goes first).
            if self.overlay == Overlay::Viewer { self.back(); }
            audio::play(Sound::Select);
            self.media_view.tab = 0;
            if self.overlay != Overlay::Media { self.push_overlay(Overlay::Media, Z_MEDIA, 0); }
        }
        self.media_pick_end();
        self.media_scan();
        if let Some(i) = at.and_then(|a| self.media_view.items.iter().position(|s| s == a)) {
            self.set_focus(Z_MEDIA, i as i32);
            self.media_view_open(i);
        }
    }

    /// The folders looked through again; the tab's items and the grid follow.
    pub fn media_scan(&mut self) {
        let all = list(&[pictures_dir(), videos_dir()]);
        let videos: Vec<PathBuf> = all.iter().filter(|p| ext_in(p, &VIDEOS)).cloned().collect();
        self.media_view.about = all.iter().map(|p| (p.to_string_lossy().into_owned(), about(p))).collect();
        self.media_view.all = all.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
        self.media_items();
        self.media_fresh();
        // The recordings' stills (and lengths) come in as they're made.
        make_stills(videos, |app| {
            for (p, a) in app.media_view.about.iter_mut().filter(|(p, _)| is_video(p)) { a.length = length_of(Path::new(p)).map(fmt_length).unwrap_or_default(); }
            app.media_push();
            if app.overlay == Overlay::Viewer && app.media_view.viewing { app.push_viewer(); }
        });
    }

    fn media_items(&mut self) {
        let v = &mut self.media_view;
        v.items = v.all.iter().filter(|p| match v.tab { 1 => !is_video(p), 2 => is_video(p), _ => true }).cloned().collect();
        v.places = lay_out(&v.dates().iter().map(|(_, n)| *n).collect::<Vec<_>>());
    }

    /// Another list on the page (opened, another tab): its tiles come in one after another.
    fn media_fresh(&mut self) {
        self.media_view.tiles = Default::default();
        self.ui().st().set_media_tiles(self.media_view.tiles.clone().into());
        self.media_push();
    }

    /// The grid, its dates and the tabs, to the screen.
    pub fn media_push(&mut self) {
        if !self.ui().st().get_media_open() { return; }
        let row = self.media_view.places.get(self.media_focus()).map_or(0, |p| p.row);
        let (mut tiles, mut keys) = (Vec::new(), Vec::new());
        for (i, path) in self.media_view.items.clone().into_iter().enumerate() {
            let r = crate::present::shot_req(&path, 480);
            let key = r.as_ref().map(|r| r.key.clone()).unwrap_or_default();
            let at = self.media_view.places[i];
            let near = at.row.abs_diff(row) <= NEAR;
            let img = if near { self.get_img(&r, crate::images::prio::TILE) } else { self.images.get(&key) };
            let about = self.media_view.about.get(&path).cloned().unwrap_or_default();
            tiles.push(crate::CaptureTile {
                loaded: img.is_some(), waiting: near && img.is_none() && r.is_some() && !self.images.has_failed(&key),
                image: img.unwrap_or_default(), video: is_video(&path), length: about.length.into(), label: about.game.into(), when: about.when.into(),
                row: at.row as i32, col: at.col as i32, heads: at.heads as i32, picked: self.media_view.picked.contains(&path),
            });
            keys.push(key);
        }
        let v = &mut self.media_view;
        v.keys = keys;
        settle(&v.tiles, tiles);
        let shots = v.all.iter().filter(|p| !is_video(p)).count();
        let (mut row, mut heads) = (0, Vec::new());
        for (i, (label, n)) in v.dates().into_iter().enumerate() {
            heads.push(crate::CaptureHead { label: label.into(), count: n.to_string().into(), row, heads: i as i32 });
            row += n.div_ceil(COLS) as i32;
        }
        let ui = self.ui();
        let st = ui.st();
        st.set_media_tab(self.media_view.tab);
        st.set_media_tabs(model(vec![
            tr!("All · {}", self.media_view.all.len()).into(),
            tr!("Screenshots · {}", shots).into(),
            tr!("Video clips · {}", self.media_view.all.len() - shots).into(),
        ]));
        st.set_media_heads(model(heads));
        st.set_media_rows(row);
        st.set_media_picking(self.media_view.picking);
        st.set_media_picked(tr!("{n} selected" | "{n} selected" % self.media_view.picked.len()).into());
    }

    /// The page's chosen tile, also while something is open over it.
    fn media_focus(&self) -> usize {
        if self.overlay == Overlay::Media { return self.idx.max(0) as usize; }
        self.stack.iter().rev().find(|s| s.0 == Overlay::Media).map_or(0, |s| s.2.max(0) as usize)
    }

    fn media_refocus(&mut self, i: usize) {
        if self.overlay == Overlay::Media { return self.set_focus(Z_MEDIA, i as i32); }
        if let Some(s) = self.stack.iter_mut().rev().find(|s| s.0 == Overlay::Media) { s.2 = i as i32; }
    }

    /// A picture came in: on its tile.
    pub fn media_image(&mut self, key: &str) {
        let Some(img) = self.media_view.keys.iter().any(|k| k == key).then(|| self.images.get(key)).flatten() else {
            // It couldn't be read: its tile stops waiting for it.
            if self.images.has_failed(key) && self.media_view.keys.iter().any(|k| k == key) { self.media_push(); }
            return;
        };
        let v = &self.media_view;
        for i in (0..v.keys.len()).filter(|i| v.keys[*i] == key) {
            if let Some(mut t) = v.tiles.row_data(i) { (t.image, t.loaded, t.waiting) = (img.clone(), true, false); v.tiles.set_row_data(i, t); }
        }
    }

    fn media_switch(&mut self, tab: i32) {
        if !(0..3).contains(&tab) { return audio::play(Sound::Boundary); }
        if tab == self.media_view.tab { return; }
        audio::play(Sound::Tab);
        self.media_pick_end();
        self.media_view.tab = tab;
        self.media_items();
        self.set_focus(Z_MEDIA, 0);
        self.media_fresh();
    }

    fn media_pick_end(&mut self) {
        self.media_view.picking = false;
        self.media_view.picked.clear();
    }

    /// The chosen tile ticked, or not any more.
    fn media_pick(&mut self, i: usize) {
        let Some(path) = self.media_view.items.get(i).cloned() else { return };
        let off = self.media_view.picked.remove(&path);
        if !off { self.media_view.picked.insert(path); }
        audio::play(if off { Sound::ToggleOff } else { Sound::ToggleOn });
        self.media_push();
    }

    pub fn act_media(&mut self, a: Act) {
        let i = self.idx.max(0) as usize;
        let Some(path) = self.media_view.items.get(i).cloned() else {
            // Nothing on this tab.
            return match a {
                Act::TabPrev => self.media_switch(self.media_view.tab - 1),
                Act::TabNext => self.media_switch(self.media_view.tab + 1),
                Act::Back => self.back_soft(),
                _ => {}
            };
        };
        if let Some(to) = step(&self.media_view.places, i, a) {
            self.move_focus(Z_MEDIA, to as i32);
            return self.media_push();
        }
        let picking = self.media_view.picking;
        match a {
            Act::TabPrev => self.media_switch(self.media_view.tab - 1),
            Act::TabNext => self.media_switch(self.media_view.tab + 1),
            Act::Confirm if picking => self.media_pick(i),
            Act::Confirm => self.media_view_open(i),
            // △ choosing several: all of them, or none again.
            Act::Search if picking => {
                let v = &mut self.media_view;
                if v.picked.len() == v.items.len() { v.picked.clear(); } else { v.picked = v.items.iter().cloned().collect(); }
                audio::play(Sound::Select);
                self.media_push();
            }
            // □: those chosen, or the one in focus.
            Act::Trailer if picking && !self.media_view.picked.is_empty() => {
                let v = &self.media_view;
                let chosen = v.items.iter().filter(|p| v.picked.contains(*p)).cloned().collect();
                self.media_ask_delete(chosen);
            }
            Act::Trailer => self.media_ask_delete(vec![path]),
            Act::Options if !picking => self.media_menu(&path),
            Act::Back if picking => { audio::play(Sound::Back); self.media_pick_end(); self.media_push(); }
            Act::Back => self.back_soft(),
            _ => {}
        }
    }

    /// A tile clicked: selected, or (already selected) opened; ticked, choosing several. A tab clicked: that tab.
    pub fn click_media(&mut self, idx: i32) {
        match idx {
            -1 => self.back_soft(),
            -4..=-2 => self.media_switch(-idx - 2),
            _ if self.media_view.picking => { self.set_focus(Z_MEDIA, idx); self.media_pick(idx.max(0) as usize) }
            _ if self.idx == idx => self.media_view_open(idx as usize),
            _ => { self.move_focus(Z_MEDIA, idx); self.media_push(); }
        }
    }

    /// One of them full screen, the others in the strip under it.
    fn media_view_open(&mut self, i: usize) {
        if self.media_view.items.is_empty() { return; }
        self.viewer_shots = self.media_view.items.clone();
        self.viewer_i = i.min(self.viewer_shots.len() - 1);
        self.media_view.viewing = true;
        self.media_view.shown = None;
        audio::play(Sound::Select);
        self.push_overlay(Overlay::Viewer, Z_SHOTS, self.viewer_i as i32);
        self.push_viewer();
    }

    /// Another picture in the viewer, `d` away; the page behind goes along, so Back is on it.
    pub fn viewer_go(&mut self, d: i32) {
        let n = self.viewer_shots.len().max(1) as i32;
        self.viewer_i = (self.viewer_i as i32 + d).rem_euclid(n) as usize;
        self.media_view.dir = d.signum();
        if self.media_view.viewing {
            if let Some(i) = self.viewer_shots.get(self.viewer_i).and_then(|p| self.media_view.items.iter().position(|x| x == p)) { self.media_refocus(i); }
        }
        audio::play(Sound::Move);
        self.push_viewer();
    }

    /// The viewer's picture: the same one, sharper, in place; another on the layer behind, which then
    /// fades in over it (ui/screens/media.slint ViewerLayer).
    pub fn viewer_show(&mut self, path: &str, img: slint::Image) {
        let ui = self.ui();
        let st = ui.st();
        let second = st.get_viewer_second();
        let put = |second: bool, img: slint::Image| if second { st.set_viewer_two(img) } else { st.set_viewer_one(img) };
        match self.media_view.shown.as_deref() {
            Some(now) if now == path => return put(second, img),
            Some(_) => {
                put(!second, img);
                st.set_viewer_dir(if self.media_view.dir < 0 { -1 } else { 1 });
                st.set_viewer_second(!second);
            }
            // Just opened: nothing to fade from.
            None => { put(!second, slint::Image::default()); put(second, img); }
        }
        self.media_view.shown = Some(path.to_string());
    }

    /// ✕ on a recording in the viewer: play it.
    pub fn play_capture(&mut self) {
        let Some(path) = self.viewer_shots.get(self.viewer_i).cloned().filter(|p| is_video(p)) else { return };
        let title = caption(Path::new(&path));
        if crate::trailer::available() {
            if let Err(e) = self.play_video(&path, &title, "") {
                self.toast(&tr!("Can't play the recording"), &e, "alert", crate::toast::FAILED);
            }
        } else {
            // No libmpv: the desktop's own player.
            audio::play(Sound::Select);
            #[cfg(unix)]
            let _ = std::process::Command::new("xdg-open").arg(&path).spawn();
            #[cfg(windows)]
            crate::util::shell_open(std::ffi::OsStr::new(&path));
        }
    }

    /// The capture Options and □ are about: the viewer's, or the page's.
    fn media_current(&self) -> Option<String> {
        if self.overlay == Overlay::Viewer { self.viewer_shots.get(self.viewer_i).cloned().filter(|_| self.media_view.viewing) }
        else { self.media_view.items.get(self.idx.max(0) as usize).cloned() }
    }

    /// □ in the viewer: as on the page.
    pub fn viewer_delete(&mut self) {
        if let Some(p) = self.media_current() { self.media_ask_delete(vec![p]); }
    }

    /// ☰ in the viewer: as on the page.
    pub fn viewer_menu(&mut self) {
        if let Some(p) = self.media_current() { self.media_menu(&p); }
    }

    /// Options for a capture. (`act_menu` hands what's chosen to `media_choice`.)
    fn media_menu(&mut self, path: &str) {
        let mk = |id: &'static str, label: String, icon: &'static str| ActionDef { id, label, icon, primary: false, danger: id == "media_delete", round: false };
        let mut items = Vec::new();
        if self.overlay == Overlay::Media {
            items.push(mk("media_view", tr!("View"), "gallery"));
            items.push(mk("media_pick", tr!("Select several"), "check"));
        }
        if !is_video(path) {
            items.push(mk("media_avatar", tr!("Use as your avatar"), "user"));
            items.push(mk("media_wallpaper", tr!("Use as wallpaper"), "palette"));
        }
        // SwarmPlayOS has no file manager to show it in.
        if !crate::os::system::on_os() { items.push(mk("media_folder", tr!("Show in folder"), "folder")); }
        items.push(mk("media_delete", tr!("Delete"), "trash"));
        self.menu_actions = items;
        self.menu_target = None;
        self.menu_download = None;
        audio::play(Sound::Menu);
        self.ui().st().set_menu_anchor(0);
        self.push_overlay(Overlay::Menu, Z_MENU, 0);
        self.push_menu(&caption(Path::new(path)));
    }

    /// A choice on that menu, closed by now: the capture is the one it opened on.
    pub fn media_choice(&mut self, id: &str) {
        let Some(path) = self.media_current() else { return };
        let p = Path::new(&path);
        match id {
            "media_view" => self.media_view_open(self.idx.max(0) as usize),
            "media_pick" => { self.media_view.picking = true; self.media_pick(self.idx.max(0) as usize); }
            "media_avatar" => if self.avatar_from_file(p) { self.toast(&tr!("Avatar changed"), "", "user", crate::toast::DONE); },
            "media_wallpaper" => match self.wallpaper_from(p) {
                Ok(()) => { audio::play(Sound::Select); self.toast(&tr!("Wallpaper changed"), &tr!("On Welcome and behind Settings"), "palette", crate::toast::DONE); }
                Err(e) => { audio::play(Sound::Error); self.toast(&tr!("Couldn't use that picture"), &e, "alert", crate::toast::FAILED); }
            },
            "media_folder" => { audio::play(Sound::Select); show_in_folder(p.to_path_buf()); }
            _ => self.media_ask_delete(vec![path]),
        }
    }

    /// The delete card, on Cancel (src/os/power.rs, the same card as the games').
    fn media_ask_delete(&mut self, paths: Vec<String>) {
        if paths.is_empty() { return; }
        self.media_view.doomed = paths;
        self.power_ask(crate::os::power::Power::DeleteMedia);
    }

    /// The card's title and words.
    pub fn media_delete_words(&self) -> (String, String) {
        delete_words(&self.media_view.doomed)
    }

    /// Delete, on the card: they go (a recording's still too), and the focus stays where they were.
    pub fn media_delete(&mut self) {
        let mut failed = None;
        for path in std::mem::take(&mut self.media_view.doomed) {
            let p = Path::new(&path);
            let still = is_video(&path).then(|| still_of(p));
            if let Err(e) = std::fs::remove_file(p) { failed = Some(e.to_string()); continue; }
            if let Some(still) = still { let _ = std::fs::remove_file(still.with_extension("txt")); let _ = std::fs::remove_file(still); }
            // A game's folder emptied by it goes too.
            if game_of(p).is_some() { if let Some(dir) = p.parent() { let _ = std::fs::remove_dir(dir); } }
            self.media_view.all.retain(|x| *x != path);
            self.viewer_shots.retain(|x| *x != path);
        }
        match failed {
            Some(e) => self.toast(&tr!("Couldn't delete it"), &e, "alert", crate::toast::FAILED),
            None => audio::play(Sound::Erase),
        }
        self.media_pick_end();
        self.media_items();
        self.media_refocus(self.media_focus().min(self.media_view.items.len().saturating_sub(1)));
        self.media_push();
        if self.overlay == Overlay::Viewer {
            if self.viewer_shots.is_empty() { return self.back_soft(); }
            self.viewer_i = self.viewer_i.min(self.viewer_shots.len() - 1);
            self.media_view.dir = 1;
            self.push_viewer();
        }
    }

    /// Share held, or the Record card: start recording the game, or stop.
    pub fn ov_record(&mut self) {
        if self.recording.is_some() { return self.ov_record_stop(); }
        let game = self.live.first().map(|s| s.name.clone()).unwrap_or_else(|| "SwarmPlay".into());
        let folder = folder_for(&game);
        let base = videos_dir().join(&folder).join(stamp_now());
        let was_open = self.ov_open;
        if was_open { self.ov_close(true); }
        // A game in its own Gamescope: its picture and sound, encoded on the graphics card
        // (src/gamescope.rs); else the screen, by the desktop's recorder.
        let gs = self.live.first().filter(|s| s.gamescope.is_some()).map(|s| s.pid);
        std::thread::spawn(move || {
            // The panel's slide away, before the first frame.
            std::thread::sleep(Duration::from_millis(if was_open { 480 } else { 50 }));
            let result = match gs {
                Some(pid) => crate::gamescope::record_start(pid, &base),
                None => crate::overlay::record_start(&base),
            };
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| match result {
                Ok(()) => {
                    app.recording = Some(Recording { since: util::now_secs(), game: folder.clone() });
                    app.play_wherever(Sound::Notify);
                    app.notify(crate::toast::Cat::Games, crate::toast::INFO, "film", &tr!("Recording"),
                        &tr!("Create → Stop recording ends it"), crate::toast::Action::None, "recording", true);
                }
                Err(e) => app.ov_failed(&tr!("Can't record"), &e),
            }));
        });
    }

    pub fn ov_record_stop(&mut self) {
        let Some(rec) = self.recording.take() else { return };
        let game = rec.game.clone();
        std::thread::spawn(move || {
            let result = if crate::gamescope::recording() { crate::gamescope::record_stop() } else { crate::overlay::record_stop() };
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                match result {
                    Ok(path) => {
                        app.play_wherever(Sound::Shutter);
                        let action = path.map_or(crate::toast::Action::None, |p| crate::toast::Action::Media(p.to_string_lossy().into_owned()));
                        app.notify(crate::toast::Cat::Games, crate::toast::DONE, "check", &tr!("Recording saved"), &tr!("Videos → SwarmPlay → {}", game),
                            action, "recording", true);
                    }
                    Err(e) => app.ov_failed(&tr!("The recording stopped badly"), &e),
                }
                if app.ov_open { app.ov_push(); }
            }));
        });
    }

    /// A game closed while recording: the recording ends with it.
    pub fn record_check(&mut self) {
        if self.recording.is_some() && self.live.is_empty() { self.ov_record_stop(); }
    }
}

impl MediaView {
    /// The dates on the page in order, and how many captures each has.
    fn dates(&self) -> Vec<(String, usize)> {
        let mut dates: Vec<(String, usize)> = Vec::new();
        for p in &self.items {
            let date = self.about.get(p).map(|a| a.date.clone()).unwrap_or_default();
            match dates.last_mut() { Some((d, n)) if *d == date => *n += 1, _ => dates.push((date, 1)) }
        }
        dates
    }
}

fn delete_words(paths: &[String]) -> (String, String) {
    match paths {
        [one] => (if is_video(one) { tr!("Delete this video clip?") } else { tr!("Delete this screenshot?") }, format!("{}\n{}", caption(Path::new(one)), tr!("It can't be brought back."))),
        many => (tr!("Delete {n} capture?" | "Delete {n} captures?" % many.len()), tr!("They can't be brought back.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_follow_user_dirs() {
        let text = "# comment\nXDG_PICTURES_DIR=\"$HOME/Imagens\"\nXDG_VIDEOS_DIR=\"/data/Vídeos\"\nXDG_MUSIC_DIR=\"$HOME/\"\n";
        assert_eq!(from_user_dirs(text, "PICTURES").as_deref(), Some("~/Imagens"));
        assert_eq!(from_user_dirs(text, "VIDEOS").as_deref(), Some("/data/Vídeos"));
        assert_eq!(from_user_dirs(text, "MUSIC"), None, "the home folder itself isn't a Music folder");
        assert_eq!(from_user_dirs(text, "DOCUMENTS"), None);
    }

    #[test]
    fn the_gallery_finds_captures_in_game_folders_newest_first() {
        let root = std::env::temp_dir().join(format!("swarmplay-media-{}", std::process::id()));
        let (pics, vids) = (root.join("Pictures/SwarmPlay"), root.join("Videos/SwarmPlay"));
        std::fs::create_dir_all(pics.join("God of War")).unwrap();
        std::fs::create_dir_all(vids.join("Sekiro")).unwrap();
        std::fs::create_dir_all(pics.join("deep/er")).unwrap();
        let write = |p: PathBuf, age: u64| {
            std::fs::write(&p, b"x").unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
            p
        };
        let old = write(pics.join("God of War/a.png"), 300);
        let new = write(vids.join("Sekiro/b.webm"), 10);
        let loose = write(pics.join("c.JPG"), 100);
        write(pics.join("God of War/notes.txt"), 0);
        write(pics.join("deep/er/too-deep.png"), 0);
        assert_eq!(list(&[pics.clone(), vids.clone(), root.join("missing")]), vec![new.clone(), loose.clone(), old.clone()]);
        assert_eq!(game_of(&old).as_deref(), Some("God of War"));
        assert_eq!(game_of(&loose), None);
        assert!(is_video(&new.to_string_lossy()) && !is_video(&old.to_string_lossy()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn each_date_starts_a_row_and_the_focus_crosses_them_in_its_column() {
        // Today 7 (a row of five and one of two), yesterday 1, November 6.
        let at = lay_out(&[7, 1, 6]);
        assert_eq!(at.len(), 14);
        assert_eq!((at[6], at[7], at[8]), (Place { row: 1, col: 1, heads: 1 }, Place { row: 2, col: 0, heads: 2 }, Place { row: 3, col: 0, heads: 3 }));
        assert_eq!(step(&at, 4, Act::Right), None, "a row ends where it ends");
        assert_eq!(step(&at, 4, Act::Down), Some(6), "a shorter row: its last one");
        assert_eq!(step(&at, 6, Act::Down), Some(7), "into yesterday");
        assert_eq!(step(&at, 7, Act::Down), Some(8));
        assert_eq!(step(&at, 8, Act::Up), Some(7));
        assert_eq!(step(&at, 13, Act::Down), None, "the last row");
        assert_eq!(step(&at, 0, Act::Up), None);
        assert_eq!(step(&at, 1, Act::PageDown), Some(9), "R2: three rows down, the same column");
        assert_eq!(step(&at, 9, Act::PageDown), Some(13), "then the last one");
        assert_eq!(step(&at, 13, Act::PageUp), Some(5), "L2: three rows up");
        assert_eq!((step(&at, 3, Act::Last), step(&at, 3, Act::First), step(&at, 0, Act::First)), (Some(13), Some(0), None));
        assert_eq!(step(&[], 0, Act::Right), None, "an empty tab");
    }

    #[test]
    fn captures_go_under_today_yesterday_then_their_month() {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        (tm.tm_year, tm.tm_yday, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min) = (126, 325, 10, 22, 22, 3);
        assert_eq!(dated(&tm, (126, 325), (126, 324)), ("Today".into(), "10:03 PM".into()));
        assert_eq!(dated(&tm, (126, 326), (126, 325)), ("Yesterday".into(), "10:03 PM".into()));
        assert_eq!(dated(&tm, (127, 325), (127, 324)), ("Nov 2026".into(), "Nov 22".into()), "a year ago isn't today");
    }

    #[test]
    fn the_delete_card_says_what_goes() {
        assert_eq!(delete_words(&["/v/a.mp4".into()]).0, "Delete this video clip?");
        assert_eq!(delete_words(&["/p/a.png".into()]).0, "Delete this screenshot?");
        assert_eq!(delete_words(&["/p/a.png".into(), "/v/a.mp4".into()]).0, "Delete 2 captures?");
    }

    #[test]
    fn a_list_settles_in_place() {
        let m = VecModel::from(vec![1, 2, 3, 4]);
        settle(&m, vec![1, 3]);
        assert_eq!(m.iter().collect::<Vec<_>>(), [1, 3]);
        settle(&m, vec![0, 3, 5]);
        assert_eq!(m.iter().collect::<Vec<_>>(), [0, 3, 5]);
    }

    #[test]
    fn a_file_managers_address_has_no_commas_or_spaces() {
        // (dbus-send reads a comma as the next item of its list.)
        assert_eq!(uri_of(Path::new("/home/a/Gods, Inc/é 1.png")), "file:///home/a/Gods%2C%20Inc/%C3%A9%201.png");
    }

    #[test]
    fn game_names_become_folder_names() {
        assert_eq!(folder_for("God of War: III Remastered"), "God of War_ III Remastered");
        assert_eq!(folder_for(" a/b "), "a_b");
    }
}

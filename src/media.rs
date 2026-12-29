//! The Media gallery: the screenshots (Pictures/SwarmPlay/<game>/) and the recordings
//! (Videos/SwarmPlay/<game>/) taken in games, newest first, in SwarmPlay's own viewer. A recording
//! shows as a still taken from it (made once, in the cache) and plays in the trailer player, or in
//! the desktop's own player without libmpv.
//!
//! Recording: the Record card on the in-game panel, or Share held down, starts and stops it
//! (src/overlay.rs does the recording on each desktop).

use crate::sys::libc;
use crate::app::*;
use crate::audio::{self, Sound};
use crate::util;
use std::path::{Path, PathBuf};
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

/// Tiles per row on the gallery page (ui/app.slint's too).
pub const COLS: i32 = 5;

/// The Media gallery page: what's on it, and which filter.
#[derive(Default)]
pub struct MediaView {
    /// 0 All, 1 Screenshots, 2 Video clips.
    pub tab: i32,
    /// Everything found, newest first.
    pub all: Vec<String>,
    /// What the tab shows.
    pub items: Vec<String>,
    /// The tiles' image keys, to put pictures in as they arrive.
    pub keys: Vec<String>,
    /// □ pressed once on this one: pressed again, it's deleted.
    pub confirm_delete: Option<String>,
    /// The viewer is showing the gallery's (□ deletes, ✕ plays a recording), not a Game Hub's.
    pub viewing: bool,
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
            self.push_overlay(Overlay::Media, Z_MEDIA, 0);
        }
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
        self.media_view.all = all.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
        self.media_items();
        self.media_push();
        // The recordings' stills come in as they're made.
        make_stills(videos, |app| {
            if app.ui().st().get_media_open() { app.media_push(); }
            if app.overlay == Overlay::Viewer && app.media_view.viewing { app.push_viewer(); }
        });
    }

    fn media_items(&mut self) {
        let tab = self.media_view.tab;
        self.media_view.items = self.media_view.all.iter().filter(|p| match tab { 1 => !is_video(p), 2 => is_video(p), _ => true }).cloned().collect();
    }

    /// The grid, the tabs and the focused one's caption, to the screen.
    pub fn media_push(&mut self) {
        if !self.ui().st().get_media_open() { return; }
        let mut tiles = Vec::new();
        let mut keys = Vec::new();
        for path in self.media_view.items.clone() {
            let r = crate::present::shot_req(&path, 480);
            keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, crate::images::prio::TILE);
            let video = is_video(&path);
            let length = if video { length_of(Path::new(&path)).map(fmt_length).unwrap_or_default() } else { String::new() };
            tiles.push(crate::MediaTile { image: img.clone().unwrap_or_default(), loaded: img.is_some(), video, length: length.into() });
        }
        self.media_view.keys = keys;
        let shots = self.media_view.all.iter().filter(|p| !is_video(p)).count();
        let clips = self.media_view.all.len() - shots;
        let i = self.idx.max(0) as usize;
        let caption = if self.zone == Z_MEDIA { self.media_view.items.get(i).map(|p| caption(Path::new(p))).unwrap_or_default() } else { String::new() };
        let confirm = self.media_view.confirm_delete.is_some() && self.media_view.confirm_delete.as_ref() == self.media_view.items.get(i);
        let ui = self.ui();
        ui.st().set_media_tab(self.media_view.tab);
        ui.st().set_media_tabs(model(vec![
            tr!("All · {}", self.media_view.all.len()).into(),
            tr!("Screenshots · {}", shots).into(),
            tr!("Video clips · {}", clips).into(),
        ]));
        ui.st().set_media_tiles(model(tiles));
        ui.st().set_media_caption(caption.into());
        ui.st().set_media_confirm(confirm);
    }

    /// A picture came in.
    pub fn media_image(&mut self, key: &str) {
        if self.images.get(key).is_some() && self.media_view.keys.iter().any(|k| k == key) { self.media_push(); }
    }

    fn media_switch(&mut self, tab: i32) {
        if tab == self.media_view.tab || !(0..3).contains(&tab) { return; }
        audio::play(Sound::Tab);
        self.media_view.tab = tab;
        self.media_view.confirm_delete = None;
        self.media_items();
        self.set_focus(Z_MEDIA, 0);
        self.media_push();
    }

    fn media_focus(&mut self, i: i32) {
        self.media_view.confirm_delete = None;
        self.move_focus(Z_MEDIA, i);
        self.media_push();
    }

    pub fn act_media(&mut self, a: Act) {
        let n = self.media_view.items.len() as i32;
        let i = self.idx.max(0);
        match a {
            Act::Left if i % COLS > 0 => self.media_focus(i - 1),
            Act::Right if i % COLS < COLS - 1 && i + 1 < n => self.media_focus(i + 1),
            Act::Up if i >= COLS => self.media_focus(i - COLS),
            Act::Down if i + COLS < n => self.media_focus(i + COLS),
            // The last row may be short: Down lands on its last one.
            Act::Down if i / COLS < (n - 1) / COLS => self.media_focus(n - 1),
            Act::TabPrev => self.media_switch(self.media_view.tab - 1),
            Act::TabNext => self.media_switch(self.media_view.tab + 1),
            Act::Confirm if i < n => self.media_view_open(i as usize),
            Act::Trailer if i < n => { self.media_delete(i as usize); }
            Act::Back => { self.media_view.confirm_delete = None; self.back_soft() }
            _ => {}
        }
    }

    /// A tile clicked: selected, or (already selected) opened. A tab clicked: that tab.
    pub fn click_media(&mut self, idx: i32) {
        match idx {
            -1 => self.back_soft(),
            -4..=-2 => self.media_switch(-idx - 2),
            _ if self.idx == idx => self.media_view_open(idx as usize),
            _ => self.media_focus(idx),
        }
    }

    /// One of them full screen, the others in the strip under it.
    fn media_view_open(&mut self, i: usize) {
        if self.media_view.items.is_empty() { return; }
        self.viewer_shots = self.media_view.items.clone();
        self.viewer_i = i.min(self.viewer_shots.len() - 1);
        self.media_view.viewing = true;
        self.media_view.confirm_delete = None;
        audio::play(Sound::Select);
        self.push_overlay(Overlay::Viewer, Z_SHOTS, self.viewer_i as i32);
        self.push_viewer();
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

    /// □ in the viewer: as on the page.
    pub fn viewer_delete(&mut self) {
        let Some(path) = self.viewer_shots.get(self.viewer_i).cloned() else { return };
        let Some(i) = self.media_view.items.iter().position(|p| *p == path) else { return };
        if self.media_delete(i) {
            self.viewer_shots.retain(|p| *p != path);
            if self.viewer_shots.is_empty() { return self.back_soft(); }
            self.viewer_i = self.viewer_i.min(self.viewer_shots.len() - 1);
        }
        self.push_viewer();
    }

    /// □: pressed once, it asks; again, the capture is deleted (its still too). True once deleted.
    fn media_delete(&mut self, i: usize) -> bool {
        let Some(path) = self.media_view.items.get(i).cloned() else { return false };
        if self.media_view.confirm_delete.as_ref() != Some(&path) {
            self.media_view.confirm_delete = Some(path);
            audio::play(Sound::Move);
            self.media_push();
            return false;
        }
        self.media_view.confirm_delete = None;
        let p = Path::new(&path);
        if is_video(&path) { let still = still_of(p); let _ = std::fs::remove_file(still.with_extension("txt")); let _ = std::fs::remove_file(still); }
        if let Err(e) = std::fs::remove_file(p) {
            self.toast(&tr!("Couldn't delete it"), &e.to_string(), "alert", crate::toast::FAILED);
            return false;
        }
        // A game's folder emptied by it goes too.
        if game_of(p).is_some() { if let Some(dir) = p.parent() { let _ = std::fs::remove_dir(dir); } }
        audio::play(Sound::Back);
        self.media_view.all.retain(|x| *x != path);
        self.media_items();
        let n = self.media_view.items.len() as i32;
        if self.overlay == Overlay::Media { self.set_focus(Z_MEDIA, self.idx.min(n - 1).max(0)); }
        else if let Some(s) = self.stack.iter_mut().rev().find(|s| s.0 == Overlay::Media) { s.2 = s.2.min(n - 1).max(0); }
        self.media_push();
        true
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
                Err(e) => app.toast(&tr!("Can't record"), &e, "alert", crate::toast::FAILED),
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
                    Err(e) => app.toast(&tr!("The recording stopped badly"), &e, "alert", crate::toast::FAILED),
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
    fn game_names_become_folder_names() {
        assert_eq!(folder_for("God of War: III Remastered"), "God of War_ III Remastered");
        assert_eq!(folder_for(" a/b "), "a_b");
    }
}

//! Turning app state into Slint models, and image requests for what is on screen.

use tr::tr;
use crate::app::*;
use crate::images::{prio, Src};
use crate::psn::{sized, Info};
use crate::util;
use crate::{ActionData, CardData, CardRow, ChipData, Fact, FactRow, GenreChip, HeroData, HubData, MenuItem, Shot, TileData};
use slint::{ComponentHandle, Image, Model, SharedString};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct ImgReq {
    pub key: String,
    pub src: Src,
    pub w: u32,
    pub crop: f32,
}

pub fn req_url(url: &str, w: u32, crop: f32) -> Option<ImgReq> {
    (!url.is_empty()).then(|| ImgReq { key: format!("{url}#{w}#{crop}"), src: Src::Url(sized(url, w)), w, crop })
}

/// How wide to decode a square tile shown `shown` real pixels wide: the next of a few sizes, so
/// screens of nearly the same size share a picture instead of each keeping its own.
fn tile_px(shown: f32) -> u32 {
    [160, 240, 320, 440].into_iter().find(|w| *w as f32 >= shown).unwrap_or(640)
}

/// A tile's picture, decoded no bigger than it's shown. The file is still asked for at the size
/// already on disk (another size is another download); only past that is a bigger one fetched.
fn shrunk(url: &str, crop: f32, px: u32) -> Option<ImgReq> {
    let mut r = req_url(url, px.max(440), crop)?;
    r.key = format!("{url}#sq{px}#{crop}");
    r.w = px;
    Some(r)
}

/// A screenshot the viewer shows: a file of the Media gallery (an absolute path), else a URL.
/// A recording shows as its still, once made (src/media.rs).
pub fn shot_req(u: &str, w: u32) -> Option<ImgReq> {
    if !u.starts_with('/') { return req_url(u, w, 0.0); }
    if crate::media::is_video(u) {
        let still = crate::media::still_of(std::path::Path::new(u));
        return still.is_file().then(|| req_file(&still, w));
    }
    Some(req_file(std::path::Path::new(u), w))
}

pub fn req_file(p: &std::path::Path, w: u32) -> ImgReq {
    ImgReq { key: format!("file:{}#{w}", p.display()), src: Src::File(p.to_path_buf()), w, crop: 0.0 }
}

const COVER_CROP: f32 = 0.0; // RuTracker artwork has no uniform banner to crop.
/// `bg_key` while the backdrop is plain (the game has no artwork).
const NO_BACKDROP: &str = "-";
/// How long another game's art takes to fade in (ui/theme.slint Motion.page).
const BG_FADE: std::time::Duration = std::time::Duration::from_millis(560);

fn yt_art(id: &str) -> Option<ImgReq> {
    (!id.is_empty()).then(|| req_url(&format!("https://i.ytimg.com/vi/{id}/maxresdefault.jpg"), 1920, 0.0)).flatten()
}

fn chip(icon: &str, text: impl Into<SharedString>, gold: bool) -> ChipData {
    ChipData { icon: icon.into(), text: text.into(), gold, dot: 0, stars: 0.0 }
}

/// "● In-game on Linux" / "● In-game on Windows · untested on Linux" / "● Untested on KytyPS5".
fn compat_chip(e: Option<&crate::compat::Entry>, platform: crate::platform::Platform) -> ChipData {
    match e {
        Some(e) => ChipData { icon: "".into(), text: e.chip_text().into(), gold: false, dot: e.status.level(), stars: 0.0 },
        None => ChipData { icon: "".into(), text: tr!("Untested on {}", platform.emulator()).into(), gold: false, dot: 5, stars: 0.0 },
    }
}

/// A Game Hub fact's heading in the interface's language. The code keeps the English one (some
/// are filtered by it); this is only what's shown.
fn fact_label(key: &str) -> String {
    match key {
        "YOUR RESULT" => tr!("YOUR RESULT"),
        "ON LINUX" => tr!("ON LINUX"),
        "ON WINDOWS" => tr!("ON WINDOWS"),
        "LAST TESTED" => tr!("LAST TESTED"),
        "TESTED ON" => tr!("TESTED ON"),
        "PUBLISHER" => tr!("PUBLISHER"),
        "RELEASE" => tr!("RELEASE"),
        "SIZE" => tr!("SIZE"),
        "MODE" => tr!("MODE"),
        "TITLE ID" => tr!("TITLE ID"),
        "REGION" => tr!("REGION"),
        "UPDATE" => tr!("UPDATE"),
        "SHARING IT (SEEDERS)" => tr!("SHARING IT (SEEDERS)"),
        "GETTING IT (LEECHERS)" => tr!("GETTING IT (LEECHERS)"),
        "COUNTED" => tr!("COUNTED"),
        "RELEASE VERSION" => tr!("RELEASE VERSION"),
        "DEVELOPER" => tr!("DEVELOPER"),
        "FORMAT" => tr!("FORMAT"),
        "CONSOLE FIRMWARE NOTE" => tr!("CONSOLE FIRMWARE NOTE"),
        "INTERFACE LANGUAGES" => tr!("INTERFACE LANGUAGES"),
        "AUDIO LANGUAGES" => tr!("AUDIO LANGUAGES"),
        "SOURCE" => tr!("SOURCE"),
        "PLAY TIME" => tr!("PLAY TIME"),
        "LAST PLAYED" => tr!("LAST PLAYED"),
        "INSTALLED VERSION" => tr!("INSTALLED VERSION"),
        "LOCATION" => tr!("LOCATION"),
        "AVAILABILITY" => tr!("AVAILABILITY"),
        "VERSION" => tr!("VERSION"),
        "PLAYERS" => tr!("PLAYERS"),
        "DOWNLOAD SIZE" => tr!("DOWNLOAD SIZE"),
        "METACRITIC" => tr!("METACRITIC"),
        "STEAM" => tr!("STEAM"),
        "STARTS WITH" => tr!("STARTS WITH"),
        key => key.to_string(),
    }
}

/// "3 players" / "1 player".
fn players(p: i64) -> String {
    tr!("{n} player" | "{n} players" % p.max(0) as u64)
}

/// The catalog's "mode" in the interface's language. It's free text from the release pages; the
/// common forms are translated ("Single player", "Multiplayer", "4x" players), the rest shows as
/// written.
fn mode_label(mode: &str) -> String {
    let m = mode.trim();
    match m {
        "Single player" | "None (Single player)" => return tr!("Single player"),
        "Multiplayer" => return tr!("Multiplayer"),
        _ => {}
    }
    // "2x", "x4", "4x": that many players.
    let digits = m.trim_start_matches('x').trim_end_matches('x');
    match digits.parse::<i64>() {
        Ok(n) if digits.len() < m.len() && n > 1 => players(n),
        _ => m.to_string(),
    }
}

fn action_data(a: &ActionDef) -> ActionData {
    ActionData { id: a.id.into(), label: a.label.clone().into(), icon: a.icon.into(), primary: a.primary, danger: a.danger, round: a.round }
}

/// A small, blurred copy of a picture: what frosted glass shows of the art behind it (Slint
/// can't blur what's behind an element, so glass draws this copy, lined up with the art).
fn frosted(buf: slint::SharedPixelBuffer<slint::Rgba8Pixel>) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let src = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec())?;
    let w = 480u32.min(src.width().max(1));
    let h = ((src.height() as u64 * w as u64) / src.width().max(1) as u64).max(1) as u32;
    let small = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
    let blurred = image::imageops::fast_blur(&small, 9.0);
    Some(slint::SharedPixelBuffer::clone_from_slice(blurred.as_raw(), w, h))
}

fn logo_size(img: &Image, max_w: f32, max_h: f32) -> (f32, f32) {
    let s = img.size();
    if s.width == 0 || s.height == 0 {
        return (max_w, max_h);
    }
    let k = (max_w / s.width as f32).min(max_h / s.height as f32);
    (s.width as f32 * k, s.height as f32 * k)
}

/// Smallest text scale for Settings and dialogs (the Library uses the same floor).
pub const TEXT_SCALE_MIN: f32 = 0.75;

impl App {
    pub(crate) fn get_img(&mut self, r: &Option<ImgReq>, p: u8) -> Option<Image> {
        let r = r.as_ref()?;
        self.images.want(&r.key, r.src.clone(), r.w, r.crop, p)
    }

    /// The frosted copy of an image that has arrived. Made once, in the background (the glass is
    /// plain tint until then); the last few used are kept.
    pub fn frost_of(&mut self, key: &str) -> Option<Image> {
        if let Some(img) = self.frost_cached(key) { return Some(img); }
        if !self.frost_pending.contains(key) && !self.frost_failed.contains(key) {
            if let Some(buf) = self.images.get(key).and_then(|img| img.to_rgba8()) {
                self.frost_pending.insert(key.to_string());
                let key = key.to_string();
                std::thread::spawn(move || {
                    let blurred = frosted(buf);
                    let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.frost_done(key, blurred)));
                });
            }
        }
        None
    }

    /// A blur made already (the last used are kept), without making one.
    fn frost_cached(&mut self, key: &str) -> Option<Image> {
        let i = self.frost.iter().position(|(k, _)| k == key)?;
        let entry = self.frost.remove(i);
        let img = entry.1.clone();
        self.frost.push(entry);
        Some(img)
    }

    fn frost_done(&mut self, key: String, buf: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>) {
        self.frost_pending.remove(&key);
        // One that can't be made is never tried again (and its art goes without glass).
        // The glass changes only for the art on screen (a blur for art already passed waits in
        // the cache), and only the glass: rebuilding Settings' rows would restart one being typed.
        let current = key == self.bg_key;
        let Some(buf) = buf else {
            self.frost_failed.insert(key);
            if current { self.push_glass(false); }
            return;
        };
        if self.frost.len() >= 16 { self.frost.remove(0); }
        self.frost.push((key, Image::from_rgba8(buf)));
        if current { self.push_glass(false); }
        match self.overlay {
            Overlay::Downloads => self.push_downloads(),
            Overlay::Setup => self.push_setup(),
            _ => {}
        }
    }

    // ------------------------------------------------------------------ artwork choices

    /// RuTracker covers: PS4 box art loses its blue "PS4" band, so cards stay clean like PS5's.
    fn cover_crop(&self, t: Target) -> f32 {
        if self.target_platform(t) == crate::platform::Platform::Ps4 { crate::images::CROP_PS4_BAND } else { COVER_CROP }
    }

    pub fn tile_req(&self, item: RowItem) -> Option<ImgReq> {
        let (info, local, cover) = match item {
            RowItem::Local(l) => (self.locals[l].info.as_ref(), Some(&self.locals[l].l), self.locals[l].cat.map(|c| self.games[c].g.cover.clone())),
            RowItem::Cat(g) | RowItem::Download(g) => (self.games[g].info.as_ref(), None, Some(self.games[g].g.cover.clone())),
            // A repack: its catalog release's art, when it has one.
            RowItem::Repack(r) => match self.repacks.get(r).and_then(|v| v.cat) {
                Some(g) => (self.games[g].info.as_ref(), None, Some(self.games[g].g.cover.clone())),
                None => return None,
            },
            // A capture: its own picture (a recording's still).
            RowItem::Capture(i) => return self.media_recent.get(i).and_then(|p| shot_req(p, 400)),
            RowItem::All | RowItem::Welcome | RowItem::Store | RowItem::Gallery => return None,
        };
        // Steam's games: its library cover (a sharp box cover, the title on it), cut to the square
        // from its middle. Its hero (the `master` here) is a wide strip: a square of it is a third
        // of its height blown up, blurred and washed out, and often a corner of the art.
        let steam = info.is_some_and(|i| i.source.as_deref() == Some("steam"));
        if let Some(r) = info.and_then(|i| if steam { req_url(&i.portrait, 400, 0.0) } else { req_url(&i.master, 256, 0.0) }) {
            return Some(r);
        }
        if let Some(p) = local.and_then(|l| l.icon0.as_ref()) {
            return Some(req_file(p, 256));
        }
        let crop = self.cover_crop(match item { RowItem::Local(l) => Target { game: self.locals[l].cat, local: Some(l) }, RowItem::Cat(g) | RowItem::Download(g) => Target { game: Some(g), local: None }, RowItem::Repack(r) => Target { game: self.repacks.get(r).and_then(|v| v.cat), local: None }, _ => Target { game: None, local: None } });
        if let Some(r) = cover.and_then(|c| req_url(&c, 256, crop)) {
            return Some(r);
        }
        // Last, a wide picture: wide enough that its middle fills the square sharply.
        info.and_then(|i| req_url(&i.hub, 1024, 0.0))
    }

    pub fn target_bg_url(&self, t: Target) -> Option<ImgReq> {
        let info = self.target_info(t);
        if let Some(r) = info.as_ref().and_then(|i| req_url(&i.hub, 1920, 0.0)) {
            return Some(r);
        }
        if let Some(p) = t.local.and_then(|l| self.locals[l].l.pic0.clone()) {
            return Some(req_file(&p, 1920));
        }
        let g = t.game.map(|g| &self.games[g].g)?;
        yt_art(&g.trailer).or_else(|| req_url(&g.cover, 1280, self.cover_crop(t)))
    }

    /// The small cover shown while a big background downloads (usually already on disk).
    pub fn cover_req(&self, t: Target) -> Option<ImgReq> {
        t.game.and_then(|g| self.card_req(g))
            .or_else(|| t.local.and_then(|l| self.locals[l].l.icon0.clone()).map(|p| req_file(&p, 512)))
    }

    pub fn row_cover_req(&self, i: usize) -> Option<ImgReq> {
        match self.row.get(i)? {
            RowItem::All | RowItem::Store => None,
            // The Media row: the latest capture behind the gallery, each capture behind itself.
            RowItem::Gallery => self.media_recent.first().and_then(|p| shot_req(p, 480)),
            RowItem::Capture(c) => self.media_recent.get(*c).and_then(|p| shot_req(p, 480)),
            // The Welcome shows the last game played's art (a wallpaper, until themes).
            RowItem::Welcome => self.row.get(2).and_then(|_| self.cover_req(self.row_target(2))),
            _ => self.cover_req(self.row_target(i)),
        }
    }

    /// Show row item `i`'s background, with its cover standing in until it has downloaded.
    pub fn show_row_background(&mut self, i: usize) {
        // No installed games: the plain backdrop. One game's key art there reads as an ad,
        // or as a game you already own.
        let (bg, cover) = if self.row.is_empty() { (None, None) } else { (self.hero_bg_url(i), self.row_cover_req(i)) };
        self.want_background_or(bg, cover);
    }

    pub fn hero_bg_url(&self, i: usize) -> Option<ImgReq> {
        match self.row.get(i)? {
            RowItem::All => {
                let g = self.games.iter().find(|g| g.info.as_ref().is_some_and(|i| !i.hub.is_empty()))?;
                req_url(&g.info.as_ref()?.hub, 1920, 0.0)
            }
            RowItem::Welcome => self.row.get(2).and_then(|_| self.target_bg_url(self.row_target(2))),
            // The Store: the game Discover features, else any with a wide picture.
            RowItem::Store => match self.discover_hero {
                Some(g) => self.target_bg_url(Target { game: Some(g), local: self.games[g].local }),
                None => {
                    let g = self.games.iter().rev().find(|g| g.info.as_ref().is_some_and(|i| !i.hub.is_empty()))?;
                    req_url(&g.info.as_ref()?.hub, 1920, 0.0)
                }
            },
            RowItem::Gallery => self.media_recent.first().and_then(|p| shot_req(p, 1920)),
            RowItem::Capture(c) => self.media_recent.get(*c).and_then(|p| shot_req(p, 1920)),
            _ => self.target_bg_url(self.row_target(i)),
        }
    }

    fn logo_req(info: Option<&Info>) -> Option<ImgReq> {
        info.and_then(|i| req_url(&i.logo, 960, 0.0))
    }

    /// `card_req` would find a picture: the same sources, without building the request (the
    /// Library asks for every release on every keystroke).
    pub fn has_card_art(&self, gi: usize) -> bool {
        self.card_sources(gi).iter().any(|(url, _, _)| !url.is_empty())
    }

    pub fn card_req(&self, gi: usize) -> Option<ImgReq> {
        self.card_sources(gi).iter().find_map(|(url, w, crop)| req_url(url, *w, *crop))
    }

    /// A square tile `size` design px wide (the Store, the Game Library, Downloads): a console
    /// game's square key art, else the cover (cut to the square from its middle; Steam's `master`
    /// is a wide strip, see `tile_req`). Decoded as big as the chosen one, grown, is on screen.
    pub fn square_req(&self, gi: usize, size: f32) -> Option<ImgReq> {
        let px = tile_px(size * 1.06 * self.scale * self.ui().window().scale_factor().max(0.1));
        let info = self.games[gi].info.as_ref().filter(|i| i.source.as_deref() != Some("steam"));
        info.and_then(|i| shrunk(&i.master, 0.0, px)).or_else(|| {
            // The last resort is a wide picture: its middle needs all of its height.
            self.card_sources(gi).iter().find_map(|(url, w, crop)| if *w > 440 { req_url(url, *w, *crop) } else { shrunk(url, *crop, px) })
        })
    }

    /// Where a card's picture comes from, best first (url, width, crop): `card_req` takes the
    /// first there is, `has_card_art` says whether there's any.
    fn card_sources(&self, gi: usize) -> [(&str, u32, f32); 5] {
        let g = &self.games[gi];
        let info = g.info.as_ref();
        let field = |f: fn(&crate::psn::Info) -> &str| info.map(f).unwrap_or("");
        // Steam's other art is wide: the release's own cover reads better on a 2:3 card.
        let wide = info.is_some_and(|i| i.source.as_deref() == Some("steam"));
        let cover_crop = if g.g.platform == crate::platform::Platform::Ps4 { crate::images::CROP_PS4_BAND } else { COVER_CROP };
        [
            (field(|i| &i.portrait), 440, 0.0),
            (if wide { "" } else { field(|i| &i.master) }, 440, 0.0),
            (&g.g.cover, 440, cover_crop),
            (field(|i| &i.master), 440, 0.0),
            (field(|i| &i.hub), 640, 0.0),
        ]
    }

    // ------------------------------------------------------------------ push everything

    pub fn push_all(&mut self) {
        self.push_row();
        self.push_hero();
        self.push_library();
        if self.overlay == Overlay::Hub {
            self.push_hub();
        }
        if self.view == 0 && self.overlay == Overlay::None {
            self.show_row_background(self.sel);
        }
    }

    // ------------------------------------------------------------------ home

    pub fn push_row(&mut self) {
        let items = self.row.clone();
        let mut tiles = Vec::with_capacity(items.len());
        let mut keys = Vec::with_capacity(items.len());
        for (i, it) in items.iter().enumerate() {
            let req = self.tile_req(*it);
            let p = if i.abs_diff(self.sel) < 12 { prio::TILE } else { prio::PREFETCH };
            let img = self.get_img(&req, p);
            keys.push(req.map(|r| r.key).unwrap_or_default());
            let (disc, progress) = match it {
                RowItem::Repack(r) => (true, self.repack_progress(*r)),
                // Moving to another drive: a bar along its foot, as an install's.
                RowItem::Local(l) => (false, self.move_progress(&self.locals[*l].l.path).map_or(-1.0, |(f, _)| f)),
                RowItem::Download(g) => (false, self.home_download_frac(*g)),
                _ => (false, -1.0),
            };
            let icon = match it { RowItem::Store => "bag", RowItem::Gallery => "gallery", _ => "" };
            let video = matches!(it, RowItem::Capture(c) if self.media_recent.get(*c).is_some_and(|p| crate::media::is_video(p)));
            tiles.push(TileData { loaded: img.is_some(), image: img.unwrap_or_default(), special: matches!(it, RowItem::All | RowItem::Store | RowItem::Gallery),
                welcome: *it == RowItem::Welcome, badge: self.tile_badge_label(*it).into(), disc, progress, icon: icon.into(), video });
        }
        self.tile_keys = keys;
        // The same tiles: only those that changed, so the row doesn't redraw (or restart its
        // animations) every second a download moves.
        use slint::Model;
        if self.tile_model.row_count() == tiles.len() {
            for (i, t) in tiles.into_iter().enumerate() {
                if self.tile_model.row_data(i).as_ref() != Some(&t) { self.tile_model.set_row_data(i, t); }
            }
        } else {
            self.tile_model.set_vec(tiles);
        }
        let ui = self.ui();
        ui.st().set_sel(self.sel as i32);
        self.push_row_text();
    }

    /// How far a Games row download is (0..1; below 0 when it hasn't started).
    pub fn home_download_frac(&self, g: usize) -> f32 {
        self.home_download_job(g).filter(|j| j.total > 0).map_or(-1.0, |j| (j.done as f64 / j.total as f64) as f32)
    }

    fn tile_badge(&self, it: RowItem) -> &'static str {
        match it {
            RowItem::Local(l) if self.session_for_local(l).is_some() => "Playing",
            // Everything on the Games tab is installed, so only a running game gets a badge.
            _ => "",
        }
    }

    /// The badge as shown (the tile's border still goes by the English one).
    fn tile_badge_label(&self, it: RowItem) -> String {
        match self.tile_badge(it) {
            "Playing" => tr!("Playing"),
            other => other.to_string(),
        }
    }

    pub fn push_row_text(&mut self) {
        let (name, sub) = match self.row.get(self.sel).copied() {
            None => (String::new(), String::new()),
            Some(RowItem::All) => (tr!("Game Library"), tr!("{n} game installed" | "{n} games installed" % self.shown_locals().len())),
            Some(RowItem::Welcome) => (tr!("Welcome"), tr!("Your SwarmPlay at a glance")),
            Some(RowItem::Store) => (tr!("Store"), tr!("{n} game" | "{n} games" % self.groups.members.len())),
            Some(RowItem::Gallery) => (tr!("Media Gallery"), tr!("{n} capture" | "{n} captures" % crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()]).len())),
            Some(RowItem::Capture(c)) => {
                let path = self.media_recent.get(c).cloned().unwrap_or_default();
                let kind = if crate::media::is_video(&path) { tr!("Video clip") } else { tr!("Screenshot") };
                (kind, crate::media::caption(std::path::Path::new(&path)))
            }
            Some(RowItem::Repack(r)) => (self.repacks.get(r).map(|v| v.r.name.clone()).unwrap_or_default(), self.repack_sub(r)),
            Some(RowItem::Local(l)) => {
                let lv = &self.locals[l];
                let sub = if let Some(s) = self.session_for_local(l) {
                    let _ = s;
                    tr!("Playing now")
                } else if let Some((_, line)) = self.move_progress(&lv.l.path) {
                    line
                } else {
                    let pt = self.playtime(&lv.l);
                    // As a console's: when, then how long in all (from an hour on).
                    let hours = (pt.total / 3600.0).floor() as u64;
                    if pt.last > 0.0 && hours > 0 {
                        format!("{} · {}", tr!("Last played {}", util::fmt_last_played(pt.last).to_lowercase()), tr!("{} h played", hours))
                    } else if pt.last > 0.0 {
                        tr!("Last played {}", util::fmt_last_played(pt.last).to_lowercase())
                    } else {
                        tr!("Not played yet")
                    }
                };
                (lv.name.clone(), sub)
            }
            Some(RowItem::Download(g)) => {
                let job = self.home_download_job(g);
                let pct = (self.home_download_frac(g).max(0.0) * 100.0).floor() as u32;
                let line = match job.map(|j| j.state) {
                    Some(crate::downloads::State::Paused) => tr!("Paused · {}%", pct),
                    Some(s) if s.active() => tr!("Downloading · {}%", pct),
                    _ => tr!("Waiting to download"),
                };
                (self.games[g].name.clone(), line)
            }
            Some(RowItem::Cat(g)) => {
                let gv = &self.games[g];
                let genre = gv.info.as_ref().and_then(|i| i.genres.first().cloned()).or_else(|| gv.g.genres.first().cloned()).unwrap_or_default();
                let status = self.game_compat(gv).map(|e| e.chip_text()).unwrap_or_default();
                (gv.name.clone(), [genre, gv.g.size.clone(), status].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))
            }
        };
        let ui = self.ui();
        let front_b = ui.st().get_row_front_b();
        let flip = std::mem::take(&mut self.row_flip);
        // New selection: write the hidden slot and crossfade to it; otherwise update in place.
        if flip != front_b {
            ui.st().set_row_name_b(name.into());
            ui.st().set_row_sub_b(sub.into());
        } else {
            ui.st().set_row_name(name.into());
            ui.st().set_row_sub(sub.into());
        }
        if flip {
            ui.st().set_row_front_b(!front_b);
        }
    }

    /// The small line above a title. Only says things nothing else on screen already says:
    /// a running session, total playtime (Home), or when a game was added to the catalog.
    fn kicker_for(&self, t: Target, in_hub: bool) -> (String, String, bool) {
        if let Some(l) = t.local {
            if let Some(s) = self.session_for_local(l) {
                return (util::fmt_clock(util::now_secs() - s.since), format!("● {}", tr!("PLAYING")), true);
            }
            let pt = self.playtime(&self.locals[l].l);
            // In the Game Hub, playtime is in the facts below.
            let text = if pt.total > 0.0 && !in_hub { tr!("PLAYED {}", util::fmt_duration_words(pt.total).to_uppercase()) } else { String::new() };
            return (text, String::new(), false);
        }
        if let Some(g) = t.game {
            let gv = &self.games[g];
            let added = util::fmt_date(util::parse_iso_date(&gv.g.date)).to_uppercase();
            if added.is_empty() {
                // Nothing to say: where it comes from is in the Game Hub's technical details.
                return (String::new(), String::new(), false);
            }
            return (if gv.is_new { tr!("NEW · ADDED {added}", added) } else { tr!("ADDED {added}", added) }, String::new(), false);
        }
        (String::new(), String::new(), false)
    }

    /// The Game Hub's sections as cards peeking under Home, each with a line about it:
    /// Compatibility, Versions, Trailers & screenshots, Details (open_hub_at opens each).
    fn peek_cards(&self, t: Target) -> Vec<Fact> {
        let info = self.target_info(t);
        let g = t.game.map(|g| &self.games[g]);
        let compat = self.target_compat(t).map(|e| compat_chip(Some(e), self.target_platform(t)).text.to_string())
            .unwrap_or_else(|| tr!("Not tested yet"));
        let releases = t.game.map(|i| self.groups.releases(i).len()).unwrap_or(0);
        let versions = match releases { 0 => tr!("Installed on this PC"), n => tr!("{n} release" | "{n} releases" % n) };
        let shots = info.as_ref().map(|i| i.shots.len()).unwrap_or(0);
        let trailer = info.as_ref().is_some_and(|i| !i.video.is_empty());
        let media = match (shots, trailer) {
            (0, false) => tr!("None yet"),
            (0, true) => tr!("Trailer"),
            (n, false) => tr!("{n} screenshot" | "{n} screenshots" % n),
            (n, true) => tr!("{n} screenshot · trailer" | "{n} screenshots · trailer" % n),
        };
        let details = g.and_then(|g| size_label(&g.g)).map(|s| tr!("{} · files and paths", s)).unwrap_or_else(|| tr!("Files and paths"));
        // Played: the hours first (a console's activity card says how long you've played).
        let hours = t.local.map(|l| (self.playtime(&self.locals[l].l).total / 3600.0).floor() as u64).unwrap_or(0);
        let details = if hours > 0 { format!("{} · {}", tr!("{} h played", hours), details) } else { details };
        // Compatibility's colour bar: 1 plays, 2 starts or menus, 3 doesn't start (0: no result).
        let level = match self.target_compat(t).map(|e| compat_chip(Some(e), self.target_platform(t)).dot) { Some(1) => 1, Some(2 | 3) => 2, Some(4) => 3, _ => 0 };
        [(tr!("Compatibility"), compat, level), (tr!("Versions"), versions, 0), (tr!("Trailers & screenshots"), media, 0), (tr!("Details"), details, 0)]
            .into_iter().map(|(k, v, kind)| Fact { key: k.into(), value: v.into(), kind }).collect()
    }

    fn chips_for(&self, t: Target) -> Vec<ChipData> {
        let info = self.target_info(t);
        let g = t.game.map(|g| &self.games[g]);
        let mut c: Vec<ChipData> = self.target_compat(t).map(|e| compat_chip(Some(e), self.target_platform(t))).into_iter().collect();
        if let Some(r) = info.as_ref().and_then(|i| i.rating.as_ref()) {
            c.push(ChipData { stars: r.score as f32, ..chip("", format!("{} · {}", crate::i18n::num(r.score as f64, 1), tr!("{n} rating" | "{n} ratings" % r.total as u64).replace(&r.total.to_string(), &thousands(r.total))), false) });
        }
        let genres: Vec<String> = info.as_ref().filter(|i| !i.genres.is_empty()).map(|i| i.genres.clone()).or_else(|| g.map(|g| g.g.genres.clone())).unwrap_or_default();
        if !genres.is_empty() {
            c.push(chip("tag", genres.iter().take(2).cloned().collect::<Vec<_>>().join(" · "), false));
        }
        if let Some(g) = g.filter(|g| !g.g.size.is_empty()) {
            c.push(chip("disk", g.g.size.clone(), false));
        }
        // A repack: whose, and Brazilian Portuguese when it has its language file.
        if let Some(g) = g.filter(|g| !g.g.maker.is_empty()) {
            c.push(chip("tag", tr!("{} repack", g.g.maker), false));
            if crate::catalog::has_brazilian(&g.g) { c.push(chip("sound", tr!("Brazilian Portuguese"), true)); }
        }
        let rel = g.map(|g| g.g.release.clone()).filter(|r| !r.is_empty()).or_else(|| info.as_ref().map(|i| util::fmt_date(util::parse_iso_date(&i.release)))).unwrap_or_default();
        if !rel.is_empty() {
            c.push(chip("cal", rel, false));
        }
        if g.is_none() {
            // Not in the catalog: its title ID, or "PC" (PC games have none).
            if let Some(l) = t.local.map(|l| &self.locals[l].l) {
                c.push(chip("tag", if l.title_id.is_empty() { l.platform.label().to_string() } else { l.title_id.clone() }, false));
            }
        }
        c
    }

    pub fn push_hero_kicker(&mut self) {
        let ui = self.ui();
        let mut h = if ui.st().get_hero_front_b() { ui.st().get_hero_b() } else { ui.st().get_hero() };
        if let Some(it) = self.row.get(self.sel).copied() {
            if it.is_game() {
                let (k, a, live) = self.kicker_for(self.row_target(self.sel), false);
                h.kicker = k.into();
                h.kicker_accent = a.into();
                h.kicker_live = live;
                if ui.st().get_hero_front_b() { ui.st().set_hero_b(h) } else { ui.st().set_hero(h) }
            }
        }
    }

    pub fn push_hero(&mut self) {
        let it = self.row.get(self.sel).copied();
        let mut h = HeroData::default();
        let mut peek: Vec<Fact> = Vec::new();
        self.hero_logo_key.clear();
        match it {
            None => {
                // No installed games: getting one from the Library comes first; a folder of games
                // already on this PC is the other way in.
                let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
                h.title = tr!("No games yet").into();
                h.desc = tr!("Pick a game in the Store, then Download and Install.").into();
                self.hero_actions = vec![mk("library", &tr!("Browse games"), "grid", true), mk("add_folder", &tr!("Add game folder"), "folder", false)];
            }
            Some(RowItem::All) => {
                let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
                if self.locals.is_empty() {
                    h.kicker = tr!("GET STARTED").into();
                    h.title = tr!("No games yet").into();
                    h.chips = model(vec![chip("grid", tr!("{n} game in the Store" | "{n} games in the Store" % self.groups.members.len()), false)]);
                    h.desc = tr!("Pick a game in the Store, then Download and Install.").into();
                    self.hero_actions = vec![mk("library", &tr!("Browse games"), "grid", true), mk("add_folder", &tr!("Add game folder"), "folder", false)];
                } else {
                    h.kicker = tr!("COLLECTION").into();
                    h.title = tr!("Game Library").into();
                    h.chips = model(vec![chip("grid", tr!("{n} game installed" | "{n} games installed" % self.shown_locals().len()), false)]);
                    h.desc = tr!("Your games, apart from the catalog: what's installed and what's on its way. Play them, move them to another drive or delete them.").into();
                    self.hero_actions = vec![mk("game_library", &tr!("Open Game Library"), "grid", true)];
                }
            }
            // Its widgets show in place of a hero (src/welcome.rs); nothing to press but them.
            Some(RowItem::Welcome) => self.hero_actions.clear(),
            Some(RowItem::Store) => {
                let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
                h.kicker = tr!("STORE").into();
                h.title = tr!("Store").into();
                h.chips = model(vec![chip("bag", tr!("{n} game in the Store" | "{n} games in the Store" % self.groups.members.len()), false)]);
                h.desc = tr!("What's new in the catalog and what's shared the most: download, install and play.").into();
                self.hero_actions = vec![mk("library", &tr!("Open the Store"), "bag", true)];
            }
            Some(RowItem::Gallery) => {
                let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
                let all = crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()]);
                let clips = all.iter().filter(|p| crate::media::is_video(&p.to_string_lossy())).count();
                let shots = all.len() - clips;
                h.kicker = tr!("MEDIA").into();
                h.title = tr!("Media Gallery").into();
                h.chips = model(vec![chip("camera", tr!("{n} screenshot" | "{n} screenshots" % shots), false), chip("record", tr!("{n} video clip" | "{n} video clips" % clips), false)]);
                h.desc = if all.is_empty() { crate::pad_kind::pick(tr!("Your screenshots and recordings show here: in a game, Create (or Share) takes one."), tr!("Your screenshots and recordings show here: in a game, View (or Share) takes one.")) }
                    else { tr!("Your screenshots and recordings, newest first.") }.into();
                self.hero_actions = vec![mk("gallery", &tr!("Open the gallery"), "gallery", true)];
            }
            Some(RowItem::Capture(c)) => {
                let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
                let path = self.media_recent.get(c).cloned().unwrap_or_default();
                let video = crate::media::is_video(&path);
                h.kicker = if video { tr!("VIDEO CLIP") } else { tr!("SCREENSHOT") }.into();
                h.title = crate::media::game_of(std::path::Path::new(&path)).unwrap_or_else(|| tr!("Desktop")).into();
                h.desc = crate::media::caption(std::path::Path::new(&path)).into();
                self.hero_actions = vec![mk("capture", &if video { tr!("Trailer" => "Play") } else { tr!("View") }, if video { "play" } else { "eye" }, true),
                    mk("gallery", &tr!("Media Gallery"), "gallery", false)];
            }
            Some(RowItem::Repack(r)) => {
                let t = self.row_target(self.sel);
                let info = self.target_info(t);
                h.title = self.repacks.get(r).map(|v| v.r.name.clone()).unwrap_or_default().into();
                let lr = Self::logo_req(info.as_ref());
                if let Some(rq) = &lr {
                    self.hero_logo_key = rq.key.clone();
                    if let Some(img) = self.get_img(&lr, prio::HERO) {
                        let (w, hh) = logo_size(&img, 520.0, 170.0);
                        (h.logo, h.has_logo, h.logo_w, h.logo_h) = (img, true, w * self.scale, hh * self.scale);
                    }
                }
                self.repack_hero(r, &mut h);
                self.hero_actions = self.repack_actions(r);
            }
            Some(_) => {
                let t = self.row_target(self.sel);
                let info = self.target_info(t);
                let (k, a, live) = self.kicker_for(t, false);
                h.kicker = k.into();
                h.kicker_accent = a.into();
                h.kicker_live = live;
                h.title = target_name(self, t).into();
                let lr = Self::logo_req(info.as_ref());
                if let Some(r) = &lr {
                    self.hero_logo_key = r.key.clone();
                    match self.get_img(&lr, prio::HERO) {
                        Some(img) => {
                            let (w, hh) = logo_size(&img, 520.0, 170.0);
                            h.logo = img;
                            h.has_logo = true;
                            h.logo_w = w * self.scale;
                            h.logo_h = hh * self.scale;
                        }
                        // On disk: it decodes in a few ms, so keep the space empty instead of flashing
                        // the text name. Still downloading: show the name as text meanwhile.
                        None if self.images.on_disk(&r.key, &r.src) => h.title = SharedString::default(),
                        None => {}
                    }
                }
                h.chips = model(self.chips_for(t));
                // Home shows the store's blurb and nothing more (a console's home stays quiet); the
                // release's own technical text (versions, firmware, emulator notes) is in the Game Hub.
                let desc = info.as_ref().map(|i| i.short.clone()).filter(|s| s.chars().count() > 30 && s.chars().any(|c| c.is_lowercase()))
                    .unwrap_or_else(|| match self.target_platform(t) {
                        crate::platform::Platform::Pc if cfg!(windows) => tr!("Installed locally. Runs on Windows by itself, no emulator needed."),
                        crate::platform::Platform::Pc if self.pc_windows(t) => tr!("Installed locally. A Windows game, run with Proton or Wine."),
                        crate::platform::Platform::Pc => tr!("Installed locally. Runs on Linux by itself, no emulator needed."),
                        platform => tr!("Installed locally. Launches with the {} emulator.", platform.emulator()),
                    });
                h.desc = truncate(&desc, 260).into();
                let key = self.game_key(t);
                // (Not under the Library, where the note may be for the card pressed.)
                if self.hub.is_none() && self.view == 0 { self.keep_brief_notes_for(&key); }
                if let Some((note, warn)) = self.game_note(&key) {
                    (h.note, h.note_warn) = (note.into(), warn);
                }
                self.hero_actions = self.actions_for(t, false);
                if t.local.is_some() {
                    peek = self.peek_cards(t);
                    // Trailers & screenshots shows its first screenshot (once it's in).
                    let r = self.target_info(t).and_then(|i| i.shots.first().cloned()).and_then(|u| req_url(&u, 480, 0.0));
                    self.peek_shot_key = r.as_ref().map(|r| r.key.clone()).unwrap_or_default();
                    let img = self.get_img(&r, prio::DETAIL);
                    self.ui().st().set_home_peek_shot(img.unwrap_or_default());
                }
            }
        }
        h.actions = model(self.hero_actions.iter().map(action_data).collect());
        self.home_peek = peek.len();
        if self.zone == Z_HOME_PEEK && (self.home_peek == 0 || self.idx as usize >= self.home_peek) && self.overlay == Overlay::None {
            self.set_focus(Z_ACTIONS, 0);
        }
        self.ui().st().set_home_peek(model(peek));
        self.push_welcome();
        // No tiles to select: selection lives on the buttons.
        if self.row.is_empty() && self.zone == Z_ROW && self.overlay == Overlay::None && !self.hero_actions.is_empty() {
            self.set_focus(Z_ACTIONS, 0);
        }
        if self.zone == Z_ACTIONS && self.idx as usize >= self.hero_actions.len() {
            self.set_focus(Z_ACTIONS, self.hero_actions.len().saturating_sub(1) as i32);
        }
        // A new selection goes into the hidden layer, which then crossfades in; anything else
        // (a logo arriving, the play timer) updates the visible layer in place.
        let ui = self.ui();
        ui.st().set_home_has_game(!self.row.is_empty());
        let on = self.row_target(self.sel);
        ui.st().set_home_on_game(on.game.is_some() || on.local.is_some());
        let front_b = ui.st().get_hero_front_b();
        if std::mem::take(&mut self.hero_flip) {
            if front_b { ui.st().set_hero(h) } else { ui.st().set_hero_b(h) }
            ui.st().set_hero_front_b(!front_b);
        } else if front_b {
            ui.st().set_hero_b(h)
        } else {
            ui.st().set_hero(h)
        }
    }

    /// Screenshots of a game you've paused on start downloading right away, so they're there
    /// when you open its Game Hub (~1 s each from Sony's servers, 16 in parallel).
    pub fn prefetch_shots(&mut self, t: Target) {
        let Some(info) = self.target_info(t) else { return };
        for u in info.shots.iter().take(8) {
            if let Some(r) = req_url(u, 480, 0.0) {
                self.images.want(&r.key, r.src, r.w, r.crop, prio::PREFETCH);
            }
        }
    }

    /// Called whenever the selection moves; acts once it has rested for 350 ms.
    pub fn schedule_rest_prefetch(&mut self) {
        self.rest_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(350), || {
            crate::app::with_app(|app| {
                let t = match (app.view, app.zone) {
                    (0, Z_ROW | Z_ACTIONS) => Some(app.row_target(app.sel)),
                    (1, Z_GRID) => app.filtered.get(app.idx as usize).map(|&g| Target { game: Some(g), local: app.games[g].local }),
                    _ => None,
                };
                if let Some(t) = t {
                    app.prefetch_shots(t);
                }
            })
        });
    }

    pub fn prefetch_neighbors(&mut self) {
        for d in [1i64, -1, 2] {
            let i = self.sel as i64 + d;
            if i < 0 || i as usize >= self.row.len() {
                continue;
            }
            let i = i as usize;
            if let Some(r) = self.hero_bg_url(i) {
                self.images.want(&r.key, r.src, r.w, r.crop, prio::PREFETCH);
            }
            let info = match self.row[i] {
                RowItem::All | RowItem::Welcome | RowItem::Store | RowItem::Gallery | RowItem::Capture(_) => None,
                _ => self.target_info(self.row_target(i)),
            };
            if let Some(r) = Self::logo_req(info.as_ref()) {
                self.images.want(&r.key, r.src, r.w, r.crop, prio::PREFETCH + 1);
            }
        }
    }

    // ------------------------------------------------------------------ background

    /// Crossfade the backdrop to `req`, with a stand-in image (usually already on disk) to show
    /// while `req` downloads.
    pub fn want_background_or(&mut self, req: Option<ImgReq>, standin: Option<ImgReq>) {
        // No background art (or it can't be downloaded): its cover, else a plain backdrop, never
        // the previous game's art.
        let usable = |r: Option<ImgReq>| r.filter(|r| !self.images.has_failed(&r.key));
        let (req, standin) = match usable(req) { Some(r) => (Some(r), standin), None => (usable(standin), None) };
        let Some(r) = req else {
            if self.bg_key != NO_BACKDROP {
                self.images.cancel_unless(|j| j.prio != prio::HERO || j.max_w < 1000);
                self.bg_standin = None;
                self.apply_bg(NO_BACKDROP.into(), Image::default());
            } else {
                (self.bg_pending, self.bg_standin) = (None, None);
            }
            return;
        };
        // Back on the game whose art is there: whatever was on its way in isn't wanted any more.
        if r.key == self.bg_key {
            (self.bg_pending, self.bg_standin) = (None, None);
            return;
        }
        self.bg_pending = Some(r.key.clone());
        self.bg_standin = None;
        let keep = r.key.clone();
        // Moving quickly: drop queued backgrounds we already moved past.
        self.images.cancel_unless(move |j| j.prio != prio::HERO || j.key == keep || j.max_w < 1000);
        let downloading = !self.images.on_disk(&r.key, &r.src);
        if let Some(img) = self.images.want(&r.key, r.src, r.w, r.crop, prio::HERO) {
            self.apply_bg(r.key, img);
            return;
        }
        // Not downloaded yet (≈1 s from Sony's servers): show the game's cover meanwhile, so the
        // previous game's art never lingers behind this game's details.
        if downloading {
            if let Some(c) = standin {
                self.bg_standin = Some(c.key.clone());
                if let Some(img) = self.images.want(&c.key, c.src, c.w, c.crop, prio::HERO) {
                    self.apply_bg_standin(img);
                }
            }
        }
    }

    /// How long until the art on its way in is all there: another put in its slot before that would
    /// jump on screen (moving quickly along the row). Nothing to wait for with Reduce motion.
    fn bg_wait(&self) -> std::time::Duration {
        if self.cfg.lock().unwrap().reduce_motion { return std::time::Duration::ZERO; }
        self.bg_flipped.map_or(std::time::Duration::ZERO, |at| BG_FADE.saturating_sub(at.elapsed()))
    }

    /// Once the art coming in is there: what's wanted by then (only the last one asked for).
    fn bg_later(&self, wait: std::time::Duration) {
        self.bg_settle.start(slint::TimerMode::SingleShot, wait, || with_app(|app| {
            let ready = |app: &mut App, key: &Option<String>| key.as_ref().and_then(|k| Some((k.clone(), if k == NO_BACKDROP { Image::default() } else { app.images.get(k)? })));
            let (pending, standin) = (app.bg_pending.clone(), app.bg_standin.clone());
            if let Some((key, img)) = ready(app, &pending) { app.apply_bg(key, img) }
            else if let Some((_, img)) = ready(app, &standin) { app.apply_bg_standin(img) }
        }));
    }

    /// Put `img` in the slot out of sight and fade it in.
    fn bg_flip(&mut self, img: Image) {
        self.bg_show_b = !self.bg_show_b;
        self.bg_flipped = Some(std::time::Instant::now());
        let ui = self.ui();
        if self.bg_show_b { ui.st().set_bg_b(img) } else { ui.st().set_bg_a(img) }
        ui.st().set_bg_show_b(self.bg_show_b);
        self.bg_changed();
    }

    /// The cover, while the art itself downloads (`bg_standin` stays set until it's shown).
    fn apply_bg_standin(&mut self, img: Image) {
        let wait = self.bg_wait();
        if !wait.is_zero() { return self.bg_later(wait); }
        self.bg_standin = None;
        self.bg_key = String::new();
        self.bg_flip(img);
    }

    /// The glass over the art follows it: at once when its blur is made already, otherwise once
    /// the art has stayed a moment (moving along a row doesn't blur every tile's art on the way).
    pub fn bg_changed(&mut self) {
        let key = self.bg_key.clone();
        if self.view != 0 || self.frost.iter().any(|(k, _)| *k == key) { return self.push_glass(true); }
        slint::Timer::single_shot(std::time::Duration::from_millis(400), move || with_app(move |app| {
            if app.bg_key == key { app.push_glass(true); }
        }));
    }

    /// The glass over the art: the art behind it, blurred (none over the dimmed Library).
    /// `Err` while its blur is still being made: the glass shown stays until it's ready (no
    /// flash of a solid pill in between).
    /// `make`: start its blur if there isn't one yet.
    pub fn bg_glass(&mut self, make: bool) -> Result<Option<Image>, ()> {
        if self.view != 0 { return Ok(None); }
        let key = self.bg_key.clone();
        let found = if make { self.frost_of(&key) } else { self.frost_cached(&key) };
        match found {
            Some(img) => Ok(Some(img)),
            None if self.frost_pending.contains(&key) => Err(()),
            None => Ok(None),
        }
    }

    /// Every glass on screen: the top bar's, and Settings' while it's open.
    fn push_glass(&mut self, make: bool) {
        self.push_bar_glass(make);
        if self.overlay == Overlay::Settings { self.push_settings_glass(make); }
    }

    fn apply_bg(&mut self, key: String, img: Image) {
        let wait = self.bg_wait();
        if !wait.is_zero() {
            self.bg_pending = Some(key);
            return self.bg_later(wait);
        }
        (self.bg_pending, self.bg_standin) = (None, None);
        self.bg_key = key;
        self.bg_flip(img);
    }

    /// An image finished loading: update whatever shows it.
    pub fn refresh_images(&mut self, key: &str) {
        self.games_image(key);
        self.game_page_image(key);
        if !self.peek_shot_key.is_empty() && key == self.peek_shot_key {
            if let Some(img) = self.images.get(key) { self.ui().st().set_home_peek_shot(img); }
        }
        // A strip thumbnail of the viewer came in (only one that did: see discover_image).
        if self.overlay == Overlay::Viewer && self.images.get(key).is_some() && self.viewer_strip_keys.iter().any(|k| k == key) { self.push_viewer(); }
        self.lib_image(key);
        self.media_image(key);
        self.profile_image(key);
        self.discover_image(key);
        if self.bg_standin.as_deref() == Some(key) && self.bg_pending.is_some() {
            if let Some(img) = self.images.get(key) {
                self.apply_bg_standin(img);
            }
        }
        if self.bg_pending.as_deref() == Some(key) {
            if let Some(img) = self.images.get(key) {
                self.apply_bg(key.to_string(), img);
            } else if self.images.has_failed(key) {
                // The background couldn't be downloaded: keep the cover standing in for it, or
                // go plain rather than leave the previous game's art.
                self.bg_pending = None;
                if !self.bg_key.is_empty() {
                    self.apply_bg(NO_BACKDROP.into(), Image::default());
                }
            }
        }
        if let Some(i) = self.tile_keys.iter().position(|k| k == key) {
            if let (Some(img), Some(mut t)) = (self.images.get(key), self.tile_model.row_data(i)) {
                t.image = img;
                t.loaded = true;
                self.tile_model.set_row_data(i, t);
            }
        }
        if key == self.hero_logo_key {
            self.push_hero();
        }
        self.grid_image_loaded(key);
        self.avatar_image_loaded(key);
        if self.hub_keys.contains(key) {
            self.push_hub();
        }
        if self.dl_keys.contains(key) && self.overlay == Overlay::Downloads {
            self.push_downloads();
        }
        if key == self.viewer_key {
            self.push_viewer();
        }
        if self.launch_keys.iter().any(|k| k == key) {
            if let Some(l) = self.launch_local {
                self.push_launch(l);
            }
        }
        self.boot_image_loaded(key);
        self.boot_cover_loaded(key);
    }

    // ------------------------------------------------------------------ library

    /// Recompute grid geometry from the window size.
    pub fn relayout(&mut self) {
        let (w, _) = self.logical_size();
        let compact = self.cfg.lock().unwrap().library_compact;
        let grid = crate::library_layout::Grid::new(w, self.scale, compact);
        self.cols = grid.cols;
        self.card_w = grid.card;
        self.row_h = grid.row;
        let (ui, k) = (self.ui(), self.scale);
        ui.st().set_card_w(self.card_w * k);
        ui.st().set_row_h(self.row_h * k);
        ui.st().set_grid_gap(grid.gap * k);
        ui.st().set_library_type_scale(grid.typography);
        ui.st().set_library_top(crate::library_layout::TOP * k);
        ui.st().set_library_compact(compact);
    }

    /// Window size in design units (the 1920×1080 canvas the UI is laid out on).
    pub fn logical_size(&self) -> (f32, f32) {
        let ui = self.ui();
        let s = ui.window().size();
        let sf = ui.window().scale_factor().max(0.1);
        if s.width == 0 {
            return (1920.0, 1080.0);
        }
        (s.width as f32 / sf / self.scale, s.height as f32 / sf / self.scale)
    }

    /// Map the design canvas onto the real window. Returns true if the scale changed.
    pub fn update_scale(&mut self) -> bool {
        let ui = self.ui();
        let s = ui.window().size();
        let sf = ui.window().scale_factor().max(0.1);
        if s.width < 100 || s.height < 100 {
            return false;
        }
        let (w, h) = (s.width as f32 / sf, s.height as f32 / sf);
        let user = std::env::var("SWARMPLAY_SCALE").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        let k = ((w / 1920.0).min(h / 1080.0) * user).clamp(0.3, 4.0);
        if (k - self.scale).abs() < 0.001 {
            return false;
        }
        self.scale = k;
        ui.global::<crate::S>().set_k(k);
        // Settings → Accessibility → Text size on top.
        ui.global::<crate::S>().set_t(k.max(TEXT_SCALE_MIN) * self.text_k());
        true
    }

    pub fn push_library(&mut self) {
        // The catalog changed under Discover: its shelves again.
        if self.carousel.stale && self.view == 1 && self.store_tab == 0 { self.refresh_discover(); }
        let ui = self.ui();
        ui.st().set_sort_label(crate::app::sort_label(self.sort).into());
        ui.st().set_sort_options(model((0..SORTS.len()).map(|i| SharedString::from(crate::app::sort_label(i))).collect()));
        ui.st().set_sort_selected(self.sort as i32);
        // When the list (and its availability) was last counted: the newest count, else when the
        // launcher last loaded it. Each game's own date is in its Game Hub's technical details.
        let counted = self.games.iter().map(|game| game.g.peers_observed.as_str()).filter_map(util::parse_iso_date).max()
            .or_else(|| (self.catalog_updated > 0.0).then(|| util::civil_from_days((self.catalog_updated / 86400.0) as i64)));
        let updated = util::fmt_date(counted);
        ui.st().set_peer_snapshot_label(if updated.is_empty() { SharedString::default() } else { tr!("List updated {updated}", updated).into() });
        self.push_genres();
        self.push_grid();
    }

    pub fn push_genres(&mut self) {
        // As matched for the grid, unless the games changed since.
        let fresh;
        let hits = if self.hits.scores.len() == self.games.len() { &self.hits } else { fresh = self.search_hits(); &fresh };
        let n = self.status_count;
        let mut status_counts = vec![0usize; n];
        let mut genre_counts = std::collections::HashMap::<&str, usize>::new();
        let mut genre_total = 0;
        // As the grid: before a search, only the games it shows.
        let shown = if self.searching() { vec![true; self.groups.members.len()] } else { self.browsable() };
        for (members, _) in self.groups.members.iter().zip(shown).filter(|(_, shown)| *shown) {
            let mut status = vec![false; n];
            let mut buckets = HashSet::new();
            let mut any = false;
            for &index in members {
                let game = &self.games[index];
                if hits.scores[index].is_none() { continue; }
                let genre_ok = self.genre == "All" || game.buckets.contains(&self.genre.as_str());
                // Console chips count what pressing them would show, with the other filters.
                if genre_ok && self.mixed_consoles && self.status_filter_ok(game) {
                    if let Some(p) = self.consoles.iter().position(|p| *p == game.g.platform) {
                        status[n - self.consoles.len() + p] = true;
                    }
                }
                // "All" resets every filter, so it always counts everything.
                status[0] |= genre_ok;
                if genre_ok && self.platform_ok(game) {
                    status[1] |= game.local.is_some();
                    let compat = self.game_compat(game);
                    status[2] |= compat.is_some_and(|entry| entry.in_game());
                }
                if self.matches_status(index) { any = true; buckets.extend(game.buckets.iter().copied()); }
            }
            for (count, present) in status_counts.iter_mut().zip(status) { *count += usize::from(present); }
            genre_total += usize::from(any);
            for bucket in buckets { *genre_counts.entry(bucket).or_default() += 1; }
        }
        let mut x = 0.0f32;
        let mut chips = Vec::new();
        let mut statuses = Vec::new();
        let mut focus_x = 0.0;
        let typography = self.scale.max(0.75);
        let mut status_end = 0.0f32;
        for (i, (label, _)) in self.genre_list.iter().enumerate() {
            if i == n { status_end = x; x = 0.0; }
            let count = if i < n { status_counts[i] } else if i == n { genre_total } else { *genre_counts.get(label.as_str()).unwrap_or(&0) };
            let c = count.to_string();
            let shown = crate::app::filter_label(label);
            let w = 32.0 * self.scale + (shown.chars().count() as f32 * 9.5 + 6.0 + c.len() as f32 * 8.6) * typography;
            if i >= n && ((self.zone == Z_CHIPS && i as i32 == self.idx) || ((self.zone != Z_CHIPS || self.idx < n as i32) && *label == self.genre)) {
                focus_x = x;
            }
            let on = if let Some(p) = self.console_chip(i) { self.platform_filter == Some(p) }
                else if i == 0 { self.status_filter == "All" && self.platform_filter.is_none() }
                else if i < n { *label == self.status_filter } else { *label == self.genre || (i == n && self.genre == "All") };
            let chip = GenreChip { index: i as i32, label: shown.into(), count: c.into(), on, x, w };
            if i < n { statuses.push(chip); } else { chips.push(chip); }
            x += w + 10.0 * self.scale;
        }
        let (win_w, _) = self.logical_size();
        let view_w = (win_w - 192.0 - 168.0) * self.scale;
        let max_scroll = (x - view_w).max(0.0);
        let scroll = (focus_x - view_w * 0.35).clamp(0.0, max_scroll);
        let ui = self.ui();
        ui.st().set_genres(model(chips));
        ui.st().set_status_filters(model(statuses));
        ui.st().set_status_filters_end(status_end);
        ui.st().set_genres_x(-scroll);
        ui.st().set_genres_more_right(x - scroll > view_w + 1.0);
    }

    pub fn push_grid(&mut self) {
        let rows = self.filtered.len().div_ceil(self.cols.max(1));
        let ui = self.ui();
        ui.st().set_grid_h((rows as f32 * self.row_h + 60.0) * self.scale);
        ui.st().set_filter_summary(self.filter_summary().into());
        ui.st().set_count_label(if self.filtered.len() == self.library_total {
            tr!("{n} game" | "{n} games" % self.filtered.len())
        } else { tr!("{0} of {n} game" | "{0} of {n} games" % self.library_total, self.filtered.len()) }.into());
        let (title, tip, button) = self.grid_nothing();
        ui.st().set_catalog_busy(self.games.is_empty() && self.syncing);
        ui.st().set_grid_empty(title.into());
        ui.st().set_grid_empty_tip(tip.into());
        ui.st().set_grid_empty_button(button.into());
        ui.st().set_search_note(self.search_note.clone().into());
        if self.zone == Z_GRID && self.idx as usize >= self.filtered.len() {
            let i = self.filtered.len().saturating_sub(1) as i32;
            self.set_focus(if self.filtered.is_empty() { Z_SEARCH } else { Z_GRID }, i.max(0));
        }
        self.grid_window = (usize::MAX, 0);
        self.push_grid_window();
        // The search keyboard's best matches follow the results.
        if self.overlay == Overlay::SearchKeys {
            self.sk_push();
        }
    }

    /// What Browse says with nothing in its grid: what happened, what to try, and a button that
    /// does it (`grid_nothing_pressed`). All empty with games to show.
    fn grid_nothing(&self) -> (String, String, String) {
        let none = String::new;
        if !self.filtered.is_empty() {
            (none(), none(), none())
        } else if self.games.is_empty() {
            if self.syncing { (tr!("Loading catalog…"), tr!("The first time takes a moment. After that it opens at once."), none()) }
            else { (tr!("Catalog is empty"), tr!("SwarmPlay couldn't get the list of games. Check your internet connection, then open SwarmPlay again."), none()) }
        } else if !self.searching() {
            if self.filters_on() { (tr!("No games with these filters"), tr!("Clear them to see every game, or choose others in Sort and filter."), tr!("Clear filters")) }
            else { (tr!("No games to show yet"), none(), none()) }
        } else if self.hits.scores.iter().any(Option::is_some) {
            (tr!("Your filters hide what you're looking for"), tr!("There are games that match “{}”, just not with these filters.", self.query.trim()), tr!("Clear filters"))
        } else {
            (tr!("No games match “{}”", self.query.trim()),
                tr!("Check the spelling, or type less of the name. Initials work too (gow finds God of War), and so does a genre, like racing."), tr!("Clear search"))
        }
    }

    pub(crate) fn filters_on(&self) -> bool {
        self.status_filter != "All" || self.platform_filter.is_some() || self.genre != "All"
    }

    /// Only rows around the viewport exist as UI elements; this keeps the grid instant with any catalog size.
    /// Scroll the Library to `pos` (design px from the top), gliding over `glide_ms`.
    pub fn set_grid_scroll(&mut self, pos: f32, glide_ms: i64) {
        let pos = pos.clamp(0.0, self.grid_scroll_max());
        let from = self.grid_scroll;
        self.grid_scroll = pos;
        let ui = self.ui();
        ui.st().set_grid_glide(glide_ms.max(0));
        ui.st().set_grid_y(-pos * self.scale);
        // Cover the whole glide path so no row is missing mid-animation, then trim.
        self.push_grid_window_span(from.min(pos), from.max(pos));
        if (from - pos).abs() > 1.0 {
            self.grid_trim.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(glide_ms.max(0) as u64 + 60), || {
                crate::app::with_app(|app| app.push_grid_window())
            });
        }
    }

    /// Mouse wheel / touchpad over the Library. A wheel notch (60 px) moves about half a row.
    pub fn grid_wheel(&mut self, dy: f32) {
        if dy == 0.0 {
            return;
        }
        // Discover goes shelf by shelf (src/store.rs).
        if self.store_tab == 0 { return self.discover_wheel(dy); }
        let notches = dy / 60.0;
        let is_wheel = dy.abs() >= 59.0 && (notches - notches.round()).abs() < 0.01;
        let step = if is_wheel { notches * self.row_h * 0.5 } else { dy / self.scale };
        let target = self.grid_scroll - step;
        self.set_grid_scroll(target, if is_wheel { 180 } else { 0 });
    }

    pub fn push_grid_window(&mut self) {
        let y = self.grid_scroll;
        self.push_grid_window_span(y, y);
    }

    /// Keep rows for scroll positions `lo..=hi` (plus 2 spare rows each side) in the model,
    /// adding and dropping rows at the edges instead of rebuilding the whole grid.
    fn push_grid_window_span(&mut self, lo: f32, hi: f32) {
        let (_, h) = self.logical_size();
        let view_h = h - crate::library_layout::TOP;
        let rows = self.filtered.len().div_ceil(self.cols.max(1));
        let first = ((lo / self.row_h).floor() as i64 - 2).max(0) as usize;
        let last = (((hi + view_h) / self.row_h).ceil() as usize + 2).min(rows);
        let (f0, l0) = self.grid_window;
        if (first, last) == (f0, l0) {
            return;
        }
        let m = self.grid_model.clone();
        let overlap = f0 < l0 && m.row_count() == l0 - f0 && first < l0 && last > f0;
        if !overlap {
            self.grid_window = (first, last);
            self.push_grid_rows();
        } else {
            for _ in f0..first.min(l0) {
                if first > f0 { m.remove(0); }
            }
            if last < l0 {
                for _ in last..l0 { m.remove(m.row_count() - 1); }
            }
            if first < f0 {
                for r in (first..f0).rev() {
                    let row = self.build_card_row(r);
                    m.insert(0, row);
                }
            }
            if last > l0 {
                for r in l0..last {
                    let row = self.build_card_row(r);
                    m.push(row);
                }
            }
            self.grid_window = (first, last);
            let (lo_k, hi_k) = (first * self.cols, last * self.cols);
            self.grid_keys.retain(|_, cards| {
                cards.retain(|k| *k >= lo_k && *k < hi_k);
                !cards.is_empty()
            });
            let keep: HashSet<String> = self.grid_keys.keys().cloned().collect();
            self.images.cancel_unless(move |j| j.prio != prio::CARD || keep.contains(&j.key));
        }
        // Look ahead so covers are ready before they scroll in.
        let ahead_to = ((last + 3) * self.cols).min(self.filtered.len());
        for k in (last * self.cols).min(ahead_to)..ahead_to {
            if let Some(r) = self.square_req(self.filtered[k], self.card_w) {
                self.images.want(&r.key, r.src, r.w, r.crop, prio::PREFETCH);
            }
        }
    }

    fn build_card_row(&mut self, r: usize) -> CardRow {
        let mut cards = Vec::new();
        // Where each game's download stands, for the covers' badges (one look per row).
        let jobs = self.downloads.snapshot();
        let installs = self.installer.snapshot();
        for c in 0..self.cols {
            let k = r * self.cols + c;
            let Some(&gi) = self.filtered.get(k) else { break };
            let req = self.square_req(gi, self.card_w);
            let img = self.get_img(&req, prio::CARD);
            if let Some(r) = &req {
                // Several cards can show the same cover (releases sharing Steam's art).
                let cards = self.grid_keys.entry(r.key.clone()).or_default();
                if !cards.contains(&k) {
                    cards.push(k);
                }
            }
            let g = &self.games[gi];
            let ce = self.game_compat(g);
            // Covers show Linux results only; the Game Hub has the rest.
            let (compat, compat_level) = ce.and_then(|e| Some((e.tag()?, e.status.level()))).unwrap_or_default();
            // Size is always visible. Version/region details belong to the selected Hub release.
            // A one-console Library says how many releases (as the Game Hub numbers them); a mixed
            // one shows the platforms there instead.
            let releases = if self.mixed_consoles { 0 } else { self.release_count(gi) };
            // Sorted by the newest, everything on screen would be marked New: the order says it.
            let mark_new = g.is_new && self.sort != 0;
            // One quiet line, as a console's store: the platforms (Hades on PS5, PS4 and PC is one
            // card), then the size.
            let mut meta: Vec<String> = if self.mixed_consoles { self.game_platforms(gi).into_iter().map(|p| p.label().to_string()).collect() } else { Vec::new() };
            meta.push(size_label(&g.g).unwrap_or_else(|| tr!("Size unknown")));
            if releases > 1 { meta.push(tr!("{n} release" | "{n} releases" % releases)); }
            cards.push(CardData {
                index: k as i32,
                title: self.game_title(gi).into(),
                meta: meta.join(" · ").into(),
                availability: crate::words::Availability::of(g.g.seeders).label().into(),
                availability_kind: crate::words::Availability::of(g.g.seeders).kind(),
                rating: g.info.as_ref().and_then(|i| i.rating.as_ref()).map(|r| crate::i18n::num(r.score as f64, 1)).unwrap_or_default().into(),
                // As a console's store: installed, or where its download stands, else new.
                badge: if let Some(l) = g.local { if self.is_hidden(l) { tr!("Hidden") } else { tr!("Installed") }.into() } else {
                    let pct = |f: f32| (f * 100.0).floor() as u32;
                    match jobs.iter().find(|j| j.topic == g.g.id) {
                        Some(j) => match installs.iter().find(|i| i.key == j.key && i.state.active()) {
                            Some(i) => tr!("Installing {}%", pct(i.progress())),
                            None => match j.state {
                                crate::downloads::State::Complete => tr!("Ready to install"),
                                crate::downloads::State::Downloading | crate::downloads::State::Checking => tr!("Downloading {}%", pct(j.progress())),
                                crate::downloads::State::Paused => tr!("Paused {}%", pct(j.progress())),
                                _ if mark_new => tr!("New"),
                                _ => String::new(),
                            },
                        },
                        None if mark_new => tr!("New"),
                        None => String::new(),
                    }.into()
                },
                console: if self.mixed_consoles { g.g.platform.label().into() } else { "".into() },
                compat: compat.into(),
                compat_level,
                loaded: img.is_some(),
                no_art: img.is_none() && req.as_ref().is_none_or(|r| self.images.has_failed(&r.key)),
                image: img.unwrap_or_default(),
            });
        }
        CardRow { index: r as i32, cards: model(cards) }
    }

    pub fn push_grid_rows(&mut self) {
        let (first, last) = self.grid_window;
        self.grid_keys.clear();
        let rows: Vec<CardRow> = (first..last.max(first)).map(|r| self.build_card_row(r)).collect();
        let keep: HashSet<String> = self.grid_keys.keys().cloned().collect();
        self.images.cancel_unless(move |j| j.prio != prio::CARD || keep.contains(&j.key));
        self.grid_model.set_vec(rows);
    }

    /// A cover finished loading: update just the cards showing it, not the whole grid.
    fn grid_image_loaded(&mut self, key: &str) {
        let Some(cards) = self.grid_keys.get(key).cloned() else { return };
        let img = self.images.get(key);
        // Neither loaded nor failed (yet): nothing to show.
        if img.is_none() && !self.images.has_failed(key) {
            return;
        }
        let (first, _) = self.grid_window;
        for k in cards {
            let (r, c) = (k / self.cols.max(1), k % self.cols.max(1));
            if r < first {
                continue;
            }
            if let Some(row) = self.grid_model.row_data(r - first) {
                if let Some(mut card) = row.cards.row_data(c) {
                    // A cover that couldn't be downloaded: the game's name instead.
                    card.no_art = img.is_none();
                    card.loaded = img.is_some();
                    card.image = img.clone().unwrap_or_default();
                    row.cards.set_row_data(c, card);
                }
            }
        }
    }

    pub fn first_visible_card(&self) -> usize {
        let y = self.grid_scroll;
        // First row whose top is on screen (a row scrolled away by a few pixels still counts).
        let row = ((y - 20.0) / self.row_h).ceil().max(0.0) as usize;
        (row * self.cols).min(self.filtered.len().saturating_sub(1))
    }

    pub fn ensure_grid_visible(&mut self) {
        let new_y = self.grid_scroll_to_show(self.idx.max(0) as usize);
        if (new_y - self.grid_scroll).abs() > 0.5 {
            self.set_grid_scroll(new_y, 260);
        }
    }

    /// The Library's scroll that shows card `card` on screen: the current one when it's in view
    /// already (and the list still reaches that far down).
    pub fn grid_scroll_to_show(&self, card: usize) -> f32 {
        let (_, h) = self.logical_size();
        let view_h = h - crate::library_layout::TOP;
        let row = card / self.cols.max(1);
        let top = row as f32 * self.row_h;
        let y = self.grid_scroll;
        // Rows sit on a grid of row_h (plus a fixed top margin in the UI), so scrolling to a
        // multiple of row_h leaves no part of the row above peeking out under the header.
        let new_y = if top < y {
            top
        } else if top + self.row_h > y + view_h {
            let min_y = top + self.row_h - view_h + 20.0;
            let snapped = (min_y / self.row_h).ceil() * self.row_h;
            // If the selected row doesn't fit below a whole row, put it at the top instead.
            if snapped <= top { snapped } else { top }
        } else {
            y
        };
        // A shorter list can't stay scrolled past its end.
        new_y.clamp(0.0, self.grid_scroll_max())
    }

    /// How far the Library scrolls: its last row (and the margin under it) at the bottom.
    pub fn grid_scroll_max(&self) -> f32 {
        let (_, h) = self.logical_size();
        let rows = self.filtered.len().div_ceil(self.cols.max(1));
        (rows as f32 * self.row_h + 60.0 - (h - crate::library_layout::TOP)).max(0.0)
    }

    /// The Library's backdrop follows the selected game, once the selection rests for a moment
    /// (scrolling past twenty games shouldn't start twenty full-screen downloads).
    pub fn focus_card_changed(&mut self) {
        self.schedule_rest_prefetch();
        self.bg_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(160), || {
            crate::app::with_app(|app| {
                if app.view != 1 || app.zone != Z_GRID || app.overlay != Overlay::None {
                    return;
                }
                if let Some(&gi) = app.filtered.get(app.idx as usize) {
                    let t = Target { game: Some(gi), local: app.games[gi].local };
                    let (bg, cover) = (app.target_bg_url(t), app.cover_req(t));
                    app.want_background_or(bg, cover);
                }
            })
        });
    }

    pub fn cycle_sort(&mut self, d: i32) {
        self.sort = (self.sort as i32 + d).rem_euclid(SORTS.len() as i32) as usize;
        self.remember_library_view();
        audio_move();
        self.apply_filter();
        self.set_grid_scroll(0.0, 0);
        self.push_library();
    }

    // ------------------------------------------------------------------ game hub

    pub fn push_hub(&mut self) {
        let Some(t) = self.hub else { return };
        let info = self.target_info(t);
        let mut keys = HashSet::new();
        let mut h = HubData::default();
        let (k, a, live) = self.kicker_for(t, true);
        h.kicker = k.into();
        h.kicker_accent = a.into();
        h.kicker_live = live;
        h.title = target_name(self, t).into();

        let lr = Self::logo_req(info.as_ref());
        if let Some(r) = &lr {
            keys.insert(r.key.clone());
            match self.get_img(&lr, prio::DETAIL) {
                Some(img) => {
                    let (w, hh) = logo_size(&img, 520.0, 170.0);
                    h.logo = img;
                    h.has_logo = true;
                    h.logo_w = w * self.scale;
                    h.logo_h = hh * self.scale;
                }
                None if self.images.on_disk(&r.key, &r.src) => h.title = SharedString::default(),
                None => {}
            }
        }
        // Same image as the Library card: it's already on disk, so the Hub opens with it instantly.
        let cover = t.game.and_then(|g| self.card_req(g))
            .or_else(|| info.as_ref().and_then(|i| req_url(&i.portrait, 440, 0.0)))
            .or_else(|| info.as_ref().and_then(|i| req_url(&i.master, 440, 0.0)))
            .or_else(|| t.local.and_then(|l| self.locals[l].l.icon0.clone()).map(|p| req_file(&p, 512)));
        if let Some(r) = &cover {
            keys.insert(r.key.clone());
        }
        if let Some(img) = self.get_img(&cover, prio::DETAIL) {
            h.cover = img;
            h.cover_loaded = true;
        }
        h.no_art = !h.cover_loaded && cover.as_ref().is_none_or(|r| self.images.has_failed(&r.key));
        h.console = self.target_platform(t).label().into();

        // KytyPS5 status is in the facts grid below, so it isn't repeated as a chip here.
        let mut chips: Vec<ChipData> = Vec::new();
        if let Some(r) = info.as_ref().and_then(|i| i.rating.as_ref()) {
            chips.push(ChipData { stars: r.score as f32, ..chip("", format!("{} · {}", crate::i18n::num(r.score as f64, 2), tr!("{n} rating" | "{n} ratings" % r.total as u64).replace(&r.total.to_string(), &thousands(r.total))), false) });
        }
        if let Some(a) = info.as_ref().and_then(|i| i.age.as_ref()).filter(|a| !a.name.is_empty()) {
            chips.push(chip("", a.name.clone(), false));
        }
        let genres: Vec<String> = info.as_ref().filter(|i| !i.genres.is_empty()).map(|i| i.genres.clone())
            .or_else(|| t.game.map(|g| self.games[g].buckets.iter().map(|s| crate::app::filter_label(s)).collect())).unwrap_or_default();
        for g in genres.into_iter().take(3) {
            chips.push(chip("", g, false));
        }
        // A repack: whose, and Brazilian Portuguese when its language file is in it.
        if let Some(g) = t.game.map(|g| &self.games[g].g).filter(|g| !g.maker.is_empty()) {
            chips.push(chip("", tr!("{} repack", g.maker), false));
            if crate::catalog::has_brazilian(g) { chips.push(chip("", tr!("Brazilian Portuguese"), true)); }
        }
        h.chips = model(chips);

        self.hub_actions = self.actions_for(t, true);
        h.actions = model(self.hub_actions.iter().map(action_data).collect());

        let g_owned = t.game.map(|i| self.games[i].g.clone());
        let g = g_owned.as_ref();
        let region = g.map(|g| g.region.clone()).unwrap_or_default();
        let ce = self.target_compat(t).cloned();
        let ps4 = self.target_platform(t) == crate::platform::Platform::Ps4;
        let mut facts: Vec<(&str, String)> = vec![
            ("YOUR RESULT", ce.as_ref().filter(|e| e.mine).map(|e| e.status.meaning().to_string()).unwrap_or_default()),
            // (On Windows the list's results for this system are Windows' own: one box, never empty.)
            ("ON LINUX", if cfg!(windows) { String::new() } else { ce.as_ref().and_then(|e| e.linux).map(|l| l.meaning().to_string()).unwrap_or_else(|| tr!("Not tested yet")) }),
            ("ON WINDOWS", ce.as_ref().and_then(|e| e.windows).map(|w| w.meaning().to_string()).unwrap_or_else(|| if cfg!(windows) { tr!("Not tested yet") } else { String::new() })),
            // Short values only: a fact box fits ~28 characters.
            ("LAST TESTED", ce.as_ref().map(|e| {
                let d = util::fmt_date(util::parse_iso_date(&e.tested_date()));
                let r = match e.reports { 0 => String::new(), n => tr!("{n} report" | "{n} reports" % n) };
                [if d.is_empty() { e.tested_date() } else { d }, r].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
            }).unwrap_or_default()),
            ("TESTED ON", ce.as_ref().map(|e| e.platforms.join(", ")).unwrap_or_default()),
            ("PUBLISHER", info.as_ref().map(|i| i.publisher.clone()).filter(|publisher| !publisher.is_empty()).unwrap_or_else(|| g.map(|g| g.detail("publisher")).unwrap_or_default())),
            ("RELEASE", g.map(|g| g.release.clone()).filter(|s| !s.is_empty()).or_else(|| info.as_ref().map(|i| util::fmt_date(util::parse_iso_date(&i.release)))).unwrap_or_default()),
            ("SIZE", g.map(|g| g.size.clone()).unwrap_or_default()),
            ("MODE", g.map(|g| mode_label(&g.mode)).filter(|s| !s.is_empty()).or_else(|| info.as_ref().and_then(|i| i.players.as_ref()).and_then(|p| p.as_i64()).map(players)).unwrap_or_default()),
            ("TITLE ID", g.map(|g| g.title_id.clone()).filter(|s| !s.is_empty()).or_else(|| t.local.map(|l| self.locals[l].l.title_id.clone())).unwrap_or_default()),
            ("REGION", region),
            ("UPDATE", g.map(|g| g.update.clone()).unwrap_or_default()),
        ];
        if let Some(game) = g {
            let observed = util::fmt_date(util::parse_iso_date(&game.peers_observed));
            facts.extend([
                // Behind "Availability": the catalog's counts, not live ones.
                ("SHARING IT (SEEDERS)", game.seeders.map(|count| count.to_string()).unwrap_or_else(|| tr!("Unknown"))),
                ("GETTING IT (LEECHERS)", game.leechers.map(|count| count.to_string()).unwrap_or_else(|| tr!("Unknown"))),
                ("COUNTED", if observed.is_empty() { tr!("Date unknown") } else { tr!("{observed} · not live", observed) }),
            ]);
            facts.extend([
                ("RELEASE VERSION", game.version.clone()),
                ("DEVELOPER", game.detail("developer")),
                ("FORMAT", game.detail("format")),
                ("CONSOLE FIRMWARE NOTE", game.detail("minimum_firmware")),
                ("INTERFACE LANGUAGES", game.detail("interface_languages")),
                ("AUDIO LANGUAGES", game.detail("audio_languages")),
                ("SOURCE", if game.maker.is_empty() { "RuTracker".to_string() } else { tr!("{} repack", game.maker) }),
            ]);
        }
        if let Some(l) = t.local {
            let lv = &self.locals[l];
            let pt = self.playtime(&lv.l);
            facts.push(("PLAY TIME", if pt.total > 0.0 { util::fmt_duration(pt.total) } else { tr!("Never played") }));
            facts.push(("LAST PLAYED", util::fmt_last_played(pt.last)));
            facts.push(("INSTALLED VERSION", lv.l.version.clone()));
            facts.push(("LOCATION", util::display_path(&lv.l.path.to_string_lossy())));
        }
        // A compact overview; technical provenance and installation data are expandable rows.
        let console = if ps4 || self.mixed_consoles { self.target_platform(t).label().to_string() } else { String::new() };
        h.subtitle = [
            console,
            info.as_ref().map(|i| i.publisher.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| g.map(|g| g.detail("publisher")).unwrap_or_default()),
            g.map(|g| g.release.clone()).unwrap_or_default(), g.map(|g| g.region.clone()).unwrap_or_default(),
        ].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into();
        h.release_name = g.and_then(|g| release_name(&target_name(self, t), &g.name)).unwrap_or_default().into();
        // The game on other platforms: "Play it on" PS5 / PS4 / PC (versions.rs).
        h.versions = model(self.version_tiles(t));
        if let Some(index) = t.game {
            // "Release 3 of 3 · newest version": releases numbered oldest first; no topic numbers.
            let members = self.release_order(index);
            h.release_count = members.len() as i32;
            let position = members.iter().position(|i| *i == index).unwrap_or(0) + 1;
            // Said by version, not by upload order (a newer upload can be an older version).
            let shown = &self.games[index];
            let newest = if shown.newer.is_some() {
                format!(" · {}", tr!("older version"))
            } else if shown.newest {
                format!(" · {}", tr!("newest version"))
            } else {
                String::new()
            };
            let count = members.len();
            let game = &self.games[index].g;
            // A repack says whose.
            let maker = if game.maker.is_empty() { String::new() } else { format!(" · {}", tr!("{} repack", game.maker)) };
            h.release_label = format!("{}{maker}{newest}", tr!("Release {position} of {count}", position, count)).into();
            h.release_detail = [game.version.clone(), game.region.clone(), size_label(game).unwrap_or_default(),
                if crate::catalog::has_brazilian(game) { tr!("Brazilian Portuguese") } else { String::new() }, game.name.clone()].into_iter()
                .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into();
        }

        // Will it play here? One headline, with the results behind it folded underneath.
        if let Some(outlook) = self.outlook(t) {
            h.verdict = outlook.headline().into();
            h.verdict_kind = outlook.kind();
            h.verdict_detail = self.verdict_detail(t).into();
        }
        // Something about this game (it crashed, it couldn't start) comes before what Download means.
        let key = self.game_key(t);
        self.keep_brief_notes_for(&key);
        if let Some((note, warn)) = self.game_note(&key).or_else(|| self.download_note(t)) {
            h.download_note = note.into();
            h.download_note_warn = warn;
        }

        // PC games: how it runs on Linux, natively or through Wine (with ProtonDB's rating).
        let pc_game = self.target_platform(t) == crate::platform::Platform::Pc;
        let steam = g.and_then(|g| g.steam.clone());
        // How it runs, said as on its "Play it on" tile (versions.rs): native, or Wine-packed,
        // or an installed .exe (catalogued or not) through Proton or Wine.
        // (Its heading comes already in the interface's language.)
        let pc_runs: Option<(String, String, i32)> = pc_game.then(|| self.plays_for(t).hub_fact()).flatten();
        // Three overview boxes: how it runs (PC games), how easy it is to get, which version.
        // The size is in the line under Download.
        let availability = g.filter(|_| t.local.is_none()).map(|g| (crate::words::Availability::of(g.seeders), crate::words::Availability::with_count(g.seeders)));
        let mode = g.map(|g| mode_label(&g.mode)).filter(|s| !s.is_empty())
            .or_else(|| info.as_ref().and_then(|i| i.players.as_ref()).and_then(|p| p.as_i64()).map(players))
            .unwrap_or_default();
        let summary: Vec<Fact> = [
            pc_runs,
            availability.map(|(a, text)| (fact_label("AVAILABILITY"), text, a.kind())),
            Some(if let Some(local) = t.local { (fact_label("INSTALLED VERSION"), self.locals[local].l.version.clone(), 0) }
                else { (fact_label("VERSION"), g.map(|g| g.version.clone()).unwrap_or_default(), 0) }),
            Some((fact_label("PLAYERS"), mode, 0)),
            Some((fact_label("DOWNLOAD SIZE"), g.and_then(size_label).unwrap_or_default(), 0)),
        ].into_iter().flatten().filter(|(_, v, _)| !v.is_empty()).take(3)
            .map(|(k, v, kind)| Fact { key: k.into(), value: v.into(), kind }).collect();
        h.facts = model(summary.chunks(3).map(|c| FactRow { items: model(c.to_vec()) }).collect());
        let mut facts = facts;
        if pc_game {
            // The emulator lists and console fields don't apply to PC games; Steam's do.
            facts.retain(|(k, _)| !matches!(*k, "YOUR RESULT" | "ON LINUX" | "ON WINDOWS" | "LAST TESTED" | "TESTED ON" | "TITLE ID" | "CONSOLE FIRMWARE NOTE" | "UPDATE"));
            if let Some(s) = &steam {
                facts.push(("METACRITIC", s.metacritic.map(|m| m.to_string()).unwrap_or_default()));
                // Whether Steam has a Linux version only matters on Linux.
                if cfg!(unix) { facts.push(("STEAM", if s.linux { tr!("Has a Linux version") } else { tr!("Windows only on Steam") })); }
                if !s.developers.is_empty() { facts.push(("DEVELOPER", s.developers.join(", "))); }
            }
            if let Some(m) = t.local.and_then(|l| self.locals[l].l.pc.as_ref()) {
                facts.push(("STARTS WITH", m.launch.clone()));
            }
        }
        let details: Vec<Fact> = facts.into_iter().filter(|(k, v)| !v.is_empty()
            && !matches!(*k, "SIZE" | "PUBLISHER" | "RELEASE" | "REGION"))
            .map(|(k, v)| Fact { key: fact_label(k).into(), value: v.into(), kind: 0 }).collect();
        h.details = model(vec![FactRow { items: model(details) }]);

        h.activity = model(self.hub_activity_cards(t, &mut keys));

        let shots_urls = self.hub_shots.clone();
        let mut shots = Vec::new();
        for u in &shots_urls {
            let r = req_url(u, 480, 0.0);
            if let Some(r) = &r {
                keys.insert(r.key.clone());
            }
            let img = self.get_img(&r, prio::DETAIL - 1);
            shots.push(Shot { loaded: img.is_some(), image: img.unwrap_or_default(), video: false });
        }
        h.shots = model(shots);

        let about: Vec<SharedString> = match info.as_ref().filter(|i| !i.long.is_empty()) {
            Some(i) => i.long.split('\n').map(str::trim).filter(|s| !s.is_empty()).map(SharedString::from).collect(),
            None => g.map(|g| if g.description.is_empty() { vec![g.excerpt.clone()] } else { g.description.clone() }).unwrap_or_default()
                .into_iter().filter(|s| !s.is_empty()).map(SharedString::from).collect(),
        };
        h.about = model(about);
        self.hub_keys = keys;
        if self.overlay == Overlay::Hub && self.zone == Z_HUB && self.idx as usize >= self.hub_actions.len() {
            self.set_focus(Z_HUB, 0);
        }
        self.ui().st().set_hub(h);
    }

    /// The results behind the Hub's verdict, in smaller text under it: what was seen on Linux
    /// and elsewhere, where that comes from, and this PC.
    fn verdict_detail(&self, t: Target) -> String {
        let platform = self.target_platform(t);
        let low = |s: &str| -> String { let mut c = s.chars(); c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default() };
        let mut lines = Vec::new();
        match self.target_compat(t) {
            Some(e) => {
                let mut seen = Vec::new();
                if e.mine {
                    seen.push(tr!("Your result on this PC: {}", low(e.status.meaning())));
                }
                // On Windows `linux` holds Windows' results (src/compat.rs `Os`), so the Windows line
                // isn't said twice.
                let windows = cfg!(windows);
                match e.linux {
                    Some(l) if e.mine && windows => seen.push(tr!("Others on Windows: {}", low(l.meaning()))),
                    Some(l) if e.mine => seen.push(tr!("Others on Linux: {}", low(l.meaning()))),
                    Some(l) if windows => seen.push(tr!("On Windows: {}", low(l.meaning()))),
                    Some(l) => seen.push(tr!("On Linux: {}", low(l.meaning()))),
                    None if !e.mine && windows => seen.push(tr!("On Windows: not tested yet")),
                    None if !e.mine => seen.push(tr!("On Linux: not tested yet")),
                    None => {}
                }
                if let Some(w) = e.windows.filter(|_| !windows) {
                    seen.push(tr!("On Windows: {}", low(w.meaning())));
                } else if !e.on_linux && !e.mine {
                    seen.push(tr!("On {0}: {1}", e.source(), low(e.status.meaning())));
                }
                lines.push(seen.join(" · "));
                let date = util::fmt_date(util::parse_iso_date(&e.tested_date()));
                let reports = match e.reports { 0 => String::new(), n => format!(" ({})", tr!("{n} report" | "{n} reports" % n)) };
                if e.reports > 0 || !date.is_empty() {
                    let from = if date.is_empty() { tr!("From the {} community list", platform.emulator()) }
                        else { tr!("From the {0} community list, last tested {1}", platform.emulator(), date) };
                    lines.push(format!("{from}{reports}"));
                }
            }
            None => lines.push(tr!("Nobody has reported how far it gets on {} yet", platform.emulator())),
        }
        lines.extend(self.pc_line(t));
        lines.join("\n")
    }

    /// The Game Hub's Activity row, for an installed game: how long it's been played, your captures
    /// of it (the latest behind), and its files (size and where).
    fn hub_activity_cards(&mut self, t: Target, keys: &mut HashSet<String>) -> Vec<crate::ActivityCard> {
        self.hub_activity.clear();
        self.hub_capture = None;
        let Some(l) = t.local else { return Vec::new() };
        let (name, path) = (self.locals[l].name.clone(), self.locals[l].l.path.clone());
        let mut cards = Vec::new();
        let pt = self.playtime(&self.locals[l].l);
        let (value, sub) = if pt.total >= 60.0 {
            let last = util::fmt_last_played(pt.last);
            let times = tr!("Played {n} time" | "Played {n} times" % pt.count.max(1));
            (util::fmt_duration_words(pt.total), if last.is_empty() { times } else { format!("{times} · {}", tr!("Last played {}", last.to_lowercase())) })
        } else {
            (tr!("Not played yet"), tr!("Your play time shows here"))
        };
        cards.push(crate::ActivityCard { icon: "gamepad".into(), kicker: tr!("PLAY TIME").into(), value: value.into(), sub: sub.into(), ..Default::default() });
        self.hub_activity.push("playtime");

        let folder = crate::media::folder_for(&name);
        let mine: Vec<std::path::PathBuf> = crate::media::list(&[crate::media::pictures_dir(), crate::media::videos_dir()])
            .into_iter().filter(|p| crate::media::game_of(p).as_deref() == Some(folder.as_str())).collect();
        let mut card = crate::ActivityCard { icon: "camera".into(), kicker: tr!("YOUR CAPTURES").into(), ..Default::default() };
        if let Some(latest) = mine.first() {
            card.value = tr!("{n} capture" | "{n} captures" % mine.len()).into();
            card.sub = crate::media::caption(latest).into();
            let r = shot_req(&latest.to_string_lossy(), 480);
            if let Some(r) = &r { keys.insert(r.key.clone()); }
            if let Some(img) = self.get_img(&r, prio::DETAIL) { card.image = img; card.has_image = true; }
            self.hub_capture = Some(latest.to_string_lossy().into_owned());
        } else {
            card.value = tr!("No captures yet").into();
            card.sub = crate::pad_kind::pick(tr!("In the game, Create takes a screenshot or a clip"), tr!("In the game, View takes a screenshot or a clip")).into();
        }
        cards.push(card);
        self.hub_activity.push("captures");

        let size = t.game.and_then(|g| size_label(&self.games[g].g)).unwrap_or_else(|| tr!("Installed"));
        let place = path.parent().map(|p| util::display_path(&p.to_string_lossy())).unwrap_or_default();
        cards.push(crate::ActivityCard { icon: "disk".into(), kicker: tr!("GAME FILES").into(), value: size.into(),
            sub: tr!("In {} · move or delete", place).into(), ..Default::default() });
        self.hub_activity.push("files");
        cards
    }

    /// ✕ on an Activity card: its part (your play history, the capture, the installed games).
    pub fn hub_activity_pressed(&mut self) {
        match self.hub_activity.get(self.idx.max(0) as usize).copied() {
            Some("playtime") => self.open_profile_page(),
            Some("captures") => match self.hub_capture.clone() {
                Some(at) => { self.open_gallery_at(Some(&at)); }
                None => self.open_media(),
            },
            Some("files") => {
                let path = self.hub.and_then(|t| t.local).map(|l| self.locals[l].l.path.clone());
                self.open_games(None, path.as_deref());
            }
            _ => {}
        }
    }

    pub fn scroll_hub(&mut self) {
        // The Hub's sections report where they start (ui/app.slint): the chosen one comes to
        // just under the top, as a page scrolls on a console.
        let ui = self.ui();
        let at = |l: f32| l / self.scale - 110.0;
        // Never scroll past the real end of the page (measured by the UI, not estimated).
        let max = ((ui.st().get_hub_content_h() - ui.st().get_hub_view_h()) / self.scale).max(0.0);
        let about = at(ui.st().get_hub_at_about());
        let y = match self.zone {
            Z_VERSIONS | Z_RELEASES => at(ui.st().get_hub_at_versions()),
            Z_SHOTS => at(ui.st().get_hub_at_shots()),
            Z_HUB_DETAILS => at(ui.st().get_hub_at_details()),
            Z_DESC => about + self.idx as f32 * 360.0,
            _ => 0.0,
        };
        if self.zone == Z_DESC && y > max && self.idx > 0 {
            // At the bottom already: don't let further presses build up.
            self.idx = ((max - about) / 360.0).ceil().max(0.0) as i32;
        }
        ui.st().set_hub_glide(420);
        ui.st().set_hub_y(-y.clamp(0.0, max) * self.scale);
    }

    /// The wheel or a touchpad over the Hub's page: a notch glides a step, a touchpad follows.
    pub fn hub_wheel(&mut self, dy: f32) {
        if dy == 0.0 { return; }
        let ui = self.ui();
        let notches = dy / 60.0;
        let is_wheel = dy.abs() >= 59.0 && (notches - notches.round()).abs() < 0.01;
        let step = if is_wheel { notches * 160.0 * self.scale } else { dy };
        let max = (ui.st().get_hub_content_h() - ui.st().get_hub_view_h()).max(0.0);
        ui.st().set_hub_glide(if is_wheel { 220 } else { 0 });
        ui.st().set_hub_y((ui.st().get_hub_y() + step).clamp(-max, 0.0));
    }

    /// The viewer's full-size copies of the selected screenshot and the next one.
    pub fn prefetch_viewer(&mut self) {
        for d in 0..2 {
            if let Some(u) = self.hub_shots.get(self.idx.max(0) as usize + d).cloned() {
                if let Some(r) = req_url(&u, 1920, 0.0) {
                    self.images.want(&r.key, r.src, r.w, r.crop, prio::PREFETCH + 2);
                }
            }
        }
    }

    pub fn scroll_shots(&mut self) {
        self.prefetch_viewer();
        let (w, _) = self.logical_size();
        let view = w - 96.0 + 30.0;
        let x = self.idx as f32 * 424.0;
        let total = self.hub_shots.len() as f32 * 424.0 + 72.0;
        self.ui().st().set_shots_x(-(x - view * 0.4).clamp(0.0, (total - view).max(0.0)) * self.scale);
    }

    pub fn push_viewer(&mut self) {
        let Some(u) = self.viewer_shots.get(self.viewer_i).cloned() else { return };
        let r = shot_req(&u, 1920);
        self.viewer_key = r.as_ref().map(|r| r.key.clone()).unwrap_or_default();
        let img = self.get_img(&r, prio::HERO);
        let n = self.viewer_shots.len();
        // Preload the neighbours for instant browsing.
        for d in [1, n.saturating_sub(1)] {
            if let Some(next) = self.viewer_shots.get((self.viewer_i + d) % n.max(1)).cloned() {
                let r = shot_req(&next, 1920);
                self.get_img(&r, prio::PREFETCH);
            }
        }
        // The strip, from the same list (the Hub's are its own thumbnails, already loaded).
        let mut keys = Vec::new();
        let mut strip = Vec::new();
        for s in self.viewer_shots.clone() {
            let r = shot_req(&s, 480);
            keys.push(r.as_ref().map(|r| r.key.clone()).unwrap_or_default());
            let img = self.get_img(&r, prio::DETAIL - 1);
            strip.push(Shot { loaded: img.is_some(), image: img.unwrap_or_default(), video: crate::media::is_video(&s) });
        }
        self.viewer_strip_keys = keys;
        crate::media::settle(&self.media_view.strip, strip);
        // The already loaded thumbnail at once, while the full-size image decodes. A recording without
        // a still has none: black behind its ▶, not the picture before it.
        let thumb = shot_req(&u, 480).and_then(|r| self.images.get(&r.key));
        if let Some(img) = img.or(thumb).or_else(|| r.is_none().then(Image::default)) { self.viewer_show(&u, img); }
        let ui = self.ui();
        ui.st().set_viewer_strip(self.media_view.strip.clone().into());
        ui.st().set_viewer_count(tr!("{0} of {1}", self.viewer_i + 1, n).into());
        // The gallery's: what it is and when, a recording's ▶, Options and □.
        let gallery = self.media_view.viewing && u.starts_with('/');
        ui.st().set_viewer_media(gallery);
        ui.st().set_viewer_caption(if gallery { crate::media::caption(std::path::Path::new(&u)) } else { String::new() }.into());
        ui.st().set_viewer_video(gallery && crate::media::is_video(&u));
        ui.st().set_viewer_index(self.viewer_i as i32);
    }

    pub fn push_menu(&mut self, title: &str) {
        let items: Vec<MenuItem> = self.menu_actions.iter().map(|a| MenuItem { label: a.label.clone().into(), icon: a.icon.into() }).collect();
        let ui = self.ui();
        ui.st().set_menu_title(title.into());
        ui.st().set_menu_items(model(items));
    }

    pub fn push_launch(&mut self, l: usize) {
        self.launch_local = Some(l);
        let t = Target { game: self.locals[l].cat, local: Some(l) };
        let bg = self.target_bg_url(t);
        let icon = self.tile_req(RowItem::Local(l));
        let logo = Self::logo_req(self.target_info(t).as_ref());
        self.launch_keys = [&bg, &icon, &logo].iter().filter_map(|r| r.as_ref().map(|r| r.key.clone())).collect();
        let (bgi, ici, logoi) = (self.get_img(&bg, prio::HERO), self.get_img(&icon, prio::HERO), self.get_img(&logo, prio::HERO));
        let ui = self.ui();
        ui.st().set_launch_name(self.locals[l].name.clone().into());
        ui.st().set_launch_bg(bgi.unwrap_or_default());
        ui.st().set_launch_icon(ici.unwrap_or_default());
        // Its logo, big in the middle (the name instead while there's none).
        ui.st().set_launch_has_logo(logoi.is_some());
        if let Some(img) = logoi {
            let (w, h) = logo_size(&img, 640.0, 240.0);
            ui.st().set_launch_logo_w(w * self.scale);
            ui.st().set_launch_logo_h(h * self.scale);
            ui.st().set_launch_logo(img);
        }
    }
}

fn audio_move() {
    crate::audio::play(crate::audio::Sound::Move);
}

/// A release's download size, the same everywhere it's shown ("183.4 GB", "766.9 MB").
pub fn size_label(g: &crate::catalog::Game) -> Option<String> {
    g.size_gb.map(|gb| crate::setup_ui::size_label((gb * (1u64 << 30) as f64) as u64))
        .or_else(|| (!g.size.is_empty()).then(|| g.size.clone()))
}

/// A count with its thousands grouped as the interface's language writes them: "77,838" in
/// English, "77.838" in Portuguese.
pub fn thousands(n: i64) -> String {
    let sep = match crate::i18n::current() { crate::i18n::Lang::PtBr => '.', _ => ',' };
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && c != '-' && (s.len() - i) % 3 == 0 && !out.ends_with('-') {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{}…", cut.rsplit_once(' ').map(|x| x.0).unwrap_or(&cut))
}

/// A release's own name for the Game Hub, when it names more than the title shown there (a
/// store's name for the game): "Tom Clancy's Splinter Cell: Blacklist Deluxe Edition" under
/// Steam's "Tom Clancy's Splinter Cell" shows what Download gets, even when the store's game is
/// the wrong one. None when it only repeats the title (in other spelling, case or numerals).
fn release_name(shown: &str, release: &str) -> Option<String> {
    fn words(s: &str) -> Vec<String> {
        const ROMAN: [(&str, &str); 9] = [("ii", "2"), ("iii", "3"), ("iv", "4"), ("v", "5"), ("vi", "6"), ("vii", "7"), ("viii", "8"), ("ix", "9"), ("x", "10")];
        let s: String = s.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
        util::norm(&s).split_whitespace()
            .filter(|w| !["the", "a", "an", "of", "and", "edition"].contains(w))
            .map(|w| ROMAN.iter().find(|(r, _)| *r == w).map_or(w, |(_, n)| *n).to_string()).collect()
    }
    let release = release.trim();
    let shown = words(shown);
    words(release).iter().any(|w| !shown.contains(w)).then(|| release.to_string())
}

#[cfg(test)]
mod release_name_tests {
    use super::release_name;

    #[test]
    fn shown_when_it_names_more_than_the_title() {
        let blacklist = "Tom Clancy’s Splinter Cell: Blacklist Deluxe Edition";
        assert_eq!(release_name("Tom Clancy's Splinter Cell", blacklist).as_deref(), Some(blacklist));
        assert_eq!(release_name("Space Engineers 2", "Space Engineers 2 - Pioneer Edition").as_deref(), Some("Space Engineers 2 - Pioneer Edition"));
    }

    #[test]
    fn hidden_when_it_repeats_the_title() {
        assert_eq!(release_name("Tom Clancy’s Splinter Cell Blacklist", "Tom Clancy's Splinter Cell: Blacklist"), None);
        assert_eq!(release_name("ELDEN RING", "Elden Ring"), None);
        assert_eq!(release_name("Heroes of Might and Magic III", "Heroes of Might & Magic 3"), None);
        assert_eq!(release_name("Mortal Kombat 1: Definitive Edition", "Mortal Kombat 1 Definitive"), None);
        assert_eq!(release_name("Celeste", ""), None);
    }
}

//! Games on a drive that's out. A console keeps showing a game installed on its extended storage
//! once that's unplugged, and says to connect it; so does SwarmPlay. Each time the game folders
//! are looked through, the games on extra drives are written down (with a copy of their pictures,
//! which are on the drive too), and shown from that while their drive isn't there.
//!
//! Only a drive that's out keeps its games: one deleted from a drive that's in leaves the list.
//! A drive is known by its UUID (config::KnownDrive), so another one in the same place isn't it.

use crate::app::*;
use crate::config::{Config, KnownDrive};
use crate::library::LocalGame;
use crate::storage::{drive_name, mounted_drives};
use crate::util;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tr::tr;

/// A drive that's out: where it was mounted, its name and its UUID.
#[derive(Clone, Debug, PartialEq)]
pub struct Gone {
    pub mount: PathBuf,
    pub name: String,
    pub uuid: String,
}

/// The drives out now, as last looked (`look`): asked by the downloads' thread too.
static GONE: Mutex<Vec<Gone>> = Mutex::new(Vec::new());

/// A game on an extra drive, as it was when last seen.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Kept {
    uuid: String,
    drive: String,
    game: LocalGame,
}

/// Of the drives known, the ones that aren't mounted. `now`: those with their UUID; `mounts`:
/// everything mounted where drives go (one whose UUID can't be read is still there).
fn gone(known: &[KnownDrive], now: &[(PathBuf, String)], mounts: &[PathBuf]) -> Vec<Gone> {
    known.iter().filter(|k| {
        let at = Path::new(&k.mount);
        !now.iter().any(|(_, uuid)| *uuid == k.uuid) && (now.iter().any(|(m, _)| m == at) || !mounts.iter().any(|m| m == at))
    }).map(|k| Gone { mount: PathBuf::from(&k.mount), name: drive_name(&k.mount), uuid: k.uuid.clone() }).collect()
}

#[cfg(unix)]
fn mounts() -> Vec<PathBuf> {
    crate::folder_pick::mounted(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default()).into_iter().map(|(at, _)| at).collect()
}
#[cfg(windows)]
fn mounts() -> Vec<PathBuf> { mounted_drives().into_iter().map(|(at, _)| at).collect() }

/// See which drives are out. (The ones that left, the ones that came back) since the last look.
pub fn look(known: &[KnownDrive], now: &[(PathBuf, String)]) -> (Vec<Gone>, Vec<Gone>) {
    let new = gone(known, now, &mounts());
    let mut last = GONE.lock().unwrap();
    let left = new.iter().filter(|g| !last.iter().any(|o| o.uuid == g.uuid)).cloned().collect();
    // Forgotten isn't back: only one that's mounted.
    let back = last.iter().filter(|o| now.iter().any(|(_, uuid)| *uuid == o.uuid)).cloned().collect();
    *last = new;
    (left, back)
}

/// The name of the drive `path` is on, when it's out (None: the path is there, or its drive is).
pub fn drive_of(path: &Path) -> Option<String> {
    if path.exists() { return None; }
    if let Some(g) = GONE.lock().unwrap().iter().filter(|g| path.starts_with(&g.mount)).max_by_key(|g| g.mount.as_os_str().len()) {
        return Some(g.name.clone());
    }
    unknown_drive(path, crate::storage::drive_connected(path))
}

/// A drive nobody wrote down (a download on one that holds no folder of Settings'): where the
/// desktop mounts drives by itself, a folder is only ever on one. Not /mnt: people make folders there.
#[cfg_attr(windows, allow(dead_code))]
fn unknown_drive(path: &Path, connected: bool) -> Option<String> {
    let rest = path.strip_prefix("/run/media").ok()?;
    // /run/media/<user>/<drive>
    let name = rest.components().nth(1)?.as_os_str();
    (!connected).then(|| name.to_string_lossy().into_owned())
}

fn store() -> PathBuf { util::config_dir().join("drive-games.json") }
fn art_dir() -> PathBuf { util::data_dir().join("drive-art") }

fn load() -> Vec<Kept> {
    std::fs::read(store()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(kept: &[Kept]) {
    let Ok(json) = serde_json::to_vec_pretty(kept) else { return };
    if std::fs::read(store()).is_ok_and(|old| old == json) || (kept.is_empty() && !store().exists()) { return; }
    if let Err(e) = util::atomic_write(&store(), &json) { crate::log!("couldn't write down the games on extra drives: {e}"); }
}

/// What's written down after a look: the games `found` on each drive that was in all along
/// (`here`: where, UUID), whatever was known of the others while its folder is still in Settings.
fn update(kept: Vec<Kept>, found: &[LocalGame], here: &[(PathBuf, String)], dirs: &[PathBuf]) -> Vec<Kept> {
    let mut new: Vec<Kept> = kept.into_iter()
        .filter(|k| !here.iter().any(|(_, uuid)| *uuid == k.uuid) && dirs.iter().any(|d| k.game.path.starts_with(d))).collect();
    for g in found {
        if let Some((at, uuid)) = here.iter().filter(|(at, _)| g.path.starts_with(at)).max_by_key(|(at, _)| at.as_os_str().len()) {
            new.push(Kept { uuid: uuid.clone(), drive: drive_name(&at.to_string_lossy()), game: g.clone() });
        }
    }
    new
}

/// The games of the drives that are out, but for those found all the same.
fn missing(kept: &[Kept], found: &[LocalGame], gone: &[Gone]) -> Vec<LocalGame> {
    kept.iter().filter(|k| gone.iter().any(|g| g.uuid == k.uuid) && !found.iter().any(|f| f.id == k.game.id))
        .map(|k| LocalGame { away: Some(k.drive.clone()), ..k.game.clone() }).collect()
}

/// Copies of a game's pictures, to show while its drive is out (made again when they changed).
fn keep_art(dir: &Path, game: &mut LocalGame) {
    let copy = |from: &Option<PathBuf>, what: &str| -> Option<PathBuf> {
        let from = from.as_ref()?;
        let to = dir.join(format!("{}-{what}.png", game.id));
        if to == *from { return Some(to); }
        let size = std::fs::metadata(from).ok()?.len();
        if std::fs::metadata(&to).is_ok_and(|m| m.len() == size) { return Some(to); }
        std::fs::create_dir_all(dir).ok()?;
        std::fs::copy(from, &to).ok()?;
        Some(to)
    };
    let (icon, pic) = (copy(&game.icon0, "icon"), copy(&game.pic0, "pic"));
    (game.icon0, game.pic0) = (icon, pic);
}

/// Every installed game: the ones in the game folders, and the ones on drives that are out.
pub fn library(cfg: &Config) -> Vec<LocalGame> {
    let dirs = cfg.game_dir_paths();
    let before = mounted_drives();
    let mut found = crate::library::scan(&dirs);
    let after = mounted_drives();
    // Only a drive in before and after, every folder of it read, says what's on it: one pulled out
    // meanwhile looks empty.
    let read = |at: &Path| dirs.iter().filter(|d| d.starts_with(at))
        .all(|d| std::fs::read_dir(d).map_or_else(|e| e.kind() == std::io::ErrorKind::NotFound, |_| true));
    let here: Vec<(PathBuf, String)> = after.iter()
        .filter(|d| before.contains(d) && cfg.drives.iter().any(|k| k.uuid == d.1) && read(&d.0)).cloned().collect();
    let mut kept = update(load(), &found, &here, &dirs);
    for k in &mut kept { if here.iter().any(|(_, uuid)| *uuid == k.uuid) { keep_art(&art_dir(), &mut k.game); } }
    save(&kept);
    // Pictures of games no longer written down go.
    for e in std::fs::read_dir(art_dir()).into_iter().flatten().flatten() {
        if !kept.iter().any(|k| [&k.game.icon0, &k.game.pic0].into_iter().flatten().any(|p| *p == e.path())) { let _ = std::fs::remove_file(e.path()); }
    }
    found.extend(missing(&kept, &found, &gone(&cfg.drives, &after, &mounts())));
    found.sort_by_key(|g| g.name.to_lowercase());
    found
}

impl App {
    /// The drives that left or came back since the last look, said once each. Whether any did.
    pub fn drives_look(&mut self, now: &[(PathBuf, String)]) -> bool {
        let (known, folders) = {
            let c = self.cfg.lock().unwrap();
            let folders: Vec<PathBuf> = c.storage.iter().chain([&c.install_dir, &c.download_dir]).map(|f| util::expand_home(f)).chain(c.game_dir_paths()).collect();
            (c.drives.clone(), folders)
        };
        // One with nothing of SwarmPlay's any more comes and goes unsaid.
        let used = |g: &Gone| folders.iter().any(|f| f.starts_with(&g.mount));
        let (left, back) = look(&known, now);
        if left.is_empty() && back.is_empty() { return false; }
        let kept = load();
        let games = |g: &Gone| kept.iter().filter(|k| k.uuid == g.uuid).count();
        for g in left.iter().filter(|g| used(g)) {
            crate::log!("drive {} is out", g.mount.display());
            let n = games(g);
            let text = if n > 0 { tr!("{n} game waits for it" | "{n} games wait for it" % n) } else { tr!("What's on it waits for it") };
            self.notify(crate::toast::Cat::System, crate::toast::WARN, "disk", &tr!("{} disconnected", g.name), &text,
                crate::toast::Action::Settings("STORAGE".into()), &format!("drive:{}", g.uuid), false);
        }
        for g in back.iter().filter(|g| used(g)) {
            crate::log!("drive {} is back", g.name);
            let n = games(g);
            let text = if n > 0 { tr!("{n} game ready to play" | "{n} games ready to play" % n) } else { tr!("Ready to use") };
            self.notify(crate::toast::Cat::System, crate::toast::DONE, "disk", &tr!("{} connected", g.name), &text,
                crate::toast::Action::Settings("STORAGE".into()), &format!("drive:{}", g.uuid), false);
        }
        true
    }

    /// Play (or Connect) on a game whose drive is out: look again, in case it was just put in;
    /// otherwise say what to do.
    pub fn away_press(&mut self, id: &str) {
        self.rescan_library();
        let Some(l) = self.locals.iter().position(|g| g.l.id == id) else { return };
        match self.locals[l].l.away.clone() {
            Some(drive) => {
                crate::audio::play(crate::audio::Sound::Error);
                self.note_game_brief(id, &tr!("It's on {}: connect that drive to play", drive), true);
            }
            None => self.launch(l),
        }
    }

    /// Off the list, for a drive that isn't coming back. Nothing on it is touched: put in again,
    /// its games show again.
    pub fn away_forget(&mut self, id: &str) {
        let mut kept = load();
        kept.retain(|k| k.game.id != id);
        save(&kept);
        crate::audio::play(crate::audio::Sound::Back);
        self.rescan_library();
        self.toast(&tr!("Taken off the list"), &tr!("It shows again when its drive is connected"), "disk", crate::toast::DONE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(at: &str, uuid: &str) -> KnownDrive { KnownDrive { uuid: uuid.into(), mount: at.into() } }
    fn at(path: &str, uuid: &str) -> (PathBuf, String) { (path.into(), uuid.into()) }
    fn game(id: &str, path: &str) -> LocalGame { LocalGame { id: id.into(), name: id.into(), path: path.into(), ..Default::default() } }
    fn ids(kept: &[Kept]) -> Vec<&str> { kept.iter().map(|k| k.game.id.as_str()).collect() }

    #[test]
    fn a_drive_is_out_by_its_uuid_not_by_its_place() {
        let drives = [known("/run/media/me/SSD", "u1")];
        assert_eq!(gone(&drives, &[], &[]).len(), 1);
        assert!(gone(&drives, &[at("/run/media/me/SSD", "u1")], &["/run/media/me/SSD".into()]).is_empty());
        assert!(gone(&drives, &[at("/run/media/other/SSD", "u1")], &[]).is_empty(), "mounted somewhere else");
        assert_eq!(gone(&drives, &[at("/run/media/me/SSD", "u2")], &["/run/media/me/SSD".into()]).len(), 1, "another drive in its place");
        assert!(gone(&drives, &[], &["/run/media/me/SSD".into()]).is_empty(), "there, its UUID can't be read");
    }

    #[test]
    fn games_stay_while_their_drive_is_out_and_go_when_deleted_from_it() {
        let dirs = [PathBuf::from("/home/me/Games"), PathBuf::from("/run/media/me/SSD/Games")];
        let ssd = [at("/run/media/me/SSD", "u1")];
        let (home, a, b) = (game("home", "/home/me/Games/h"), game("a", "/run/media/me/SSD/Games/a"), game("b", "/run/media/me/SSD/Games/b"));
        let kept = update(vec![], &[home.clone(), a.clone(), b.clone()], &ssd, &dirs);
        assert_eq!(ids(&kept), ["a", "b"], "not the ones on this PC's own drive");
        // Unplugged: both still there, saying which drive.
        let kept = update(kept, &[home.clone()], &[], &dirs);
        let out = gone(&[known("/run/media/me/SSD", "u1")], &[], &[]);
        let away = missing(&kept, &[home.clone()], &out);
        assert_eq!(away.iter().map(|g| (g.id.as_str(), g.away.is_some())).collect::<Vec<_>>(), [("a", true), ("b", true)]);
        // Back, with one deleted meanwhile: only what's on it.
        let kept = update(kept, &[home.clone(), a.clone()], &ssd, &dirs);
        assert_eq!(ids(&kept), ["a"]);
        assert!(missing(&kept, &[home, a], &[]).is_empty());
        // Its folder taken off Settings while it's out: its games go too.
        assert!(update(kept, &[], &[], &dirs[..1]).is_empty());
    }

    #[test]
    fn what_is_written_down_reads_back() {
        let pc = crate::pcgame::Manifest { version: 1, name: "Celeste".into(), topic: 5, launch: "start.sh".into(), kind: crate::pcgame::Kind::Script, alternatives: vec![] };
        let kept = vec![Kept { uuid: "u1".into(), drive: "SSD".into(), game: LocalGame { pc: Some(pc), away: Some("SSD".into()), ..game("a", "/x/a") } }];
        let back: Vec<Kept> = serde_json::from_slice(&serde_json::to_vec(&kept).unwrap()).unwrap();
        assert_eq!((back[0].game.path.clone(), back[0].game.pc.clone()), (kept[0].game.path.clone(), kept[0].game.pc.clone()));
        assert_eq!(back[0].game.away, None, "whether it's out is seen, not read");
    }

    #[test]
    fn a_games_pictures_are_kept_for_when_its_drive_is_out() {
        let t = tempfile::tempdir().unwrap();
        let icon = t.path().join("icon0.png");
        std::fs::write(&icon, b"one").unwrap();
        let mut g = LocalGame { icon0: Some(icon.clone()), pic0: Some(t.path().join("none.png")), ..game("a", "/x/a") };
        let art = t.path().join("art");
        keep_art(&art, &mut g);
        std::fs::remove_file(&icon).unwrap();
        assert_eq!(std::fs::read(g.icon0.as_ref().unwrap()).unwrap(), b"one");
        assert_eq!(g.pic0, None);
    }

    #[test]
    #[cfg(unix)]
    fn a_download_on_a_drive_nobody_wrote_down_still_says_which() {
        let p = Path::new("/run/media/me/Games SSD/dl/torrent-x");
        assert_eq!(unknown_drive(p, false).as_deref(), Some("Games SSD"));
        assert_eq!(unknown_drive(p, true), None, "it's in: the folder is what's gone");
        assert_eq!(unknown_drive(Path::new("/mnt/games/x"), false), None);
        assert_eq!(unknown_drive(Path::new("/home/me/x"), false), None);
    }
}

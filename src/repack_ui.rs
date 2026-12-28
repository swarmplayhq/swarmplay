//! Repacks on Home (src/repack.rs): each one found on a drive shows as a console shows a disc put
//! in, its cover at the front of the row with the disc peeking out. Install asks where (a button per
//! drive, with its free space), then checks the files and installs it with the disc spinning and a
//! bar on the cover; the island says how far. Once installed it's an ordinary game in the Library.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::repack::Repack;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tr::tr;

/// A repack found, with its catalog release when one has its name (for its art and details).
#[derive(Clone, Debug)]
pub struct RepackV {
    pub r: Repack,
    pub cat: Option<usize>,
}

/// The repack being installed.
pub struct RepackJob {
    pub dir: PathBuf,
    /// The download it came from, if it did: its install is recorded under it (Downloads).
    pub key: Option<String>,
    /// What its archives weigh (its record's total).
    pub size: u64,
    pub name: String,
    /// 0: checking its files, 1: installing, 2: checking the installed game's.
    pub phase: u8,
    pub frac: f32,
    pub cancel: Arc<AtomicBool>,
}

impl App {
    /// Where repacks are looked for: the downloads folder, the game folders, the top of every drive
    /// the settings know, and the home's Downloads.
    fn repack_roots(&self) -> Vec<PathBuf> {
        let c = self.cfg.lock().unwrap();
        // The drives in the settings (Storage), not every one mounted.
        let mut roots = vec![crate::util::expand_home(&c.download_dir)];
        roots.extend(c.game_dir_paths());
        roots.extend(c.drives.iter().map(|d| PathBuf::from(&d.mount)));
        roots.extend(c.storage.iter().map(|p| crate::util::expand_home(p)));
        roots.push(crate::util::expand_home("~/Downloads"));
        roots.sort();
        roots.dedup();
        roots
    }

    /// Look for repacks, in the background (reading installers to tell Inno ones takes a moment).
    pub fn repack_scan(&mut self) {
        let roots = self.repack_roots();
        std::thread::spawn(move || {
            let found = crate::repack::scan(&roots);
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.repacks_found(found)));
        });
    }

    /// A download's release title by its key, for naming a repack that sits in its `torrent-<key>` folder.
    fn download_title(&self) -> impl Fn(&str) -> Option<String> {
        let titles: std::collections::HashMap<String, String> = self.downloads.snapshot().into_iter().map(|j| (j.key, j.name)).collect();
        move |key| titles.get(key).cloned()
    }

    fn repacks_found(&mut self, mut found: Vec<Repack>) {
        let title = self.download_title();
        for r in &mut found { crate::repack::name_from_download(r, &title); }
        if found.len() != self.repacks.len() { crate::log!("repacks: {} on the drives", found.len()); }
        // One already installed (the Library has a PC game of that name) is a disc already copied.
        let installed: std::collections::HashSet<String> = self.locals.iter()
            .filter(|l| l.l.platform == crate::platform::Platform::Pc).map(|l| crate::util::norm(&l.name)).collect();
        // A download's (FitGirl's from the Store) is installed from Downloads, by itself: not
        // a disc on Home too, named after its torrent folder.
        let downloads: Vec<PathBuf> = self.downloads.snapshot().into_iter().map(|j| j.folder).collect();
        let index = CatalogIndex::new(self.games.iter().map(|g| (&g.g, g.name.as_str())));
        let list: Vec<RepackV> = found.into_iter()
            .filter(|r| !downloads.iter().any(|d| r.dir.starts_with(d)))
            .filter(|r| !installed.contains(&crate::util::norm(&r.name)) || self.repack_job.as_ref().is_some_and(|j| j.dir == r.dir))
            .map(|r| {
                let probe = crate::library::LocalGame { name: r.name.clone(), platform: crate::platform::Platform::Pc, ..Default::default() };
                RepackV { cat: index.find(&probe), r }
            }).collect();
        // Said once each: a new one found.
        for v in &list {
            let key = format!("repack:{}", v.r.dir.display());
            if self.repack_told.insert(v.r.dir.clone()) && !self.boot_first_scan {
                let place = crate::storage::drive_name(&crate::storage::mount_point(&v.r.dir));
                self.notify(crate::toast::Cat::Installs, crate::toast::INFO, "download", &tr!("{} is ready to install", v.r.name),
                    &tr!("A repack on {} · on Home", place), crate::toast::Action::None, &key, false);
            }
        }
        self.boot_first_scan = false;
        let same = list.len() == self.repacks.len() && list.iter().zip(&self.repacks).all(|(a, b)| a.r == b.r && a.cat == b.cat);
        if same { return; }
        self.repacks = list;
        self.build_row();
        self.push_row();
        self.push_hero();
        if self.view == 0 && self.row_repack(self.sel).is_some() { self.show_row_background(self.sel, true); }
    }

    /// Each repack's catalog release again (the catalog came in after they were found, or changed):
    /// their art and details come from it.
    pub fn repack_relink(&mut self) {
        if self.repacks.is_empty() { return; }
        let index = CatalogIndex::new(self.games.iter().map(|g| (&g.g, g.name.as_str())));
        let mut changed = false;
        for v in &mut self.repacks {
            let probe = crate::library::LocalGame { name: v.r.name.clone(), platform: crate::platform::Platform::Pc, ..Default::default() };
            let cat = index.find(&probe);
            if cat != v.cat { v.cat = cat; changed = true; }
        }
        if changed && self.view == 0 {
            self.push_row();
            if self.row_repack(self.sel).is_some() {
                self.push_hero();
                self.show_row_background(self.sel, true);
            }
        }
    }

    /// The repack row item `i` is, if it is one.
    pub fn row_repack(&self, i: usize) -> Option<usize> {
        match self.row.get(i) { Some(RowItem::Repack(r)) => Some(*r), _ => None }
    }

    /// How far a repack's install is (below 0: not installing).
    pub fn repack_progress(&self, r: usize) -> f32 {
        match (&self.repack_job, self.repacks.get(r)) {
            (Some(j), Some(v)) if j.dir == v.r.dir => whole(j.phase, j.frac),
            _ => -1.0,
        }
    }

    /// The line under a repack's name on Home.
    pub fn repack_sub(&self, r: usize) -> String {
        let Some(v) = self.repacks.get(r) else { return String::new() };
        match &self.repack_job {
            Some(j) if j.dir == v.r.dir && j.phase != 1 => tr!("Checking its files · {}%", (j.frac * 100.0) as u32),
            Some(j) if j.dir == v.r.dir => tr!("Copying · {}%", (self.repack_progress(r) * 100.0) as u32),
            _ => {
                let size = crate::storage::size(v.r.size());
                let what = if v.r.maker.is_empty() { tr!("Repack") } else { tr!("{} repack", v.r.maker) };
                let dub = if v.r.brazilian() { format!(" · {}", tr!("Brazilian Portuguese")) } else { String::new() };
                format!("{what} · {size}{dub}")
            }
        }
    }

    /// The hero beside a repack: what it is, and Install (or Cancel while it installs).
    pub fn repack_hero(&self, r: usize, h: &mut crate::HeroData) {
        let Some(v) = self.repacks.get(r) else { return };
        let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
        let busy = self.repack_job.as_ref().is_some_and(|j| j.dir == v.r.dir);
        let place = crate::storage::drive_name(&crate::storage::mount_point(&v.r.dir));
        h.kicker = if busy { tr!("INSTALLING") } else { tr!("READY TO INSTALL") }.into();
        h.kicker_live = busy;
        h.desc = if busy {
            tr!("It installs on its own: its installer runs out of sight. You can keep using SwarmPlay, even play.")
        } else {
            tr!("A repack on {}. Install checks its files, then installs it without its installer's windows, like copying a disc.", place)
        }.into();
        let mut chips = vec![crate::ChipData { icon: "disk".into(), text: crate::storage::size(v.r.size()).into(), gold: false, dot: 0, stars: 0.0 }];
        if !v.r.maker.is_empty() {
            chips.push(crate::ChipData { icon: "tag".into(), text: tr!("{} repack", v.r.maker).into(), gold: false, dot: 0, stars: 0.0 });
        }
        if v.r.brazilian() {
            chips.push(crate::ChipData { icon: "sound".into(), text: tr!("Brazilian Portuguese").into(), gold: true, dot: 0, stars: 0.0 });
        }
        h.chips = slint::ModelRc::new(slint::VecModel::from(chips));
        let actions = if busy { vec![ActionDef { danger: true, ..mk("repack_cancel", &tr!("Cancel install"), "close", true) }] }
            else { vec![mk("repack_install", &tr!("Install"), "download", true)] };
        h.actions = slint::ModelRc::new(slint::VecModel::from(actions.iter().map(|a| crate::ActionData {
            id: a.id.into(), label: a.label.clone().into(), icon: a.icon.into(), primary: a.primary, danger: a.danger, round: a.round,
        }).collect::<Vec<_>>()));
    }

    pub fn repack_actions(&self, r: usize) -> Vec<ActionDef> {
        let mk = |id, label: &str, icon, primary| ActionDef { id, label: label.into(), icon, primary, danger: false, round: false };
        let busy = self.repacks.get(r).is_some_and(|v| self.repack_job.as_ref().is_some_and(|j| j.dir == v.r.dir));
        if busy { vec![ActionDef { danger: true, ..mk("repack_cancel", &tr!("Cancel install"), "close", true) }] }
        else { vec![mk("repack_install", &tr!("Install"), "download", true)] }
    }

    /// What a repack takes on its drive once installed, when its catalog page says.
    fn repack_installed(&self, v: &RepackV) -> Option<u64> {
        v.cat.and_then(|c| self.games.get(c)).and_then(|g| g.g.installed_bytes())
    }

    /// The drives a game can go to, with room for `need`: (games folder, drive's name, free bytes).
    /// The folder new games go to first, then the other game folders and Storage's places.
    fn drives_with_room(&self, need: u64) -> Vec<(PathBuf, String, u64)> {
        let (dirs, install) = { let c = self.cfg.lock().unwrap(); (c.game_dir_paths(), crate::util::expand_home(&c.install_dir)) };
        let places = self.storage_places().into_iter().map(|p| crate::util::expand_home(&p.install));
        let mut choices: Vec<(PathBuf, String, u64)> = Vec::new();
        for d in std::iter::once(install).chain(dirs).chain(places) {
            if !crate::storage::drive_connected(&d) { continue; }
            let mount = crate::storage::mount_point(&d);
            if choices.iter().any(|(p, _, _)| crate::storage::mount_point(p) == mount) { continue; }
            let free = crate::downloads::free_space(&d).unwrap_or(0);
            choices.push((d, crate::storage::drive_name(&mount), free));
        }
        choices.retain(|(_, _, free)| *free > need);
        choices
    }

    /// Install pressed: where to? A button for each drive with room for the game installed.
    pub fn repack_ask(&mut self, r: usize) {
        let Some(v) = self.repacks.get(r) else { return };
        if self.repack_job.is_some() {
            return self.toast(&tr!("One install at a time"), &tr!("{} is installing", self.repack_job.as_ref().map(|j| j.name.clone()).unwrap_or_default()), "alert", crate::toast::FAILED);
        }
        let need = crate::repack::room_needed(v.r.size(), self.repack_installed(v));
        let choices = self.drives_with_room(need);
        if choices.is_empty() {
            return self.toast(&tr!("No drive has room for it"), &tr!("It needs about {} free", crate::storage::size(need)), "alert", crate::toast::FAILED);
        }
        self.power_choices = choices.iter().map(|(p, name, free)| (p.clone(), tr!("Install on {} · {} free", name, crate::storage::size(*free)))).collect();
        self.power_repack = r;
        self.power_install = None;
        self.power_ask(crate::os::power::Power::Repack);
    }

    /// Install on another drive (Downloads, a finished download): a button for each drive with
    /// room for the game installed, as a repack's Install asks.
    pub fn install_elsewhere(&mut self, key: &str) {
        let Some(job) = self.downloads.job(key) else { return };
        let game = self.games.iter().find(|g| g.g.id == job.topic);
        let need = match game {
            Some(g) if !g.g.maker.is_empty() => crate::repack::room_needed(job.total, g.g.installed_bytes()),
            _ => job.total + job.total / 10,
        };
        // Not the drive it was going to: that's why another is asked for.
        let current = job.install_to.clone().unwrap_or_else(|| crate::util::expand_home(&self.cfg.lock().unwrap().install_dir));
        let here = crate::storage::mount_point(&current);
        let choices: Vec<_> = self.drives_with_room(need).into_iter().filter(|(p, _, _)| crate::storage::mount_point(p) != here).collect();
        if choices.is_empty() {
            audio::play(Sound::Error);
            return self.note_download(key, &tr!("No other drive has room for it: it needs about {} free", crate::storage::size(need)));
        }
        self.power_choices = choices.iter().map(|(p, name, free)| (p.clone(), tr!("Install on {} · {} free", name, crate::storage::size(*free)))).collect();
        self.power_install = Some((key.to_string(), job.name.clone()));
        self.power_ask(crate::os::power::Power::Repack);
    }

    /// The card's words: what it is and what happens.
    pub fn repack_card_words(&self) -> (String, String) {
        if let Some((_, name)) = &self.power_install {
            return (tr!("Install {} on another drive?", name), tr!("The download stays where it is; the game is installed on the drive you choose."));
        }
        let Some(v) = self.repacks.get(self.power_repack) else { return (String::new(), String::new()) };
        let mut text = tr!("SwarmPlay checks its files, then installs it out of sight: no installer windows.");
        if v.r.brazilian() { text = format!("{text} {}", tr!("Brazilian Portuguese included.")); }
        (tr!("Install {}?", v.r.name), text)
    }

    /// A drive chosen on the card: install there.
    pub fn repack_start(&mut self, base: PathBuf) {
        if let Some((key, _)) = self.power_install.take() {
            self.install_failures.remove(&key);
            self.downloads.set_install_to(&key, Some(base));
            return self.install_download(&key);
        }
        let Some(v) = self.repacks.get(self.power_repack).cloned() else { return };
        if let Err(e) = self.repack_begin(v.clone(), base, None) {
            audio::play(Sound::Error);
            self.toast(&tr!("Couldn't install {}", v.r.name), &e, "alert", crate::toast::FAILED);
        }
    }

    /// A repack downloaded from the catalog (FitGirl's), installed like one found on a drive: its
    /// folder is the download's, or the one folder in it.
    /// Not one (false): installed as any other download. One that can't start says why.
    pub fn repack_from_download(&mut self, key: &str, folder: &std::path::Path, cat: Option<usize>, base: PathBuf) -> Result<bool, String> {
        let found = crate::repack::find(folder).or_else(|| {
            let dirs: Vec<PathBuf> = std::fs::read_dir(folder).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            (dirs.len() == 1).then(|| crate::repack::find(&dirs[0])).flatten()
        });
        let Some(mut r) = found else { return Ok(false) };
        // Named as the catalog names the game (the folder may be the torrent's).
        if let Some(c) = cat { r.name = self.games[c].name.clone(); } else { crate::repack::name_from_download(&mut r, self.download_title()); }
        // Installed already (before installs from a download were recorded): recorded now, so
        // Downloads says so and it isn't tried again.
        let dest = base.join(crate::pcgame::folder_name(&r.name));
        if crate::pcgame::Manifest::read(&dest).is_some() {
            let topic = cat.map(|c| self.games[c].g.id).unwrap_or(0);
            let recorded = self.installer.outside_begin(key, topic, &r.name, r.size())
                .and_then(|()| self.installer.outside_end(key, Ok(dest.clone()), false));
            match recorded {
                Ok(()) => crate::log!("repack: {} was already installed at {}", r.name, dest.display()),
                Err(e) => crate::log!("repack: {} is installed at {}, but not recorded: {e:#}", r.name, dest.display()),
            }
            return Ok(true);
        }
        if self.repack_job.is_some() {
            return Err(tr!("{} is installing: one install at a time", self.repack_job.as_ref().map(|j| j.name.clone()).unwrap_or_default()));
        }
        self.repack_begin(RepackV { r, cat }, base, Some(key.to_string()))?;
        Ok(true)
    }

    fn repack_begin(&mut self, v: RepackV, base: PathBuf, key: Option<String>) -> Result<(), String> {
        let dest = base.join(crate::pcgame::folder_name(&v.r.name));
        if crate::pcgame::Manifest::read(&dest).is_some() {
            return Err(tr!("Already installed at {}", dest.display()));
        }
        // Room for the game installed, checked now rather than after an hour of unpacking (the
        // download on the same drive is already counted: it's there).
        let need = crate::repack::room_needed(v.r.size(), self.repack_installed(&v));
        let free = crate::downloads::free_space(&base).unwrap_or(u64::MAX);
        if free < need {
            return Err(crate::repack::no_room(&base, need, free));
        }
        let topic = v.cat.map(|c| self.games[c].g.id).unwrap_or(0);
        if let Some(key) = &key {
            self.installer.outside_begin(key, topic, &v.r.name, v.r.size()).map_err(|e| format!("{e:#}"))?;
        }
        // The prefix it'll play in (sessions.rs: prefixes/<the game's id>), so what its installer
        // set up there is there for the game.
        let id = crate::util::sha1_hex(&dest.to_string_lossy())[..12].to_string();
        let prefix = crate::util::data_dir().join("prefixes").join(id);
        let cancel = Arc::new(AtomicBool::new(false));
        let from_download = key.is_some();
        self.repack_job = Some(RepackJob { dir: v.r.dir.clone(), key, size: v.r.size(), name: v.r.name.clone(), phase: 0, frac: 0.0, cancel: cancel.clone() });
        audio::play(Sound::Select);
        self.repack_changed();
        let r = v.r.clone();
        std::thread::spawn(move || {
            let last = std::sync::Mutex::new((u8::MAX, -1.0f32, std::time::Instant::now()));
            let report = |phase: u8, done: u64, total: u64| {
                let frac = if total == 0 { 0.0 } else { (done as f64 / total as f64).min(0.999) as f32 };
                let mut l = last.lock().unwrap();
                // A few times a second, whatever the files do.
                if l.0 == phase && (frac - l.1).abs() < 0.002 && l.2.elapsed().as_millis() < 700 { return; }
                *l = (phase, frac, std::time::Instant::now());
                let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.repack_progressed(phase, frac)));
            };
            // A download's own: the torrent checked every piece already.
            let checked = if from_download { Ok(()) } else { crate::repack::verify(&r, &|d, t| report(0, d, t), &cancel) };
            let result = checked
                .and_then(|()| crate::repack::install(&r, &dest, &prefix, topic, &|d, t| report(1, d, t), &cancel))
                .map(|()| {
                    let bad = crate::repack::damaged(&dest, &|d, t| report(2, d, t), &cancel);
                    (dest, bad.len())
                });
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.repack_done(result)));
        });
        Ok(())
    }

    fn repack_progressed(&mut self, phase: u8, frac: f32) {
        let Some(j) = &mut self.repack_job else { return };
        j.phase = phase;
        j.frac = frac;
        if let Some(key) = &j.key {
            let state = if phase == 0 { crate::installer::State::Inspecting } else { crate::installer::State::Extracting };
            self.installer.outside_progress(key, state, (j.size as f64 * whole(phase, frac) as f64) as u64);
        }
        self.repack_changed();
    }

    /// The row, the line under the name and the island, for a change in the install.
    fn repack_changed(&mut self) {
        if self.view == 0 {
            self.push_row();
            if self.row_repack(self.sel).is_some() { self.push_hero(); }
        }
        self.push_ring();
    }

    /// `result`: where the game is, and how many of its files came out damaged.
    fn repack_done(&mut self, result: Result<(PathBuf, usize), String>) {
        let Some(job) = self.repack_job.take() else { return };
        let bad = result.as_ref().map_or(0, |r| r.1);
        let result = result.map(|r| r.0);
        let cancelled = job.cancel.load(Ordering::Relaxed);
        // One from a download: its record says how it ended, and Downloads tells (push_installs).
        if let Some(key) = &job.key {
            if let Err(e) = self.installer.outside_end(key, result.clone(), cancelled) { crate::log!("repack: {} not recorded: {e:#}", job.name); }
            if let Ok(dest) = &result { crate::log!("repack: {} installed at {}", job.name, dest.display()); self.rescan_library(); }
            if let Err(e) = &result { crate::log!("repack: {} failed: {e}", job.name); }
            self.push_installs();
            self.push_downloads();
            self.repack_scan();
            self.repack_warn(&job, bad);
            return self.repack_changed();
        }
        match result {
            Ok(dest) => {
                crate::log!("repack: {} installed at {}", job.name, dest.display());
                audio::play(Sound::Notify);
                self.notify(crate::toast::Cat::Installs, crate::toast::DONE, "check", &tr!("{} is ready to play", job.name),
                    &tr!("Installed from its repack"), crate::toast::Action::Play(dest.display().to_string()), &format!("repack-done:{}", job.dir.display()), true);
                self.rescan_library();
            }
            Err(e) => {
                crate::log!("repack: {} failed: {e}", job.name);
                if !job.cancel.load(Ordering::Relaxed) {
                    audio::play(Sound::Error);
                    self.notify(crate::toast::Cat::Installs, crate::toast::FAILED, "alert", &tr!("Couldn't install {}", job.name), &e,
                        crate::toast::Action::None, &format!("repack-failed:{}", job.dir.display()), true);
                }
            }
        }
        self.repack_scan();
        self.repack_warn(&job, bad);
        self.repack_changed();
    }

    /// Installed, with files that aren't what they should be: it may start, or stay on a black
    /// screen. Said now, while its download is still there to install it from again.
    fn repack_warn(&mut self, job: &RepackJob, bad: usize) {
        if bad == 0 { return; }
        audio::play(Sound::Warning);
        self.notify(crate::toast::Cat::Installs, crate::toast::FAILED, "alert", &tr!("{} may not run well", job.name),
            &tr!("{n} damaged file: install it again" | "{n} damaged files: install it again" % bad),
            crate::toast::Action::None, &format!("repack-damaged:{}", job.dir.display()), true);
    }

    /// Cancel install pressed.
    pub fn repack_cancel(&mut self) {
        if let Some(j) = &self.repack_job {
            j.cancel.store(true, Ordering::Relaxed);
            audio::play(Sound::Back);
        }
    }
}

/// How far a repack's install is, whole: checking its files is the first tenth, checking the
/// game's the last twentieth, unpacking the rest.
fn whole(phase: u8, frac: f32) -> f32 {
    match phase { 0 => frac * 0.1, 1 => 0.1 + frac * 0.85, _ => 0.95 + frac * 0.05 }
}

#[cfg(test)]
mod tests {
    use super::whole;

    #[test]
    fn the_bar_never_goes_back_between_checking_unpacking_and_checking() {
        assert!(whole(0, 1.0) <= whole(1, 0.0) + 1e-6);
        assert!(whole(1, 1.0) <= whole(2, 0.0) + 1e-6);
        assert!((whole(2, 1.0) - 1.0).abs() < 1e-6);
    }
}

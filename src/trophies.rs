//! Trophies, read from what shadPS4 writes (PS4 games only; nothing else keeps them).
//!
//! When a game starts, shadPS4 decrypts its `TROPHY00.TRP` (only with the trophy key in its
//! `keys.json`) into `<user>/trophy/<NPCOMMID>/` — `Xml/TROPCONF.XML`, `Xml/TROP.XML` (names),
//! `Xml/TROP_XX.XML` (names per language), `Icons/ICON0.PNG`, `Icons/TROPnnn.PNG` — and copies
//! `TROPCONF.XML` to each of its users as `<user>/home/<user id>/trophy/<NPCOMMID>.xml`. Earning one
//! adds `unlockstate="true"` and `timestamp="<unix seconds>"` to its `<trophy>` there. That per-user
//! copy is what's read here: one set per file, its trophies, earned or not. `<user>` is shadPS4's
//! data folder, `~/.local/share/shadPS4`; the player is its first user (`users.json`, 1000).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trophy {
    pub id: i32,
    /// 'P' platinum, 'G' gold, 'S' silver, 'B' bronze.
    pub grade: char,
    pub hidden: bool,
    pub earned: bool,
    /// When it was earned (unix seconds; 0 unknown).
    pub when: u64,
    pub name: String,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub struct TrophySet {
    pub np_comm_id: String,
    pub title: String,
    pub trophies: Vec<Trophy>,
    /// The set's extracted files (icons, names), `<user>/trophy/<NPCOMMID>`.
    pub dir: PathBuf,
}

/// What each grade is worth towards a set's progress, as on the console.
fn points(grade: char) -> u32 {
    match grade { 'P' => 180, 'G' => 90, 'S' => 30, _ => 15 }
}

impl TrophySet {
    pub fn earned(&self) -> usize { self.trophies.iter().filter(|t| t.earned).count() }
    pub fn total(&self) -> usize { self.trophies.len() }

    /// Earned and total of one grade.
    pub fn grade(&self, g: char) -> (usize, usize) {
        let of = self.trophies.iter().filter(|t| t.grade == g);
        (of.clone().filter(|t| t.earned).count(), of.count())
    }

    /// 0..1, by the grades' points (a gold counts for more than a bronze).
    pub fn progress(&self) -> f32 {
        let all: u32 = self.trophies.iter().map(|t| points(t.grade)).sum();
        let got: u32 = self.trophies.iter().filter(|t| t.earned).map(|t| points(t.grade)).sum();
        if all == 0 { 0.0 } else { got as f32 / all as f32 }
    }

    /// The last time one was earned (0 none).
    pub fn last(&self) -> u64 { self.trophies.iter().filter(|t| t.earned).map(|t| t.when).max().unwrap_or(0) }

    /// The one earned last.
    pub fn latest(&self) -> Option<&Trophy> { self.trophies.iter().filter(|t| t.earned).max_by_key(|t| t.when) }

    /// How many are earned of each grade: platinum, gold, silver, bronze.
    pub fn grades(&self) -> [i32; 4] { ['P', 'G', 'S', 'B'].map(|g| self.grade(g).0 as i32) }

    pub fn icon(&self, id: i32) -> PathBuf { self.dir.join("Icons").join(format!("TROP{id:03}.PNG")) }
    pub fn game_icon(&self) -> PathBuf { self.dir.join("Icons").join("ICON0.PNG") }
}

/// shadPS4's data folder.
pub fn user_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::util::expand_home("~/.local/share")).join("shadPS4")
}

/// SwarmPlay's trophy sound where shadPS4 looks for one of your own, if there's none there yet:
/// it plays it as a trophy is earned (it knows the moment; the save file only says so later).
/// One of yours is never touched, nor is this one written twice.
pub fn own_sound(user: &Path) {
    // The names shadPS4 tries, in its order (its trophy_ui.cpp).
    let dir = user.join("custom_trophy");
    if ["snd_msg_trophy.wav", "snd_msg_trophy.mp3", "trophy.wav", "trophy.mp3"].iter().any(|n| dir.join(n).exists()) { return; }
    let result = std::fs::create_dir_all(&dir).map_err(|e| e.to_string())
        .and_then(|_| crate::util::atomic_write(&dir.join("trophy.wav"), &crate::audio::trophy_wav()).map_err(|e| e.to_string()));
    match result {
        Ok(()) => crate::log!("trophies: SwarmPlay's sound given to shadPS4 ({})", dir.display()),
        Err(e) => crate::log!("trophies: no sound for shadPS4 in {}: {e}", dir.display()),
    }
}

/// The user games run as: the first player in `users.json` (1000 when it says nothing).
fn player_one(dir: &Path) -> u64 {
    let users: serde_json::Value = std::fs::read(dir.join("users.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let list = users["Users"]["user"].as_array().cloned().unwrap_or_default();
    list.iter().find(|u| u["player_index"].as_u64() == Some(1)).or(list.first())
        .and_then(|u| u["user_id"].as_u64()).unwrap_or(1000)
}

/// Every set the player has, the latest earned first (then by title). `pt_br`: names in Brazilian
/// Portuguese where the game has them.
pub fn load(dir: &Path, pt_br: bool) -> Vec<TrophySet> {
    let saves = dir.join("home").join(player_one(dir).to_string()).join("trophy");
    let Ok(entries) = std::fs::read_dir(&saves) else { return Vec::new() };
    let mut sets: Vec<TrophySet> = entries.flatten().filter_map(|e| {
        let path = e.path();
        if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")) { return None; }
        let id = path.file_stem()?.to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).ok()?;
        let set_dir = dir.join("trophy").join(&id);
        let names = [if pt_br { Some("TROP_17.XML") } else { None }, Some("TROP.XML")].into_iter().flatten()
            .find_map(|f| std::fs::read_to_string(set_dir.join("Xml").join(f)).ok());
        let set = parse(&id, &text, names.as_deref(), set_dir);
        (!set.trophies.is_empty()).then_some(set)
    }).collect();
    sets.sort_by(|a, b| b.last().cmp(&a.last()).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    sets
}

/// One set from the player's copy of `TROPCONF.XML`; `names` is a `TROP*.XML` with the trophies'
/// names and details (the copy has none, or only the master language's).
pub fn parse(np_comm_id: &str, save: &str, names: Option<&str>, dir: PathBuf) -> TrophySet {
    let named: Vec<(i32, String, String)> = names.map(|n| elements(n, "trophy").into_iter()
        .map(|(attrs, body)| (int(attr(&attrs, "id")), child(&body, "name"), child(&body, "detail"))).collect()).unwrap_or_default();
    let title = names.map(|n| child(n, "title-name")).filter(|t| !t.is_empty()).unwrap_or_else(|| child(save, "title-name"));
    let trophies = elements(save, "trophy").into_iter().map(|(attrs, body)| {
        let id = int(attr(&attrs, "id"));
        let (mut name, mut detail) = (child(&body, "name"), child(&body, "detail"));
        if let Some((_, n, d)) = named.iter().find(|t| t.0 == id) {
            if !n.is_empty() { name = n.clone(); }
            if !d.is_empty() { detail = d.clone(); }
        }
        Trophy {
            id,
            grade: attr(&attrs, "ttype").chars().next().unwrap_or('B').to_ascii_uppercase(),
            hidden: truthy(attr(&attrs, "hidden")),
            earned: truthy(attr(&attrs, "unlockstate")),
            when: attr(&attrs, "timestamp").parse().unwrap_or(0),
            name,
            detail,
        }
    }).collect();
    TrophySet { np_comm_id: np_comm_id.to_string(), title: if title.is_empty() { np_comm_id.to_string() } else { title }, trophies, dir }
}

/// The trophy sets a game folder names (`sce_sys/npbind.dat` lists its NPCOMMIDs).
pub fn sets_of_game(game: &Path) -> Vec<String> {
    let Ok(bytes) = std::fs::read(game.join("sce_sys").join("npbind.dat")) else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0..bytes.len().saturating_sub(11) {
        let w = &bytes[i..i + 12];
        if w.starts_with(b"NPWR") && w[4..9].iter().all(u8::is_ascii_digit) && w[9] == b'_' && w[10..12].iter().all(u8::is_ascii_digit) {
            let id = String::from_utf8_lossy(w).into_owned();
            if !out.contains(&id) { out.push(id); }
        }
    }
    out
}

/// A title as compared with a game's name: letters and digits only, lower case.
pub fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

// pugixml writes these files: plain elements, attributes in double quotes, the five entities.
// Enough of XML to read them, no more.

/// Each `<tag …>` element: its attributes' text and what's inside (empty when it closes itself).
fn elements(xml: &str, tag: &str) -> Vec<(String, String)> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(p) = xml[at..].find(&open) {
        let start = at + p + open.len();
        // `<trophyconf` isn't a `<trophy`.
        if !xml[start..].starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') { at = start; continue; }
        let Some(end) = tag_end(&xml[start..]) else { break };
        let attrs = xml[start..start + end].trim_end_matches('/').to_string();
        let after = start + end + 1;
        if xml[start..start + end].ends_with('/') {
            out.push((attrs, String::new()));
            at = after;
        } else {
            let inner_end = xml[after..].find(&close).map(|c| after + c).unwrap_or(xml.len());
            out.push((attrs, xml[after..inner_end].to_string()));
            at = (inner_end + close.len()).min(xml.len());
        }
    }
    out
}

/// Where the tag's `>` is, past quoted values.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn attr(attrs: &str, name: &str) -> String {
    let mut rest = attrs;
    while let Some(p) = rest.find(name) {
        let before_ok = p == 0 || rest[..p].ends_with(char::is_whitespace);
        let after = rest[p + name.len()..].trim_start();
        if before_ok && after.starts_with('=') {
            let v = after[1..].trim_start();
            if let Some(q) = v.chars().next().filter(|q| *q == '"' || *q == '\'') {
                return v[1..].find(q).map(|e| unescape(&v[1..1 + e])).unwrap_or_default();
            }
        }
        rest = &rest[p + name.len()..];
    }
    String::new()
}

/// The first `<tag>`'s text.
fn child(xml: &str, tag: &str) -> String {
    elements(xml, tag).into_iter().next().map(|(_, body)| unescape(body.trim())).unwrap_or_default()
}

fn int(s: String) -> i32 { s.trim().parse().unwrap_or(-1) }

/// pugixml's as_bool: true, yes, 1.
fn truthy(s: String) -> bool { s.starts_with(['1', 't', 'T', 'y', 'Y']) }

fn unescape(s: &str) -> String {
    if !s.contains('&') { return s.to_string(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let Some(semi) = rest.find(';').filter(|e| *e <= 10) else { out.push('&'); rest = &rest[1..]; continue };
        let ent = &rest[1..semi];
        let ch = match ent {
            "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" => Some('\''),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => { out.push(c); rest = &rest[semi + 1..]; }
            None => { out.push('&'); rest = &rest[1..]; }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<trophyconf version="1.1" policy="large">
	<npcommid>NPWR09999_00</npcommid>
	<trophyset-version>01.00</trophyset-version>
	<title-name>Rock &amp; Roll</title-name>
	<trophy id="000" hidden="no" ttype="P" pid="-1"><name>All of them</name></trophy>
	<trophy id="001" hidden="no" ttype="B" pid="000" unlockstate="true" timestamp="1764000000"><name>First steps</name></trophy>
	<trophy id="002" hidden="yes" ttype="G" pid="000"/>
	<trophy id="003" hidden="no" ttype="S" pid="000" unlockstate="false"/>
</trophyconf>"#;

    #[test]
    fn a_players_copy_reads_as_earned_and_total() {
        let s = parse("NPWR09999_00", SAVE, None, PathBuf::from("/t"));
        assert_eq!(s.title, "Rock & Roll");
        assert_eq!((s.earned(), s.total()), (1, 4));
        assert_eq!(s.grade('B'), (1, 1));
        assert_eq!(s.grade('G'), (0, 1));
        assert_eq!(s.last(), 1764000000);
        assert_eq!((s.latest().map(|t| t.id), s.grades()), (Some(1), [0, 0, 0, 1]));
        assert!(s.trophies[2].hidden && !s.trophies[3].earned, "hidden=yes and unlockstate=false read right");
        assert_eq!(s.trophies[1].name, "First steps");
    }

    #[test]
    fn progress_counts_points_not_trophies() {
        let s = parse("x", SAVE, None, PathBuf::new());
        // A bronze (15) of 180 + 15 + 90 + 30.
        assert!((s.progress() - 15.0 / 315.0).abs() < 1e-6);
    }

    #[test]
    fn names_come_from_the_language_file() {
        let names = r#"<trophyconf><title-name>Rock and Roll</title-name>
<trophy id="001" ttype="B"><name>Primeiros passos</name><detail>Comece o jogo &#233;</detail></trophy></trophyconf>"#;
        let s = parse("x", SAVE, Some(names), PathBuf::new());
        assert_eq!(s.title, "Rock and Roll");
        assert_eq!(s.trophies[1].name, "Primeiros passos");
        assert_eq!(s.trophies[1].detail, "Comece o jogo é");
        assert_eq!(s.trophies[0].name, "All of them", "a trophy the file doesn't name keeps its own");
    }

    #[test]
    fn the_first_players_files_are_read_latest_first() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("users.json"), r#"{"Users":{"user":[{"player_index":2,"user_id":1001},{"player_index":1,"user_id":1005}]}}"#).unwrap();
        let saves = t.path().join("home/1005/trophy");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("NPWR09999_00.xml"), SAVE).unwrap();
        std::fs::write(saves.join("NPWR00001_00.xml"), r#"<trophyconf><title-name>Later</title-name><trophy id="0" ttype="B" unlockstate="true" timestamp="1765000000"/></trophyconf>"#).unwrap();
        std::fs::write(saves.join("notes.txt"), "not a set").unwrap();
        let sets = load(t.path(), false);
        assert_eq!(sets.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Later", "Rock & Roll"]);
        assert_eq!(sets[1].icon(2), t.path().join("trophy/NPWR09999_00/Icons/TROP002.PNG"));
    }

    #[test]
    fn no_shadps4_folder_means_no_trophies() {
        let t = tempfile::tempdir().unwrap();
        assert!(load(&t.path().join("missing"), false).is_empty());
    }

    #[test]
    fn a_games_npbind_names_its_sets() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("sce_sys")).unwrap();
        let mut bind = b"\x00\x00NPBD\x00".to_vec();
        bind.extend_from_slice(b"NPWR12345_00\x00\x00junkNPWR1_00NPWR12345_00");
        std::fs::write(t.path().join("sce_sys/npbind.dat"), bind).unwrap();
        assert_eq!(sets_of_game(t.path()), ["NPWR12345_00"]);
    }

    #[test]
    fn titles_compare_without_marks_or_case() {
        assert_eq!(plain("ASTRO BOT™"), plain("Astro Bot"));
    }

    #[test]
    fn shadps4_gets_the_trophy_sound_unless_the_player_has_their_own() {
        let t = tempfile::tempdir().unwrap();
        own_sound(t.path());
        let ours = std::fs::read(t.path().join("custom_trophy/trophy.wav")).unwrap();
        assert!(ours.starts_with(b"RIFF") && ours.len() > 48_000);
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("custom_trophy")).unwrap();
        std::fs::write(t.path().join("custom_trophy/trophy.mp3"), "mine").unwrap();
        own_sound(t.path());
        assert!(!t.path().join("custom_trophy/trophy.wav").exists());
    }
}

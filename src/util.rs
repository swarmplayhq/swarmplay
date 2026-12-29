//! Small shared helpers: paths, logging, HTTP, text cleanup.

use crate::sys::libc;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "swarmplay";
/// The folders' name before SwarmPlay went its own way (Azrak Launcher's): moved on the first start,
/// a link left behind (see `move_legacy_dirs`).
const LEGACY_NAME: &str = "azrak";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130 Safari/537.36";

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {{
        let t = $crate::util::now_secs() as u64;
        eprintln!("[{:02}:{:02}:{:02}] {}", (t / 3600 + $crate::util::tz_offset_hours()) % 24, t / 60 % 60, t % 60, format!($($arg)*));
    }};
}

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Local UTC offset in hours (for log timestamps only).
pub fn tz_offset_hours() -> u64 {
    static OFF: LazyLock<u64> = LazyLock::new(|| unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        ((tm.tm_gmtoff / 3600).rem_euclid(24)) as u64
    });
    *OFF
}

#[cfg(unix)]
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// The user's profile folder (`C:\Users\<name>`): Windows sets USERPROFILE, not HOME.
#[cfg(windows)]
pub fn home() -> PathBuf {
    ["USERPROFILE", "HOME"].iter().find_map(|v| std::env::var_os(v).filter(|p| !p.is_empty())).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

#[cfg(unix)]
pub fn config_base() -> PathBuf { std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")) }
#[cfg(unix)]
fn data_base() -> PathBuf { std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local").join("share")) }
#[cfg(unix)]
fn cache_base() -> PathBuf { std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache")) }

#[cfg(unix)]
pub fn config_dir() -> PathBuf { in_base(config_base()) }
#[cfg(unix)]
pub fn data_dir() -> PathBuf { in_base(data_base()) }
#[cfg(unix)]
pub fn cache_dir() -> PathBuf { in_base(cache_base()) }

/// Windows' own places: the settings in the roaming `%APPDATA%` (small, they follow the user), the
/// emulators and the cache under `%LOCALAPPDATA%` (big, this PC's), in folders of their own.
#[cfg(windows)]
pub fn config_base() -> PathBuf { known_dir("APPDATA", r"AppData\Roaming") }
#[cfg(windows)]
fn local_base() -> PathBuf { known_dir("LOCALAPPDATA", r"AppData\Local").join(APP_NAME) }
#[cfg(windows)]
fn known_dir(var: &str, under_home: &str) -> PathBuf {
    std::env::var_os(var).filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(under_home))
}
#[cfg(windows)]
pub fn config_dir() -> PathBuf { config_base().join(APP_NAME) }
#[cfg(windows)]
pub fn data_dir() -> PathBuf { local_base().join("data") }
#[cfg(windows)]
pub fn cache_dir() -> PathBuf { local_base().join("cache") }

/// SwarmPlay's folder in `base`; the old one while it couldn't be moved (and has not been).
#[cfg_attr(windows, allow(dead_code))]
fn in_base(base: PathBuf) -> PathBuf {
    let new = base.join(APP_NAME);
    let old = base.join(LEGACY_NAME);
    // `is_dir` follows a link: an old folder someone linked to another drive counts too.
    if !new.exists() && old.is_dir() { old } else { new }
}

#[cfg_attr(windows, allow(dead_code))]
fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// First start after SwarmPlay went its own way: ~/.config/swarmplay, ~/.local/share/swarmplay and
/// ~/.cache/swarmplay become …/swarmplay. A link stays at the old name, so paths saved before (an
/// emulator's settings, a Wine prefix) still lead there; the settings' own copies of those paths
/// are rewritten. Nothing is moved if a SwarmPlay folder is already there.
#[cfg(unix)]
pub fn move_legacy_dirs() {
    let mut moved = Vec::new();
    for base in [config_base(), data_base(), cache_base()] {
        match move_legacy_dir(&base) {
            Ok(true) => moved.push((base.join(LEGACY_NAME), base.join(APP_NAME))),
            Ok(false) => {}
            Err(e) => eprintln!("could not move {}: {e}", base.join(LEGACY_NAME).display()),
        }
    }
    // Every moved folder's old path, wherever the settings (or a moved folder's own lists) name it.
    let mut places: Vec<PathBuf> = moved.iter().map(|(_, new)| new.clone()).collect();
    if !places.contains(&config_dir()) {
        places.push(config_dir());
    }
    for (old, new) in &moved {
        for place in &places {
            rewrite_paths(place, old, new);
        }
    }
}

/// SwarmPlay never ran on Windows under its old name: nothing to move.
#[cfg(windows)]
pub fn move_legacy_dirs() {}

/// True when it moved. An old folder that is itself a link (to another drive) moves as the link.
/// Once moved it counts as moved, even if the link back can't be made: the settings' paths are
/// rewritten either way.
#[cfg_attr(windows, allow(dead_code))]
fn move_legacy_dir(base: &Path) -> std::io::Result<bool> {
    let (old, new) = (base.join(LEGACY_NAME), base.join(APP_NAME));
    if new.exists() || !old.is_dir() {
        return Ok(false);
    }
    std::fs::rename(&old, &new)?;
    if let Err(e) = crate::sys::fs::symlink(APP_NAME, &old) {
        eprintln!("moved {} to {}, but no link was left at the old name: {e}", old.display(), new.display());
    }
    Ok(true)
}

/// The JSON files right under `dir` and a level down (settings, download and install lists) with
/// `from/…` written as `to/…`.
#[cfg_attr(windows, allow(dead_code))]
fn rewrite_paths(dir: &Path, from: &Path, to: &Path) {
    let (from, to) = (format!("{}/", from.display()), format!("{}/", to.display()));
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if p.is_dir() && !is_link(&p) {
            files.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
        } else {
            files.push(p);
        }
    }
    for p in files.into_iter().filter(|p| p.extension().is_some_and(|e| e == "json")) {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        if text.contains(&from) {
            let _ = atomic_write(&p, text.replace(&from, &to).as_bytes());
        }
    }
}

/// What a folder is renamed to while it's deleted in the background (games, downloads): hidden,
/// and finished at the next start if the launcher closed first.
pub fn deleting_name(key: &str) -> String {
    format!("{DELETING}{key}-{}", now_nanos())
}
fn now_nanos() -> u128 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()) }
const DELETING: &str = ".swarmplay-deleting-";
/// Background deletes a launcher from before SwarmPlay's own name left unfinished.
const LEGACY_DELETING: &str = ".azrak-deleting-";

/// The background deletes still going (one folder per line), so the next start finishes them
/// wherever they are.
static DELETES: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn note_delete(path: &Path, going: bool) {
    if cfg!(test) { return; }
    let _one_at_a_time = DELETES.lock().unwrap_or_else(|e| e.into_inner());
    let file = config_dir().join("deleting.txt");
    let shown = path.to_string_lossy().into_owned();
    let mut lines: Vec<String> = std::fs::read_to_string(&file).unwrap_or_default().lines().map(String::from).collect();
    lines.retain(|line| *line != shown);
    if going { lines.push(shown); }
    let result = if lines.is_empty() { std::fs::remove_file(&file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) }
        else { atomic_write(&file, (lines.join("\n") + "\n").as_bytes()) };
    if let Err(error) = result { crate::log!("could not note a delete: {error}"); }
}

/// Delete `doomed` (already renamed with `deleting_name`) with `remove`, on its own thread.
pub fn delete_in_background(doomed: PathBuf, remove: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    note_delete(&doomed, true);
    std::thread::spawn(move || match remove() {
        Ok(()) => note_delete(&doomed, false),
        // Finished by someone else (the start-up sweep) is finished too.
        Err(_) if std::fs::symlink_metadata(&doomed).is_err() => note_delete(&doomed, false),
        Err(error) => crate::log!("deleting {} failed: {error:#}", doomed.display()),
    });
}

/// Finish deletes the launcher closed in the middle of, in the background: the ones noted, and
/// any left right inside `dirs`. Only this user's own hidden `.swarmplay-deleting-` folders (or `.azrak-deleting-`, from before); links
/// in them are removed, never followed.
pub fn finish_deletes(dirs: Vec<PathBuf>) {
    use crate::sys::fs::MetadataExt;
    let noted: Vec<PathBuf> = std::fs::read_to_string(config_dir().join("deleting.txt")).unwrap_or_default().lines().map(PathBuf::from).collect();
    // Deletes started from now on are this run's own, going already.
    let started = now_nanos();
    std::thread::spawn(move || {
        let mut found: Vec<PathBuf> = dirs.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().flatten().map(|e| e.path()).collect();
        found.extend(noted.iter().cloned());
        found.sort();
        found.dedup();
        for path in found {
            let earlier = path.file_name().and_then(|name| name.to_string_lossy().rsplit('-').next()?.parse::<u128>().ok()).is_none_or(|at| at < started);
            let ours = earlier && path.file_name().is_some_and(|name| { let n = name.to_string_lossy(); n.starts_with(DELETING) || n.starts_with(LEGACY_DELETING) })
                && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && m.uid() == unsafe { libc::geteuid() });
            if ours {
                if let Err(error) = std::fs::remove_dir_all(&path) { crate::log!("deleting {} failed: {error}", path.display()); continue; }
            }
            // Gone, or not one of ours to delete: no longer noted.
            if noted.contains(&path) && (!ours || std::fs::symlink_metadata(&path).is_err()) { note_delete(&path, false); }
        }
    });
}

/// Open a file, folder or web address with what Windows opens it with (Explorer, the browser, the
/// default player), as `xdg-open` does on Linux. Fire and forget, as there.
#[cfg(windows)]
pub fn shell_open(target: &std::ffi::OsStr) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide: Vec<u16> = target.encode_wide().chain([0]).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL); }
}

pub fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        home().join(rest)
    } else if p == "~" {
        home()
    } else {
        PathBuf::from(p)
    }
}

/// Show paths under the home folder as "~/…" (shorter, and no user names on screen).
pub fn display_path(p: &str) -> String {
    let home = home();
    let home = home.to_string_lossy();
    match p.strip_prefix(home.as_ref()) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => p.to_string(),
    }
}

pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}.{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

pub fn sha1_hex(s: &str) -> String {
    sha1_smol::Sha1::from(s).digest().to_string()
}

// ------------------------------------------------------------------ HTTP

/// The agent everything is fetched with. It keeps connections open to use again, but never closes
/// one its server has closed (a game's pictures come from dozens of sites, visited once): after
/// `IDLE_SECS` without a request it's replaced (`close_idle`), and its connections go with it.
struct Http(Mutex<(ureq::Agent, Instant)>);

const IDLE_SECS: u64 = 30;

static HTTP: LazyLock<Http> = LazyLock::new(Http::new);

impl Http {
    fn new() -> Http { Http(Mutex::new((Http::fresh(), Instant::now()))) }

    fn fresh() -> ureq::Agent {
        ureq::AgentBuilder::new()
            .user_agent(USER_AGENT)
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(40))
            .max_idle_connections(24)
            .max_idle_connections_per_host(8)
            .build()
    }

    fn agent(&self) -> ureq::Agent {
        let mut kept = self.0.lock().unwrap();
        kept.1 = Instant::now();
        kept.0.clone()
    }

    /// A request still going keeps the old agent until it ends.
    fn close_idle(&self, after: Duration) {
        let mut kept = self.0.lock().unwrap();
        if kept.1.elapsed() >= after { *kept = (Http::fresh(), Instant::now()); }
    }
}

/// Close the connections nothing has used for a while (from the tick).
pub fn close_idle_http() { HTTP.close_idle(Duration::from_secs(IDLE_SECS)); }

/// Percent-encode characters that are not valid in a URL (e.g. en dashes in file names).
pub fn iri_to_uri(url: &str) -> String {
    const KEEP: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS.add(b' ').add(b'"').add(b'<').add(b'>').add(b'`').add(b'{').add(b'}').add(b'|').add(b'\\').add(b'^');
    percent_encoding::utf8_percent_encode(url, KEEP).to_string()
}

/// An HTTP error that means "no network" (the name didn't resolve, the connection failed),
/// rather than an answer from the server.
pub fn is_network_error(error: &str) -> bool {
    ["Dns Failed", "Connection Failed", "Connect error", "timed out", "Network is unreachable", "Connection reset", "download interrupted"]
        .iter().any(|m| error.contains(m))
}

/// The network is up: GitHub's API name resolves.
pub fn network_up() -> bool {
    use std::net::ToSocketAddrs;
    ("api.github.com", 443).to_socket_addrs().is_ok_and(|mut a| a.next().is_some())
}

pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let resp = HTTP.agent().get(&iri_to_uri(url)).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        other => other.to_string(),
    })?;
    let mut buf = Vec::with_capacity(64 * 1024);
    resp.into_reader().take(64 * 1024 * 1024).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Where a URL ends up after its redirects (the answer itself is left unread).
pub fn http_final_url(url: &str) -> Result<String, String> {
    let resp = HTTP.agent().get(&iri_to_uri(url)).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        other => other.to_string(),
    })?;
    Ok(resp.get_url().to_string())
}

pub fn http_json(url: &str) -> Result<serde_json::Value, String> {
    let bytes = http_get(url)?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

pub fn query_escape(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

// ------------------------------------------------------------------ text

static TAG_RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?s)<(script|style)[^>]*>.*?</(script|style)>|<[^>]+>").unwrap());
static BR_RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)<br\s*/?>").unwrap());

/// Strip HTML tags and decode entities, keeping line breaks from <br>.
pub fn clean_multiline(s: &str) -> String {
    let with_nl = BR_RE.replace_all(s, "\n");
    let no_tags = TAG_RE.replace_all(&with_nl, "");
    html_escape::decode_html_entities(&no_tags).trim().to_string()
}

/// Lowercase, strip accents/punctuation: used for search and matching.
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for c in s.chars() {
        let c = fold_accent(c);
        if c == '\u{0}' {
            continue; // apostrophes join words: "Assassin's" -> "assassins"
        }
        if c.is_alphanumeric() {
            for l in c.to_lowercase() {
                out.push(l);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim_end().to_string()
}

fn fold_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        '’' | '\'' => '\u{0}',
        other => other,
    }
}

// ------------------------------------------------------------------ dates

/// Month names as English sources write them (parsing only; dates are shown by i18n::date).
const MONTHS_LONG: [&str; 12] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
];

/// "2026-09-22T13:14:02" or "2026-09-22" -> (y, m, d)
pub fn parse_iso_date(s: &str) -> Option<(i32, u32, u32)> {
    let s = s.get(..10)?;
    let mut it = s.split('-');
    let y = it.next()?.parse().ok()?;
    let m = it.next()?.parse().ok()?;
    let d = it.next()?.parse().ok()?;
    Some((y, m, d))
}

/// "February 13, 2026" / "March 05, 2021" -> (y, m, d)
pub fn parse_long_date(s: &str) -> Option<(i32, u32, u32)> {
    let s = s.trim().to_lowercase().replace(',', " ");
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 3 {
        return parse_iso_date(&s);
    }
    let m = MONTHS_LONG.iter().position(|x| x.starts_with(parts[0]) || parts[0].starts_with(&x[..3]))? as u32 + 1;
    let d = parts[1].parse().ok()?;
    let y = parts[2].parse().ok()?;
    Some((y, m, d))
}

/// A day as the interface writes it, in its language ("Oct 30, 2026", "30 de out. de 2026").
pub fn fmt_date(ymd: Option<(i32, u32, u32)>) -> String {
    match ymd {
        Some((y, m, d)) if (1..=12).contains(&m) => crate::i18n::date(y, m, d),
        _ => String::new(),
    }
}

/// Days since the Unix epoch (civil calendar), for sorting and "new" badges.
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 {
        return format!("{s}s");
    }
    let (h, m) = (s / 3600, s / 60 % 60);
    if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}

/// "16 sec", "12 min", "2 hr 5 min" — for places written in capitals, where "16S" reads badly.
pub fn fmt_duration_words(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m) = (s / 3600, s / 60 % 60);
    match (h, m) {
        (0, 0) => tr::tr!("{s} sec", s),
        (0, m) => tr::tr!("{m} min", m),
        (h, 0) => tr::tr!("{h} hr", h),
        (h, m) => tr::tr!("{h} hr {m} min", h, m),
    }
}

/// The local time of day at Unix time `t`, as the clock shows it ("8:00 AM").
pub fn fmt_clock_at(t: f64) -> String {
    let tt = t as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&tt, &mut tm) };
    crate::i18n::clock(tm.tm_hour.max(0) as u32, tm.tm_min.max(0) as u32)
}

pub fn fmt_clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, x) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{x:02}") } else { format!("{m}:{x:02}") }
}

pub fn local_time() -> libc::tm {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

pub fn fmt_last_played(ts: f64) -> String {
    if ts <= 0.0 {
        return String::new();
    }
    let off = unsafe {
        let t = ts as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm.tm_gmtoff as f64
    };
    let day = |t: f64| ((t + off) / 86400.0).floor() as i64;
    let diff = day(now_secs()) - day(ts);
    match diff {
        0 => tr::tr!("Today"),
        1 => tr::tr!("Yesterday"),
        2..=6 => tr::tr!("{n} day ago" | "{n} days ago" % diff),
        _ => {
            let days = day(ts);
            fmt_date(Some(civil_from_days(days)))
        }
    }
}

pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_nothing_uses_are_closed_and_a_request_still_going_is_left_alone() {
        use std::io::Write;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let http = Http::new();
        // Answers with "ok", its last byte only once `rest` is called, and keeps the connection open.
        let accept = || {
            let (mut to, _) = server.accept().unwrap();
            to.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") { let mut b = [0]; to.read_exact(&mut b).unwrap(); asked.push(b[0]); }
            to.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\no").unwrap();
            to
        };
        let ask = || { let (agent, url) = (http.agent(), url.clone()); std::thread::spawn(move || agent.get(&url).call().unwrap().into_string().unwrap()) };
        let open = |to: &mut std::net::TcpStream| to.read(&mut [0]).is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));

        let asking = ask();
        let mut first = accept();
        first.write_all(b"k").unwrap();
        assert_eq!(asking.join().unwrap(), "ok");
        http.close_idle(Duration::from_secs(60));
        assert!(open(&mut first), "used a moment ago: kept for the next request");
        http.close_idle(Duration::ZERO);
        assert_eq!(first.read(&mut [0]).unwrap(), 0, "closed");

        let asking = ask();
        let mut second = accept();
        http.close_idle(Duration::ZERO);
        assert!(open(&mut second), "still being answered");
        second.write_all(b"k").unwrap();
        assert_eq!(asking.join().unwrap(), "ok");
        assert_eq!(second.read(&mut [0]).unwrap(), 0, "closed once it ended");
    }

    #[test]
    #[cfg(unix)]
    fn the_old_azrak_folder_becomes_swarmplays_with_a_link_left_and_its_lists_rewritten() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("azrak");
        std::fs::create_dir_all(old.join("transfers")).unwrap();
        let saved = format!("{{\"folder\": \"{}/kyty/bin\"}}", old.display());
        std::fs::write(old.join("config.json"), &saved).unwrap();
        std::fs::write(old.join("transfers/jobs.json"), &saved).unwrap();
        assert!(move_legacy_dir(base.path()).unwrap());
        let new = base.path().join("swarmplay");
        rewrite_paths(&new, &old, &new);
        assert!(new.is_dir() && is_link(&old), "moved, a link at the old name");
        assert_eq!(std::fs::read_link(&old).unwrap(), std::path::PathBuf::from("swarmplay"));
        let want = format!("{{\"folder\": \"{}/kyty/bin\"}}", new.display());
        assert_eq!(std::fs::read_to_string(new.join("config.json")).unwrap(), want);
        assert_eq!(std::fs::read_to_string(new.join("transfers/jobs.json")).unwrap(), want);
        // A second start: nothing to do.
        assert!(!move_legacy_dir(base.path()).unwrap());
        assert!(new.is_dir());
    }

    #[test]
    #[cfg(unix)]
    fn an_old_folder_linked_to_another_drive_moves_as_the_link() {
        let base = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("jobs.json"), "[]").unwrap();
        crate::sys::fs::symlink(elsewhere.path(), base.path().join("azrak")).unwrap();
        assert_eq!(in_base(base.path().into()), base.path().join("azrak"), "used before it moves");
        assert!(move_legacy_dir(base.path()).unwrap());
        assert_eq!(std::fs::read_link(base.path().join("swarmplay")).unwrap(), elsewhere.path());
        assert!(base.path().join("swarmplay/jobs.json").is_file() && base.path().join("azrak/jobs.json").is_file());
    }

    #[test]
    fn nothing_moves_when_a_swarmplay_folder_is_already_there() {
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir(base.path().join("azrak")).unwrap();
        std::fs::create_dir(base.path().join("swarmplay")).unwrap();
        assert!(!move_legacy_dir(base.path()).unwrap());
        assert!(base.path().join("azrak").is_dir() && !is_link(&base.path().join("azrak")));
        assert_eq!(in_base(base.path().into()), base.path().join("swarmplay"));
    }

    #[test]
    fn the_old_folder_is_used_while_it_could_not_be_moved() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(in_base(base.path().into()), base.path().join("swarmplay"), "a new install");
        std::fs::create_dir(base.path().join("azrak")).unwrap();
        assert_eq!(in_base(base.path().into()), base.path().join("azrak"));
    }
    #[test]
    fn dates_roundtrip() {
        let d = days_from_civil(2026, 9, 29);
        assert_eq!(civil_from_days(d), (2026, 9, 29));
        assert_eq!(parse_long_date("February 13, 2026"), Some((2026, 2, 13)));
        assert_eq!(parse_long_date("March 05, 2021"), Some((2021, 3, 5)));
        assert_eq!(fmt_date(Some((2026, 10, 30))), "Oct 30, 2026");
        assert_eq!(fmt_date(Some((2026, 13, 1))), "");
        assert_eq!(fmt_duration_words(3900.0), "1 hr 5 min");
    }
    #[test]
    fn norm_works() {
        assert_eq!(norm("Pokémon: Legends™ Z-A"), "pokemon legends z a");
        assert_eq!(norm("Assassin's Creed"), "assassins creed");
    }
}

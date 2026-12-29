//! Settings → System → Power saving, and a laptop's brightness (Screen and video → Video output):
//!
//! - the screen stays on while someone plays, the PC awake while it downloads (src/os/inhibit.rs)
//! - the sleep timer: rest mode by itself in a while, or once the downloads finish, told a minute
//!   before. Also in the Power menu; never kept from one start to the next.
//! - the performance profile (power-profiles-daemon or tuned, through `powerprofilesctl`), the
//!   battery's charge limit (UPower) and the screen's brightness (/sys/class/backlight, set through
//!   logind). A row whose tool or hardware isn't there doesn't show.
//!
//! The tools are asked in the background, while a page that shows them is open.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::os::{inhibit, system};
use crate::settings::SId;
use crate::toast::{self, Action, Cat};
use crate::SettingData;
use tr::tr;

/// How long the notification before rest mode leaves to say no.
const NOTICE: f64 = 60.0;
/// A download that hasn't moved for this long no longer keeps the PC awake (nobody has the file:
/// that can last for days).
const STALLED: f64 = 600.0;

// ------------------------------------------------------------------ the sleep timer

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sleep {
    #[default]
    Off,
    Minutes(u32),
    /// Once nothing is downloading or installing.
    Downloads,
}

#[derive(Debug, Default)]
pub struct SleepTimer {
    pub choice: Sleep,
    /// When it goes to rest (`Downloads`: 0 until they finish).
    pub at: f64,
    told: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Due {
    /// A minute left.
    Soon,
    /// It was a minute away, but something is downloading again.
    Later,
    Now,
}

impl SleepTimer {
    fn new(choice: Sleep, now: f64) -> SleepTimer {
        let at = if let Sleep::Minutes(m) = choice { now + m as f64 * 60.0 } else { 0.0 };
        SleepTimer { choice, at, told: false }
    }

    /// Every second. `busy`: something is downloading or installing.
    fn step(&mut self, now: f64, busy: bool) -> Option<Due> {
        if self.choice == Sleep::Off { return None; }
        if self.choice == Sleep::Downloads {
            if busy {
                let told = std::mem::take(&mut self.told);
                self.at = 0.0;
                return told.then_some(Due::Later);
            }
            if self.at == 0.0 { self.at = now + NOTICE; }
        }
        // Long past: the PC was asleep when it was due (someone put it there). Waking it isn't asking
        // for it to sleep again.
        if now > self.at + 30.0 { *self = SleepTimer::default(); return None; }
        if now >= self.at { *self = SleepTimer::default(); return Some(Due::Now); }
        if !self.told && self.at - now <= NOTICE { self.told = true; return Some(Due::Soon); }
        None
    }
}

/// The timer's choices, with the ids the Power menu knows them by. "When downloads finish" is one
/// only while there's something to wait for (or it's chosen already).
fn sleep_choices(downloads: bool) -> Vec<(&'static str, Sleep)> {
    let mut all = vec![("timer_off", Sleep::Off), ("timer_30", Sleep::Minutes(30)), ("timer_60", Sleep::Minutes(60)), ("timer_120", Sleep::Minutes(120))];
    if downloads { all.push(("timer_downloads", Sleep::Downloads)); }
    all
}

fn sleep_label(s: Sleep) -> String {
    match s {
        Sleep::Off => tr!("Off"),
        Sleep::Minutes(m) if m >= 60 => tr!("In {n} hour" | "In {n} hours" % m / 60),
        Sleep::Minutes(m) => tr!("In {m} minutes", m),
        Sleep::Downloads => tr!("When downloads finish"),
    }
}

/// Whether what's downloading still counts as going on: it moved lately, or only just began.
#[derive(Debug, Default)]
struct Fetching { moved: Option<f64> }

impl Fetching {
    fn step(&mut self, active: bool, moving: bool, now: f64) -> bool {
        if !active { self.moved = None; return false; }
        if moving || self.moved.is_none() { self.moved = Some(now); }
        self.moved.is_some_and(|t| now - t < STALLED)
    }
}

// ------------------------------------------------------------------ what the PC has

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Charge {
    /// UPower's name for the battery.
    path: String,
    on: bool,
    /// Where it stops, in percent.
    end: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Light {
    /// Its name in /sys/class/backlight.
    name: String,
    now: u32,
    max: u32,
}

/// As last read; empty for what this PC hasn't got.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tools {
    /// The profiles there are, from saving to performance, and the one in use.
    profiles: Vec<String>,
    profile: String,
    charge: Option<Charge>,
    light: Option<Light>,
}

#[derive(Clone, Debug, PartialEq)]
enum Change { Profile(String), Charge(String, bool), Light(String, u32) }

impl Change {
    fn row(&self) -> SId {
        match self { Change::Profile(_) => SId::PowerProfile, Change::Charge(..) => SId::ChargeLimit, Change::Light(..) => SId::Brightness }
    }

    /// The command that does it (all three may be run by whoever is at the PC, no password).
    fn command(&self) -> (&'static str, Vec<String>) {
        let s = |list: &[&str]| list.iter().map(|x| x.to_string()).collect();
        match self {
            Change::Profile(p) => ("powerprofilesctl", s(&["set", p])),
            Change::Charge(path, on) => ("busctl", s(&["--system", "call", "org.freedesktop.UPower", path, "org.freedesktop.UPower.Device",
                "EnableChargeThreshold", "b", if *on { "true" } else { "false" }])),
            Change::Light(name, raw) => ("busctl", s(&["--system", "call", "org.freedesktop.login1", "/org/freedesktop/login1/session/auto",
                "org.freedesktop.login1.Session", "SetBrightness", "ssu", "backlight", name, &raw.to_string()])),
        }
    }
}

type Run<'a> = &'a dyn Fn(&str, &[&str]) -> Result<String, String>;

fn run(program: &str, args: &[&str]) -> Result<String, String> { system::run_for(8, program, args) }

fn read_tools() -> Tools {
    if cfg!(windows) { return Tools::default(); }
    read_with(&run, std::path::Path::new("/sys/class/backlight"))
}

fn read_with(run: Run, lights: &std::path::Path) -> Tools {
    let (profiles, profile) = run("powerprofilesctl", &["list"]).map(|t| parse_profiles(&t)).unwrap_or_default();
    Tools { profiles, profile, charge: read_charge(run), light: read_light(lights) }
}

/// `powerprofilesctl list`: a heading per profile ("* balanced:" the one in use, "  performance:"),
/// what drives it further in under each.
fn parse_profiles(text: &str) -> (Vec<String>, String) {
    let mut found = Vec::new();
    let mut now = String::new();
    for line in text.lines() {
        let Some((mark, name)) = line.split_at_checked(2) else { continue };
        let Some(name) = name.strip_suffix(':').filter(|n| !n.starts_with([' ', '\t'])) else { continue };
        if mark == "* " { now = name.to_string(); } else if mark != "  " { continue; }
        found.push(name.to_string());
    }
    let order = |p: &String| ["power-saver", "balanced", "performance"].iter().position(|k| k == p).unwrap_or(9);
    found.sort_by_key(order);
    (found, now)
}

fn profile_label(key: &str) -> String {
    match key {
        "power-saver" => tr!("Power saver"),
        "balanced" => tr!("Balanced"),
        "performance" => tr!("Performance"),
        other => other.to_string(),
    }
}

/// The PC's own battery, when UPower can hold its charge.
fn read_charge(run: Run) -> Option<Charge> {
    let list = run("busctl", &["--system", "call", "org.freedesktop.UPower", "/org/freedesktop/UPower", "org.freedesktop.UPower", "EnumerateDevices"]).ok()?;
    list.split('"').filter(|p| p.contains("/battery_")).find_map(|path| {
        let text = run("busctl", &["--system", "get-property", "org.freedesktop.UPower", path, "org.freedesktop.UPower.Device",
            "PowerSupply", "ChargeThresholdSupported", "ChargeThresholdEnabled", "ChargeEndThreshold"]).ok()?;
        parse_charge(path, &text)
    })
}

/// A line per property asked, its type first: "b true", "b true", "b false", "u 80".
fn parse_charge(path: &str, text: &str) -> Option<Charge> {
    let v: Vec<&str> = text.lines().filter_map(|l| l.split_whitespace().nth(1)).collect();
    let [supply, supported, on, end] = v[..] else { return None };
    if supply != "true" || supported != "true" { return None; }
    Some(Charge { path: path.into(), on: on == "true", end: end.parse().ok()? })
}

/// The laptop's own screen: the firmware's control before the graphics card's raw one, as the
/// kernel's documentation asks.
fn read_light(root: &std::path::Path) -> Option<Light> {
    let mut all: Vec<_> = std::fs::read_dir(root).ok()?.flatten().filter_map(|e| {
        let read = |f: &str| std::fs::read_to_string(e.path().join(f)).ok().map(|s| s.trim().to_string());
        let kind = read("type").unwrap_or_default();
        let light = Light { name: e.file_name().to_string_lossy().into_owned(), now: read("brightness")?.parse().ok()?, max: read("max_brightness")?.parse().ok()? };
        (light.max > 0).then_some((["firmware", "platform", "raw"].iter().position(|k| *k == kind).unwrap_or(3), light))
    }).collect();
    all.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    all.into_iter().next().map(|(_, l)| l)
}

impl Light {
    fn percent(&self) -> u32 { ((self.now as f64 / self.max as f64 * 100.0).round() as u32).min(100) }

    /// A step up or down: 5, 10, 20… 100. Never 0: on many laptops that turns the screen off.
    fn step(&self, dir: i32) -> u32 {
        const LEVELS: [u32; 11] = [5, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
        let now = self.percent();
        let to = if dir > 0 { LEVELS.iter().find(|l| **l > now).copied().unwrap_or(100) }
            else { LEVELS.iter().rev().find(|l| **l < now).copied().unwrap_or(5) };
        ((self.max as f64 * to as f64 / 100.0).round() as u32).max(1)
    }
}

// ------------------------------------------------------------------ the launcher's side

#[derive(Default)]
pub struct Energy {
    pub timer: SleepTimer,
    fetching: Fetching,
    /// Something is downloading or installing, as of the last tick.
    busy: bool,
    tools: Tools,
    /// When they were last read (0: never), and whether they're being read or changed now.
    read_at: f64,
    working: bool,
    /// Pressed while the last one was being done: the latest of each kind.
    waiting: Vec<Change>,
}

impl App {
    /// Every second: what should be held awake now, the sleep timer, and the tools' rows.
    pub fn energy_tick(&mut self) {
        let now = crate::util::now_secs();
        let jobs = self.downloads.snapshot();
        let installing = self.repack_job.is_some() || self.installer.snapshot().iter().any(|r| r.state.active());
        let active = installing || jobs.iter().any(|j| j.state.active());
        let moving = installing || jobs.iter().any(|j| j.state.active() && (j.speed > 0.0 || j.state == crate::downloads::State::Checking));
        self.energy.busy = self.energy.fetching.step(active, moving, now);
        let (screen, awake) = { let c = self.cfg.lock().unwrap(); (c.screen_awake, c.awake_download) };
        inhibit::want(inhibit::Want { screen: screen && !self.live.is_empty(), awake: awake && self.energy.busy });

        match self.energy.timer.step(now, self.energy.busy) {
            None => {}
            Some(Due::Soon) => self.sleep_note(toast::WARN, &tr!("Rest mode in 1 minute"), &tr!("Open this notification to keep the PC on"), Action::StayOn),
            Some(Due::Later) => self.sleep_note(toast::INFO, &tr!("Rest mode waits"), &tr!("Something is downloading again"), Action::None),
            Some(Due::Now) => {
                crate::log!("sleep timer: rest mode");
                self.power_ask(crate::os::power::Power::Rest);
            }
        }
        // Read once at the start, then while a page showing them is open.
        let shown = self.on_settings_page("POWER") || self.on_settings_page("OUTPUT");
        if self.energy.read_at == 0.0 || (shown && now - self.energy.read_at > 5.0) { self.energy_work(); }
    }

    /// About the timer: each takes the last one's place.
    fn sleep_note(&mut self, kind: i32, title: &str, body: &str, action: Action) {
        self.notify(Cat::System, kind, "power", title, body, action, "sleep-timer", true);
    }

    /// Set the timer (Off: not going to rest after all).
    pub fn sleep_timer_set(&mut self, choice: Sleep) {
        self.energy.timer = SleepTimer::new(choice, crate::util::now_secs());
        if self.overlay == Overlay::Settings { self.refresh_settings(); }
    }

    /// The notification before rest mode, opened: the PC stays on.
    pub fn sleep_timer_stay(&mut self) {
        if self.energy.timer.choice == Sleep::Off { return; }
        self.sleep_timer_set(Sleep::Off);
        self.sleep_note(toast::DONE, &tr!("The PC stays on"), &tr!("The sleep timer is off"), Action::None);
    }

    fn sleep_choices(&self) -> Vec<(&'static str, Sleep)> {
        sleep_choices(self.energy.busy || self.energy.timer.choice == Sleep::Downloads)
    }

    /// When it goes to rest, in words; empty while that isn't known.
    fn sleep_when(&self) -> String {
        if self.energy.timer.at <= 0.0 { return String::new(); }
        tr!("Rest mode at {}", crate::util::fmt_clock_at(self.energy.timer.at))
    }

    /// Power menu → Sleep timer: its choices, on the one in use.
    pub fn open_sleep_timer_menu(&mut self) {
        let choices = self.sleep_choices();
        let at = choices.iter().position(|(_, s)| *s == self.energy.timer.choice).unwrap_or(0);
        self.menu_actions = choices.into_iter().map(|(id, s)| ActionDef { id, label: sleep_label(s).into(), icon: "power", primary: false, danger: false, round: false }).collect();
        self.menu_target = None;
        audio::play(Sound::Menu);
        self.ui().st().set_menu_anchor(2);
        self.push_overlay(Overlay::Menu, Z_MENU, at as i32);
        let when = self.sleep_when();
        self.push_menu(&if when.is_empty() { tr!("Sleep timer") } else { format!("{} · {when}", tr!("Sleep timer")) });
    }

    /// One of them chosen.
    pub fn sleep_timer_choice(&mut self, id: &str) {
        let Some((_, choice)) = sleep_choices(true).into_iter().find(|(i, _)| *i == id) else { return };
        audio::play(Sound::Select);
        let was = self.energy.timer.choice;
        self.sleep_timer_set(choice);
        match choice {
            Sleep::Off if was == Sleep::Off => {}
            Sleep::Off => self.toast(&tr!("The sleep timer is off"), "", "power", toast::INFO),
            Sleep::Downloads => self.toast(&tr!("Sleep timer"), &tr!("Rest mode once the downloads finish"), "power", toast::DONE),
            Sleep::Minutes(_) => { let when = self.sleep_when(); self.toast(&tr!("Sleep timer"), &when, "power", toast::DONE) }
        }
    }

    /// Do what's waiting, then read everything again, in the background.
    fn energy_work(&mut self) {
        if self.energy.working { return; }
        self.energy.working = true;
        let changes = std::mem::take(&mut self.energy.waiting);
        std::thread::spawn(move || {
            let failed: Vec<(SId, String)> = changes.iter().filter_map(|c| {
                let (program, args) = c.command();
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                run(program, &args).err().map(|e| (c.row(), e))
            }).collect();
            let tools = read_tools();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                app.energy.working = false;
                app.energy.read_at = crate::util::now_secs();
                for (id, error) in failed {
                    audio::play(Sound::Error);
                    app.note_setting(id, &tr!("Couldn't change it: {error}", error), 2);
                }
                // Pressed again meanwhile: what's shown is already ahead of what was read.
                if !app.energy.waiting.is_empty() { return app.energy_work(); }
                if app.energy.tools != tools {
                    app.energy.tools = tools;
                    if app.overlay == Overlay::Settings && app.edit_index < 0 { app.refresh_settings(); }
                }
            }));
        });
    }

    fn energy_ask(&mut self, change: Change) {
        self.energy.waiting.retain(|c| std::mem::discriminant(c) != std::mem::discriminant(&change));
        self.energy.waiting.push(change);
        self.energy_work();
        self.refresh_settings();
    }

    pub fn energy_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let mut rows = Vec::new();
        let mut r = row(2, &tr!("Keep the screen on while playing"));
        r.on = cfg.screen_awake;
        r.help = tr!("A controller doesn't count as activity for the PC, which could turn the screen off in the middle of a game").into();
        rows.push((SId::ScreenAwake, r));
        let mut r = row(2, &tr!("Stay awake while downloading"));
        r.on = cfg.awake_download;
        r.help = tr!("The PC doesn't go to sleep by itself while games download or install · the screen can still turn off").into();
        rows.push((SId::AwakeDownload, r));
        let mut r = row(3, &tr!("Sleep timer"));
        r.value = sleep_label(self.energy.timer.choice).into();
        r.help = tr!("Rest mode by itself, a game and all · you're told a minute before").into();
        let when = self.sleep_when();
        if !when.is_empty() { (r.hint, r.hint_kind) = (when.into(), 1); }
        rows.push((SId::SleepTimer, r));
        let t = &self.energy.tools;
        if t.profiles.len() > 1 {
            let mut r = row(3, &tr!("Performance profile"));
            r.value = profile_label(&t.profile).into();
            r.help = tr!("Performance runs games faster · Power saver is quieter and lasts longer on the battery").into();
            rows.push((SId::PowerProfile, r));
        }
        if let Some(c) = &t.charge {
            let mut r = row(2, &tr!("Battery charge limit"));
            r.on = c.on;
            r.help = tr!("Stops charging at {end}%: a laptop that stays plugged in keeps its battery healthy for longer", end = c.end).into();
            rows.push((SId::ChargeLimit, r));
        }
        if let Some(l) = &t.light {
            let mut r = row(3, &tr!("Brightness"));
            r.value = format!("{}%", l.percent()).into();
            r.has_bar = true;
            r.bar = l.percent() as f32 / 100.0;
            r.help = tr!("This laptop's own screen · ◂ ▸ change it").into();
            rows.push((SId::Brightness, r));
        }
        rows
    }

    /// A row pressed. False: not one of these.
    pub fn energy_activate(&mut self, id: SId) -> bool {
        let on = match id {
            SId::ScreenAwake => self.cfg.lock().unwrap().screen_awake,
            SId::AwakeDownload => self.cfg.lock().unwrap().awake_download,
            SId::ChargeLimit => self.energy.tools.charge.as_ref().is_some_and(|c| c.on),
            // A choice: on to the next.
            _ => false,
        };
        self.energy_change(id, if on { -1 } else { 1 })
    }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn energy_change(&mut self, id: SId, dir: i32) -> bool {
        let toggled = if dir > 0 { Sound::ToggleOn } else { Sound::ToggleOff };
        match id {
            SId::ScreenAwake | SId::AwakeDownload => {
                audio::play(toggled);
                self.save_cfg(|c| if id == SId::ScreenAwake { c.screen_awake = dir > 0 } else { c.awake_download = dir > 0 });
                self.refresh_settings();
            }
            SId::SleepTimer => {
                audio::play(Sound::Move);
                let all = self.sleep_choices();
                let at = all.iter().position(|(_, s)| *s == self.energy.timer.choice).unwrap_or(0) as i32;
                self.sleep_timer_set(all[(at + dir).rem_euclid(all.len() as i32) as usize].1);
            }
            SId::PowerProfile => {
                let t = &mut self.energy.tools;
                if t.profiles.is_empty() { return true; }
                let at = t.profiles.iter().position(|p| *p == t.profile).unwrap_or(0) as i32;
                t.profile = t.profiles[(at + dir).rem_euclid(t.profiles.len() as i32) as usize].clone();
                let change = Change::Profile(t.profile.clone());
                audio::play(Sound::Move);
                self.energy_ask(change);
            }
            SId::ChargeLimit => {
                let Some(c) = &mut self.energy.tools.charge else { return true };
                c.on = dir > 0;
                let change = Change::Charge(c.path.clone(), c.on);
                audio::play(toggled);
                self.energy_ask(change);
            }
            SId::Brightness => {
                let Some(l) = &mut self.energy.tools.light else { return true };
                let to = l.step(dir);
                if to == l.now { return true; }
                l.now = to;
                let change = Change::Light(l.name.clone(), to);
                audio::play(Sound::Move);
                self.energy_ask(change);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_tells_a_minute_before_then_rests_once() {
        let mut t = SleepTimer::new(Sleep::Minutes(30), 1000.0);
        assert_eq!(t.at, 2800.0);
        assert_eq!(t.step(1001.0, false), None);
        assert_eq!(t.step(2740.0, true), Some(Due::Soon), "downloads don't hold a timer of minutes");
        assert_eq!(t.step(2741.0, false), None, "told once");
        assert_eq!(t.step(2800.0, false), Some(Due::Now));
        assert_eq!(t.step(2801.0, false), None);
        assert_eq!(t.choice, Sleep::Off, "it doesn't start over");
    }

    #[test]
    fn a_pc_woken_long_after_the_timer_was_due_stays_awake() {
        let mut t = SleepTimer::new(Sleep::Minutes(30), 1000.0);
        assert_eq!(t.step(1100.0, false), None);
        // Suspended by hand at 1100, woken the next morning.
        assert_eq!(t.step(40_000.0, false), None);
        assert_eq!(t.choice, Sleep::Off);
    }

    #[test]
    fn after_the_downloads_it_waits_a_minute_and_for_one_that_starts_again() {
        let mut t = SleepTimer::new(Sleep::Downloads, 0.0);
        assert_eq!(t.step(5000.0, true), None);
        assert_eq!(t.step(6000.0, false), Some(Due::Soon), "they finished");
        assert_eq!(t.step(6030.0, true), Some(Due::Later), "another began");
        assert_eq!(t.step(6031.0, true), None);
        assert_eq!(t.step(7000.0, false), Some(Due::Soon));
        assert_eq!(t.step(7059.0, false), None);
        assert_eq!(t.step(7060.0, false), Some(Due::Now));
        assert!(!sleep_choices(false).iter().any(|(_, s)| *s == Sleep::Downloads), "nothing to wait for: not a choice");
    }

    #[test]
    fn a_download_nobody_has_stops_keeping_the_pc_awake() {
        let mut f = Fetching::default();
        assert!(!f.step(false, false, 0.0));
        assert!(f.step(true, false, 100.0), "it only just began");
        assert!(f.step(true, true, 500.0));
        assert!(f.step(true, false, 1000.0));
        assert!(!f.step(true, false, 1101.0), "ten minutes without a byte");
        assert!(f.step(true, true, 1200.0), "it moves again");
        assert!(!f.step(false, false, 1201.0));
    }

    #[test]
    fn reads_the_power_profiles() {
        let text = "  performance:\n    CpuDriver:\tamd_pstate\n    PlatformDriver:\tplatform_profile\n    Degraded:   no\n\n* balanced:\n    CpuDriver:\tamd_pstate\n\n  power-saver:\n    CpuDriver:\tamd_pstate\n";
        assert_eq!(parse_profiles(text), (vec!["power-saver".into(), "balanced".into(), "performance".into()], "balanced".into()));
        assert_eq!(parse_profiles(""), (vec![], String::new()));
        assert_eq!(profile_label("power-saver"), "Power saver");
    }

    #[test]
    fn the_charge_limit_shows_only_for_a_battery_that_has_one() {
        let answers = |supported: &'static str| move |program: &str, args: &[&str]| -> Result<String, String> {
            assert_eq!(program, "busctl");
            if args.contains(&"EnumerateDevices") { return Ok("ao 3 \"/org/freedesktop/UPower/devices/battery_ps_controller\" \"/org/freedesktop/UPower/devices/battery_BAT0\" \"/org/freedesktop/UPower/devices/line_power_AC\"\n".into()); }
            assert!(args.contains(&"get-property"), "reading only");
            // A controller's battery doesn't power the PC.
            Ok(if args.contains(&"/org/freedesktop/UPower/devices/battery_BAT0") { format!("b true\nb {supported}\nb false\nu 80\n") } else { "b false\nb false\nb false\nu 0\n".into() })
        };
        assert_eq!(read_charge(&answers("true")), Some(Charge { path: "/org/freedesktop/UPower/devices/battery_BAT0".into(), on: false, end: 80 }));
        assert_eq!(read_charge(&answers("false")), None);
        assert_eq!(read_charge(&|_, _| Err("busctl isn't installed".into())), None);
        // An older UPower without the properties prints an error instead.
        assert_eq!(parse_charge("x", ""), None);
    }

    #[test]
    fn brightness_goes_in_steps_and_never_to_nothing() {
        let l = |now| Light { name: "amdgpu_bl1".into(), now, max: 400 };
        assert_eq!(l(200).percent(), 50);
        assert_eq!(l(200).step(1), 240);
        assert_eq!(l(200).step(-1), 160);
        assert_eq!(l(212).step(-1), 200, "from between two steps, to the nearest that way");
        assert_eq!(l(20).step(-1), 20, "5% is the lowest");
        assert_eq!(l(0).step(-1), 20);
        assert_eq!(l(400).step(1), 400);
        assert_eq!(Light { name: "tiny".into(), now: 1, max: 7 }.step(-1), 1, "a screen with few levels keeps its lowest");
    }

    #[test]
    fn the_firmwares_brightness_comes_before_the_graphics_cards() {
        let dir = tempfile::tempdir().unwrap();
        for (name, kind, now) in [("amdgpu_bl1", "raw", "100"), ("thinkpad_screen", "firmware", "7")] {
            let d = dir.path().join(name);
            std::fs::create_dir(&d).unwrap();
            for (f, v) in [("type", kind), ("brightness", now), ("max_brightness", "255")] { std::fs::write(d.join(f), format!("{v}\n")).unwrap(); }
        }
        assert_eq!(read_light(dir.path()), Some(Light { name: "thinkpad_screen".into(), now: 7, max: 255 }));
        assert_eq!(read_light(&dir.path().join("none")), None, "a desktop has none");
    }

    #[test]
    fn each_change_runs_the_tool_that_makes_it() {
        let said = |c: Change| { let (p, a) = c.command(); format!("{p} {}", a.join(" ")) };
        assert_eq!(said(Change::Profile("performance".into())), "powerprofilesctl set performance");
        assert_eq!(said(Change::Charge("/org/freedesktop/UPower/devices/battery_BAT0".into(), true)),
            "busctl --system call org.freedesktop.UPower /org/freedesktop/UPower/devices/battery_BAT0 org.freedesktop.UPower.Device EnableChargeThreshold b true");
        assert_eq!(said(Change::Light("amdgpu_bl1".into(), 120)),
            "busctl --system call org.freedesktop.login1 /org/freedesktop/login1/session/auto org.freedesktop.login1.Session SetBrightness ssu backlight amdgpu_bl1 120");
    }
}

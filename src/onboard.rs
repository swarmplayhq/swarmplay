//! The first-run setup, as a console's first start: full screen, one calm question a page, the
//! controller all it takes, the highlight already on the likely answer. A new install goes through
//! it right after the start-up logo (the catalog and emulators come in meanwhile) and arrives at
//! Home; Settings → System → Set up again opens it any time. docs/ONBOARDING.md says why the pages
//! are these, in this order.
//!
//! Most pages are answered in one press: the choice pressed is taken and the next page comes in.
//! What a page opens (the drive picker, a Wi-Fi password, the name's keyboard) comes back to it.

use crate::app::*;
use crate::audio::{self, Sound};
use crate::i18n::Lang;
use crate::settings::SId;
use crate::{ActionData, OnboardData, SettingData};
use slint::{ComponentHandle, Model, VecModel};
use std::rc::Rc;
use std::time::Duration;
use tr::tr;

/// The pages (ui/onboard.slint goes by the numbers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// "Connect your controller", then "Press the button on it" (or a key).
    Press = 0,
    /// Pairing over Bluetooth: SwarmPlayOS's, and a desktop's that has Bluetooth but no controller yet.
    Controller = 1,
    Language = 2,
    Internet = 3,
    TextSize = 4,
    /// What happens while nobody plays: a console's rest mode presets.
    Rest = 5,
    Storage = 6,
    Name = 7,
    Avatar = 8,
    /// Wallpaper and accent: a new user's (Add user), who has nothing else to set up.
    Look = 9,
}

/// The pages a setup goes through, in a console's order: the controller, the language, the network,
/// the screen, power, then who's playing. `pair`: there's Bluetooth to pair a controller with. A desktop
/// that's online needs no Internet page, nor one that has a controller to pair another; SwarmPlayOS
/// always shows both, and its launcher never closes (no Rest). Opened from Settings, there's nothing
/// to press first.
pub fn steps(on_os: bool, online: bool, first_run: bool, pair: bool) -> Vec<Step> {
    use Step::*;
    let page = |shown: bool, step: Step| shown.then_some(step);
    [page(first_run, Press), page(pair, Controller), Some(Language), page(on_os || !online, Internet), Some(TextSize),
        page(!on_os, Rest), Some(Storage), Some(Name), Some(Avatar)].into_iter().flatten().collect()
}

/// Add user's: who they are first, then what's theirs alone.
const NEW_USER: [Step; 4] = [Step::Name, Step::Avatar, Step::Language, Step::Look];

/// The pages for what's there now. SWARMPLAY_ONBOARD=all: every page, whatever is connected (screenshots).
fn pages(online: bool, first_run: bool, pair: bool) -> Vec<Step> {
    if std::env::var_os("SWARMPLAY_ONBOARD").is_some_and(|v| v == "all") {
        let mut every = steps(true, false, first_run, true);
        let at = every.iter().position(|s| *s == Step::Storage).unwrap_or(every.len());
        every.insert(at, Step::Rest);
        return every;
    }
    steps(crate::os::system::on_os(), online, first_run, pair)
}

/// Settings' rows a page shows (the others have choices of their own).
fn wants(step: Step, id: SId) -> bool {
    use SId::*;
    match step {
        Step::Controller => matches!(id, BtRadio | BtPair | BtFound(_) | BtDevice(_)),
        // (How it stands is the page's own line, `Line::Info`.)
        Step::Internet => matches!(id, WifiRadio | WifiNet(_) | WifiMore | WifiHidden),
        Step::Storage => id == StorageAdd,
        Step::Avatar => matches!(id, Avatar | AvatarColor),
        Step::Look => matches!(id, ThemeWallpaper | ThemeAccent),
        _ => false,
    }
}

/// A line on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    /// One of Settings' rows.
    Setting(SId),
    Lang(Lang),
    /// A text size, in percent: shown live while it's highlighted.
    Text(u32),
    /// Keep ready in the background (true), or only while it's open.
    Rest(bool),
    /// Where games go: one of Storage's places.
    Place(usize),
    /// The name's field.
    Name,
    /// Something to read (the network found): never selected.
    Info,
}

/// A switch that's already on has nothing to ask in the setup (Wi-Fi's, Bluetooth's).
fn settled(id: SId, r: &SettingData) -> bool {
    r.kind == 2 && r.on && matches!(id, SId::WifiRadio | SId::BtRadio)
}

/// The preset the settings amount to, if any: someone who chose each switch in Settings has neither.
fn rest_now(keep_running: bool, updates: bool) -> Option<bool> {
    (keep_running == updates).then_some(keep_running)
}

pub struct Onboard {
    steps: Vec<Step>,
    at: usize,
    lines: Vec<Line>,
    /// The page has its "Next" button (pages answered by choosing have none).
    button: bool,
    /// Opened at startup (Home comes after; Some(first run)) or from Settings (None).
    first_run: Option<bool>,
    /// Add user (src/profiles.rs): the short setup for a new profile, from the start screen.
    new_user: bool,
    /// They've said their name (always true from Settings, where they have one).
    named: bool,
    /// Next was pressed without a name: the field says so.
    asked_name: bool,
    /// The page is fading out for the next: presses wait for it.
    turning: bool,
    online: bool,
    /// The network is being asked (a slow answer isn't asked for twice).
    asking: bool,
    pads: Vec<String>,
    /// Bumped on every page change: the window builds the new page (and its entrance) afresh.
    page: i32,
    /// Which way the last page change went (1 forward, -1 back): the page comes in from there.
    dir: i32,
    /// Controllers, read every second while it's open.
    _watch: slint::Timer,
    /// The page's rows and buttons, changed in place: a row that changes isn't made again (its
    /// entrance would play again).
    rows: Rc<VecModel<SettingData>>,
    actions: Rc<VecModel<ActionData>>,
}

/// `model` holds `items` after this, changing only the rows that differ when the count is the same.
fn update<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    if model.row_count() != items.len() {
        return model.set_vec(items);
    }
    for (i, item) in items.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&item) {
            model.set_row_data(i, item);
        }
    }
}

/// One of a page's choices (ui: kind 8), ticked when it's the one in use.
fn choice(label: String, hint: String, on: bool) -> SettingData {
    SettingData { kind: 8, label: label.into(), hint: hint.into(), on, ..Default::default() }
}

impl Onboard {
    fn step(&self) -> Step {
        self.steps[self.at]
    }

    /// Where the highlight can go: the lines that can be chosen, then the button.
    fn stops(&self) -> Vec<usize> {
        let lines = self.lines.iter().enumerate().filter(|(_, l)| **l != Line::Info).map(|(i, _)| i);
        lines.chain(self.button.then_some(self.lines.len())).collect()
    }

    /// The page `dir` from here, if there's one to go to: "press the button" is no question to go
    /// back to.
    fn target(&self, dir: i32) -> Option<usize> {
        let at = usize::try_from(self.at as i32 + dir).ok()?;
        self.steps.get(at).filter(|s| **s != Step::Press).map(|_| at)
    }
}

impl App {
    /// Open the setup. `first_run`: at startup (Some), from Settings (None).
    pub fn onboard_open(&mut self, first_run: Option<bool>) {
        self.onboard_begin(first_run, false);
    }

    /// The short setup for a new user (Add user on the start screen): who they are, their
    /// language and their look. The start screen asks who's playing again at its end.
    pub fn onboard_open_new_user(&mut self) {
        self.onboard_begin(None, true);
    }

    /// Whether the setup has its page to pair a controller, with what's known of the PC now.
    fn onboard_pairs(&self, pads: &[String]) -> bool {
        self.pairs_controllers() && pads.is_empty() || crate::os::system::on_os() && crate::os::bluetooth::adapter()
    }

    /// The setup is on its Internet page: the networks are looked for (src/os/net_ui.rs).
    pub fn onboard_on_internet(&self) -> bool {
        self.overlay == Overlay::Onboard && self.ob.as_ref().is_some_and(|o| o.step() == Step::Internet)
    }

    fn onboard_begin(&mut self, first_run: Option<bool>, new_user: bool) {
        let online = !self.net_down;
        let pads = crate::gamepad::connected();
        let watch = slint::Timer::default();
        watch.start(slint::TimerMode::Repeated, Duration::from_secs(1), || with_app(|app| app.onboard_watch()));
        // A first run left half-way has the name typed then; a new user's is only a stand-in.
        let named = !new_user && (first_run.is_none() || !self.cfg.lock().unwrap().user_name.trim().is_empty());
        self.ob = Some(Onboard {
            steps: if new_user { NEW_USER.to_vec() } else { pages(online, first_run.is_some(), self.onboard_pairs(&pads)) },
            at: 0,
            lines: Vec::new(),
            button: false,
            first_run,
            new_user,
            named,
            asked_name: false,
            turning: false,
            online,
            asking: false,
            pads,
            page: 1,
            dir: 1,
            _watch: watch,
            rows: Rc::new(VecModel::default()),
            actions: Rc::new(VecModel::default()),
        });
        // The rows' state as it is now (as opening Settings does).
        self.sys_poll();
        self.build_settings();
        self.push_overlay(Overlay::Onboard, Z_ONBOARD, 0);
        self.ui().st().set_onboard_leaving(false);
        self.ui().st().set_onboard_open(true);
        if first_run.is_none() {
            audio::play(Sound::Open);
        }
        self.onboard_push();
        self.onboard_focus_first();
        self.onboard_ask_network();
    }

    /// Online or not, for the Internet page: asked of the network itself, not guessed.
    fn onboard_ask_network(&mut self) {
        let Some(ob) = self.ob.as_mut() else { return };
        if std::mem::replace(&mut ob.asking, true) {
            return;
        }
        std::thread::spawn(|| {
            let up = crate::util::network_up();
            let _ = slint::invoke_from_event_loop(move || with_app(move |app| app.onboard_online(up)));
        });
    }

    fn onboard_online(&mut self, up: bool) {
        let Some(ob) = self.ob.as_mut() else { return };
        ob.asking = false;
        if ob.online != up {
            ob.online = up;
            self.onboard_restep();
        }
    }

    /// Every second while it's open: a controller plugged in shows, and so does the network coming
    /// up while there's none.
    fn onboard_watch(&mut self) {
        let Some(ob) = self.ob.as_mut() else { return };
        let pads = crate::gamepad::connected();
        if pads != ob.pads {
            // (It chimed as it connected, src/gamepad.rs.)
            ob.pads = pads;
            // Plugged in now: there's none to pair any more.
            self.onboard_restep();
        }
        // The networks and the paired controllers as they are, on the pages that show them.
        if self.overlay == Overlay::Onboard && self.ob.as_ref().is_some_and(|o| matches!(o.step(), Step::Press | Step::Internet | Step::Controller)) { self.sys_poll(); }
        if self.ob.as_ref().is_some_and(|o| !o.online) {
            self.onboard_ask_network();
        }
    }

    /// The pages again (the network changed), staying on the one shown.
    fn onboard_restep(&mut self) {
        let pair = self.ob.as_ref().is_some_and(|o| self.onboard_pairs(&o.pads));
        let Some(ob) = self.ob.as_mut() else { return };
        if !ob.new_user {
            let now = ob.step();
            let next = pages(ob.online, ob.first_run.is_some(), pair);
            // The page on screen stays, even one no longer needed: Internet says it's connected.
            if let Some(at) = next.iter().position(|s| *s == now) {
                ob.steps = next;
                ob.at = at;
            }
        }
        if self.in_setup() {
            self.onboard_push();
        }
    }

    /// The first page is up, waiting for any button (the PS button too: src/control_center.rs).
    pub fn onboard_waits_for_press(&self) -> bool {
        self.overlay == Overlay::Onboard && self.ob.as_ref().is_some_and(|o| o.step() == Step::Press)
    }

    /// The first start is still going on: about to ask, its questions, or the arrival after them.
    pub fn first_start(&self) -> bool {
        self.needs_setup || self.ob.as_ref().is_some_and(|o| o.first_run.is_some()) || (self.boot.active && self.boot.arriving)
    }

    /// The setup is asking a name nobody has typed yet.
    pub fn onboard_unnamed(&self) -> bool {
        self.ob.as_ref().is_some_and(|o| !o.named)
    }

    /// A name was typed: the field shows it, and the highlight goes to Next, which comes with it.
    pub fn onboard_named(&mut self) {
        let Some(ob) = self.ob.as_mut() else { return };
        (ob.named, ob.asked_name) = (true, false);
        self.onboard_push();
        if let Some(ob) = self.ob.as_ref().filter(|o| o.step() == Step::Name) {
            let next = ob.lines.len() as i32;
            self.set_focus(Z_ONBOARD, next);
        }
    }

    /// A key on the name's page: a letter opens the keyboard with it typed.
    pub fn onboard_key(&mut self, text: &str) -> bool {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return false };
        if !c.is_alphanumeric() || !self.ob.as_ref().is_some_and(|o| o.step() == Step::Name && !o.turning) {
            return false;
        }
        self.onboard_type_name();
        self.search_keys_key(text, false, false)
    }

    fn onboard_type_name(&mut self) {
        // It's being answered: the field stops asking.
        if let Some(ob) = self.ob.as_mut() { ob.asked_name = false; }
        self.onboard_push();
        self.open_name_keys();
    }

    /// The rows of the page shown, and what each is.
    fn onboard_rows(&self, ob: &Onboard) -> Vec<(Line, SettingData)> {
        let step = ob.step();
        let mut rows: Vec<(Line, SettingData)> = Vec::new();
        match step {
            Step::Language => rows.extend(Lang::ALL.into_iter().map(|l| (Line::Lang(l), choice(l.name().into(), String::new(), l == crate::i18n::current())))),
            Step::TextSize => {
                let now = self.cfg.lock().unwrap().text_size;
                rows.extend(crate::theme::TEXT_SIZES.map(|s| (Line::Text(s), choice(crate::theme::text_size_label(s), String::new(), s == now))));
            }
            Step::Rest => {
                let now = { let c = self.cfg.lock().unwrap(); rest_now(c.keep_running, c.app_auto_update) };
                rows.push((Line::Rest(true), choice(tr!("Always ready"),
                    tr!("Downloads go on after you close SwarmPlay, and updates come by themselves"), now == Some(true))));
                rows.push((Line::Rest(false), choice(tr!("Only while it's open"),
                    tr!("Closing SwarmPlay stops everything, and you choose when to update"), now == Some(false))));
            }
            Step::Storage => for (i, p) in self.storage_places().iter().enumerate().filter(|(_, p)| p.total > 0) {
                let hint = format!("{} · {}", tr!("Free space: {}", crate::storage::size(p.free)), crate::util::display_path(&p.install));
                rows.push((Line::Place(i), choice(p.name.clone(), hint, p.default)));
            },
            // Kind 9: the field. Its label shows while it's empty.
            Step::Name => rows.push((Line::Name, SettingData {
                kind: 9, label: tr!("Your name").into(), value: if ob.named { self.player_name() } else { String::new() }.into(),
                hint: if ob.asked_name { tr!("Type a name to go on") } else { String::new() }.into(), hint_kind: 2, ..Default::default()
            })),
            Step::Internet => {
                let name = self.sys.net.link.name.clone();
                let (value, kind, icon) = if ob.online { (if name.is_empty() { tr!("Connected") } else { name }, 1, "check") } else { (tr!("Not connected"), 2, "alert") };
                rows.push((Line::Info, SettingData { kind: 7, label: tr!("Internet").into(), value: value.into(), value_kind: kind, icon: icon.into(), ..Default::default() }));
            }
            _ => {}
        }
        rows.extend(self.settings_ids.iter().zip(&self.settings_rows).filter(|(id, r)| wants(step, **id) && !settled(**id, r)).map(|(id, r)| {
            // No selection to show it under in the setup: what a row is for is said under it,
            // unless it has news of its own.
            let mut r = r.clone();
            if r.hint.is_empty() { r.hint = std::mem::take(&mut r.help); }
            (Line::Setting(*id), r)
        }));
        rows
    }

    /// The question and the line under it.
    fn onboard_words(&self, ob: &Onboard) -> (String, String) {
        let on_os = crate::os::system::on_os();
        match ob.step() {
            Step::Press => match ob.pads.first() {
                Some(pad) => (crate::pad_kind::press_the_button(), pad.clone()),
                None if on_os => (tr!("Connect your controller"), tr!("Plug it in with a USB cable")),
                None if ob.steps.contains(&Step::Controller) => (tr!("Connect your controller"), tr!("With a USB cable, or press any key to pair it over Bluetooth")),
                None => (tr!("Connect your controller"), tr!("With a USB cable, or over Bluetooth in your system's settings")),
            },
            Step::Controller => (tr!("Play without the cable"),
                crate::pad_kind::pick(tr!("Hold the controller's PS and Share buttons until its light flashes, then pair it here"), tr!("Hold the pair button on top of the controller until the Xbox button flashes fast, then pair it here"))),
            Step::Language => (tr!("Choose your language"), String::new()),
            Step::Internet if ob.online => (tr!("You're connected"), tr!("Games, their pictures and updates come from the internet")),
            Step::Internet if self.joins_wifi() => (tr!("Connect to the internet"), tr!("Games, their pictures and updates come from the internet")),
            Step::Internet => (tr!("Connect to the internet"), tr!("Use your system's network settings · SwarmPlay notices by itself")),
            Step::TextSize => (tr!("Can you read this from where you play?"), tr!("Choose the size that's comfortable from your seat")),
            Step::Rest => (tr!("When you're not playing"), tr!("Choose what SwarmPlay does in the meantime")),
            Step::Storage => (tr!("Where should games go?"), tr!("New games and their downloads are kept there")),
            Step::Name => (tr!("What's your name?"), tr!("It's how SwarmPlay greets you")),
            Step::Avatar => (tr!("Choose your avatar"), String::new()),
            Step::Look => (tr!("Choose your look"), tr!("A wallpaper and an accent colour · they show right away")),
        }
    }

    /// Show the page as it is now (also after its rows changed behind it).
    pub fn onboard_push(&mut self) {
        let Some(ob) = self.ob.as_ref() else { return };
        let step = ob.step();
        let (lines, rows): (Vec<Line>, Vec<SettingData>) = self.onboard_rows(ob).into_iter().unzip();
        let (title, sub) = self.onboard_words(ob);
        // Pages answered by choosing need no button, nor does a name until there is one.
        let button = match step {
            Step::Controller | Step::Internet | Step::Avatar | Step::Look => true,
            Step::Name => ob.named,
            _ => false,
        };
        let last = ob.at + 1 == ob.steps.len() && ob.first_run.is_none();
        let label = match step {
            // Nothing connected: going on is skipping it.
            Step::Internet if !ob.online => tr!("Skip"),
            Step::Controller if ob.pads.is_empty() && !self.sys.bt.paired.iter().any(|d| d.connected) => tr!("Skip"),
            _ if last => tr!("Done"),
            _ => tr!("Setup" => "Next"),
        };
        let actions = if button { vec![ActionData { id: "next".into(), label: label.into(), icon: "".into(), primary: true, danger: false, round: false }] } else { Vec::new() };
        let data = OnboardData {
            step: step as i32,
            title: title.into(),
            subtitle: sub.into(),
            rows: ob.rows.clone().into(),
            buttons: ob.actions.clone().into(),
            can_back: ob.first_run.is_none() || ob.target(-1).is_some(),
            has_pad: !ob.pads.is_empty(),
        };
        let (page, dir) = (ob.page, ob.dir);
        update(&ob.rows, rows);
        update(&ob.actions, actions);
        if let Some(ob) = self.ob.as_mut() {
            (ob.lines, ob.button) = (lines, button);
        }
        let ui = self.ui();
        ui.st().set_onboard(data);
        ui.st().set_onboard_dir(dir);
        // A new page: a new model, so the window makes the page again and plays its entrance.
        if ui.st().get_onboard_page().row_count() != 1 || ui.st().get_onboard_page().row_data(0) != Some(page) {
            ui.st().set_onboard_page(model(vec![page]));
        }
        // Rows can go (a network out of reach): the highlight stays on something there.
        if self.overlay == Overlay::Onboard && self.zone == Z_ONBOARD {
            let stops = self.ob.as_ref().map(|o| o.stops()).unwrap_or_default();
            if !stops.is_empty() && !stops.contains(&(self.idx.max(0) as usize)) {
                let last = *stops.last().unwrap_or(&0);
                self.set_focus(Z_ONBOARD, last as i32);
            }
        }
    }

    /// A page's first highlight: the answer in use, else its first row, else its button. A page with
    /// nothing to change unless something's wrong (a name already typed) starts on going on.
    fn onboard_focus_first(&mut self) {
        let Some(ob) = self.ob.as_ref() else { return };
        let stops = ob.stops();
        let ticked = (0..ob.lines.len()).find(|i| ob.rows.row_data(*i).is_some_and(|r| r.kind == 8 && r.on));
        let first = match ob.step() {
            Step::Name if ob.named => stops.last().copied(),
            _ => ticked.or_else(|| stops.first().copied()),
        };
        self.set_focus(Z_ONBOARD, first.unwrap_or(0) as i32);
        self.onboard_preview();
    }

    /// The text size highlighted, shown at once; the saved one on every other page.
    fn onboard_preview(&self) {
        let here = self.ob.as_ref().and_then(|o| o.lines.get(self.idx.max(0) as usize));
        match here {
            Some(Line::Text(size)) => self.ui().global::<crate::S>()
                .set_t(self.scale.max(crate::present::TEXT_SCALE_MIN) * crate::theme::text_factor(*size)),
            _ => self.apply_access(),
        }
    }

    /// To the next page (or the previous: -1): the one shown fades out, then the other comes in.
    pub(crate) fn onboard_go(&mut self, dir: i32) {
        let Some(ob) = self.ob.as_mut() else { return };
        if ob.turning || ob.target(dir).is_none() {
            return;
        }
        ob.turning = true;
        audio::play(if dir < 0 { Sound::Back } else if ob.step() == Step::Press { Sound::Start } else { Sound::Select });
        self.ui().st().set_onboard_leaving(true);
        // As long as the fade (Motion.short); nothing fades with Reduce motion on.
        let fade = if self.cfg.lock().unwrap().reduce_motion { 0 } else { 180 };
        slint::Timer::single_shot(Duration::from_millis(fade), move || with_app(move |app| app.onboard_turned(dir)));
    }

    fn onboard_turned(&mut self, dir: i32) {
        let Some(ob) = self.ob.as_mut() else { return };
        ob.turning = false;
        // Where it leads now: the pages can have changed while it faded.
        if let Some(at) = ob.target(dir) {
            (ob.at, ob.dir, ob.asked_name) = (at, dir, false);
            ob.page += 1;
        }
        // Each page with its rows as they are now.
        self.build_settings();
        self.onboard_push();
        self.ui().st().set_onboard_leaving(false);
        self.onboard_focus_first();
    }

    pub fn act_onboard(&mut self, a: Act) {
        let Some(ob) = self.ob.as_ref() else { return self.back() };
        if ob.turning {
            return;
        }
        // The first page: any button (or key) goes on.
        if ob.step() == Step::Press {
            if matches!(a, Act::Confirm | Act::Up | Act::Down | Act::Left | Act::Right | Act::Options | Act::Search | Act::Trailer) {
                self.onboard_go(1);
            }
            return;
        }
        let stops = ob.stops();
        let here = self.idx.max(0) as usize;
        let pos = stops.iter().position(|s| *s == here);
        let line = ob.lines.get(here).copied();
        match a {
            Act::Up | Act::Down => {
                let next = match (pos, a) {
                    (Some(p), Act::Up) => p.checked_sub(1),
                    (Some(p), _) => Some(p + 1),
                    (None, _) => Some(0),
                };
                if let Some(&s) = next.and_then(|p| stops.get(p)) {
                    self.move_focus(Z_ONBOARD, s as i32);
                    self.onboard_preview();
                }
            }
            // ◂ ▸ step a choice, as in Settings.
            Act::Left | Act::Right => {
                if let Some(Line::Setting(id)) = line {
                    let kind = self.settings_ids.iter().position(|s| *s == id).and_then(|i| self.settings_rows.get(i)).map_or(0, |r| r.kind);
                    if kind == 3 {
                        self.onboard_change(id, if a == Act::Left { -1 } else { 1 });
                    }
                }
            }
            Act::Confirm => self.onboard_press(here),
            // R2 / Options: on from anywhere, everything as it is.
            Act::PageDown | Act::Options => self.onboard_next(),
            Act::Back => {
                if ob.target(-1).is_some() {
                    self.onboard_go(-1);
                } else if ob.first_run.is_none() {
                    // From Settings, Back on its first page leaves; at startup there's nothing behind.
                    self.onboard_close();
                }
            }
            _ => {}
        }
    }

    fn onboard_next(&mut self) {
        let Some(ob) = self.ob.as_mut() else { return };
        // Who they are is the one thing nobody can answer for them.
        if ob.step() == Step::Name && !ob.named {
            ob.asked_name = true;
            audio::play(Sound::Error);
            return self.onboard_push();
        }
        if ob.at + 1 == ob.steps.len() {
            self.onboard_finish();
        } else {
            self.onboard_go(1);
        }
    }

    /// ✕ (or a click) on line `i`, or on the button after them.
    fn onboard_press(&mut self, i: usize) {
        let Some(ob) = self.ob.as_ref() else { return };
        let Some(line) = ob.lines.get(i).copied() else { return self.onboard_next() };
        match line {
            Line::Lang(l) => {
                if l != crate::i18n::current() {
                    self.save_cfg(|c| c.language = l.code().into());
                    crate::i18n::set_lang(l);
                    // Everything already in the window, in the new language (this page too).
                    self.relocalize();
                }
                self.onboard_next();
            }
            Line::Text(size) => {
                self.save_cfg(|c| c.text_size = size);
                self.apply_access();
                self.onboard_next();
            }
            Line::Rest(ready) => {
                let before = self.cfg.lock().unwrap().app_auto_update;
                self.save_cfg(|c| {
                    c.keep_running = ready;
                    (c.app_auto_update, c.kyty_auto_update, c.shad_auto_update) = (ready, ready, ready);
                });
                // Turned on: what it does in Settings (src/settings.rs) happens here too.
                if ready && !before {
                    self.kyty_check(false);
                    self.shad_tick();
                }
                self.onboard_next();
            }
            Line::Place(k) => {
                let Some(place) = self.storage_places().get(k).cloned() else { return };
                if !place.default {
                    if let Err(e) = self.storage_put(&place) {
                        audio::play(Sound::Error);
                        return self.note_setting(SId::StorageAdd, &tr!("Can't use it: {e}", e), 2);
                    }
                }
                self.onboard_next();
            }
            Line::Name => self.onboard_type_name(),
            Line::Setting(id) => {
                if let Some(k) = self.settings_ids.iter().position(|s| *s == id) {
                    self.settings_activate(k);
                    self.onboard_push();
                }
            }
            Line::Info => {}
        }
    }

    fn onboard_change(&mut self, id: SId, dir: i32) {
        if let Some(k) = self.settings_ids.iter().position(|s| *s == id) {
            self.settings_change(k, dir);
            self.onboard_push();
        }
    }

    pub fn click_onboard(&mut self, idx: i32) {
        let Some(ob) = self.ob.as_ref().filter(|o| !o.turning) else { return };
        if ob.step() == Step::Press {
            return self.onboard_go(1);
        }
        if idx < 0 || !ob.stops().contains(&(idx as usize)) {
            return;
        }
        if self.idx != idx {
            self.set_focus(Z_ONBOARD, idx);
        }
        self.onboard_press(idx as usize);
    }

    pub fn hover_onboard(&mut self, idx: i32) {
        let there = self.ob.as_ref().is_some_and(|o| !o.turning && idx >= 0 && o.stops().contains(&(idx as usize)));
        if there && idx != self.idx {
            self.move_focus(Z_ONBOARD, idx);
            self.onboard_preview();
        }
    }

    /// The last question answered: set up for good, then the arrival at Home (at startup), who's
    /// playing (a new user) or Settings again.
    fn onboard_finish(&mut self) {
        let Some(ob) = self.ob.take() else { return };
        self.save_cfg(|c| c.setup_done = true);
        audio::play(Sound::Welcome);
        if let Some(first) = ob.first_run {
            // The page fades over the arrival, which comes up under it in the same light; Home
            // would show for a moment if it went at once.
            self.ui().st().set_onboard_leaving(true);
            self.onboard_pop();
            self.boot_arrive(first);
            slint::Timer::single_shot(Duration::from_millis(700), || with_app(|app| if app.ob.is_none() { app.ui().st().set_onboard_open(false) }));
            return;
        }
        self.onboard_pop();
        self.ui().st().set_onboard_open(false);
        if ob.new_user { self.new_user_done(true) } else { self.refresh_settings() }
    }

    /// Left from Settings before the end: what was changed stays changed.
    fn onboard_close(&mut self) {
        let new_user = self.ob.take().is_some_and(|o| o.new_user);
        audio::play(Sound::Back);
        self.onboard_pop();
        self.ui().st().set_onboard_open(false);
        // A text size only looked at goes back.
        self.apply_access();
        if new_user {
            // Added, then left at once: the new profile goes.
            return self.new_user_done(false);
        }
        self.refresh_settings();
    }

    /// Back to what was under it.
    fn onboard_pop(&mut self) {
        let (ov, zone, idx) = self.stack.pop().unwrap_or((Overlay::None, Z_ROW, 0));
        self.overlay = ov;
        self.ui().st().set_overlay(ov as i32);
        self.set_focus(zone, idx);
        self.music_update();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;

    #[test]
    fn a_desktop_online_goes_from_the_controller_to_who_is_playing() {
        assert_eq!(steps(false, true, true, false), [Press, Language, TextSize, Rest, Storage, Name, Avatar]);
        assert_eq!(steps(false, false, true, false)[..3], [Press, Language, Internet], "offline, it asks for the network");
        assert_eq!(steps(false, true, true, true)[..3], [Press, Controller, Language], "Bluetooth and no controller yet: pair one");
    }

    #[test]
    fn swarmplayos_pairs_and_joins_wifi_itself_and_never_closes() {
        let s = steps(true, true, true, true);
        assert_eq!(s[..4], [Press, Controller, Language, Internet]);
        assert!(!s.contains(&Rest));
        assert!(!steps(true, true, true, false).contains(&Controller), "no Bluetooth: an empty page helps nobody");
    }

    #[test]
    fn from_settings_there_is_nothing_to_press_first() {
        assert_eq!(steps(false, true, false, false)[0], Language);
    }

    #[test]
    fn everyone_is_asked_their_name_before_their_avatar() {
        // The avatar shows the initial: the name comes first, and always.
        for (on_os, online, first) in [(false, true, true), (false, false, false), (true, true, true), (true, false, false)] {
            let s = steps(on_os, online, first, on_os);
            assert_eq!(s[s.len() - 2..], [Name, Avatar]);
        }
        assert_eq!(NEW_USER[..2], [Name, Avatar]);
    }

    #[test]
    fn a_switch_is_asked_about_only_while_its_off() {
        let r = |kind: i32, on: bool| SettingData { kind, on, ..Default::default() };
        assert!(wants(Internet, SId::WifiRadio) && settled(SId::WifiRadio, &r(2, true)) && !settled(SId::WifiRadio, &r(2, false)));
        assert!(!settled(SId::BtPair, &r(4, true)));
        assert!(!wants(Internet, SId::Internet), "the page has its own line for it");
    }

    #[test]
    fn each_page_shows_its_own_rows() {
        assert!(wants(Look, SId::ThemeAccent));
        assert!(!wants(Look, SId::ThemeImage), "a path to type has no place in the setup");
        assert!(wants(Internet, SId::WifiNet(3)));
        assert!(wants(Avatar, SId::AvatarColor) && !wants(Avatar, SId::Name), "the name has a page of its own");
        assert!(!wants(Storage, SId::InstallDir), "a drive is one answer: games and downloads both");
    }

    #[test]
    fn a_mix_of_switches_from_settings_is_neither_preset() {
        assert_eq!(rest_now(true, true), Some(true));
        assert_eq!(rest_now(false, false), Some(false));
        assert_eq!(rest_now(true, false), None, "nothing is ticked, nothing changes unless it's pressed");
    }

    /// A page of the setup as it stands, for where the highlight and the buttons lead.
    fn at(steps: Vec<Step>, at: usize, lines: Vec<Line>, button: bool) -> Onboard {
        Onboard { steps, at, lines, button, first_run: Some(true), new_user: false, named: false, asked_name: false, turning: false, online: true,
            asking: false, pads: Vec::new(), page: 1, dir: 1, _watch: slint::Timer::default(), rows: Rc::default(), actions: Rc::default() }
    }

    #[test]
    fn back_never_returns_to_press_the_button() {
        let all = steps(false, true, true, false);
        assert_eq!(at(all.clone(), 1, vec![], false).target(-1), None);
        assert_eq!(at(all.clone(), 2, vec![], false).target(-1), Some(1));
        let last = all.len() - 1;
        assert_eq!(at(all, last, vec![], false).target(1), None);
    }

    #[test]
    fn the_highlight_passes_over_what_is_only_to_read() {
        let page = at(vec![Internet], 0, vec![Line::Info], true);
        assert_eq!(page.stops(), [1], "straight to the button");
        assert_eq!(at(vec![Name], 0, vec![Line::Name], false).stops(), [0], "no button until there's a name");
    }
}

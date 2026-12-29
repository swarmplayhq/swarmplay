//! Whose buttons the interface shows: the controller in hand's. The input thread (src/gamepad.rs)
//! says which controller was pressed or came; its family (PlayStation, Xbox, another) decides the
//! buttons drawn (ui/theme.slint `Pads`, which KeyCap and HintBar read), the sentences that name one
//! (`pick`, `keys`), the opening and the start screen. Settings → Controllers → Button icons sets
//! them by hand. `SWARMPLAY_PAD_KIND=xbox|playstation|other` pretends one is in use (screenshots).
//!
//! What differs between controllers on Linux is evened out here too (`Who`), from the drivers' code:
//! - xpad, xone, xpadneo and Bluetooth's plain HID name the face buttons by their letter (BTN_X is
//!   the same code as BTN_NORTH, but X is on the left), hid-playstation and hid-nintendo by place.
//! - xpad and xone have the triggers as axes only (ABS_Z, ABS_RZ); over Bluetooth they're ABS_BRAKE
//!   and ABS_GAS, and ABS_Z, ABS_RZ the right stick.
//! - the Share button of Series pads is KEY_RECORD.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind { PlayStation = 1, Xbox = 2, Other = 3 }

/// The family of the controller in hand (a Kind; 0: none seen yet).
static HAND: AtomicU8 = AtomicU8::new(0);
/// Xbox buttons are the ones shown (the family, or the choice in Settings).
static XBOX: AtomicBool = AtomicBool::new(false);
/// A controller that says what it is, is connected (Steam's stand-in doesn't).
static REAL: AtomicBool = AtomicBool::new(false);

fn hand() -> Option<Kind> {
    match HAND.load(Ordering::Relaxed) { 1 => Some(Kind::PlayStation), 2 => Some(Kind::Xbox), 3 => Some(Kind::Other), _ => None }
}

/// The family pretended (`SWARMPLAY_PAD_KIND`): button hints show from the start, and keys don't
/// turn them off.
pub fn forced() -> Option<Kind> {
    match std::env::var("SWARMPLAY_PAD_KIND").ok()?.to_ascii_lowercase().as_str() {
        "xbox" => Some(Kind::Xbox),
        "playstation" => Some(Kind::PlayStation),
        "other" => Some(Kind::Other),
        _ => None,
    }
}

/// A controller's family, from its USB ids, the kernel driver behind it ("" where there's none: Windows,
/// uinput) and its name. None: Steam Input's virtual one, an Xbox 360 pad whatever is in hand.
pub fn of(vendor: u16, product: u16, driver: &str, name: &str) -> Option<Kind> {
    if (vendor, product) == (0x28de, 0x11ff) { return None; }
    let name = name.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| name.contains(w));
    Some(if vendor == 0x054c || matches!(driver, "playstation" | "sony") || says(&["dualsense", "dualshock", "playstation", "ps3", "ps4", "ps5"]) { Kind::PlayStation }
        // 8BitDo's have Nintendo's letters on many (A on the right): "A" for the bottom one would be wrong.
        else if matches!(vendor, 0x057e | 0x2dc8) || driver == "nintendo" || says(&["nintendo", "8bitdo"]) { Kind::Other }
        // Whatever xpad or xone drive is made as an Xbox one; Valve's have its letters too.
        else if matches!(vendor, 0x045e | 0x28de) || matches!(driver, "xpad" | "xpadneo" | "microsoft") || driver.starts_with("xone") || says(&["xbox", "x-box"]) { Kind::Xbox }
        else { Kind::Other })
}

/// Input thread: a controller of `kind` was pressed. Steam's virtual one says nothing while the real
/// one beside it can (both report the same press); alone, it's an Xbox one, as games see it.
pub fn in_hand(kind: Option<Kind>) {
    let Some(k) = heard(kind, REAL.load(Ordering::Relaxed)) else { return };
    if HAND.swap(k as u8, Ordering::Relaxed) != k as u8 { post(|app| app.pad_kind_sync()); }
}

fn heard(kind: Option<Kind>, real: bool) -> Option<Kind> {
    kind.or((!real).then_some(Kind::Xbox))
}

/// Input thread: the controllers connected now, when one came or went. `came`: the new one's (not
/// those there at the start); the interface follows it at once.
pub fn connected(kinds: &[Option<Kind>], came: Option<Option<Kind>>) {
    REAL.store(kinds.iter().any(Option::is_some), Ordering::Relaxed);
    if let Some(kind) = came {
        in_hand(kind);
        return post(|app| app.pad_came());
    }
    // The one in hand went (or nobody pressed yet): the first of those left.
    if !kinds.iter().any(|k| *k == hand()) || hand().is_none() {
        if let Some(k) = kinds.iter().flatten().next().copied().or((!kinds.is_empty()).then_some(Kind::Xbox)) { in_hand(Some(k)); }
    }
}

fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

/// Before the window's first frame: the controller already connected, so the opening is its own. (On
/// Windows the input thread finds it a moment later.)
pub fn look() {
    let kind = forced().or_else(|| {
        #[cfg(unix)]
        {
            if std::env::var_os("SWARMPLAY_NO_PAD").is_some() && crate::gamepad::stand_in().is_none() { return None; }
            let pads: Vec<Option<Kind>> = crate::gamepad::controllers().iter().map(|p| Who::of_pad(p).kind).collect();
            REAL.store(pads.iter().any(Option::is_some), Ordering::Relaxed);
            pads.iter().flatten().next().copied().or((!pads.is_empty()).then_some(Kind::Xbox))
        }
        #[cfg(not(unix))]
        None
    });
    if let Some(k) = kind { HAND.store(k as u8, Ordering::Relaxed); }
}

/// Whether Xbox buttons are shown: the choice in Settings, else the family in hand.
fn xbox_shown(choice: &str, hand: Option<Kind>) -> bool {
    match choice { "Xbox" => true, "PlayStation" => false, _ => hand == Some(Kind::Xbox) }
}

/// The opening's and the start screen's family (ui `Pads.family`): 0 none or another, 1 PlayStation, 2 Xbox.
fn family(choice: &str, hand: Option<Kind>) -> i32 {
    match hand {
        None => 0,
        Some(_) if xbox_shown(choice, hand) => 2,
        Some(_) if choice == "PlayStation" => 1,
        Some(k) => (k == Kind::PlayStation) as i32,
    }
}

// ------------------------------------------------------------------ words

/// Of a sentence that names a button, the one for the buttons shown.
pub fn pick(playstation: String, xbox: String) -> String {
    if XBOX.load(Ordering::Relaxed) { xbox } else { playstation }
}

/// A sentence with button symbols in it (✕ ○ □ △), as the buttons shown.
pub fn keys(text: String) -> String {
    if XBOX.load(Ordering::Relaxed) { lettered(&text) } else { text }
}

fn lettered(text: &str) -> String {
    text.chars().map(|c| match c { '✕' => 'A', '○' => 'B', '□' => 'X', '△' => 'Y', c => c }).collect()
}

/// The setup's first page and, in ui/screens/boot.slint, the start screen's: whose button to press.
pub fn press_the_button() -> String {
    match (hand(), xbox()) {
        (None | Some(Kind::Other), false) => tr::tr!("Press the button on your controller"),
        (_, true) => tr::tr!("Press the Xbox button on your controller"),
        _ => tr::tr!("Press the PS button on your controller"),
    }
}

/// Xbox buttons shown (for the overlay's window, src/overlay_host.rs).
pub fn xbox() -> bool { XBOX.load(Ordering::Relaxed) }

// ------------------------------------------------------------------ one controller (Linux)

/// What the input thread knows of a controller besides its events: its family, and what its driver
/// does its own way.
#[cfg(unix)]
#[derive(Debug, Default)]
pub struct Who {
    pub kind: Option<Kind>,
    /// Its driver names the face buttons by letter: BTN_X (BTN_NORTH's code) is the left one.
    letters: bool,
    /// Old xpad: the d-pad of wireless 360 pads as BTN_TRIGGER_HAPPY1 to 4.
    xpad: bool,
    /// A direction or a trigger is held (told once as a press, not as it repeats).
    moving: bool,
}

#[cfg(unix)]
impl Who {
    /// A connected controller's; a stand-in's (tests, screenshots) from what its list says alone.
    pub fn of_pad(pad: &crate::gamepad::Connected) -> Who {
        if crate::gamepad::stand_in().is_some() { Who::of_listed(pad) } else { Who::of_node(&pad.id) }
    }

    pub fn of_listed(pad: &crate::gamepad::Connected) -> Who {
        Who::new(u16::from_str_radix(&pad.vendor, 16).unwrap_or(0), 0, "", &pad.name)
    }

    /// From sysfs, without opening it: `/dev/input/event5` → /sys/class/input/event5/device.
    fn of_node(path: &str) -> Who {
        let dir = std::path::Path::new("/sys/class/input").join(path.rsplit('/').next().unwrap_or_default()).join("device");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        let id = |f: &str| u16::from_str_radix(&read(f), 16).unwrap_or(0);
        let driver = std::fs::read_link(dir.join("device/driver")).ok()
            .and_then(|l| Some(l.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
        Who::new(id("id/vendor"), id("id/product"), &driver, &read("name"))
    }

    fn new(vendor: u16, product: u16, driver: &str, name: &str) -> Who {
        let kind = of(vendor, product, driver, name);
        Who { kind, letters: matches!(kind, Some(Kind::Xbox) | None) || driver == "xpad", xpad: driver == "xpad", ..Default::default() }
    }

    /// A button's code as src/gamepad.rs `button_of` knows it (the kernel's gamepad.rst).
    pub fn code(&self, code: u16) -> u16 {
        match code {
            0x133 if self.letters => 0x134,
            0x134 if self.letters => 0x133,
            // KEY_RECORD: Share on a Series pad, beside View. KEY_HOMEPAGE: the Xbox button over
            // Bluetooth with old firmware.
            0xa7 if self.letters => 0x13a,
            0xac if self.letters => 0x13c,
            0x2c0 if self.xpad => 0x222,
            0x2c1 if self.xpad => 0x223,
            0x2c2 if self.xpad => 0x220,
            0x2c3 if self.xpad => 0x221,
            c => c,
        }
    }

    /// Its directions and triggers now: pressing one makes it the controller in hand.
    pub fn moved(&mut self, any: bool) {
        if any && !self.moving { in_hand(self.kind); }
        self.moving = any;
    }
}

// ------------------------------------------------------------------ the interface

impl App {
    /// The buttons shown, the start screen and the texts already up follow the controller in hand (or
    /// the choice in Settings).
    pub fn pad_kind_sync(&mut self) {
        let choice = self.cfg.lock().unwrap().pad_icons.clone();
        let (shown, family) = (xbox_shown(&choice, hand()), family(&choice, hand()));
        let changed = XBOX.swap(shown, Ordering::Relaxed) != shown;
        let ui = self.ui();
        let pads = ui.global::<crate::Pads>();
        pads.set_xbox(shown);
        if pads.get_family() != family {
            pads.set_family(family);
            // On the start screen it's seen at once whose button is meant.
            if self.boot.active && !self.intro.covering() { self.pad_pulse(); }
        }
        if !changed { return; }
        // Sentences that name a button: the ones showing now (others are made as they open).
        self.refresh_settings();
        self.push_all();
        self.ov_push();
    }

    /// First of all, before anything shows.
    pub fn pad_kind_begin(&mut self) {
        look();
        if forced().is_some() {
            self.pad_hints = true;
            self.ui().st().set_pad_hints(true);
        }
        self.pad_kind_sync();
    }

    /// A controller was just connected: its notification now, not at the next look (src/toast.rs), with
    /// a pulse of light in its colour.
    fn pad_came(&mut self) {
        self.pad_kind_sync();
        self.pad_pulse();
        // 0 is "not looked yet": the first look only learns who was there from the start.
        if self.watch_at > 0.0 {
            self.watch_at = 1.0;
            self.notify_watch();
        }
    }

    /// A ring of light in the family's colour, once: round the start screen's button, or the
    /// notification's picture. Not with Reduce motion.
    fn pad_pulse(&self) {
        if self.cfg.lock().unwrap().reduce_motion { return; }
        self.ui().global::<crate::Pads>().invoke_start_pulse();
        // Its clock stops with it (unless another began meanwhile).
        slint::Timer::single_shot(std::time::Duration::from_millis(1600), || with_app(|app| app.ui().global::<crate::Pads>().invoke_end_pulse()));
    }

    /// Settings → Controllers: whose buttons to show.
    pub fn pad_icons_row(&self, cfg: &crate::config::Config) -> (SId, SettingData) {
        (SId::PadIcons, SettingData {
            kind: 3,
            label: tr::tr!("Button icons").into(),
            value: crate::pc_pads::label(&cfg.pad_icons).into(),
            help: tr::tr!("Automatic shows the buttons of the controller you're using").into(),
            ..Default::default()
        })
    }

    /// ◂ ▸ (or pressed) on it. False: another row.
    pub fn pad_icons_change(&mut self, id: SId, dir: i32) -> bool {
        if id != SId::PadIcons { return false; }
        let next = step(&self.cfg.lock().unwrap().pad_icons, dir);
        self.save_cfg(|c| c.pad_icons = next.into());
        self.pad_kind_sync();
        self.refresh_settings();
        true
    }
}

fn step(now: &str, dir: i32) -> &'static str {
    let all = crate::pc_pads::KINDS;
    let at = all.iter().position(|k| *k == now).unwrap_or(0) as i32;
    all[(at + dir).rem_euclid(all.len() as i32) as usize]
}

/// A connected controller's name for its notification, with its battery when it's the only one there
/// (batteries aren't told apart by controller).
pub fn with_battery(name: &str, pads: usize, batteries: &[crate::battery::Battery]) -> String {
    match batteries { [b] if pads == 1 => format!("{name} · {}%", b.percent), _ => name.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_controller_is_of_its_family() {
        for (vendor, product, driver, name, kind) in [
            (0x054c, 0x0ce6, "playstation", "Sony Interactive Entertainment DualSense Wireless Controller", Kind::PlayStation),
            (0x054c, 0x09cc, "", "Wireless Controller", Kind::PlayStation),
            (0x1532, 0x100b, "hid-generic", "Razer Wolverine V2 Pro for PS5", Kind::PlayStation),
            (0x045e, 0x0b12, "xpad", "Microsoft Xbox Series S|X Controller", Kind::Xbox),
            (0x045e, 0x0b13, "microsoft", "Xbox Wireless Controller", Kind::Xbox),
            (0x045e, 0x028e, "xpadneo", "Xbox Wireless Controller", Kind::Xbox),
            (0x0000, 0x0000, "xone-gip-gamepad", "Some pad", Kind::Xbox),
            (0x046d, 0xc21d, "xpad", "Logitech Gamepad F310", Kind::Xbox),
            (0x28de, 0x1205, "hid-steam", "Steam Deck", Kind::Xbox),
            (0x057e, 0x2009, "nintendo", "Nintendo Switch Pro Controller", Kind::Other),
            (0x2dc8, 0x3106, "xpad", "8BitDo Pro 2 Wired Controller", Kind::Other),
            (0x0079, 0x0006, "hid-generic", "DragonRise Inc. Generic USB Joystick", Kind::Other),
        ] { assert_eq!(of(vendor, product, driver, name), Some(kind), "{name}"); }
    }

    #[test]
    fn steams_virtual_pad_speaks_only_when_it_is_alone() {
        let steam = of(0x28de, 0x11ff, "", "Microsoft X-Box 360 pad 0");
        assert_eq!(steam, None);
        assert_eq!(heard(steam, true), None, "the DualSense behind it says what it is");
        assert_eq!(heard(steam, false), Some(Kind::Xbox));
        assert_eq!(heard(Some(Kind::PlayStation), true), Some(Kind::PlayStation));
    }

    #[test]
    fn the_buttons_follow_the_hand_unless_chosen() {
        assert!(xbox_shown("Automatic", Some(Kind::Xbox)));
        assert!(!xbox_shown("Automatic", Some(Kind::Other)) && !xbox_shown("Automatic", None));
        assert!(xbox_shown("Xbox", Some(Kind::PlayStation)) && !xbox_shown("PlayStation", Some(Kind::Xbox)));
        assert_eq!([family("Automatic", None), family("Xbox", None)], [0, 0], "no controller: today's opening");
        assert_eq!(family("Automatic", Some(Kind::Other)), 0);
        assert_eq!([family("Automatic", Some(Kind::PlayStation)), family("Automatic", Some(Kind::Xbox))], [1, 2]);
        assert_eq!([family("PlayStation", Some(Kind::Xbox)), family("Xbox", Some(Kind::Other))], [1, 2]);
    }

    #[test]
    fn the_choice_goes_round() {
        assert_eq!(step("Automatic", 1), "PlayStation");
        assert_eq!(step("Xbox", 1), "Automatic");
        assert_eq!(step("Automatic", -1), "Xbox");
        assert_eq!(step("nonsense", 1), "PlayStation");
    }

    #[test]
    fn symbols_in_a_sentence_become_letters() {
        assert_eq!(lettered("2 picked · □ deletes them · ○ lets go"), "2 picked · X deletes them · B lets go");
        assert_eq!(lettered("✕ △"), "A Y");
    }

    #[test]
    fn the_battery_shows_only_when_its_owner_is_sure() {
        let b = crate::battery::Battery { percent: 80, plugged: false };
        assert_eq!(with_battery("Pad", 1, &[b]), "Pad · 80%");
        assert_eq!(with_battery("Pad", 2, &[b]), "Pad");
        assert_eq!(with_battery("Pad", 1, &[]), "Pad");
    }

    #[cfg(unix)]
    mod linux {
        use super::super::*;

        #[test]
        fn x_and_y_are_where_the_console_has_square_and_triangle() {
            // xpad: BTN_X (0x133) is the left button; hid-playstation: BTN_NORTH (0x133) is the top one.
            let (xpad, ds) = (Who::new(0x045e, 0x0b12, "xpad", ""), Who::new(0x054c, 0x0ce6, "playstation", ""));
            assert_eq!([xpad.code(0x133), xpad.code(0x134)], [0x134, 0x133]);
            assert_eq!([ds.code(0x133), ds.code(0x134)], [0x133, 0x134]);
            for c in [0x130, 0x131, 0x136, 0x13a, 0x13b, 0x13c] { assert_eq!(xpad.code(c), c, "the others are the same"); }
            assert_eq!(Who::new(0x2dc8, 0x3106, "xpad", "8BitDo").code(0x133), 0x134, "xpad's way whoever made it");
            assert_eq!(Who::new(0x28de, 0x11ff, "", "").code(0x133), 0x134, "Steam's pad does as xpad");
            assert_eq!([xpad.code(0xa7), ds.code(0xa7)], [0x13a, 0xa7], "Share on a Series pad");
        }
    }
}

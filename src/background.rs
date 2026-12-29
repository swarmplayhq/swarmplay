//! SwarmPlay in the background, as Steam's Big Picture: it can start with the computer without a
//! window (`--background`, from ~/.config/autostart), and closing its window (the close button,
//! Alt+F4, Ctrl+W) only hides it while Settings → System → Keep running when closed is on.
//! Downloads, sharing, the catalog, notifications (the desktop's own, while hidden) and the
//! controllers go on; Power → Quit SwarmPlay, Settings → Quit SwarmPlay, Ctrl+Q and the top bar
//! icon's Quit end it for real.
//!
//! While hidden it's silent (src/audio.rs), the controllers aren't grabbed and every button and
//! key is ignored but the PS button, which brings the window up as a console wakes: who's playing
//! when more than one plays here, else Home coming in. A game SwarmPlay started keeps its own
//! PS button (the in-game overlay). A second `swarmplay` (the app grid's icon) asks the running
//! one to show itself (src/ipc.rs `show`) and ends.
//!
//! Hiding on Wayland: winit can't hide a Wayland window, so Slint destroys it on hide() and makes
//! a new one on show() (i-slint-backend-winit, `suspend`). The new window comes without the
//! full-screen state and placement, which `show_window` puts back (display::place_window). GNOME
//! gives focus to a window that maps for the first time unless focus-stealing prevention holds it
//! back (then it can come up behind the window in use, with "SwarmPlay is ready"); winit can't
//! ask for focus on Wayland (its focus_window does nothing there) and Slint makes the new window
//! without an activation token, so where SwarmPlay's GNOME helper is installed it's asked to focus
//! the window too (overlay::focus_main), as the PS button already does over a game. On X11 the
//! window is only unmapped and mapped again, and winit's focus_window raises it.

use crate::app::*;
use crate::audio;
use slint::ComponentHandle;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::time::Duration;
use tr::tr;

/// The autostart entry's file name (the menu entry's, src/update.rs ICON_NAME).
#[cfg(unix)]
const ENTRY: &str = "swarmplay.desktop";

/// ~/.config/autostart (or under XDG_CONFIG_HOME): where the desktop looks for what to start
/// when someone logs in.
#[cfg(unix)]
pub fn autostart_dir() -> PathBuf {
    crate::util::config_base().join("autostart")
}

/// The command the autostart entry runs: this binary, as `--background`.
fn this_binary() -> String {
    std::env::current_exe().ok()
        // A binary replaced by an update reads "…/swarmplay (deleted)": the path itself is the new one.
        .map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| crate::util::APP_NAME.to_string())
}

/// One argument of a desktop entry's Exec line, quoted as the Desktop Entry spec asks when it
/// holds a space or another reserved character; `%` is always doubled (field codes).
#[cfg(unix)]
fn exec_arg(arg: &str) -> String {
    let arg = arg.replace('%', "%%");
    if !arg.chars().any(|c| " \t\n\"'\\><~|&;$*?#()`".contains(c)) {
        return arg;
    }
    let mut quoted = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') { quoted.push('\\'); }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// The autostart entry: the menu entry's name and icon (install.sh), started in the background.
#[cfg(unix)]
pub fn desktop_entry(binary: &str) -> String {
    format!("[Desktop Entry]
Type=Application
Name=SwarmPlay
GenericName=Game Launcher
Comment=Console-style game launcher for Linux
Exec={} --background
Icon={}
Terminal=false
Categories=Game;
StartupWMClass={}
X-GNOME-Autostart-enabled=true
", exec_arg(binary), crate::update::ICON_NAME, crate::update::ICON_NAME)
}

/// Starts with the computer: the entry is there (whoever wrote it: install.sh --autostart too).
#[cfg(unix)]
pub fn autostart_in(dir: &Path) -> bool {
    dir.join(ENTRY).is_file()
}

/// Write the entry into `dir`, or take it away.
#[cfg(unix)]
pub fn set_autostart_in(dir: &Path, on: bool, binary: &str) -> std::io::Result<()> {
    let path = dir.join(ENTRY);
    if on {
        std::fs::create_dir_all(dir)?;
        crate::util::atomic_write(&path, desktop_entry(binary).as_bytes())
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(unix)]
pub fn autostart() -> bool {
    autostart_in(&autostart_dir())
}

#[cfg(unix)]
pub fn set_autostart(on: bool) -> std::io::Result<()> {
    set_autostart_in(&autostart_dir(), on, &this_binary())
}

/// Windows' list of what starts when someone logs in (Task Manager → Startup apps shows it).
#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// SwarmPlay's value in it.
#[cfg(windows)]
const RUN_VALUE: &str = "SwarmPlay";

/// The Run value's command: this binary, quoted (paths have spaces), as `--background`.
#[cfg(windows)]
pub fn run_command(binary: &str) -> String {
    format!("\"{binary}\" --background")
}

#[cfg(windows)]
pub fn autostart() -> bool {
    crate::windesk::reg_get(crate::windesk::HKCU, RUN_KEY, RUN_VALUE).is_some()
}

#[cfg(windows)]
pub fn set_autostart(on: bool) -> std::io::Result<()> {
    use crate::windesk::{reg_delete, reg_set, HKCU};
    if on { reg_set(HKCU, RUN_KEY, RUN_VALUE, &run_command(&this_binary())) } else { reg_delete(HKCU, RUN_KEY, RUN_VALUE) }
}

/// What closing the window does: hide it (keep running), quit, or nothing (SwarmPlayOS, where the
/// launcher is the whole screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Hide,
    Quit,
    Stay,
}

pub fn on_close(on_os: bool, keep_running: bool) -> Close {
    match (on_os, keep_running) {
        (true, _) => Close::Stay,
        (false, true) => Close::Hide,
        (false, false) => Close::Quit,
    }
}

/// What a controller's button does while the window is hidden: bring it up, what it does over a
/// game (the game SwarmPlay started has the PS button, and Share over it), or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hidden {
    Show,
    AsInGame,
    Ignore,
}

pub fn hidden_pad(p: crate::gamepad::Pad, game_running: bool) -> Hidden {
    use crate::gamepad::Pad;
    match p {
        Pad::Ps | Pad::PsHold if !game_running => Hidden::Show,
        Pad::Ps | Pad::PsHold | Pad::Share | Pad::ShareHold | Pad::ShareDouble if game_running => Hidden::AsInGame,
        _ => Hidden::Ignore,
    }
}

/// SwarmPlay's own window is a Wayland one.
pub fn on_wayland() -> bool {
    cfg!(unix) && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
}

impl App {
    /// The window has focus, as far as anything can tell (hidden: never).
    pub fn window_focused(&self) -> bool {
        !self.hidden && crate::display::window_has_focus(&self.ui())
    }

    /// The window's close button or Alt+F4 (Slint asks). True: let the window go (hidden, or
    /// SwarmPlay quitting).
    pub fn close_requested(&mut self) -> bool {
        let keep = self.cfg.lock().unwrap().keep_running;
        match on_close(crate::os::system::on_os(), keep) {
            Close::Hide => { self.hide_window("window closed", false); true }
            // Quits (or, on SwarmPlayOS, says why it stays and keeps the window).
            Close::Quit | Close::Stay => quit("window closed"),
        }
    }

    /// Ctrl+W: closes the window as its close button does.
    pub fn close_window_key(&mut self) {
        let keep = self.cfg.lock().unwrap().keep_running;
        match on_close(crate::os::system::on_os(), keep) {
            Close::Hide => self.hide_window("Ctrl+W pressed", true),
            _ => { quit("Ctrl+W pressed"); }
        }
    }

    /// Into the background: the window goes (`now`: hidden here; else Slint hides it, as the
    /// close button asked), SwarmPlay keeps running quietly.
    pub fn hide_window(&mut self, why: &str, now: bool) {
        if self.hidden { return; }
        crate::log!("window hidden ({why}): SwarmPlay keeps running in the background");
        // Whatever was being typed or played over it stops first.
        if self.search_editing { self.stop_search_edit(); }
        if self.overlay == Overlay::Trailer { self.back(); }
        crate::trailer::close();
        self.enter_background();
        // Once the key that asked has been handled: on Wayland hiding destroys the window, which
        // mustn't happen while it's still delivering that key.
        if now {
            slint::Timer::single_shot(Duration::ZERO, || with_app(|app| if app.hidden { let _ = app.ui().hide(); }));
        }
        if !self.told_hidden {
            self.told_hidden = true;
            // Once a run: closing the window didn't close SwarmPlay, and how to get it back.
            let (title, body) = (tr!("SwarmPlay is still running"), crate::pad_kind::pick(tr!("Downloads and sharing go on. Press the PS button, or open SwarmPlay again, to bring it back."), tr!("Downloads and sharing go on. Press the Xbox button, or open SwarmPlay again, to bring it back.")));
            // Windows: the tray icon's own notification (Windows shows it as a toast).
            #[cfg(windows)]
            crate::tray::notify(&title, &body, None);
            #[cfg(unix)]
            std::thread::spawn(move || {
                let _ = std::process::Command::new("notify-send").args(["-a", "SwarmPlay", "-i", crate::update::ICON_NAME, &title, &body])
                    .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            });
        }
    }

    /// Hidden from now on (a hidden window, or a start in the background): silent, the
    /// controllers left to the desktop, nothing moving on screen.
    pub fn enter_background(&mut self) {
        self.hidden = true;
        audio::set_hidden(true);
        // The overlay can't be open with no game in front; never keep the controllers from the desktop.
        if !self.ov_open { crate::gamepad::GRAB.store(false, std::sync::atomic::Ordering::Relaxed); }
        self.music_update();
        // Animations that tick the UI's clock until they end: nothing is drawn while hidden anyway.
        let ui = self.ui();
        ui.st().set_home_in_on(false);
        if self.intro.on {
            self.intro.on = false;
            ui.st().set_intro_on(false);
        }
        self.tray_push();
    }

    /// Out of the background: the window on its display, full screen, in front. `wake`: as a
    /// console wakes (who's playing, or Home coming in); else as it was (a game's overlay that
    /// couldn't show, `--home`, a notification's Open).
    pub fn show_window(&mut self, wake: bool) {
        let ui = self.ui();
        if !self.hidden {
            // Already up: only to the front.
            crate::display::raise(&ui);
            return self.to_front();
        }
        crate::log!("window shown (out of the background)");
        self.hidden = false;
        audio::set_hidden(false);
        if let Err(e) = ui.show() {
            crate::log!("could not show the window: {e}");
        }
        let (target, windowed) = self.window_place.clone();
        // A new window on Wayland: placed and made full screen again, then asked to the front.
        crate::display::place_window_again(&ui, target.as_ref(), windowed);
        crate::display::raise(&ui);
        // GNOME may keep a window that wasn't asked for by a click behind the one in use: its
        // helper, where installed, brings it forward (see the module's notes).
        slint::Timer::single_shot(Duration::from_millis(400), || {
            std::thread::spawn(|| { crate::overlay::focus_main(); });
        });
        if wake { self.wake_screen(); }
        self.music_update();
        self.tray_push();
    }

    /// SwarmPlay's window in front, over a game too. The desktop is asked first (its helper, KWin,
    /// xdotool); where nothing can ask it (GNOME without the helper), the window is made anew:
    /// a desktop puts a new window in front, but never an old one that asks for it by itself.
    pub fn to_front(&mut self) {
        if self.hidden { return self.show_window(false); }
        self.tucked = false;
        std::thread::spawn(|| {
            if crate::overlay::focus_main() { return; }
            let _ = slint::invoke_from_event_loop(|| with_app(|app| app.window_anew()));
        });
    }

    fn window_anew(&mut self) {
        if self.hidden || self.window_focused() { return; }
        let ui = self.ui();
        if !on_wayland() { return crate::display::raise(&ui); }
        crate::log!("window made anew, to come to the front");
        let _ = ui.hide();
        // The old one gone first: shown in the same turn it would only be the same one still.
        slint::Timer::single_shot(Duration::ZERO, || with_app(|app| {
            if app.hidden { return; }
            let ui = app.ui();
            if let Err(e) = ui.show() { crate::log!("could not show the window: {e}"); }
            let (target, windowed) = app.window_place.clone();
            crate::display::place_window_again(&ui, target.as_ref(), windowed);
        }));
    }

    /// Out of the game's way, where nothing can put the game's window in front: SwarmPlay's is
    /// minimized, and the desktop goes to the one behind it. False: not here.
    pub fn tuck_away(&mut self) -> bool {
        if !on_wayland() || self.hidden { return false; }
        use slint::winit_030::{winit, WinitWindowAccessor};
        let done = self.ui().window().with_winit_window(|w: &winit::window::Window| w.set_minimized(true)).is_some();
        self.tucked = done;
        done
    }

    /// The game ended with SwarmPlay's window out of its way: back, if that's what the settings say.
    pub fn untuck(&mut self) {
        let back = self.cfg.lock().unwrap().return_on_exit;
        if std::mem::take(&mut self.tucked) && back { self.to_front(); }
    }

    /// The console's wake: who's playing when more than one plays here, else Home coming in.
    fn wake_screen(&mut self) {
        if self.in_setup() { return; }
        let many = self.cfg.lock().unwrap().profiles.len() > 1;
        if self.boot.active {
            // Started in the background: the start screen was waiting for "Press the button".
            // The first start's own screen (the catalog coming in) stays as it is.
            if self.boot.first { return; }
            self.boot_press(false);
            if !many { self.boot_choose(self.boot.pick); }
            return;
        }
        for _ in 0..12 {
            if self.overlay == Overlay::None { break; }
            self.back();
        }
        if many {
            self.boot_start(false);
            return self.boot_press(false);
        }
        if self.view != 0 { self.switch_view(0, false); }
        self.set_focus(self.home_zone(), 0);
        self.home_in_begin();
        audio::play(audio::Sound::Profile);
    }

    /// A start with `--background`: no window, no start-up animation or chime; everything else
    /// runs.
    pub fn start_hidden(&mut self) {
        crate::log!("started in the background: the PS button or the top bar icon brings SwarmPlay up");
        self.enter_background();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::Pad;

    #[test]
    #[cfg(unix)]
    fn the_autostart_entry_starts_this_binary_in_the_background() {
        let e = desktop_entry("/home/ana/.local/bin/swarmplay");
        assert!(e.starts_with("[Desktop Entry]\n"));
        assert!(e.contains("\nExec=/home/ana/.local/bin/swarmplay --background\n"));
        assert!(e.contains("\nName=SwarmPlay\n") && e.contains("\nIcon=swarmplay\n"), "the menu entry's name and icon");
        assert!(e.contains("\nX-GNOME-Autostart-enabled=true\n"));
    }

    #[test]
    #[cfg(unix)]
    fn exec_paths_are_quoted_when_the_spec_asks() {
        assert_eq!(exec_arg("/usr/bin/swarmplay"), "/usr/bin/swarmplay");
        assert_eq!(exec_arg("/home/ana/My Games/swarmplay"), "\"/home/ana/My Games/swarmplay\"");
        assert_eq!(exec_arg("/opt/a$b"), "\"/opt/a\\$b\"");
        assert_eq!(exec_arg("/opt/100%"), "/opt/100%%");
    }

    #[test]
    #[cfg(unix)]
    fn starting_with_the_computer_writes_and_removes_the_entry() {
        let dir = std::env::temp_dir().join(format!("swarmplay-autostart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!autostart_in(&dir));
        set_autostart_in(&dir, true, "/usr/bin/swarmplay").unwrap();
        assert!(autostart_in(&dir), "the row follows the file");
        assert!(std::fs::read_to_string(dir.join(ENTRY)).unwrap().contains("Exec=/usr/bin/swarmplay --background"));
        set_autostart_in(&dir, false, "/usr/bin/swarmplay").unwrap();
        assert!(!autostart_in(&dir));
        set_autostart_in(&dir, false, "/usr/bin/swarmplay").expect("already off is fine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn on_windows_the_run_value_starts_this_binary_quoted_in_the_background() {
        assert_eq!(run_command(r"C:\Program Files\SwarmPlay\swarmplay.exe"), r#""C:\Program Files\SwarmPlay\swarmplay.exe" --background"#);
    }

    #[test]
    fn closing_the_window_hides_it_only_while_keep_running_is_on() {
        assert_eq!(on_close(false, true), Close::Hide);
        assert_eq!(on_close(false, false), Close::Quit);
        assert_eq!(on_close(true, true), Close::Stay, "SwarmPlayOS: the launcher is the whole screen");
        assert_eq!(on_close(true, false), Close::Stay);
    }

    #[test]
    fn hidden_only_the_ps_button_brings_it_up() {
        assert_eq!(hidden_pad(Pad::Ps, false), Hidden::Show);
        assert_eq!(hidden_pad(Pad::PsHold, false), Hidden::Show);
        for p in [Pad::Confirm, Pad::Back, Pad::Up, Pad::Options, Pad::Share, Pad::ShareHold, Pad::L1] {
            assert_eq!(hidden_pad(p, false), Hidden::Ignore, "{p:?}");
        }
        // A game SwarmPlay started: its PS button (and Share) work as in the game.
        assert_eq!(hidden_pad(Pad::Ps, true), Hidden::AsInGame);
        assert_eq!(hidden_pad(Pad::Share, true), Hidden::AsInGame);
        assert_eq!(hidden_pad(Pad::Confirm, true), Hidden::Ignore);
    }
}

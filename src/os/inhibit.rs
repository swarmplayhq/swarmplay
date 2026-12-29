//! Keeping the screen on while someone plays and the PC awake while it downloads (Settings → System
//! → Power saving). A controller doesn't count as activity for GNOME, Cinnamon or KDE, so the screen
//! can turn off in the middle of a game.
//!
//! `want` says what should hold now (src/os/power_ui.rs, every second); a thread of its own asks the
//! desktop for it, and holds it until it's no longer wanted. On Linux each request lives on a D-Bus
//! connection or an open file that only SwarmPlay has: closed or crashed, it's gone with it, so
//! nothing left behind can keep the PC awake.
//!
//! - the screen: org.freedesktop.ScreenSaver (GNOME, KDE, Cinnamon, XFCE), else the session
//!   manager's own (GNOME's name, Cinnamon's too), and logind's "idle"
//! - the PC: the session manager's "no suspend" (what GNOME and Cinnamon look at before sleeping by
//!   themselves), org.freedesktop.PowerManagement (KDE, XFCE), and logind's "sleep:idle". The screen
//!   may still turn off, and someone choosing Suspend (or SwarmPlay's rest mode) still gets it.
//! - Windows: SetThreadExecutionState, which belongs to the thread that called it

use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;

/// What should hold now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Want {
    /// The screen stays on (a game is running).
    pub screen: bool,
    /// The PC doesn't sleep by itself (downloading, installing).
    pub awake: bool,
}

static KEEPER: Mutex<(Want, Option<Sender<Want>>)> = Mutex::new((Want { screen: false, awake: false }, None));

/// Hold this from now on, and let go of the rest. Cheap when nothing changed; the thread starts the
/// first time something is wanted.
pub fn want(want: Want) {
    let mut keeper = KEEPER.lock().unwrap_or_else(|e| e.into_inner());
    if keeper.0 == want { return; }
    keeper.0 = want;
    let tx = keeper.1.get_or_insert_with(|| {
        let (tx, rx) = channel::<Want>();
        let _ = std::thread::Builder::new().name("keep-awake".into()).spawn(move || {
            let mut held = held::Held::default();
            for mut want in rx.iter() {
                // Only the latest counts, should several be waiting.
                while let Ok(newer) = rx.try_recv() { want = newer; }
                held.set(want);
            }
        });
        tx
    });
    let _ = tx.send(want);
}

#[cfg(unix)]
mod held {
    use super::Want;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::time::Duration;
    use zbus::blocking::{connection::Builder, Connection};

    const APP: &str = "SwarmPlay";
    /// The session manager's flags: 4 no suspend, 8 the session isn't idle.
    const NO_SUSPEND: u32 = 4;
    const NOT_IDLE: u32 = 8;

    /// What's held: dropping it lets go (the desktop watches the connection, logind the file).
    #[derive(Default)]
    pub struct Held {
        now: Want,
        screen: Vec<Hold>,
        awake: Vec<Hold>,
    }

    #[allow(dead_code)] // Held for what closing them does.
    enum Hold {
        Session(Connection),
        Logind(OwnedFd),
    }

    impl Held {
        pub fn set(&mut self, want: Want) {
            if want.screen != self.now.screen {
                self.screen.clear();
                if want.screen {
                    let why = "Playing a game";
                    self.screen.extend(session("screen", |c| screensaver(c, why).or_else(|_| session_manager(c, why, NOT_IDLE))));
                    self.screen.extend(logind("idle", why));
                }
                crate::log!("keep awake: the screen {}", said(want.screen, self.screen.len()));
            }
            if want.awake != self.now.awake {
                self.awake.clear();
                if want.awake {
                    let why = "Downloading or installing a game";
                    self.awake.extend(session("PC", |c| session_manager(c, why, NO_SUSPEND).or_else(|_| power_management(c, why))));
                    self.awake.extend(logind("sleep:idle", why));
                }
                crate::log!("keep awake: the PC {}", said(want.awake, self.awake.len()));
            }
            self.now = want;
        }
    }

    fn said(on: bool, holds: usize) -> &'static str {
        match (on, holds) { (false, _) => "is free to rest", (_, 0) => "can't be held: nothing here takes the request", _ => "is held" }
    }

    /// Ask the desktop on a connection of its own, held for as long as the request.
    fn session(what: &str, ask: impl FnOnce(&Connection) -> zbus::Result<()>) -> Option<Hold> {
        let made = Builder::session().and_then(|b| b.method_timeout(Duration::from_secs(5)).build()).and_then(|c| ask(&c).map(|_| c));
        match made {
            Ok(c) => Some(Hold::Session(c)),
            Err(e) => { crate::log!("keep awake: the desktop doesn't take it for the {what}: {e}"); None }
        }
    }

    fn screensaver(c: &Connection, why: &str) -> zbus::Result<()> {
        const NAME: &str = "org.freedesktop.ScreenSaver";
        c.call_method(Some(NAME), "/org/freedesktop/ScreenSaver", Some(NAME), "Inhibit", &(APP, why)).map(|_| ())
    }

    fn session_manager(c: &Connection, why: &str, flags: u32) -> zbus::Result<()> {
        const NAME: &str = "org.gnome.SessionManager";
        c.call_method(Some(NAME), "/org/gnome/SessionManager", Some(NAME), "Inhibit", &(APP, 0u32, why, flags)).map(|_| ())
    }

    fn power_management(c: &Connection, why: &str) -> zbus::Result<()> {
        c.call_method(Some("org.freedesktop.PowerManagement"), "/org/freedesktop/PowerManagement/Inhibit",
            Some("org.freedesktop.PowerManagement.Inhibit"), "Inhibit", &(APP, why)).map(|_| ())
    }

    /// logind's inhibitor: an open file, let go when it closes. "block-weak" (systemd 257) doesn't
    /// stand in the way of whoever is at the PC choosing Suspend, as "block" didn't before it.
    fn logind(what: &str, why: &str) -> Option<Hold> {
        let ask = || -> zbus::Result<OwnedFd> {
            let c = Builder::system()?.method_timeout(Duration::from_secs(5)).build()?;
            let mut asked = Err(zbus::Error::Failure("not asked".into()));
            for mode in ["block-weak", "block"] {
                asked = c.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"),
                    "Inhibit", &(what, APP, why, mode)).and_then(|r| Ok(r.body().deserialize::<zbus::zvariant::OwnedFd>()?));
                if asked.is_ok() { break; }
            }
            let fd: OwnedFd = asked?.into();
            // zbus hands it over open to children too: a game started meanwhile would go on holding it.
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
            Ok(fd)
        };
        match ask() {
            Ok(fd) => Some(Hold::Logind(fd)),
            Err(e) => { crate::log!("keep awake: logind doesn't take {what}: {e}"); None }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// On a real desktop (`cargo test -- --ignored held_and_let_go`): held, seen in the lists the
        /// desktop and logind keep, and gone the moment it's let go. Nothing is changed on the PC.
        #[test]
        #[ignore = "needs a desktop session"]
        fn the_screen_and_the_pc_are_held_and_let_go() {
            let list = || std::process::Command::new("systemd-inhibit").args(["--list", "--no-pager", "--no-legend"]).output()
                .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.starts_with(APP)).map(str::to_string).collect::<Vec<_>>()).unwrap();
            let idle = |flags: u32| Connection::session().unwrap().call_method(Some("org.gnome.SessionManager"), "/org/gnome/SessionManager",
                Some("org.gnome.SessionManager"), "IsInhibited", &(flags,)).unwrap().body().deserialize::<bool>().unwrap();
            println!("before: {:#?}\nnot idle: {} · no suspend: {}", list(), idle(NOT_IDLE), idle(NO_SUSPEND));
            let mut held = Held::default();
            held.set(Want { screen: true, awake: true });
            println!("held: {:#?}\nnot idle: {} · no suspend: {}", list(), idle(NOT_IDLE), idle(NO_SUSPEND));
            assert_eq!(list().len(), 2);
            assert!(idle(NOT_IDLE) && idle(NO_SUSPEND));
            for hold in held.screen.iter().chain(&held.awake) {
                if let Hold::Logind(fd) = hold { assert_ne!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC, 0, "not a child's too"); }
            }
            held.set(Want { screen: false, awake: true });
            std::thread::sleep(Duration::from_millis(300));
            println!("the screen let go: {:#?}\nnot idle: {} · no suspend: {}", list(), idle(NOT_IDLE), idle(NO_SUSPEND));
            assert_eq!(list().len(), 1, "each goes by itself");
            held.set(Want::default());
            std::thread::sleep(Duration::from_millis(300));
            println!("let go: {:#?}\nnot idle: {} · no suspend: {}", list(), idle(NOT_IDLE), idle(NO_SUSPEND));
            assert!(list().is_empty());
        }
    }
}

#[cfg(windows)]
mod held {
    use super::Want;
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};

    /// Windows keeps it for the thread that asked, until it asks for less or ends.
    #[derive(Default)]
    pub struct Held;

    impl Held {
        pub fn set(&mut self, want: Want) {
            let mut state = ES_CONTINUOUS;
            if want.screen { state |= ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED; }
            if want.awake { state |= ES_SYSTEM_REQUIRED; }
            if unsafe { SetThreadExecutionState(state) } == 0 { crate::log!("keep awake: Windows didn't take it"); }
        }
    }
}

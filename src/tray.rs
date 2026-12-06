//! SwarmPlay's icon in the desktop's top bar, as Steam's: a StatusNotifierItem on the session bus
//! (KDE's tray; GNOME's "AppIndicator and KStatusNotifierItem Support" extension, which Bazzite
//! ships, shows them too), through the `ksni` crate on the zbus Slint already brings. A click
//! brings the window up as the PS button does (src/background.rs); its menu opens SwarmPlay, says
//! how the downloads go and quits SwarmPlay for real.
//!
//! Not on SwarmPlayOS (no desktop bar there). Without a bus, or without anything showing such
//! icons, there's no icon: said once in the log, and it appears by itself if the extension is
//! turned on later.
//!
//! The icon is drawn here, white dots in the shape of SwarmPlay's logo (assets/swarmplay.svg) on
//! nothing, as the bar's own symbolic icons are, at the sizes bars ask for.
//!
//! Windows has no session bus: no icon there yet (docs/WINDOWS.md, phase 4).
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use crate::app::*;
#[cfg(unix)]
use ksni::blocking::TrayMethods;
use std::sync::atomic::{AtomicBool, Ordering};
use tr::tr;

/// What a line of the menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Quit,
}

/// A line of the menu: its words, whether it can be chosen, and what it does.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub enabled: bool,
    pub action: Option<Action>,
}

/// The menu: Open SwarmPlay; how the downloads go, when some are going (only to read); Quit.
pub fn menu_items(downloads: &str) -> Vec<Item> {
    let mut items = vec![Item { label: tr!("Open SwarmPlay"), enabled: true, action: Some(Action::Open) }];
    if !downloads.is_empty() {
        items.push(Item { label: downloads.to_string(), enabled: false, action: None });
    }
    items.push(Item { label: tr!("Quit SwarmPlay"), enabled: true, action: Some(Action::Quit) });
    items
}

/// "2 downloads · 45%": the downloads going on and how far along they are together; empty when
/// none is going. `jobs`: each one's (going, bytes done, bytes in all).
pub fn downloads_line(jobs: &[(bool, u64, u64)]) -> String {
    let going: Vec<_> = jobs.iter().filter(|j| j.0).collect();
    if going.is_empty() { return String::new(); }
    let n = going.len();
    let (done, total) = going.iter().fold((0u64, 0u64), |(d, t), j| (d + j.1.min(j.2), t + j.2));
    let count = tr!("{n} download" | "{n} downloads" % n);
    if total == 0 { return count; }
    let pct = (done as f64 / total as f64 * 100.0).floor() as u64;
    format!("{count} · {pct}%")
}

/// The icon at `size`×`size`: ARGB32, the bytes in network order (alpha first), as the
/// StatusNotifierItem spec wants. The logo's ten dots (a play sign made of a swarm), white.
pub fn icon_pixels(size: u32) -> Vec<u8> {
    // The logo's dots in its own 256-unit square, and a square around them.
    const DOTS: [(f32, f32); 10] = [(98.0, 86.0), (98.0, 114.0), (98.0, 142.0), (98.0, 170.0), (126.0, 100.0),
        (126.0, 128.0), (126.0, 156.0), (154.0, 114.0), (154.0, 142.0), (182.0, 128.0)];
    const R: f32 = 10.0;
    let (cx, cy, side) = (140.0, 128.0, 124.0);
    let scale = side / size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Four samples a pixel, for soft edges.
            let mut cover = 0.0f32;
            for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let (px, py) = (cx - side / 2.0 + (x as f32 + sx) * scale, cy - side / 2.0 + (y as f32 + sy) * scale);
                if DOTS.iter().any(|(dx, dy)| (px - dx).powi(2) + (py - dy).powi(2) <= R * R) { cover += 0.25; }
            }
            out.extend_from_slice(&[(cover * 255.0).round() as u8, 255, 255, 255]);
        }
    }
    out
}

/// What the bus sees.
pub struct SwarmTray {
    /// The downloads' line (empty: none going).
    pub downloads: String,
    /// "No icon here" was logged.
    told: AtomicBool,
}

impl SwarmTray {
    fn new(downloads: String) -> Self {
        SwarmTray { downloads, told: AtomicBool::new(false) }
    }
}

fn run(action: Action) {
    let _ = slint::invoke_from_event_loop(move || with_app(move |app| match action {
        Action::Open => app.show_window(true),
        Action::Quit => { quit("top bar icon → Quit SwarmPlay"); }
    }));
}

#[cfg(unix)]
impl ksni::Tray for SwarmTray {
    fn id(&self) -> String {
        crate::util::APP_NAME.into()
    }

    fn title(&self) -> String {
        "SwarmPlay".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [16, 22, 24, 32, 48, 64].into_iter().map(|s| ksni::Icon { width: s as i32, height: s as i32, data: icon_pixels(s) }).collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "SwarmPlay".into(), description: self.downloads.clone(), ..Default::default() }
    }

    /// A click: SwarmPlay comes up, as the PS button brings it.
    fn activate(&mut self, _x: i32, _y: i32) {
        run(Action::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        menu_items(&self.downloads).into_iter().map(|item| {
            let action = item.action;
            StandardItem {
                label: item.label,
                enabled: item.enabled,
                activate: Box::new(move |_: &mut Self| if let Some(a) = action { run(a) }),
                ..Default::default()
            }.into()
        }).collect()
    }

    /// Nothing shows such icons (the extension off, or none installed): said once; the icon stays
    /// ready for when something does.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        if !self.told.swap(true, Ordering::Relaxed) {
            crate::log!("top bar icon: nothing on this desktop shows it ({reason:?}); it appears if that's turned on");
        }
        true
    }

    fn watcher_online(&self) {
        crate::log!("top bar icon: shown");
    }
}

#[cfg(unix)]
pub type Handle = ksni::blocking::Handle<SwarmTray>;

/// No icon on Windows yet: a handle that's never made.
#[cfg(not(unix))]
pub struct Handle;

#[cfg(not(unix))]
impl Handle {
    pub fn update(&self, _change: impl FnOnce(&mut SwarmTray)) {}
    pub fn shutdown(&self) {}
}

#[cfg(not(unix))]
pub fn start(_downloads: String) {}

/// Put the icon up, on a thread of its own (connecting to the bus can take a moment); the handle
/// comes back to the app. Fails quietly: one line in the log.
#[cfg(unix)]
pub fn start(downloads: String) {
    std::thread::Builder::new().name("tray".into()).spawn(move || {
        let tray = SwarmTray::new(downloads);
        match tray.assume_sni_available(true).spawn() {
            Ok(handle) => {
                let _ = slint::invoke_from_event_loop(move || with_app(move |app| {
                    app.tray = Some(handle);
                    // Whatever changed while it was coming up.
                    app.tray_key.clear();
                    app.tray_push();
                }));
            }
            Err(e) => crate::log!("top bar icon: none ({e})"),
        }
    }).ok();
}

impl App {
    /// The downloads' line for the icon's menu, as they go now.
    pub fn tray_line(&self) -> String {
        let jobs: Vec<(bool, u64, u64)> = self.downloads.snapshot().iter().map(|j| (j.state.active(), j.done, j.total)).collect();
        downloads_line(&jobs)
    }

    /// The icon's menu as things are now (the downloads, the language): sent only when it changed.
    pub fn tray_push(&mut self) {
        if self.tray.is_none() { return; }
        let line = self.tray_line();
        // The language is part of it: a switch rebuilds the menu's words too.
        let key = format!("{}|{}", crate::i18n::current().code(), line);
        if key == self.tray_key { return; }
        self.tray_key = key;
        if let Some(h) = &self.tray {
            h.update(move |t| t.downloads = line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_opens_shows_downloads_only_when_going_and_quits() {
        let idle = menu_items("");
        assert_eq!(idle.iter().map(|i| i.action).collect::<Vec<_>>(), [Some(Action::Open), Some(Action::Quit)]);
        assert!(idle.iter().all(|i| i.enabled));
        let busy = menu_items("2 downloads · 45%");
        assert_eq!(busy.len(), 3);
        assert_eq!(busy[1], Item { label: "2 downloads · 45%".into(), enabled: false, action: None }, "only to read");
        assert_eq!(busy[2].action, Some(Action::Quit), "Quit last");
    }

    #[test]
    fn the_downloads_line_counts_the_ones_going_and_their_progress_together() {
        assert_eq!(downloads_line(&[]), "");
        assert_eq!(downloads_line(&[(false, 5, 10)]), "", "paused or done ones aren't going");
        assert_eq!(downloads_line(&[(true, 45, 100)]), "1 download · 45%");
        assert_eq!(downloads_line(&[(true, 50, 100), (true, 40, 100), (false, 0, 900)]), "2 downloads · 45%");
        assert_eq!(downloads_line(&[(true, 0, 0)]), "1 download", "size not known yet");
        assert_eq!(downloads_line(&[(true, 999, 1000)]), "1 download · 99%", "never 100% before it's done");
    }

    #[test]
    fn the_icon_is_white_dots_on_nothing_at_each_size() {
        for size in [16u32, 22, 32, 64] {
            let px = icon_pixels(size);
            assert_eq!(px.len(), (size * size * 4) as usize);
            let alpha: Vec<u8> = px.chunks(4).map(|p| p[0]).collect();
            assert!(px.chunks(4).all(|p| p[1..] == [255, 255, 255]), "white");
            assert_eq!(alpha[0], 0, "the corner is clear");
            assert!(alpha.iter().any(|a| *a == 255), "some dots are solid");
            let covered = alpha.iter().filter(|a| **a > 0).count() as f32 / alpha.len() as f32;
            assert!(covered > 0.1 && covered < 0.6, "{size}px: {covered}");
        }
    }

    /// On the real session bus, with something showing such icons (GNOME's extension, KDE):
    /// `cargo test -- --ignored the_icon_registers`. The icon shows for a moment.
    #[test]
    #[ignore]
    #[cfg(unix)]
    fn the_icon_registers_with_the_watcher() {
        let handle = SwarmTray::new("1 download · 10%".into()).spawn().expect("a StatusNotifierWatcher on the session bus");
        std::thread::sleep(std::time::Duration::from_millis(800));
        let out = std::process::Command::new("dbus-send").args(["--session", "--print-reply", "--dest=org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher", "org.freedesktop.DBus.Properties.Get", "string:org.kde.StatusNotifierWatcher", "string:RegisteredStatusNotifierItems"])
            .output().expect("dbus-send");
        handle.shutdown().wait();
        let listed = String::from_utf8_lossy(&out.stdout);
        assert!(listed.contains(&format!("org.kde.StatusNotifierItem-{}-", std::process::id())), "registered: {listed}");
    }
}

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
//! On Windows it's an icon in the notification area (Shell_NotifyIcon), the program's own coloured
//! icon as Windows' tray icons are, with the same click and menu; it also carries SwarmPlay's
//! desktop notifications there (`notify`), which Windows shows as toasts.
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

#[cfg(windows)]
pub use win::{notify, start, Handle};

#[cfg(windows)]
mod win {
    use super::{menu_items, run, SwarmTray};
    use crate::windesk::wide;
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// The icon's window (0: not up), and what the menu says about the downloads.
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    static DOWNLOADS: Mutex<String> = Mutex::new(String::new());
    /// What a click on the last notification does.
    static ON_CLICK: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);
    /// Explorer's "the taskbar is back" (it restarted): the icon is put up again.
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

    const CALLBACK: u32 = WM_APP + 1;
    const REFRESH: u32 = WM_APP + 2;
    const CLOSE: u32 = WM_APP + 3;
    const ID: u32 = 1;
    /// Enter on the icon (NIN_SELECT | NINF_KEY; windows-sys has no name for it).
    const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

    /// The icon in the notification area, as ksni's handle is on Linux.
    pub struct Handle(isize);

    impl Handle {
        pub fn update(&self, change: impl FnOnce(&mut SwarmTray)) {
            let mut tray = SwarmTray::new(DOWNLOADS.lock().map(|d| d.clone()).unwrap_or_default());
            change(&mut tray);
            if let Ok(mut d) = DOWNLOADS.lock() { *d = tray.downloads; }
            unsafe { PostMessageW(self.0 as HWND, REFRESH, 0, 0) };
        }

        pub fn shutdown(&self) {
            // Take the icon down now: the program may exit before the tray thread reads CLOSE,
            // and an icon nobody deleted stays in the taskbar until the mouse passes over it.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data(self.0 as HWND));
                PostMessageW(self.0 as HWND, CLOSE, 0, 0);
            }
        }
    }

    /// Copy `text` into a fixed field, cut to fit, always ending in a 0.
    fn fill<const N: usize>(field: &mut [u16; N], text: &str) {
        let units: Vec<u16> = text.encode_utf16().take(N - 1).collect();
        field[..units.len()].copy_from_slice(&units);
        field[units.len()] = 0;
    }

    fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = ID;
        d
    }

    /// Icons already loaded, by size: each size is loaded once and kept for the program's life
    /// (not LR_SHARED, which is meant for standard sizes only).
    static ICONS: Mutex<Vec<(i32, isize)>> = Mutex::new(Vec::new());

    /// SwarmPlay's icon from the program's resources (build.rs: icon 1), at `size` pixels.
    fn icon(size: i32) -> HICON {
        let mut icons = ICONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(_, h)) = icons.iter().find(|(s, _)| *s == size) { return h as HICON; }
        let h = unsafe { LoadImageW(GetModuleHandleW(std::ptr::null()), 1 as _, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) };
        if !h.is_null() { icons.push((size, h as isize)); }
        h as HICON
    }

    fn tip() -> String {
        let downloads = DOWNLOADS.lock().map(|d| d.clone()).unwrap_or_default();
        if downloads.is_empty() { "SwarmPlay".into() } else { format!("SwarmPlay\n{downloads}") }
    }

    fn add(hwnd: HWND) -> bool {
        let mut d = data(hwnd);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = icon(unsafe { GetSystemMetrics(SM_CXSMICON) });
        fill(&mut d.szTip, &tip());
        if unsafe { Shell_NotifyIconW(NIM_ADD, &d) } == 0 { return false; }
        // Version 4: a click comes as NIN_SELECT, the menu as WM_CONTEXTMENU.
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe { Shell_NotifyIconW(NIM_SETVERSION, &d) };
        true
    }

    fn menu(hwnd: HWND) {
        let items = menu_items(&DOWNLOADS.lock().map(|d| d.clone()).unwrap_or_default());
        unsafe {
            let menu = CreatePopupMenu();
            for (i, item) in items.iter().enumerate() {
                let flags = MF_STRING | if item.enabled { MF_ENABLED } else { MF_GRAYED };
                AppendMenuW(menu, flags, i + 1, wide(&item.label).as_ptr());
            }
            // Without this the menu stays open when clicking elsewhere (Windows' own advice).
            SetForegroundWindow(hwnd);
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, at.x, at.y, 0, hwnd, std::ptr::null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            if let Some(action) = (chosen as usize).checked_sub(1).and_then(|i| items.get(i)).and_then(|i| i.action) {
                run(action);
            }
        }
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            CALLBACK => match (lparam & 0xffff) as u32 {
                NIN_SELECT | NIN_KEYSELECT => run(super::Action::Open),
                WM_CONTEXTMENU => menu(hwnd),
                NIN_BALLOONUSERCLICK => if let Some(click) = ON_CLICK.lock().ok().and_then(|mut c| c.take()) { click() },
                _ => {}
            },
            REFRESH => {
                let mut d = data(hwnd);
                d.uFlags = NIF_TIP | NIF_SHOWTIP;
                fill(&mut d.szTip, &tip());
                Shell_NotifyIconW(NIM_MODIFY, &d);
            }
            CLOSE => {
                Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
                WINDOW.store(0, Ordering::Relaxed);
                DestroyWindow(hwnd);
            }
            WM_DESTROY => PostQuitMessage(0),
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => { add(hwnd); }
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        0
    }

    /// Put the icon up on a thread of its own, which runs the icon window's messages.
    pub fn start(downloads: String) {
        if let Ok(mut d) = DOWNLOADS.lock() { *d = downloads; }
        std::thread::Builder::new().name("tray".into()).spawn(|| unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("SwarmPlayTray");
            let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&wc);
            TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
            // A top-level window that's never shown (a message-only one wouldn't hear TaskbarCreated).
            let hwnd = CreateWindowExW(0, class.as_ptr(), wide("SwarmPlay").as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0,
                std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
            if hwnd.is_null() { return crate::log!("tray icon: none (no window: {})", std::io::Error::last_os_error()); }
            if !add(hwnd) { crate::log!("tray icon: Windows didn't take it; it comes back when the taskbar does"); }
            WINDOW.store(hwnd as isize, Ordering::Relaxed);
            let handle = Handle(hwnd as isize);
            let _ = slint::invoke_from_event_loop(move || crate::app::with_app(move |app| {
                app.tray = Some(handle);
                app.tray_key.clear();
                app.tray_push();
            }));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }).ok();
    }

    /// A desktop notification from the tray icon (Windows shows it as a toast); `on_click` runs if
    /// it's clicked. Without the icon up, only the log has it.
    pub fn notify(title: &str, body: &str, on_click: Option<Box<dyn FnOnce() + Send>>) {
        let hwnd = WINDOW.load(Ordering::Relaxed);
        if hwnd == 0 { return crate::log!("notification (no tray icon to show it): {title}: {body}"); }
        if let Ok(mut c) = ON_CLICK.lock() { *c = on_click; }
        let mut d = data(hwnd as HWND);
        d.uFlags = NIF_INFO;
        fill(&mut d.szInfoTitle, title);
        fill(&mut d.szInfo, body);
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        d.hBalloonIcon = icon(unsafe { GetSystemMetrics(SM_CXICON) } * 2);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::windesk::from_wide;

        #[test]
        fn fixed_fields_are_cut_to_fit_and_end_in_a_zero() {
            let mut f = [7u16; 8];
            fill(&mut f, "SwarmPlay is long");
            assert_eq!(from_wide(&f), "SwarmPl", "seven letters and the 0");
            fill(&mut f, "ok");
            assert_eq!(from_wide(&f), "ok");
        }
    }
}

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

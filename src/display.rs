//! Monitors, window placement, focus, and external video playback.

use slint::winit_030::{winit, WinitWindowAccessor};
use slint::ComponentHandle;
#[cfg(unix)]
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct Monitor {
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub x: i32,
    pub y: i32,
    pub primary: bool,
}

/// Windows: every display (EnumDisplayMonitors), named as winit names them ("\\.\DISPLAY1"), so
/// the chosen one is found again when the window is placed.
#[cfg(windows)]
pub fn monitors() -> Vec<Monitor> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> windows_sys::core::BOOL {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut _) != 0 {
            let r = info.monitorInfo.rcMonitor;
            (*(list as *mut Vec<Monitor>)).push(Monitor {
                name: crate::windesk::from_wide(&info.szDevice),
                w: (r.right - r.left).max(0) as u32,
                h: (r.bottom - r.top).max(0) as u32,
                x: r.left,
                y: r.top,
                primary: info.monitorInfo.dwFlags & 1 != 0,
            });
        }
        1
    }
    // Real pixels, not ones scaled for a high-DPI display: winit asks the same once its window
    // is made, but this runs before that.
    unsafe {
        use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut list: Vec<Monitor> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut list as *mut Vec<Monitor> as LPARAM) };
    list
}

/// A display's name for people: Windows' "\\.\DISPLAY1" without the device prefix.
pub fn monitor_label(name: &str) -> &str {
    name.trim_start_matches(r"\\.\")
}

/// Connected displays from `xrandr --listmonitors` (X11). Empty on failure.
#[cfg(unix)]
pub fn monitors() -> Vec<Monitor> {
    let Ok(out) = Command::new("xrandr").arg("--listmonitors").stderr(Stdio::null()).output() else { return Vec::new() };
    let re = regex::Regex::new(r"^\s*\d+:\s*\+?(\*?)(\S+)\s+(\d+)/\d+x(\d+)/\d+([+-]\d+)([+-]\d+)").unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let c = re.captures(l)?;
            Some(Monitor {
                primary: !c[1].is_empty(),
                name: c[2].trim_start_matches(['+', '*']).to_string(),
                w: c[3].parse().ok()?,
                h: c[4].parse().ok()?,
                x: c[5].parse().ok()?,
                y: c[6].parse().ok()?,
            })
        })
        .collect()
}

pub fn pick(mons: &[Monitor], pref: &str) -> Option<Monitor> {
    mons.iter()
        .find(|m| !pref.is_empty() && m.name == pref)
        .or_else(|| mons.iter().find(|m| m.primary))
        .or_else(|| mons.first())
        .cloned()
}

/// Put the window on one monitor (never spanning two) and make it borderless fullscreen.
/// The native window only exists once the event loop runs, so this retries until the window
/// is there and the window manager has actually made it fullscreen.
pub fn place_window(ui: &crate::AppWindow, target: Option<&Monitor>, windowed: bool) {
    fn attempt(weak: slint::Weak<crate::AppWindow>, target: Option<Monitor>, windowed: bool, tries: u32) {
        let Some(ui) = weak.upgrade() else { return };
        let done = place_now(&ui, target.as_ref(), windowed);
        if !done && tries > 0 {
            slint::Timer::single_shot(std::time::Duration::from_millis(120), move || attempt(weak, target, windowed, tries - 1));
        }
    }
    attempt(ui.as_weak(), target.cloned(), windowed, 25);
}

/// The same for a window shown again: on X11 the window manager drops the full-screen state of a
/// window it unmapped while winit still remembers it as full screen, so once the window is mapped
/// again (a moment later: asked before that, the window manager ignores it) it's cleared and asked
/// for again. On Wayland the window is a new one, never full screen yet.
pub fn place_window_again(ui: &crate::AppWindow, target: Option<&Monitor>, windowed: bool) {
    let (weak, target) = (ui.as_weak(), target.cloned());
    slint::Timer::single_shot(std::time::Duration::from_millis(150), move || {
        let Some(ui) = weak.upgrade() else { return };
        if !windowed {
            ui.window().with_winit_window(|w: &winit::window::Window| w.set_fullscreen(None));
        }
        place_window(&ui, target.as_ref(), windowed);
    });
}

/// Returns true once the window exists and is in the requested state.
fn place_now(ui: &crate::AppWindow, target: Option<&Monitor>, windowed: bool) -> bool {
    let name = target.map(|m| m.name.clone());
    let geom = target.map(|m| (m.x, m.y, m.w, m.h));
    ui.window().with_winit_window(move |w: &winit::window::Window| {
        if !windowed && w.fullscreen().is_some() {
            return true;
        }
        let handle = name.as_ref().and_then(|n| w.available_monitors().find(|m| m.name().as_deref() == Some(n.as_str())));
        if windowed {
            if let Some((x, y, mw, mh)) = geom {
                let (ww, wh) = (1600.min(mw - 80), 900.min(mh - 80));
                let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(ww, wh));
                w.set_outer_position(winit::dpi::PhysicalPosition::new(x + (mw - ww) as i32 / 2, y + (mh - wh) as i32 / 2));
            }
        } else {
            if let Some((x, y, mw, mh)) = geom {
                w.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                // Fill the monitor even if the window manager ignores the fullscreen hint.
                let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(mw, mh));
            }
            w.set_fullscreen(Some(winit::window::Fullscreen::Borderless(handle.or_else(|| w.current_monitor()))));
        }
        w.focus_window();
        windowed
    })
    .unwrap_or(false)
}

/// Ask for the window to come to the front, once it exists (a window shown again on Wayland is a
/// new one, made a moment later). On X11 winit raises and focuses it; on Wayland winit can't
/// (see src/background.rs for what's done there instead).
pub fn raise(ui: &crate::AppWindow) {
    fn attempt(weak: slint::Weak<crate::AppWindow>, tries: u32) {
        let Some(ui) = weak.upgrade() else { return };
        let done = ui.window().with_winit_window(|w: &winit::window::Window| w.focus_window()).is_some();
        if !done && tries > 0 {
            slint::Timer::single_shot(std::time::Duration::from_millis(120), move || attempt(weak, tries - 1));
        }
    }
    attempt(ui.as_weak(), 25);
}

pub fn window_has_focus(ui: &crate::AppWindow) -> bool {
    ui.window().with_winit_window(|w: &winit::window::Window| w.has_focus()).unwrap_or(true)
}



//! The PC's battery, for laptops: the top bar shows how much is left (next to the clock), amber
//! at 20% and red at 10%, so a game doesn't just stop when it runs out. On SwarmPlayOS the launcher
//! is the whole screen, so this is the only place it shows; elsewhere too, it's handy in full
//! screen. PCs without a battery show nothing.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// 0–100.
    pub percent: u8,
    /// Plugged in (charging, or full on the charger).
    pub plugged: bool,
}

/// The PC's own batteries (not a controller's or a mouse's, which report `scope=Device`), as one:
/// laptops with two add up.
#[cfg(unix)]
pub fn read() -> Option<Battery> {
    read_from(Path::new("/sys/class/power_supply"))
}

/// Windows: what the taskbar's battery shows (GetSystemPowerStatus). A desktop says it has none.
#[cfg(windows)]
pub fn read() -> Option<Battery> {
    let mut s: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { windows_sys::Win32::System::Power::GetSystemPowerStatus(&mut s) } == 0 { return None; }
    from_status(s.ACLineStatus, s.BatteryFlag, s.BatteryLifePercent)
}

/// SYSTEM_POWER_STATUS's fields: 128 in the flags is "no system battery", 255 "unknown".
#[cfg_attr(not(windows), allow(dead_code))]
fn from_status(ac_line: u8, flags: u8, percent: u8) -> Option<Battery> {
    if flags == 255 || flags & 128 != 0 || percent > 100 { return None; }
    Some(Battery { percent, plugged: ac_line == 1 || flags & 8 != 0 })
}

#[cfg_attr(not(unix), allow(dead_code))]
fn read_from(root: &Path) -> Option<Battery> {
    let read = |dir: &Path, file: &str| std::fs::read_to_string(dir.join(file)).ok().map(|s| s.trim().to_string());
    let (mut now, mut full, mut percents) = (0u64, 0u64, Vec::new());
    let mut plugged = false;
    let mut found = false;
    let mut entries: Vec<_> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
    entries.sort();
    for dir in entries {
        match read(&dir, "type").as_deref() {
            Some("Mains") | Some("USB") if read(&dir, "online").as_deref() == Some("1") => plugged = true,
            Some("Battery") if read(&dir, "scope").as_deref() != Some("Device") => {
                // A battery that's absent (a removable one, taken out) reports present=0.
                if read(&dir, "present").as_deref() == Some("0") {
                    continue;
                }
                found = true;
                match read(&dir, "status").as_deref() {
                    Some("Charging") | Some("Full") | Some("Not charging") => plugged = true,
                    _ => {}
                }
                let num = |f: &str| read(&dir, f).and_then(|s| s.parse::<u64>().ok());
                match (num("energy_now").or(num("charge_now")), num("energy_full").or(num("charge_full"))) {
                    (Some(n), Some(f)) if f > 0 => {
                        now += n;
                        full += f;
                    }
                    _ => percents.extend(num("capacity")),
                }
            }
            _ => {}
        }
    }
    if !found {
        return None;
    }
    let percent = if full > 0 {
        (now * 100 / full).min(100)
    } else if !percents.is_empty() {
        (percents.iter().sum::<u64>() / percents.len() as u64).min(100)
    } else {
        return None;
    };
    Some(Battery { percent: percent as u8, plugged })
}

/// A controller's battery (a DualSense, a Switch Pro, an Xbox pad over Bluetooth): what the
/// kernel reports for the devices it powers (`scope=Device`), for Home's Welcome. Mice and
/// keyboards report the same way; the controller is the one whose name says so.
#[cfg(unix)]
pub fn controllers() -> Vec<Battery> {
    // Stand-ins' (src/gamepad.rs `stand_in`), one by one: none of them is in /sys.
    if crate::gamepad::stand_in().is_some() {
        return crate::gamepad::controllers().iter().filter_map(|c| controller(&c.id)).collect();
    }
    controllers_from(Path::new("/sys/class/power_supply"))
}

/// One controller's battery, by its event node: its driver hangs the battery on the same device
/// as its buttons, so two of the same model aren't mixed up. None: on a cable without one, or it
/// doesn't say.
#[cfg(unix)]
pub fn controller(id: &str) -> Option<Battery> {
    let event = Path::new(id).file_name()?;
    match crate::gamepad::stand_in() {
        Some(dir) => supply_of(&dir.join("power").join(event)),
        None => {
            // event20 → input35 → the controller, with its power_supply/<name>/.
            let dir = Path::new("/sys/class/input").join(event).join("device/device/power_supply");
            std::fs::read_dir(dir).ok()?.flatten().find_map(|e| supply_of(&e.path()))
        }
    }
}

#[cfg(windows)]
pub fn controller(id: &str) -> Option<Battery> {
    crate::gamepad::battery_of(id).map(|(percent, plugged)| Battery { percent, plugged })
}

#[cfg_attr(not(unix), allow(dead_code))]
fn supply_of(dir: &Path) -> Option<Battery> {
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).ok().map(|s| s.trim().to_string());
    let percent = read("capacity").and_then(|c| c.parse::<u8>().ok())?.min(100);
    Some(Battery { percent, plugged: matches!(read("status").as_deref(), Some("Charging") | Some("Full")) })
}

/// Windows: what the controller reader hears from each pad (gilrs; wired ones say nothing).
#[cfg(windows)]
pub fn controllers() -> Vec<Battery> {
    crate::gamepad::batteries().into_iter().map(|(percent, plugged)| Battery { percent, plugged }).collect()
}

#[cfg_attr(not(unix), allow(dead_code))]
fn controllers_from(root: &Path) -> Vec<Battery> {
    let read = |dir: &Path, file: &str| std::fs::read_to_string(dir.join(file)).ok().map(|s| s.trim().to_string());
    let Ok(dir) = std::fs::read_dir(root) else { return Vec::new() };
    let mut entries: Vec<_> = dir.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries.iter().filter(|dir| {
        let name = dir.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        read(dir, "scope").as_deref() == Some("Device")
            && ["controller", "gamepad", "joy", "xpad", "nintendo", "sony", "dualsense", "xbox"].iter().any(|k| name.contains(k))
    }).filter_map(|dir| supply_of(dir)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_power_status_shows_a_laptop_battery_and_nothing_on_a_desktop() {
        assert_eq!(from_status(0, 1, 76), Some(Battery { percent: 76, plugged: false }), "high, on battery");
        assert_eq!(from_status(1, 8, 40), Some(Battery { percent: 40, plugged: true }), "charging");
        assert_eq!(from_status(1, 128, 255), None, "no system battery");
        assert_eq!(from_status(255, 255, 255), None, "unknown");
    }

    fn supply(root: &Path, name: &str, files: &[(&str, &str)]) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (f, v) in files {
            std::fs::write(dir.join(f), format!("{v}\n")).unwrap();
        }
    }

    #[test]
    fn reads_laptop_batteries() {
        let root = std::env::temp_dir().join(format!("swarmplay-battery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // No battery (a desktop): nothing to show.
        supply(&root, "AC", &[("type", "Mains"), ("online", "0")]);
        assert_eq!(read_from(&root), None);
        // The test laptop: capacity only, charging.
        supply(&root, "BAT0", &[("type", "Battery"), ("status", "Charging"), ("capacity", "8")]);
        assert_eq!(read_from(&root), Some(Battery { percent: 8, plugged: true }));
        // A controller's battery doesn't count; two laptop batteries add up by energy.
        supply(&root, "ps-controller-battery", &[("type", "Battery"), ("scope", "Device"), ("capacity", "100")]);
        supply(&root, "BAT0", &[("type", "Battery"), ("status", "Discharging"), ("energy_now", "10000000"), ("energy_full", "40000000")]);
        supply(&root, "BAT1", &[("type", "Battery"), ("status", "Discharging"), ("energy_now", "30000000"), ("energy_full", "40000000")]);
        assert_eq!(read_from(&root), Some(Battery { percent: 50, plugged: false }));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(unix)]
    fn reads_controller_batteries_but_not_mice() {
        let root = std::env::temp_dir().join(format!("swarmplay-pad-battery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        supply(&root, "BAT0", &[("type", "Battery"), ("capacity", "40")]);
        supply(&root, "hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("capacity", "90")]);
        assert_eq!(controllers_from(&root), vec![], "a laptop's or a mouse's battery isn't a controller's");
        supply(&root, "ps-controller-battery-aa:bb", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging"), ("capacity", "70")]);
        assert_eq!(controllers_from(&root), vec![Battery { percent: 70, plugged: false }]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

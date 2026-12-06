//! Windows calls the desktop side of the launcher shares (the tray icon, autostart, power, this
//! PC, bug reports): wide strings, a few registry values, and commands started without the console
//! window a GUI program's child would otherwise flash up.
//!
//! (src/winsys.rs, from the games work, holds Windows helpers too; the two can become one later.)

use std::os::windows::process::CommandExt;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, REG_SZ, RRF_RT_REG_SZ};

pub use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER as HKCU, HKEY_LOCAL_MACHINE as HKLM};

/// A Rust string as Windows wants it: UTF-16, ending in a 0.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Up to `buf.len()` UTF-16 units, cut at the first 0.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// A text value of the registry; None when it isn't there (or isn't text).
pub fn reg_get(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let rc = unsafe { RegGetValueW(root, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
    (rc == ERROR_SUCCESS).then(|| from_wide(&buf[..(bytes as usize / 2).min(buf.len())]))
}

/// Write a text value (the key is made if it isn't there).
pub fn reg_set(root: HKEY, key: &str, name: &str, value: &str) -> std::io::Result<()> {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    let rc = unsafe { RegSetKeyValueW(root, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32) };
    if rc == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(rc as i32)) }
}

/// Take a value away; one that isn't there is fine.
pub fn reg_delete(root: HKEY, key: &str, name: &str) -> std::io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    let rc = unsafe { RegDeleteKeyValueW(root, key.as_ptr(), name.as_ptr()) };
    const NOT_FOUND: u32 = 2;
    if rc == ERROR_SUCCESS || rc == NOT_FOUND { Ok(()) } else { Err(std::io::Error::from_raw_os_error(rc as i32)) }
}

/// A console program (shutdown.exe, …) started from SwarmPlay: without this, Windows opens a
/// console window for it in front of everything for as long as it runs.
pub fn no_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_end_in_a_zero_and_come_back_the_same() {
        let w = wide("SwarmPlay é");
        assert_eq!(w.last(), Some(&0));
        assert_eq!(from_wide(&w), "SwarmPlay é");
        assert_eq!(from_wide(&[0x41, 0x42]), "AB", "no 0 at all: the whole buffer");
    }

    #[test]
    fn a_registry_value_is_written_read_and_taken_away() {
        let key = format!(r"Software\SwarmPlay-test-{}", std::process::id());
        assert_eq!(reg_get(HKCU, &key, "v"), None);
        reg_set(HKCU, &key, "v", r#""C:\Program Files\SwarmPlay\swarmplay.exe" --background"#).unwrap();
        assert_eq!(reg_get(HKCU, &key, "v").as_deref(), Some(r#""C:\Program Files\SwarmPlay\swarmplay.exe" --background"#));
        reg_delete(HKCU, &key, "v").unwrap();
        assert_eq!(reg_get(HKCU, &key, "v"), None);
        reg_delete(HKCU, &key, "v").expect("already gone is fine");
        let k = wide(&key);
        unsafe { windows_sys::Win32::System::Registry::RegDeleteKeyW(HKCU, k.as_ptr()) };
    }
}

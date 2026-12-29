//! SwarmPlayOS only: what the launcher shows when it's the whole screen of SwarmPlayOS
//! (github.com/swarmplayhq/swarmplay-os). On any other system none of it appears. What the OS provides
//! for it (the marker file, the installer, the permissions, the tools) is described in
//! docs/SWARMPLAYOS.md.
//!
//! - system: the OS's tools (NetworkManager, BlueZ, PipeWire, bootc/rpm-ostree, the installer)
//! - system_ui: Settings → SYSTEM (internet, controllers and headsets, sound, updates, power)
//! - wifi_join: the password for a Wi-Fi network, with an on-screen keyboard
//! - power: "Restart now?" and "Shut down now?"
//! - power_ui, inhibit (everywhere): Settings → System → Power saving, and keeping the PC awake
//! - install: "Install SwarmPlayOS on this PC", on the SwarmPlayOS USB stick

pub mod inhibit;
pub mod install;
pub mod power;
pub mod system;
pub mod power_ui;
pub mod system_ui;
pub mod wifi_join;

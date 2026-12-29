//! The system SwarmPlay runs on. The network and Bluetooth show on any Linux where NetworkManager and
//! BlueZ run; the rest only when the launcher is the whole screen of SwarmPlayOS
//! (github.com/swarmplayhq/swarmplay-os). What that system provides for it (the marker file, the
//! installer, the permissions, the tools) is described in docs/SWARMPLAYOS.md.
//!
//! - system: running a tool, SwarmPlayOS itself, sound outputs, power, system updates, the installer
//! - net, net_ui: NetworkManager, and Settings → Network → Internet
//! - bluetooth, bt_ui: BlueZ, and Settings → Controllers → Bluetooth
//! - system_ui: what those pages share (reading the system as they're open, tasks, menus, questions)
//! - wifi_join: the password for a Wi-Fi network, with an on-screen keyboard
//! - power: "Restart now?" and "Shut down now?"
//! - power_ui, inhibit (everywhere): Settings → System → Power saving, and keeping the PC awake
//! - install: "Install SwarmPlayOS on this PC", on the SwarmPlayOS USB stick

pub mod inhibit;
pub mod bluetooth;
pub mod bt_ui;
pub mod install;
pub mod net;
pub mod net_ui;
pub mod power;
pub mod system;
pub mod power_ui;
pub mod system_ui;
pub mod wifi_join;

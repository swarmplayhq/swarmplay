//! Settings → System → Power saving: keeping the screen and the PC awake, the sleep timer, the
//! performance profile, the battery's charge limit, a laptop's brightness.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;

impl App {
    pub fn energy_rows(&self, _cfg: &crate::config::Config) -> Vec<(SId, SettingData)> { Vec::new() }

    /// A row pressed. False: not one of these.
    pub fn energy_activate(&mut self, _id: SId) -> bool { false }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn energy_change(&mut self, _id: SId, _dir: i32) -> bool { false }
}

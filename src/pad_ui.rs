//! Settings → Controllers: each controller's battery, trying its buttons, vibration, and how long the
//! PS button is held.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;

impl App {
    pub fn pad_rows(&self, _cfg: &crate::config::Config) -> Vec<(SId, SettingData)> { Vec::new() }

    /// A row pressed. False: not one of these.
    pub fn pad_activate(&mut self, _id: SId) -> bool { false }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn pad_change(&mut self, _id: SId, _dir: i32) -> bool { false }
}

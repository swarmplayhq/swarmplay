//! Settings → Controllers: each controller's battery, trying its buttons, vibration, and how long the
//! PS button is held.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;

impl App {
    pub fn pad_rows(&self, cfg: &crate::config::Config) -> Vec<(SId, SettingData)> {
        let mut rows = Vec::new();
        rows.push(self.pad_icons_row(cfg));
        rows
    }

    /// A row pressed. False: not one of these.
    pub fn pad_activate(&mut self, id: SId) -> bool {
        if self.pad_icons_change(id, 1) { return true; }
        false
    }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn pad_change(&mut self, id: SId, dir: i32) -> bool {
        if self.pad_icons_change(id, dir) { return true; }
        false
    }
}

//! Settings → Sound → Microphone, and the test sound for the output.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;

impl App {
    pub fn mic_rows(&self, _cfg: &crate::config::Config) -> Vec<(SId, SettingData)> { Vec::new() }

    /// A row pressed. False: not one of these.
    pub fn mic_activate(&mut self, _id: SId) -> bool { false }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn mic_change(&mut self, _id: SId, _dir: i32) -> bool { false }
}

//! Settings → Screen and video → Game picture: what Gamescope does to a game's picture.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;

impl App {
    pub fn picture_rows(&self, _cfg: &crate::config::Config) -> Vec<(SId, SettingData)> { Vec::new() }

    /// A row pressed. False: not one of these.
    pub fn picture_activate(&mut self, _id: SId) -> bool { false }

    /// ◂ ▸ on a row. False: not one of these.
    pub fn picture_change(&mut self, _id: SId, _dir: i32) -> bool { false }
}

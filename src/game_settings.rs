//! What's kept for one game: its own settings over the global ones, and whether it's hidden.

use crate::app::*;
use crate::settings::SId;
use crate::SettingData;

/// What one game has of its own; None: as in Settings.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GameOverrides {
    pub gamescope: Option<bool>,
    pub perf_hud: Option<String>,
    pub framegen: Option<String>,
    pub fps: Option<u32>,
    pub filter: Option<String>,
    pub vrr: Option<bool>,
    pub hdr: Option<bool>,
}

impl App {
    /// The hidden games' row, in Settings → Games → Your games.
    pub fn hidden_rows(&self, _cfg: &crate::config::Config) -> Vec<(SId, SettingData)> { Vec::new() }

    /// A row pressed. False: not one of these.
    pub fn hidden_activate(&mut self, _id: SId) -> bool { false }
}

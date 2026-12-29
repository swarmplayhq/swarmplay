//! Themes: a wallpaper and an accent colour, chosen in Settings → Theme and kept in the
//! config. The wallpaper shows on Home's Welcome and behind Settings (a game's tile always
//! shows the game's own art, as on a console); the accent colours what's highlighted.

use crate::app::*;
use crate::settings::SId;
use crate::{util, SettingData};
use slint::{Color, ComponentHandle};
use tr::tr;

/// The wallpapers, in the order Settings steps through them; ui/app.slint draws each by its
/// position ("Your image" is the user's picture).
pub const WALLPAPERS: [&str; 7] = ["Game art", "Deep blue", "Midnight", "Aurora", "Ember", "Your image", "Particles"];
const YOUR_IMAGE: usize = 5;

/// The accent colours and their focus glow.
pub const ACCENTS: [(&str, u32); 6] = [
    ("Blue", 0x0a6cff), ("Violet", 0x7c5cff), ("Teal", 0x14b8a6), ("Orange", 0xff7a1a), ("Pink", 0xff4fa3), ("Green", 0x22c55e),
];

/// A wallpaper (WALLPAPERS' name, which the config keeps), as shown.
pub fn wallpaper_label(key: &str) -> String {
    wallpaper_text(key).unwrap_or_else(|| key.to_string())
}

fn wallpaper_text(key: &str) -> Option<String> {
    Some(match key {
        "Game art" => tr!("Game art"),
        "Deep blue" => tr!("Deep blue"),
        "Midnight" => tr!("Midnight"),
        "Aurora" => tr!("Aurora"),
        "Ember" => tr!("Ember"),
        "Your image" => tr!("Your image"),
        "Particles" => tr!("Particles"),
        _ => return None,
    })
}

/// An accent colour (ACCENTS' name, which the config keeps), as shown.
pub fn accent_label(key: &str) -> String {
    accent_text(key).unwrap_or_else(|| key.to_string())
}

fn accent_text(key: &str) -> Option<String> {
    Some(match key {
        "Blue" => tr!("Blue"),
        "Violet" => tr!("Violet"),
        "Teal" => tr!("Teal"),
        "Orange" => tr!("Orange"),
        "Pink" => tr!("Pink"),
        "Green" => tr!("Green"),
        _ => return None,
    })
}

/// An accent's colour by its name (ACCENTS'); None for an unknown or empty one.
pub fn accent_color(name: &str) -> Option<Color> {
    ACCENTS.iter().find(|(n, _)| *n == name).map(|a| rgb(a.1))
}

/// Settings → Accessibility → Text size: the steps, in percent.
pub const TEXT_SIZES: [u32; 3] = [100, 115, 130];

pub fn text_size_label(size: u32) -> String {
    match size {
        s if s >= 130 => tr!("Text size" => "Largest"),
        s if s >= 115 => tr!("Text size" => "Large"),
        _ => tr!("Text size" => "Normal"),
    }
}

/// A saved size as a factor (one edited by hand stays within reason).
pub fn text_factor(size: u32) -> f32 {
    size.clamp(80, 150) as f32 / 100.0
}

/// The next text size from `cur`, round.
pub fn text_size_step(cur: u32, dir: i32) -> u32 {
    let pos = TEXT_SIZES.iter().position(|s| *s == cur).unwrap_or(0) as i32;
    TEXT_SIZES[(pos + dir).rem_euclid(TEXT_SIZES.len() as i32) as usize]
}

fn rgb(hex: u32) -> Color {
    Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// One step through `list` from `cur` (by name; an unknown name starts at the first).
fn step<'a>(list: &[&'a str], cur: &str, dir: i32) -> &'a str {
    let pos = list.iter().position(|n| *n == cur).unwrap_or(0) as i32;
    list[(pos + dir).rem_euclid(list.len() as i32) as usize]
}

/// SWARMPLAY_SLOW_MOTION=4: every move four times as long, to look at one in a recording (a virtual
/// display without a GPU draws too few frames of it otherwise). 1 without it.
fn slow_motion() -> f32 {
    std::env::var("SWARMPLAY_SLOW_MOTION").ok().and_then(|v| v.parse().ok()).filter(|k: &f32| (1.0..=20.0).contains(k)).unwrap_or(1.0)
}

impl App {
    /// Show the chosen theme: the accent and the wallpaper. The focus halo stays white in every one.
    pub fn apply_theme(&self) {
        let cfg = self.cfg.lock().unwrap().clone();
        let ui = self.ui();
        let accent = ACCENTS.iter().find(|(n, _)| *n == cfg.theme_accent).map_or(ACCENTS[0].1, |a| a.1);
        ui.global::<crate::Theme>().set_accent(rgb(accent));
        self.ov_style();
        let kind = WALLPAPERS.iter().position(|w| *w == cfg.theme_wallpaper).unwrap_or(0);
        let image = (kind == YOUR_IMAGE)
            .then(|| slint::Image::load_from_path(&util::expand_home(&cfg.theme_image)).ok())
            .flatten();
        // The picture can't be read: the default wallpaper, not an empty one.
        ui.st().set_wallpaper_kind(if kind == YOUR_IMAGE && image.is_none() { 1 } else { kind as i32 });
        ui.st().set_wallpaper_image(image.unwrap_or_default());
        // An avatar without a colour of its own wears the accent.
        self.push_user();
        self.apply_access();
    }

    /// Settings → Accessibility, live: Reduce motion (every animation's length, ui/theme.slint
    /// Motion.k), Text size (S.t), Bigger focus highlight (FocusPrefs.big), High contrast and Bold
    /// text (LookPrefs); the overlay's windows follow.
    pub fn apply_access(&self) {
        let (reduce, big, contrast, bold) = { let c = self.cfg.lock().unwrap(); (c.reduce_motion, c.big_focus, c.high_contrast, c.bold_text) };
        let ui = self.ui();
        ui.global::<crate::MotionPrefs>().set_k(if reduce { 0.0 } else { slow_motion() });
        ui.global::<crate::FocusPrefs>().set_big(big);
        ui.global::<crate::LookPrefs>().set_contrast(contrast);
        ui.global::<crate::LookPrefs>().set_bold(bold);
        ui.global::<crate::S>().set_t(self.scale.max(crate::present::TEXT_SCALE_MIN) * self.text_k());
        self.ov_style();
    }

    /// Settings → Accessibility → Text size, as a factor on the text scale.
    pub fn text_k(&self) -> f32 {
        text_factor(self.cfg.lock().unwrap().text_size)
    }

    pub fn theme_rows(&self) -> Vec<(SId, SettingData)> {
        let cfg = self.cfg.lock().unwrap().clone();
        let row = |kind: i32, label: &str| SettingData { kind, label: label.into(), ..Default::default() };
        let mut rows = Vec::new();
        let mut r = row(3, &tr!("Wallpaper"));
        r.value = wallpaper_label(&cfg.theme_wallpaper).into();
        r.help = tr!("On Welcome and behind Settings · a game always shows its own art").into();
        rows.push((SId::ThemeWallpaper, r));
        if cfg.theme_wallpaper == WALLPAPERS[YOUR_IMAGE] {
            let mut r = row(1, &tr!("Your image"));
            r.value = util::display_path(&cfg.theme_image).into();
            let readable = slint::Image::load_from_path(&util::expand_home(&cfg.theme_image)).is_ok();
            (r.hint, r.hint_kind) = if cfg.theme_image.is_empty() { (tr!("A PNG or JPEG file, like ~/Pictures/wallpaper.png").into(), 0) }
                else if readable { (tr!("Shown as your wallpaper").into(), 1) }
                else { (tr!("Can't open this picture · showing {}", wallpaper_label("Deep blue")).into(), 2) };
            rows.push((SId::ThemeImage, r));
        }
        let mut r = row(3, &tr!("Accent colour"));
        r.value = accent_label(&cfg.theme_accent).into();
        r.help = tr!("Buttons, highlights and the focus glow").into();
        rows.push((SId::ThemeAccent, r));
        rows
    }

    /// Left or Right on a Theme row. False: not a Theme row.
    pub fn theme_change(&mut self, id: SId, dir: i32) -> bool {
        let names: Vec<&str> = ACCENTS.iter().map(|(n, _)| *n).collect();
        match id {
            SId::ThemeWallpaper => {
                let cur = self.cfg.lock().unwrap().theme_wallpaper.clone();
                let next = step(&WALLPAPERS, &cur, dir).to_string();
                self.save_theme(|c| c.theme_wallpaper = next);
            }
            SId::ThemeAccent => {
                let cur = self.cfg.lock().unwrap().theme_accent.clone();
                let next = step(&names, &cur, dir).to_string();
                self.save_theme(|c| c.theme_accent = next);
            }
            _ => return false,
        }
        true
    }

    /// The picture typed for "Your image".
    pub fn theme_image_typed(&mut self, text: &str) {
        let t = text.trim().to_string();
        self.save_theme(|c| c.theme_image = t);
    }

    /// A picture of yours (a capture, src/media.rs) as the wallpaper: a copy of it, so it stays when the
    /// picture goes. Earlier copies nobody who plays here uses any more are deleted.
    pub fn wallpaper_from(&mut self, picture: &std::path::Path) -> Result<(), String> {
        let dir = util::config_dir().join("wallpapers");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let ext = picture.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
        let copy = dir.join(format!("{}.{ext}", (util::now_secs() * 1000.0) as u64));
        std::fs::copy(picture, &copy).map_err(|e| e.to_string())?;
        if let Err(e) = slint::Image::load_from_path(&copy) {
            let _ = std::fs::remove_file(&copy);
            return Err(e.to_string());
        }
        let path = copy.to_string_lossy().into_owned();
        self.save_theme(|c| { c.theme_wallpaper = WALLPAPERS[YOUR_IMAGE].into(); c.theme_image = path; });
        let used: Vec<String> = { let c = self.cfg.lock().unwrap(); c.profiles.iter().map(|p| p.theme_image.clone()).chain(std::iter::once(c.theme_image.clone())).collect() };
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.path()) {
            if !used.iter().any(|u| util::expand_home(u) == f) { let _ = std::fs::remove_file(f); }
        }
        Ok(())
    }

    fn save_theme(&mut self, f: impl FnOnce(&mut crate::config::Config)) {
        {
            let mut c = self.cfg.lock().unwrap();
            f(&mut c);
            c.save();
        }
        self.apply_theme();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_step_round_and_start_over_when_unknown() {
        assert_eq!(step(&WALLPAPERS, "Game art", 1), "Deep blue");
        assert_eq!(step(&WALLPAPERS, "Game art", -1), "Particles");
        assert_eq!(step(&WALLPAPERS, "Particles", 1), "Game art");
        assert_eq!(step(&WALLPAPERS, "Gone", 1), "Deep blue", "an unknown name counts as the first");
    }

    #[test]
    fn text_sizes_step_round_and_stay_within_reason() {
        assert_eq!(text_size_step(100, 1), 115);
        assert_eq!(text_size_step(130, 1), 100);
        assert_eq!(text_size_step(100, -1), 130);
        assert_eq!(text_size_step(42, 1), 115, "an unknown size counts as the first");
        assert_eq!(text_factor(115), 1.15);
        assert_eq!(text_factor(400), 1.5);
        assert_eq!(text_size_label(130), "Largest");
    }

    #[test]
    fn every_choice_has_a_label() {
        for w in WALLPAPERS { assert_eq!(wallpaper_text(w).as_deref(), Some(w)); }
        for (a, _) in ACCENTS { assert_eq!(accent_text(a).as_deref(), Some(a)); }
    }
}

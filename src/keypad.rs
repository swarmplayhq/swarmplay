//! What the on-screen keyboards share (ui/screens/keyboards.slint KeyPad): where the highlight
//! is, so one highlight can glide from key to key instead of each key lighting up on its own.
//! The Library's search and names (src/search_keys.rs) and the Wi-Fi password (src/os/wifi_join.rs)
//! hand over their keys and this finds the one selected.

use crate::{KeyFocus, WjKey};

/// The selected key among `suggestions` (row -1, above the keys) and `rows`, in keys from its
/// row's left edge: the keys before it (`at`), its width (`w`), the row's width (`of`). The
/// keyboard centres each row, so that's all it takes to place the highlight.
pub fn focus(suggestions: &[WjKey], rows: &[&[WjKey]]) -> KeyFocus {
    let all = std::iter::once((-1, suggestions)).chain(rows.iter().enumerate().map(|(r, keys)| (r as i32, *keys)));
    for (row, keys) in all {
        let Some(c) = keys.iter().position(|k| k.focused) else { continue };
        return KeyFocus {
            row,
            at: keys[..c].iter().map(|k| k.w).sum(),
            w: keys[c].w,
            of: keys.iter().map(|k| k.w).sum(),
            accent: keys[c].accent,
            on: true,
        };
    }
    KeyFocus::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(w: f32, focused: bool) -> WjKey {
        WjKey { w, focused, ..Default::default() }
    }

    #[test]
    fn the_highlight_finds_the_selected_key_in_its_row() {
        let letters = [key(1.0, false), key(1.0, false), key(1.0, true)];
        let actions = [key(3.0, false), key(1.5, false)];
        let f = focus(&[], &[&letters, &actions]);
        assert_eq!((f.row, f.at, f.w, f.of, f.on), (0, 2.0, 1.0, 3.0, true));
        // A wide key further down, after a wider one.
        let actions = [key(3.0, false), key(1.5, true)];
        let f = focus(&[], &[&[key(1.0, false)], &actions]);
        assert_eq!((f.row, f.at, f.w, f.of), (1, 3.0, 1.5, 4.5));
        // The suggestions above the keys are row -1.
        let f = focus(&[key(5.0, false), key(5.0, true)], &[&letters]);
        assert_eq!((f.row, f.at), (-1, 5.0));
        // Nothing selected: no highlight.
        assert!(!focus(&[], &[&[key(1.0, false)]]).on);
    }
}

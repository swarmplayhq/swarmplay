//! What a display says about itself (its EDID, which the kernel keeps for each connector): whether
//! it takes HDR, and whether its refresh rate can follow the game's (VRR). Settings → Game picture
//! offers those only on a display that can.

use std::path::{Path, PathBuf};

/// What the display can do beyond a plain picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Can {
    pub vrr: bool,
    pub hdr: bool,
}

/// The display on `connector` ("DP-1"), or the only one connected when that isn't known.
pub fn display(connector: &str) -> Can {
    // For screenshots and tests: a folder standing in for the kernel's.
    let dir = std::env::var_os("SWARMPLAY_DRM").map(PathBuf::from).unwrap_or_else(|| "/sys/class/drm".into());
    read(&dir, connector).map(|e| parse(&e)).unwrap_or_default()
}

fn read(dir: &Path, connector: &str) -> Option<Vec<u8>> {
    // "card1-DP-1" → "DP-1"; an empty edid: nothing plugged in there.
    let mut all: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().split_once('-').filter(|(card, _)| card.starts_with("card"))?.1.to_string();
        std::fs::read(e.path().join("edid")).ok().filter(|b| b.len() >= 128).map(|b| (name, b))
    }).collect();
    if let Some(i) = all.iter().position(|(n, _)| n == connector) { return Some(all.swap_remove(i).1); }
    // Two screens and no telling which: neither is promised anything.
    (all.len() == 1).then(|| all.remove(0).1)
}

fn parse(edid: &[u8]) -> Can {
    let mut can = Can::default();
    if edid.len() < 128 || edid[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] { return can; }
    // Continuous frequency, and a range with room in it: the DisplayPort way (Adaptive-Sync). The
    // descriptor's "range limits only" (1) is what tells it from an old CRT's.
    if edid[24] & 1 != 0 {
        can.vrr = [54, 72, 90, 108].iter().map(|at| &edid[*at..*at + 18])
            .any(|d| d[..4] == [0, 0, 0, 0xfd] && d[10] == 1 && d[6].saturating_sub(d[5]) > 10);
    }
    for block in edid[128..].chunks_exact(128).filter(|b| b[0] == 2) {
        // The CTA extension's data blocks, up to where its timings start.
        let end = (block[2] as usize).clamp(4, 127);
        let mut at = 4;
        while at < end {
            let (tag, len) = (block[at] >> 5, (block[at] & 0x1f) as usize);
            let body = &block[(at + 1).min(end)..(at + 1 + len).min(end)];
            match tag {
                // HDR static metadata: the PQ curve (HDR10) among those it takes.
                7 if body.len() >= 2 && body[0] == 6 => can.hdr |= body[1] & 4 != 0,
                // FreeSync over HDMI (AMD's block), and HDMI 2.1's own: the lowest rate it goes to.
                3 if body.starts_with(&[0x1a, 0, 0]) => can.vrr = true,
                3 if body.starts_with(&[0xd8, 0x5d, 0xc4]) => can.vrr |= body.get(8).is_some_and(|b| b & 0x3f != 0),
                _ => {}
            }
            at += 1 + len;
        }
    }
    can
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        e
    }

    fn with_blocks(blocks: &[&[u8]]) -> Vec<u8> {
        let mut e = base();
        let mut ext = vec![2u8, 3, 0, 0];
        for b in blocks { ext.extend_from_slice(b); }
        ext[2] = ext.len() as u8;
        ext.resize(128, 0);
        e.extend(ext);
        e
    }

    #[test]
    fn a_plain_panel_offers_neither() {
        assert_eq!(parse(&base()), Can::default());
        assert_eq!(parse(&[]), Can::default());
        assert_eq!(parse(&[0xff; 256]), Can::default(), "not an EDID");
        let mut crt = base();
        crt[24] = 1;
        crt[54..65].copy_from_slice(&[0, 0, 0, 0xfd, 0, 50, 160, 30, 110, 25, 0]);
        assert!(!parse(&crt).vrr, "an old CRT's range isn't VRR");
    }

    #[test]
    fn a_displayport_range_means_vrr() {
        let mut e = base();
        e[24] = 1;
        e[72..83].copy_from_slice(&[0, 0, 0, 0xfd, 0, 48, 144, 30, 222, 60, 1]);
        assert_eq!(parse(&e), Can { vrr: true, hdr: false });
        e[77] = 140;
        assert!(!parse(&e).vrr, "no room in the range");
    }

    #[test]
    fn a_tv_says_hdr_and_vrr_in_its_extension() {
        // A video block first, to be stepped over; then HDR10, then HDMI 2.1 with VRR from 40 Hz.
        let hdmi: [u8; 11] = [0x6a, 0xd8, 0x5d, 0xc4, 1, 120, 0, 0, 0, 40, 0];
        assert_eq!(parse(&with_blocks(&[&[0x42, 16, 4], &[0xe3, 6, 5, 1], &hdmi])), Can { vrr: true, hdr: true });
        assert!(!parse(&with_blocks(&[&[0xe3, 6, 1, 1]])).hdr, "SDR's curve alone");
        assert!(parse(&with_blocks(&[&[0x68, 0x1a, 0, 0, 1, 1, 48, 120, 0]])).vrr, "FreeSync over HDMI");
        // Cut short by a broken length: read as far as it goes.
        assert_eq!(parse(&with_blocks(&[&[0xff, 6]])), Can::default());
    }

    #[test]
    fn the_right_screen_is_asked_and_never_guessed_between_two() {
        let t = tempfile::tempdir().unwrap();
        let put = |name: &str, bytes: &[u8]| { std::fs::create_dir_all(t.path().join(name)).unwrap(); std::fs::write(t.path().join(name).join("edid"), bytes).unwrap(); };
        put("card1-DP-1", &[]);
        put("card1-eDP-1", &base());
        put("card1", &base());
        assert!(read(t.path(), "").is_some(), "the only one connected");
        put("card1-HDMI-A-1", &with_blocks(&[&[0xe3, 6, 5, 1]]));
        assert!(read(t.path(), "").is_none());
        assert!(parse(&read(t.path(), "HDMI-A-1").unwrap()).hdr);
        assert!(!parse(&read(t.path(), "eDP-1").unwrap()).hdr);
    }
}

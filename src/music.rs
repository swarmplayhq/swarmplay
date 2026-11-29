//! The calm music under Home and the first-run setup, as a console has: slow chords on a soft
//! pad, a low root under each, and now and then a marimba note or a little bell, in a wide room.
//! Made here once when first wanted (a moment, in the background), then looped: what rings past
//! the loop's end is folded back onto its start, so it goes round without a seam.

use crate::audio::{fm, partial, reverb, SR};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Theme {
    /// Home: warm, in F.
    Home,
    /// The setup: brighter and more open, in D.
    Setup,
}

impl Theme {
    /// The number audio.rs keeps it as (0 is none).
    pub fn from_u8(n: u8) -> Option<Theme> {
        match n {
            1 => Some(Theme::Home),
            2 => Some(Theme::Setup),
            _ => None,
        }
    }
}

/// A piece: its chords (the bass note, then the voices above, as MIDI notes), how long each
/// lasts, and the scale the high notes are picked from.
struct Score {
    chords: &'static [(u8, &'static [u8])],
    secs: f32,
    scale: &'static [u8],
    /// How many high notes a chord, on average.
    notes: f32,
    seed: u32,
}

const HOME: Score = Score {
    // Fmaj9, Dm9, B♭maj9, C6/9, Am7, B♭maj7♯11.
    chords: &[
        (41, &[57, 60, 64, 67]),
        (38, &[53, 57, 60, 64]),
        (34, &[50, 53, 57, 60]),
        (36, &[52, 55, 57, 62]),
        (33, &[55, 60, 64, 67]),
        (34, &[50, 52, 57, 62]),
    ],
    secs: 7.0,
    // F major pentatonic, two octaves up.
    scale: &[77, 79, 81, 84, 86, 89, 91, 93],
    notes: 2.6,
    seed: 0x5eed_f00d,
};

const SETUP: Score = Score {
    // Dmaj9, Gmaj9, Bm11, A add9.
    chords: &[
        (38, &[54, 57, 61, 64]),
        (43, &[59, 62, 66, 69]),
        (35, &[62, 64, 69, 66]),
        (33, &[61, 64, 69, 71]),
    ],
    secs: 8.0,
    // D major pentatonic.
    scale: &[78, 81, 83, 86, 88, 90, 93, 95],
    notes: 2.0,
    seed: 0x0b0a_5e7c,
};

fn score(t: Theme) -> &'static Score {
    match t {
        Theme::Home => &HOME,
        Theme::Setup => &SETUP,
    }
}

fn hz(midi: u8) -> f32 {
    440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0)
}

/// One cycle of the pad's wave: a few soft harmonics, the higher the quieter.
fn pad_table() -> Vec<f32> {
    const N: usize = 2048;
    let mut t: Vec<f32> = (0..N).map(|i| {
        let x = i as f32 / N as f32 * std::f32::consts::TAU;
        (1..=7).map(|h| (x * h as f32).sin() / (h as f32).powf(1.7)).sum()
    }).collect();
    let peak = t.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    t.iter_mut().for_each(|x| *x /= peak);
    t
}

/// A pad note: two slightly detuned voices of the table, swelling in over `attack`, held for
/// `hold`, fading out over `release`, breathing slowly.
#[allow(clippy::too_many_arguments)]
fn pad(out: &mut [f32], table: &[f32], t0: f32, f: f32, hold: f32, amp: f32, attack: f32, release: f32, lfo: f32) {
    let n = table.len() as f32;
    let start = (t0 * SR) as usize;
    let len = ((hold + release) * SR) as usize;
    let mut ph = [0.0f32, 0.37];
    let inc = [f * 0.9977 / SR * n, f * 1.0023 / SR * n];
    for i in 0..len {
        let Some(o) = out.get_mut(start + i) else { break };
        let t = i as f32 / SR;
        let env = if t < attack { (t / attack).powf(1.5) } else if t < hold { 1.0 } else { 1.0 - (t - hold) / release };
        let breath = 1.0 + 0.12 * (t * lfo * std::f32::consts::TAU).sin();
        let mut s = 0.0;
        for k in 0..2 {
            let j = ph[k] as usize;
            let frac = ph[k] - j as f32;
            s += table[j] + (table[(j + 1) % table.len()] - table[j]) * frac;
            ph[k] += inc[k];
            if ph[k] >= n { ph[k] -= n; }
        }
        *o += s * 0.5 * env * env * breath * amp;
    }
}

/// A small random number generator (the high notes' times, pitches and sides).
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
}

/// How long one time round lasts, in seconds.
pub fn length(t: Theme) -> f32 {
    let s = score(t);
    s.chords.len() as f32 * s.secs
}

/// The whole loop, in stereo, at full level (peaks at 0.9).
pub fn render(theme: Theme) -> Vec<[f32; 2]> {
    let s = score(theme);
    let loop_len = (length(theme) * SR) as usize;
    let tail = (6.0 * SR) as usize;
    let table = pad_table();
    // Three groups, mixed to the left, the middle and the right.
    let mut groups = [vec![0.0f32; loop_len + tail], vec![0.0f32; loop_len + tail], vec![0.0f32; loop_len + tail]];
    let mut rng = Rng(s.seed);
    for (c, (bass, voices)) in s.chords.iter().enumerate() {
        let t = c as f32 * s.secs;
        // The root, low and round, in the middle.
        pad(&mut groups[1], &table, t, hz(*bass), s.secs + 0.5, 0.16, 2.0, 3.5, 0.07);
        for (v, note) in voices.iter().enumerate() {
            // Voices come in one after another, alternately left and right.
            let side = if v % 2 == 0 { 0 } else { 2 };
            pad(&mut groups[side], &table, t + v as f32 * 0.35, hz(*note), s.secs + 0.3, 0.075, 2.6, 3.8, 0.09 + v as f32 * 0.03);
        }
        // The high notes, somewhere in the chord, never two at once.
        let count = (s.notes + rng.next() * 1.5).floor() as usize;
        let mut at = t + 1.0 + rng.next() * 1.2;
        for _ in 0..count {
            if at > t + s.secs - 0.5 { break; }
            let note = hz(s.scale[(rng.next() * s.scale.len() as f32) as usize % s.scale.len()]);
            let g = &mut groups[(rng.next() * 3.0) as usize % 3];
            let mut v = Vec::new();
            if rng.next() < 0.6 {
                // A marimba's soft bar.
                fm(&mut v, 0.0, note, 4.0, 1.2, 0.015, 0.002, 0.35, 0.05);
            } else {
                // A glass bell, with its octave.
                fm(&mut v, 0.0, note, 3.5, 0.6, 0.08, 0.004, 0.6, 0.035);
                partial(&mut v, 0.0, note * 2.0, note * 2.0, 0.0, 0.004, 0.25, 0.008);
            }
            let start = (at * SR) as usize;
            for (o, x) in g[start..].iter_mut().zip(&v) { *o += x; }
            at += 1.2 + rng.next() * 2.2;
        }
    }
    // The room, long and wide.
    let n = loop_len + tail;
    let pans = [-0.55f32, 0.0, 0.55];
    let mut mono_l = vec![0.0f32; n];
    let mut mono_r = vec![0.0f32; n];
    for (g, p) in groups.iter().zip(pans) {
        let a = (p + 1.0) * std::f32::consts::FRAC_PI_4;
        let (gl, gr) = (a.cos(), a.sin());
        for i in 0..n { mono_l[i] += g[i] * gl; mono_r[i] += g[i] * gr; }
    }
    let wet_l = reverb(&mono_l, n, 4.0, 0);
    let wet_r = reverb(&mono_r, n, 4.0, 23);
    let mut out = vec![[0.0f32; 2]; loop_len];
    for i in 0..n {
        // Past the end: folded back onto the start, where the loop takes it.
        let o = &mut out[i % loop_len];
        o[0] += mono_l[i] + wet_l[i] * 0.2;
        o[1] += mono_r[i] + wet_r[i] * 0.2;
    }
    let peak = out.iter().fold(0.0f32, |m, x| m.max(x[0].abs()).max(x[1].abs())).max(1e-6);
    out.iter_mut().for_each(|x| { x[0] *= 0.9 / peak; x[1] *= 0.9 / peak; });
    out
}

/// As the player keeps it: half the memory.
pub fn render_i16(theme: Theme) -> Vec<[i16; 2]> {
    render(theme).into_iter().map(|[l, r]| [(l * i16::MAX as f32) as i16, (r * i16::MAX as f32) as i16]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_theme_is_a_clean_seamless_loop() {
        for theme in [Theme::Home, Theme::Setup] {
            let v = render(theme);
            assert_eq!(v.len(), (length(theme) * SR) as usize);
            assert!(v.iter().all(|x| x[0].is_finite() && x[1].is_finite()), "{theme:?}");
            let peak = v.iter().fold(0.0f32, |m, x| m.max(x[0].abs()));
            assert!(peak > 0.5 && peak <= 0.91, "{theme:?} peaks at {peak}");
            // Round the loop, from the last sample to the first, no bigger a step than anywhere
            // in it: no click.
            let step = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
            let biggest = v.windows(2).map(|w| step(w[0], w[1])).fold(0.0f32, f32::max);
            assert!(step(*v.last().unwrap(), v[0]) <= biggest, "{theme:?} clicks going round");
            // Never silent: the chords overlap all the way round.
            let quiet = v.chunks((SR * 0.5) as usize).filter(|c| c.iter().all(|x| x[0].abs() < 0.01)).count();
            assert_eq!(quiet, 0, "{theme:?} has silent stretches");
            // Stereo.
            assert!(v.iter().any(|x| (x[0] - x[1]).abs() > 0.01));
        }
    }

    #[test]
    fn themes_differ() {
        assert_ne!(length(Theme::Home), 0.0);
        assert_ne!(score(Theme::Home).seed, score(Theme::Setup).seed);
        assert_eq!(Theme::from_u8(Theme::Home as u8 + 1), Some(Theme::Home));
        assert_eq!(Theme::from_u8(Theme::Setup as u8 + 1), Some(Theme::Setup));
        assert_eq!(Theme::from_u8(0), None);
    }
}

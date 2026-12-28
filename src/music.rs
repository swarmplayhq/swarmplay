//! The calm music under Home and the first-run setup, as a console has: slow chords on a soft
//! pad, a low root under each, and now and then a marimba note or a little bell, in a wide room.
//! Resting on an installed game, as on a console, the music is that game's: a piece composed here
//! from its name (always the same one) and its kind (a horror game's is dark and slow, a racer's
//! bright with a pulse), not the game's own soundtrack.
//! Made once when first wanted (a moment, in the background), then looped: what rings past
//! the loop's end is folded back onto its start, so it goes round without a seam.

use crate::audio::{fm, loudness, partial, reverb, SR};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Theme {
    /// Home: warm, in F.
    Home,
    /// The setup: brighter and more open, in D.
    Setup,
    /// An installed game's own.
    Game { seed: u32, mood: Mood },
}

/// The feel of a game's piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mood { Calm, Dark, Bright }

impl Mood {
    /// From the catalog's genres (English, or as the lists write them; none known: calm).
    pub fn of(genres: &[String]) -> Mood {
        const DARK: [&str; 7] = ["horror", "terror", "survival", "stealth", "souls", "noir", "thriller"];
        const BRIGHT: [&str; 17] = ["racing", "driving", "corrida", "sport", "esporte", "platform", "arcade", "party", "family", "fighting", "luta",
            "casual", "puzzle", "quebra", "music", "kids", "rhythm"];
        let any = |words: &[&str]| genres.iter().map(|g| g.to_lowercase()).any(|g| words.iter().any(|w| g.contains(w)));
        // "Survival Horror, Arcade" is dark first.
        if any(&DARK) { Mood::Dark } else if any(&BRIGHT) { Mood::Bright } else { Mood::Calm }
    }
}

impl Theme {
    /// The piece of the game called `name`: the same every time, on every PC.
    pub fn game(name: &str, mood: Mood) -> Theme {
        // FNV-1a.
        let seed = name.trim().to_lowercase().bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
        Theme::Game { seed, mood }
    }

    /// The number audio.rs keeps it as (0 is none).
    pub fn number(self) -> u64 {
        match self {
            Theme::Home => 1,
            Theme::Setup => 2,
            Theme::Game { seed, mood } => (mood as u64 + 1) << 32 | seed as u64,
        }
    }

    pub fn from_number(n: u64) -> Option<Theme> {
        let mood = match n >> 32 {
            0 => return match n { 1 => Some(Theme::Home), 2 => Some(Theme::Setup), _ => None },
            1 => Mood::Calm,
            2 => Mood::Dark,
            _ => Mood::Bright,
        };
        Some(Theme::Game { seed: n as u32, mood })
    }
}

/// A piece: its chords (the bass note, then the voices above, as MIDI notes), how long each
/// lasts, and the scale the high notes are picked from.
#[derive(Clone, PartialEq, Debug)]
struct Score {
    chords: Vec<(u8, Vec<u8>)>,
    secs: f32,
    scale: Vec<u8>,
    /// How many high notes a chord, on average.
    notes: f32,
    seed: u32,
    /// How fast the pad's harmonics fall off: the higher, the darker.
    soft: f32,
    /// How often a high note is a marimba's rather than a bell's.
    wood: f32,
    /// A few notes that come back over every chord (steps of `scale`, and when, in parts of a
    /// chord): what makes a piece its own. None: single notes here and there.
    motif: Vec<(usize, f32)>,
    /// Quiet broken chords, this many notes a chord (0: none).
    pulse: usize,
}

fn home() -> Score {
    // Fmaj9, Dm9, B♭maj9, C6/9, Am7, B♭maj7♯11.
    made_by_hand(&[
        (41, &[57, 60, 64, 67]),
        (38, &[53, 57, 60, 64]),
        (34, &[50, 53, 57, 60]),
        (36, &[52, 55, 57, 62]),
        (33, &[55, 60, 64, 67]),
        (34, &[50, 52, 57, 62]),
    // F major pentatonic, two octaves up.
    ], 7.0, &[77, 79, 81, 84, 86, 89, 91, 93], 2.6, 0x5eed_f00d)
}

fn setup() -> Score {
    // Dmaj9, Gmaj9, Bm11, A add9.
    made_by_hand(&[
        (38, &[54, 57, 61, 64]),
        (43, &[59, 62, 66, 69]),
        (35, &[62, 64, 69, 66]),
        (33, &[61, 64, 69, 71]),
    // D major pentatonic.
    ], 8.0, &[78, 81, 83, 86, 88, 90, 93, 95], 2.0, 0x0b0a_5e7c)
}

fn made_by_hand(chords: &[(u8, &[u8])], secs: f32, scale: &[u8], notes: f32, seed: u32) -> Score {
    let chords = chords.iter().map(|(bass, voices)| (*bass, voices.to_vec())).collect();
    Score { chords, secs, scale: scale.to_vec(), notes, seed, soft: 1.7, wood: 0.6, motif: vec![], pulse: 0 }
}

/// A game's piece, composed: a key, a mode of the mood, one of its chord progressions (as steps
/// of the mode), chords in open thirds near the middle of the keyboard, and a motif over them.
fn composed(seed: u32, mood: Mood) -> Score {
    const IONIAN: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
    const LYDIAN: [u8; 7] = [0, 2, 4, 6, 7, 9, 11];
    const MIXOLYDIAN: [u8; 7] = [0, 2, 4, 5, 7, 9, 10];
    const DORIAN: [u8; 7] = [0, 2, 3, 5, 7, 9, 10];
    const AEOLIAN: [u8; 7] = [0, 2, 3, 5, 7, 8, 10];
    let (modes, progressions, secs, notes, pulse): (&[[u8; 7]], &[&[usize]], _, _, _) = match mood {
        Mood::Calm => (&[IONIAN, LYDIAN, DORIAN], &[&[0, 5, 3, 4], &[0, 2, 3, 0, 5], &[3, 0, 4, 5], &[0, 4, 5, 3, 1], &[0, 3, 1, 4, 5, 3]], (6.0, 7.5), 2.2, 0),
        Mood::Dark => (&[AEOLIAN, DORIAN], &[&[0, 5, 0, 6], &[0, 3, 5, 6], &[0, 6, 5, 3], &[0, 2, 5, 3], &[5, 0, 3, 0, 6]], (7.0, 8.5), 1.3, 0),
        Mood::Bright => (&[IONIAN, MIXOLYDIAN, LYDIAN], &[&[0, 4, 5, 3], &[0, 3, 0, 4], &[3, 4, 0, 5], &[0, 5, 1, 4, 3], &[0, 2, 3, 4, 0, 3]], (4.0, 5.2), 2.4, 8),
    };
    // Never 0: the generator would stay there. Its first numbers from a small seed are small: past them.
    let mut rng = Rng(seed ^ 0x9e37_79b9 | 1);
    for _ in 0..8 { rng.next(); }
    let mode = modes[rng.pick(modes.len())];
    let steps = progressions[rng.pick(progressions.len())];
    let key = rng.pick(12) as u8;
    // A step of the mode as a note, from the key's octave up.
    let note = |step: usize| key + mode[step % 7] + 12 * (step / 7) as u8;
    let into = |n: u8, low: u8| low + (n + 120 - low % 12) % 12;
    let ninth = rng.next() < 0.6;
    let secs = secs.0 + rng.next() * (secs.1 - secs.0);
    // Round again (with other high notes) until it's long enough not to feel like a loop.
    let rounds = (30.0 / (secs * steps.len() as f32)).ceil() as usize;
    let chords = steps.repeat(rounds).iter().map(|&s| {
        // Root in the bass (B0 up to B♭1's octave, where speakers still have it).
        let bass = into(note(s), 33);
        // Third, fifth, seventh, and the ninth or the root: closest above A2's octave.
        let low = if mood == Mood::Dark { 50 } else { 53 };
        let mut voices: Vec<u8> = [2, 4, 6, if ninth { 8 } else { 7 }].iter().map(|up| into(note(s + up), low)).collect();
        voices.sort_unstable();
        // Two neighbours a semitone apart rub: the upper one an octave up.
        for i in (1..voices.len()).rev() { if voices[i] - voices[i - 1] == 1 { voices[i] += 12; } }
        voices.sort_unstable();
        (bass, voices)
    }).collect();
    // The high notes: the five of the mode that go with every chord.
    let minor = mode[2] == 3;
    let five: [usize; 5] = if minor { [0, 2, 3, 4, 6] } else { [0, 1, 2, 4, 5] };
    let top = if mood == Mood::Dark { 69 } else { 74 };
    let mut scale: Vec<u8> = five.iter().flat_map(|s| { let n = into(note(*s), top); [n, n + 12] }).collect();
    scale.sort_unstable();
    // The motif: three to five notes in small steps, spread over the first half of a chord.
    let count = 3 + rng.pick(3);
    let mut at = rng.pick(5) + 2;
    let motif = (0..count).map(|i| {
        let when = 0.12 + (i as f32 + rng.pick(2) as f32 * 0.5) * 0.11;
        let this = at;
        at = (at as i32 + rng.pick(5) as i32 - 2).clamp(0, scale.len() as i32 - 1) as usize;
        (this, when)
    }).collect();
    let soft = match mood { Mood::Dark => 2.1, Mood::Calm => 1.6, Mood::Bright => 1.45 } + rng.next() * 0.35;
    let wood = match mood { Mood::Dark => 0.15, Mood::Calm => 0.45, Mood::Bright => 0.75 };
    Score { chords, secs, scale, notes, seed: rng.0, soft, wood, motif, pulse }
}

fn score(t: Theme) -> Score {
    match t {
        Theme::Home => home(),
        Theme::Setup => setup(),
        Theme::Game { seed, mood } => composed(seed, mood),
    }
}

fn hz(midi: u8) -> f32 {
    440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0)
}

/// One cycle of the pad's wave: a few soft harmonics, the higher the quieter (by `soft`).
fn pad_table(soft: f32) -> Vec<f32> {
    const N: usize = 2048;
    let mut t: Vec<f32> = (0..N).map(|i| {
        let x = i as f32 / N as f32 * std::f32::consts::TAU;
        (1..=7).map(|h| (x * h as f32).sin() / (h as f32).powf(soft)).sum()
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

    /// One of `n`.
    fn pick(&mut self, n: usize) -> usize {
        ((self.next() * n as f32) as usize).min(n - 1)
    }
}

/// How long one time round lasts, in seconds.
pub fn length(t: Theme) -> f32 {
    let s = score(t);
    s.chords.len() as f32 * s.secs
}

/// A high note: a marimba's soft bar, or a glass bell with its octave.
fn chime(out: &mut [f32], at: f32, note: f32, wood: bool, amp: f32) {
    let mut v = Vec::new();
    if wood {
        fm(&mut v, 0.0, note, 4.0, 1.2, 0.015, 0.002, 0.35, 0.05 * amp);
    } else {
        fm(&mut v, 0.0, note, 3.5, 0.6, 0.08, 0.004, 0.6, 0.035 * amp);
        partial(&mut v, 0.0, note * 2.0, note * 2.0, 0.0, 0.004, 0.25, 0.008 * amp);
    }
    let start = ((at * SR) as usize).min(out.len());
    for (o, x) in out[start..].iter_mut().zip(&v) { *o += x; }
}

/// Every piece's loudness over any 3 s at most, in dB: one is never louder than the next.
const LEVEL: f32 = -14.0;

/// The whole loop, in stereo, at LEVEL.
pub fn render(theme: Theme) -> Vec<[f32; 2]> {
    let s = score(theme);
    let loop_len = (length(theme) * SR) as usize;
    let tail = (6.0 * SR) as usize;
    let table = pad_table(s.soft);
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
        // Its motif, over most chords (now and then left out, to breathe).
        if !s.motif.is_empty() && rng.next() < 0.8 {
            let side = rng.pick(3);
            for (i, (step, when)) in s.motif.iter().enumerate() {
                chime(&mut groups[(side + i) % 3], t + when * s.secs, hz(s.scale[*step]), s.wood > 0.5, 0.8);
            }
        }
        // Broken chords, quietly, up and down.
        for i in 0..s.pulse {
            let up = [0, 1, 2, 3, 2, 1][i % 6] % voices.len();
            chime(&mut groups[[0, 2, 1][i % 3]], t + 0.05 + i as f32 * s.secs / s.pulse as f32, hz(voices[up] + 12), true, 0.4);
        }
        // The high notes, somewhere in the chord (after the motif), never two at once.
        let count = (s.notes + rng.next() * 1.5).floor() as usize;
        let from = if s.motif.is_empty() { 1.0 } else { s.secs * 0.6 };
        let mut at = t + from + rng.next() * 1.2;
        for _ in 0..count {
            if at > t + s.secs - 0.5 { break; }
            let note = hz(s.scale[(rng.next() * s.scale.len() as f32) as usize % s.scale.len()]);
            let g = &mut groups[(rng.next() * 3.0) as usize % 3];
            chime(g, at, note, rng.next() < s.wood, 1.0);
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
    // (Never past full scale, whatever it was made of.)
    let g = 10f32.powf((LEVEL - loudness(&out, 3.0)) / 20.0).min(0.95 / peak);
    out.iter_mut().for_each(|x| { x[0] *= g; x[1] *= g; });
    out
}

/// As the player keeps it: half the memory.
pub fn render_i16(theme: Theme) -> Vec<[i16; 2]> {
    render(theme).into_iter().map(|[l, r]| [(l * i16::MAX as f32) as i16, (r * i16::MAX as f32) as i16]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<Theme> {
        let games = ["Bloodborne", "Gran Turismo 7", "Journey", "a", "", "Astro Bot", "God of War"];
        let moods = [Mood::Calm, Mood::Dark, Mood::Bright];
        [Theme::Home, Theme::Setup].into_iter().chain(games.iter().enumerate().map(|(i, g)| Theme::game(g, moods[i % 3]))).collect()
    }

    #[test]
    fn each_theme_is_a_clean_seamless_loop_as_loud_as_the_others() {
        for theme in some() {
            let v = render(theme);
            assert_eq!(v.len(), (length(theme) * SR) as usize);
            assert!(v.iter().all(|x| x[0].is_finite() && x[1].is_finite()), "{theme:?}");
            let peak = v.iter().fold(0.0f32, |m, x| m.max(x[0].abs()).max(x[1].abs()));
            assert!(peak > 0.2 && peak <= 0.951, "{theme:?} peaks at {peak}");
            let loud = loudness(&v, 3.0);
            assert!((loud - LEVEL).abs() < 1.0, "{theme:?} is at {loud} dB");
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
    fn a_game_always_has_the_same_piece_and_its_own() {
        assert_eq!(Theme::game("Journey", Mood::Calm), Theme::game(" journey ", Mood::Calm));
        // A thousand games: hardly any two alike, every one of them playable notes.
        let mut scores: Vec<Score> = Vec::new();
        for i in 0..1000u32 {
            let mood = [Mood::Calm, Mood::Dark, Mood::Bright][i as usize % 3];
            let s = score(Theme::game(&format!("Game {i}"), mood));
            let long = s.secs * s.chords.len() as f32;
            assert!((30.0..=60.0).contains(&long), "{i} lasts {long} s");
            for (bass, voices) in &s.chords {
                assert!((33..45).contains(bass) && voices.iter().all(|v| (50..78).contains(v)), "{i}: {bass} {voices:?}");
                assert!(voices.windows(2).all(|w| w[1] > w[0] + 1), "{i}: {voices:?} rub");
            }
            assert!(s.scale.iter().all(|n| (69..100).contains(n)) && s.motif.iter().all(|(n, at)| *n < s.scale.len() && *at < 0.7));
            scores.push(s);
        }
        let tunes: std::collections::HashSet<String> = scores.iter().map(|s| format!("{:?}{:?}", s.chords, s.motif)).collect();
        assert!(tunes.len() > 950, "{} tunes for 1000 games", tunes.len());
    }

    #[test]
    fn a_games_kind_sets_the_mood() {
        let of = |g: &[&str]| Mood::of(&g.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&["Action", "Survival Horror"]), Mood::Dark);
        assert_eq!(of(&["Racing"]), Mood::Bright);
        assert_eq!(of(&["RPG", "Adventure"]), Mood::Calm);
        assert_eq!(of(&[]), Mood::Calm);
        assert_eq!(of(&["Arcade", "Horror"]), Mood::Dark, "dark first");
    }

    #[test]
    fn a_themes_number_brings_it_back() {
        for t in some() { assert_eq!(Theme::from_number(t.number()), Some(t)); }
        assert_eq!(Theme::from_number(0), None);
    }
}

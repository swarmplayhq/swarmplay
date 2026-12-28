//! How many frames to show for each of the game's, and which moments they're of, without ever
//! making the game wait: the screen shows so many a second, the game draws so many by itself, and
//! only the room between the two is filled. A game that fills the screen alone is left alone.
//!
//! The game's own rate can't be read off its frames alone: with the screen's queue full it draws as
//! slowly as we let it, and would seem slow for good. The time spent waiting on the screen
//! (`blocked`) doesn't tell either: most games draw the next frame meanwhile. So it's tried: now
//! and then one of ours is left out, and a game that was waiting comes sooner. Then the wait is
//! taken off its time; else its frames come when they come, and the screen is filled between them.
//! With nothing of ours on the screen for a while, there was nothing to wait for either.

/// Longer than this between two frames: a loading screen or a pause, nothing to go between.
const PAUSE: f64 = 0.25;
/// With fewer than this many refreshes for each of its frames, a game is left alone; and it has to
/// be past the first to begin, so it doesn't go on and off around one of them.
const BEGIN: f64 = 1.15;
const END: f64 = 1.08;
/// This near a whole number of refreshes, frames go at even steps and the game's own is shown as it is.
const WHOLE: f64 = 0.05;
/// The game's frames looked at after one of ours is left out.
const TRIAL: u32 = 4;
/// The game's frames shown alone before its pace is taken for its own; three times as many, up to the second,
/// each time ours turned out to hold it back.
const REST: (u32, u32) = (30, 4000);

pub struct Pace {
    /// The game's own time for a frame, in seconds, evened out; 0: not known yet.
    every: f64,
    /// From one of its frames to the next, waits and all, evened out.
    whole: f64,
    /// The same while its frames were last shown alone, until ours are tried; 0: not known.
    before: f64,
    /// It waits on the screen (taken for granted until tried).
    held: bool,
    /// Tried since ours came on: the first time soon, in case they hold it back.
    tried: bool,
    /// Its frames since one of ours was left out, and how long they took.
    trial: Option<(u32, f64)>,
    /// Frames in a row well under it, and well over.
    quick: u32,
    slow: u32,
    on: bool,
    /// Its frames shown alone in a row, and how many it takes to trust their pace.
    alone: u32,
    rest: u32,
    /// The moment last shown, from the newest frame (0) back to the one before it (-1).
    at: f64,
    /// Frames shown since one was last left out.
    since: u32,
}

impl Pace {
    pub fn new() -> Pace {
        Pace { every: 0.0, whole: 0.0, before: 0.0, held: true, tried: false, trial: None, quick: 0, slow: 0, on: false, alone: 0, rest: REST.0, at: 0.0, since: 0 }
    }

    /// The game brought a frame `interval` seconds after its last, `blocked` of them spent waiting
    /// on the screen. The moments to show, between its last frame (0) and this one (1), at most
    /// `most` of them; none: show the game's frame and do nothing.
    pub fn frame(&mut self, interval: f64, blocked: f64, hz: f64, most: u32) -> Vec<f32> {
        if !(interval > 0.0 && interval < PAUSE) || hz < 1.0 || most < 2 {
            *self = Pace { rest: self.rest, ..Pace::new() };
            return vec![];
        }
        self.whole = if self.whole == 0.0 { interval } else { self.whole + (interval - self.whole) * 0.2 };
        self.judge(interval, hz);
        if !self.on {
            self.alone += 1;
            self.before = if self.alone >= REST.0 { self.whole } else { 0.0 };
            if self.alone == self.rest { (self.held, self.every) = (false, self.whole); }
        }
        self.learn(if self.held { (interval - blocked).max(1e-4) } else { interval });
        // Refreshes for each of the game's frames.
        let room = self.every * hz;
        let was = self.on;
        self.on = room > if was { END } else { BEGIN };
        if !self.on {
            if was {
                self.alone = 0;
                if self.held { self.rest = (self.rest * 3).min(REST.1); }
            }
            (self.at, self.since, self.trial, self.tried) = (0.0, 0, None, false);
            return vec![];
        }
        let try_it = self.trial.is_none() && self.since as f64 > hz * match (self.tried, self.held) { (false, _) => 0.35, (_, true) => 0.7, _ => 3.0 };
        let room = room.min(most as f64);
        let whole = room.round();
        if whole >= 2.0 && (room - whole).abs() <= WHOLE {
            let mut n = whole as u32;
            if try_it { n -= 1; self.begin_trial(); }
            self.since += n;
            self.at = 0.0;
            return (1..=n).map(|i| i as f32 / n as f32).collect();
        }
        // A little under the screen's rate, so its queue runs down.
        let step = 1.0 / (room * 0.995);
        // Moments already behind the last frame are gone: after a change of pace they'd only add delay.
        self.at = self.at.max(-step * 0.99);
        let mut shown = vec![];
        while self.at + step <= 1.0 + 1e-6 && shown.len() < most as usize {
            self.at += step;
            shown.push(if self.at > 0.97 { 1.0 } else { self.at as f32 });
        }
        self.at = (self.at - 1.0).clamp(-1.0, 0.0);
        self.since += shown.len() as u32;
        if try_it && shown.len() > 1 { shown.remove(0); self.begin_trial(); }
        shown
    }

    fn begin_trial(&mut self) {
        (self.trial, self.since, self.tried) = (Some((0, 0.0)), 0, true);
    }

    /// One of ours was left out: a game waiting on the screen gained that refresh, and its next
    /// frames took less by it; one that wasn't took what it always takes.
    fn judge(&mut self, interval: f64, hz: f64) {
        let Some((n, took)) = self.trial else { return };
        let (n, took) = (n + 1, took + interval);
        self.trial = Some((n, took));
        if n < TRIAL { return; }
        self.trial = None;
        // Or it slowed down as soon as ours came on.
        let held = self.whole * n as f64 - took > 0.35 / hz || (self.before > 0.0 && self.whole > self.before * 1.2);
        self.before = 0.0;
        // Found not to be waiting: its time is all its own.
        if !held { self.rest = REST.0; }
        if self.held && !held { self.every = self.whole; }
        self.held = held;
    }

    /// The game's own time for its last frame. One odd frame changes little; a few alike, and the
    /// game has changed pace. Quicker is believed sooner: it's the one that would hold it back.
    fn learn(&mut self, own: f64) {
        if self.every == 0.0 { self.every = own; return; }
        self.quick = if own < self.every * 0.8 { self.quick + 1 } else { 0 };
        self.slow = if own > self.every * 1.4 { self.slow + 1 } else { 0 };
        if self.quick >= 2 || self.slow >= 4 {
            (self.every, self.quick, self.slow) = (own, 0, 0);
        } else {
            self.every += (own - self.every) * 0.1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A game that takes `takes(now)` seconds for a frame, drawn while the last is handed over, never
    /// more than three ahead of what's on the screen (as DXVK keeps it), before a screen that shows one frame each refresh from a queue
    /// of `room`. What came of the seconds from `from` to `to`: the game's frames and the screen's, a second.
    fn play(hz: f64, most: u32, from: f64, to: f64, room: usize, takes: impl Fn(f64) -> f64) -> (f64, f64) {
        play_with(Way::default(), hz, most, from, to, room, takes)
    }

    #[derive(Default)]
    struct Way {
        /// Handing a frame over takes this long whatever the queue (Gamescope's does).
        drag: f64,
        /// The game draws the next one meanwhile, instead of after.
        meanwhile: bool,
        /// Something under the layer lets this many a second through, ours counted (MangoHud's limit).
        limit: Option<f64>,
    }

    fn play_with(way: Way, hz: f64, most: u32, from: f64, to: f64, room: usize, takes: impl Fn(f64) -> f64) -> (f64, f64) {
        let mut let_by = 0.0f64;
        let refresh = 1.0 / hz;
        let mut pace = Pace::new();
        // When each queued frame reaches the screen, and when each of the game's did.
        let mut queue: VecDeque<f64> = VecDeque::new();
        let mut theirs: Vec<f64> = vec![];
        let (mut last_shown, mut now, mut came, mut blocked) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let (mut game, mut shown) = (0u32, 0u32);
        let mut n = 0usize;
        let mut drawn = 0.0f64;
        while now < to {
            let start = if way.meanwhile { drawn } else { now };
            drawn = start.max(if n >= 3 { theirs[n - 3] } else { 0.0 }) + takes(start);
            now = now.max(drawn);
            let moments = pace.frame(now - came, blocked, hz, most);
            assert!(moments.len() <= most as usize && moments.iter().all(|t| *t > 0.0 && *t <= 1.0));
            assert!(moments.windows(2).all(|w| w[0] < w[1]), "in order: {moments:?}");
            came = now;
            let start = now;
            for _ in 0..moments.len().max(1) {
                if let Some(l) = way.limit { now = now.max(let_by + 1.0 / l); let_by = now; }
                while queue.front().is_some_and(|t| *t <= now) { queue.pop_front(); }
                if queue.len() >= room { now = queue.pop_front().unwrap(); }
                last_shown = (last_shown + refresh).max((now / refresh).floor() * refresh + refresh);
                queue.push_back(last_shown);
                if last_shown >= from && last_shown < to { shown += 1; }
            }
            now += way.drag;
            theirs.push(last_shown);
            blocked = now - start;
            if came >= from { game += 1; }
            n += 1;
        }
        (game as f64 / (to - from), shown as f64 / (to - from))
    }

    fn near(a: f64, b: f64, by: f64) -> bool { (a - b).abs() <= by }

    #[test]
    fn a_game_at_the_screens_rate_is_left_alone() {
        for fps in [60.0, 75.0, 58.0, 200.0] {
            for most in 2..=4 {
                let (game, shown) = play(60.0, most, 2.0, 12.0, 4, |_| 1.0 / fps);
                assert!(near(game, f64::min(fps, 60.0), 1.0) && near(shown, game, 1.0), "{fps} fps, {most}x: {game} → {shown}");
            }
        }
    }

    #[test]
    fn a_slower_game_keeps_its_rate_and_the_screen_is_filled() {
        for (fps, most, want) in [(30.0, 2, 60.0), (30.0, 4, 60.0), (40.0, 2, 60.0), (45.0, 3, 60.0), (50.0, 2, 60.0), (20.0, 2, 40.0), (20.0, 3, 60.0), (15.0, 4, 60.0)] {
            let (game, shown) = play(60.0, most, 2.0, 12.0, 5, |_| 1.0 / fps);
            assert!(near(game, fps, 1.0), "{fps} fps, {most}x: held to {game}");
            assert!(near(shown, want, 2.0), "{fps} fps, {most}x: showed {shown}");
        }
    }

    #[test]
    fn waiting_that_doesnt_slow_the_game_isnt_taken_for_speed() {
        // It draws while its last frame is handed over: 30 fps of its own, not the 36 it'd seem.
        for (fps, drag) in [(30.0, 0.005), (30.0, 0.001), (40.0, 0.004), (24.0, 0.008)] {
            let (game, shown) = play_with(Way { drag, meanwhile: true, ..Default::default() }, 60.0, 3, 3.0, 13.0, 5, |_| 1.0 / fps);
            assert!(near(game, fps, 1.0) && shown > 57.5, "{fps} fps, {drag}: {game} → {shown}");
        }
        // At the screen's rate, or able to be: still let be.
        for fps in [60.0, 90.0] {
            let (game, _) = play_with(Way { drag: 0.004, meanwhile: true, ..Default::default() }, 60.0, 2, 3.0, 13.0, 5, |_| 1.0 / fps);
            assert!(game > 58.0, "{fps} fps: {game}");
        }
        let (game, _) = play_with(Way { drag: 0.004, meanwhile: true, ..Default::default() }, 60.0, 2, 12.0, 22.0, 5, |t| if t < 5.0 { 1.0 / 30.0 } else { 1.0 / 60.0 });
        assert!(game > 58.0, "faster since: {game}");
    }

    #[test]
    fn a_limit_our_frames_count_for_doesnt_halve_the_game() {
        // 30 a second, all told: ours would only take the place of the game's. It's tried now and then.
        for (limit, most) in [(30.0, 2), (40.0, 3), (30.0, 4)] {
            let (game, _) = play_with(Way { limit: Some(limit), ..Default::default() }, 60.0, most, 5.0, 65.0, 5, |_| 0.005);
            assert!(game > limit * 0.94, "{limit}, {most}x: {game}");
        }
    }

    #[test]
    fn a_game_that_gets_faster_is_let_go() {
        // 30 fps for five seconds, then able to do 60: it isn't kept at 30 by the frames made for it.
        for (room, most) in [(3, 2), (5, 2), (7, 4)] {
            let (game, _) = play(60.0, most, 11.0, 21.0, room, |t| if t < 5.0 { 1.0 / 30.0 } else { 1.0 / 60.0 });
            assert!(game > 58.0, "queue of {room}, {most}x: {game}");
        }
    }

    #[test]
    fn an_uneven_game_is_not_held_back() {
        // Between 14 and 30 ms a frame, and a hitch now and then.
        let takes = |t: f64| { let k = (t * 977.0).fract(); if k > 0.985 { 0.09 } else { 0.014 + 0.016 * k } };
        let alone = play(60.0, 1, 2.0, 22.0, 5, takes).0;
        let with = play(60.0, 2, 2.0, 22.0, 5, takes).0;
        assert!(with > alone * 0.96, "{alone} alone, {with} with");
    }

    #[test]
    fn a_fast_screen_has_room_for_a_sixty_fps_game() {
        let (game, shown) = play(144.0, 2, 2.0, 12.0, 5, |_| 1.0 / 60.0);
        assert!(near(game, 60.0, 1.0) && near(shown, 120.0, 3.0), "{game} → {shown}");
    }

    #[test]
    fn a_pause_starts_it_over() {
        let mut p = Pace::new();
        for _ in 0..20 { p.frame(1.0 / 30.0, 0.0, 60.0, 2); }
        assert_eq!(p.frame(1.0 / 30.0, 0.0, 60.0, 2), [0.5, 1.0]);
        assert!(p.frame(3.0, 0.0, 60.0, 2).is_empty());
    }
}

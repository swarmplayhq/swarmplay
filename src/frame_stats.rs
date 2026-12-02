//! How smooth the launcher draws: with SWARMPLAY_FRAME_STATS=1 the window logs, every five seconds
//! it was drawing, how many frames it drew and the time between them (average, 95th percentile,
//! the worst). `UI_MATRIX_VIDEO=1 scripts/ui_matrix.py` turns it on beside a video of the run.

use std::cell::RefCell;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(5);
/// A gap longer than this is the window idling (nothing moving), not a slow frame.
const IDLE: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Window {
    last: Option<Instant>,
    since: Option<Instant>,
    gaps: Vec<f32>,
}

/// Turns the logging on when SWARMPLAY_FRAME_STATS is set.
pub fn watch(ui: &crate::AppWindow) {
    if std::env::var_os("SWARMPLAY_FRAME_STATS").is_none() {
        return;
    }
    let w = RefCell::new(Window::default());
    let set = slint::ComponentHandle::window(ui).set_rendering_notifier(move |state, _| {
        if !matches!(state, slint::RenderingState::AfterRendering) {
            return;
        }
        let now = Instant::now();
        let mut w = w.borrow_mut();
        if let Some(last) = w.last {
            let gap = now - last;
            if gap < IDLE {
                w.gaps.push(gap.as_secs_f32() * 1000.0);
            }
        }
        w.last = Some(now);
        let since = *w.since.get_or_insert(now);
        if now - since >= EVERY && !w.gaps.is_empty() {
            eprintln!("{}", summary(&mut w.gaps));
            w.gaps.clear();
            w.since = Some(now);
        }
    });
    if let Err(e) = set {
        eprintln!("frame stats: {e:?}");
    }
}

/// "frames: 300 · avg 16.7 ms · p95 17.1 ms · worst 33.4 ms" (sorts `gaps`).
fn summary(gaps: &mut [f32]) -> String {
    gaps.sort_by(|a, b| a.total_cmp(b));
    let n = gaps.len();
    let avg = gaps.iter().sum::<f32>() / n as f32;
    let p95 = gaps[((n as f32 * 0.95) as usize).min(n - 1)];
    format!("frames: {n} · avg {avg:.1} ms · p95 {p95:.1} ms · worst {:.1} ms", gaps[n - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_gives_the_average_the_95th_percentile_and_the_worst_gap() {
        let mut gaps: Vec<f32> = (0..100).map(|i| if i == 50 { 40.0 } else { 16.0 }).collect();
        let s = summary(&mut gaps);
        assert_eq!(s, "frames: 100 · avg 16.2 ms · p95 16.0 ms · worst 40.0 ms");
    }
}

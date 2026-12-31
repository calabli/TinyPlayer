//! Daily watch time: how long something was playing, and in which hour.
//! Never what — no file, title or path is stored with it.
//!
//! Every tracker (the main player and each multi-view pane) reports whether
//! it is playing. Time counts once while any of them plays, so four panes
//! playing for ten minutes add ten minutes, not forty.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::history::{Store, UI_WAIT};

/// Gaps longer than this between ticks (sleep, a hung frame) aren't counted.
const MAX_STEP: f64 = 1.0;
/// Time is written in batches of about this many seconds.
const FLUSH_SECS: f64 = 30.0;
/// After the database was busy, a batch waits this long for its next try.
const RETRY_AFTER: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Clock {
    /// How many trackers are playing right now.
    playing: u32,
    last: Option<Instant>,
    /// Counted but not written yet.
    pending: BTreeMap<i64, f64>,
    /// When a batch last found the database busy.
    busy_at: Option<Instant>,
}

impl Clock {
    const fn new() -> Self {
        Self { playing: 0, last: None, pending: BTreeMap::new(), busy_at: None }
    }

    fn advance(&mut self, now: Instant, wall_secs: f64) {
        if let Some(t) = self.last {
            let elapsed = now.saturating_duration_since(t).as_secs_f64().min(MAX_STEP);
            // Local hour boundaries fall on minute boundaries, including
            // zones whose UTC offset is not a whole hour.
            let start = wall_secs - elapsed;
            let minute = (start.floor() as i64).div_euclid(60) * 60;
            let boundary = (minute + 60) as f64;
            if elapsed > 0.0 {
                *self.pending.entry(minute).or_default() += wall_secs.min(boundary) - start;
                if wall_secs > boundary {
                    *self.pending.entry(minute + 60).or_default() += wall_secs - boundary;
                }
            }
        }
        self.last = Some(now);
    }

    /// One tracker's report. `was` is what it reported last time.
    fn report(&mut self, was: bool, playing: bool, now: Instant, wall_secs: f64) {
        if was {
            self.advance(now, wall_secs);
        }
        match (was, playing) {
            (false, true) => {
                if self.playing == 0 {
                    self.last = Some(now);
                }
                self.playing += 1;
            }
            (true, false) => {
                self.playing = self.playing.saturating_sub(1);
                if self.playing == 0 {
                    self.last = None;
                }
            }
            _ => {}
        }
    }

    fn take(&mut self, force: bool) -> BTreeMap<i64, f64> {
        let waiting = self.busy_at.is_some_and(|at| at.elapsed() < RETRY_AFTER);
        if force || !waiting && self.pending.values().sum::<f64>() >= FLUSH_SECS {
            std::mem::take(&mut self.pending)
        } else {
            BTreeMap::new()
        }
    }
}

fn wall_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64())
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock::new());

fn clock() -> std::sync::MutexGuard<'static, Clock> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// One tracker's share of the clock.
#[derive(Default)]
pub struct Watcher {
    playing: bool,
}

impl Watcher {
    /// Call on every tick. Writes a batch to `store` when one is due, or
    /// right away when `flush` is set (pause, file change, exit).
    pub fn tick(&mut self, playing: bool, store: Option<&Store>, flush: bool) {
        self.report(playing, store, flush, UI_WAIT);
    }

    /// Stops counting and writes everything, waiting up to `wait` for the
    /// database: nothing tries again after this.
    pub fn end(&mut self, store: Option<&Store>, wait: Duration) {
        self.report(false, store, true, wait);
    }

    fn report(&mut self, playing: bool, store: Option<&Store>, flush: bool, wait: Duration) {
        clock().report(self.playing, playing, Instant::now(), wall_secs());
        // Stopping writes what's counted; another pane may play on.
        let flush = flush || (self.playing && !playing);
        self.playing = playing;
        if let Some(store) = store {
            write(store, flush, wait);
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if self.playing {
            clock().report(true, false, Instant::now(), wall_secs());
        }
    }
}

fn write(store: &Store, force: bool, wait: Duration) {
    let pending = clock().take(force);
    if pending.is_empty() {
        return;
    }
    let written = store.add_watch_time(pending.iter().map(|(at, secs)| (*at, *secs)), wait);
    let mut clock = clock();
    clock.busy_at = (!written).then(Instant::now);
    if !written {
        // Keep the original timestamps for the next batch.
        for (at, secs) in pending {
            *clock.pending.entry(at).or_default() += secs;
        }
    }
}

/// Writes whatever is counted so far, so the stats page is up to date.
pub fn flush(store: &Store) {
    write(store, true, UI_WAIT);
}

/// Forgets what's counted but not written (the stats were just cleared).
pub fn discard() {
    clock().pending.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, secs: f64) -> Instant {
        t0 + Duration::from_secs_f64(secs)
    }

    #[test]
    fn overlapping_players_count_once() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        c.report(false, true, t0, 0.0);
        c.report(false, true, at(t0, 0.1), 0.1);
        for i in 1..=100 {
            let t = at(t0, i as f64 * 0.5);
            c.report(true, true, t, i as f64 * 0.5);
            c.report(true, true, t, i as f64 * 0.5);
        }
        assert!((c.pending.values().sum::<f64>() - 50.0).abs() < 0.01);
    }

    #[test]
    fn paused_time_and_long_gaps_dont_count() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        c.report(false, true, t0, 0.0);
        c.report(true, true, at(t0, 0.5), 0.5);
        c.report(true, false, at(t0, 1.0), 1.0);
        // Paused for a minute, then playing again.
        c.report(false, true, at(t0, 61.0), 61.0);
        c.report(true, true, at(t0, 61.5), 61.5);
        // The machine slept for an hour.
        c.report(true, true, at(t0, 3661.5), 3661.5);
        assert!((c.pending.values().sum::<f64>() - 2.5).abs() < 0.01);
    }

    #[test]
    fn batches_wait_until_due_unless_forced() {
        let mut c = Clock::new();
        c.pending.insert(0, 10.0);
        assert!(c.take(false).is_empty());
        assert_eq!(c.take(true), BTreeMap::from([(0, 10.0)]));
        assert!(c.take(true).is_empty());
        c.pending.insert(0, 31.0);
        assert_eq!(c.take(false), BTreeMap::from([(0, 31.0)]));
    }

    #[test]
    fn a_tick_crossing_an_hour_boundary_is_split_before_flushing() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        c.report(false, true, t0, 86_399.5);
        c.report(true, false, at(t0, 1.0), 86_400.5);
        assert_eq!(c.take(true), BTreeMap::from([(86_340, 0.5), (86_400, 0.5)]));
    }

}

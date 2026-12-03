//! Daily watch time: how long something was playing, and in which hour.
//! Never what — no file, title or path is stored with it.
//!
//! Every tracker (the main player and each multi-view pane) reports whether
//! it is playing. Time counts once while any of them plays, so four panes
//! playing for ten minutes add ten minutes, not forty.

use std::sync::Mutex;
use std::time::Instant;

use crate::history::{self, Store};

/// Gaps longer than this between ticks (sleep, a hung frame) aren't counted.
const MAX_STEP: f64 = 1.0;
/// Time is written in batches of about this many seconds.
const FLUSH_SECS: f64 = 30.0;

#[derive(Default)]
struct Clock {
    /// How many trackers are playing right now.
    playing: u32,
    last: Option<Instant>,
    /// Counted but not written yet.
    pending: f64,
}

impl Clock {
    const fn new() -> Self {
        Self { playing: 0, last: None, pending: 0.0 }
    }

    fn advance(&mut self, now: Instant) {
        if let Some(t) = self.last {
            self.pending += now.saturating_duration_since(t).as_secs_f64().min(MAX_STEP);
        }
        self.last = Some(now);
    }

    /// One tracker's report. `was` is what it reported last time.
    fn report(&mut self, was: bool, playing: bool, now: Instant) {
        if was {
            self.advance(now);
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

    fn take(&mut self, force: bool) -> Option<f64> {
        if self.pending >= FLUSH_SECS || (force && self.pending > 0.0) {
            Some(std::mem::take(&mut self.pending))
        } else {
            None
        }
    }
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
        clock().report(self.playing, playing, Instant::now());
        // Stopping writes what's counted; another pane may play on.
        let flush = flush || (self.playing && !playing);
        self.playing = playing;
        if let Some(store) = store {
            write(store, flush);
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if self.playing {
            clock().report(true, false, Instant::now());
        }
    }
}

fn write(store: &Store, force: bool) {
    let Some(secs) = clock().take(force) else { return };
    if !store.add_watch_time(history::now_secs(), secs) {
        // Busy: keep it for the next batch.
        clock().pending += secs;
    }
}

/// Writes whatever is counted so far, so the stats page is up to date.
pub fn flush(store: &Store) {
    write(store, true);
}

/// Forgets what's counted but not written (the stats were just cleared).
pub fn discard() {
    clock().pending = 0.0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(t0: Instant, secs: f64) -> Instant {
        t0 + Duration::from_secs_f64(secs)
    }

    #[test]
    fn overlapping_players_count_once() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        c.report(false, true, t0);
        c.report(false, true, at(t0, 0.1));
        for i in 1..=100 {
            let t = at(t0, i as f64 * 0.5);
            c.report(true, true, t);
            c.report(true, true, t);
        }
        assert!((c.pending - 50.0).abs() < 0.01, "{}", c.pending);
    }

    #[test]
    fn paused_time_and_long_gaps_dont_count() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        c.report(false, true, t0);
        c.report(true, true, at(t0, 0.5));
        c.report(true, false, at(t0, 1.0));
        // Paused for a minute, then playing again.
        c.report(false, true, at(t0, 61.0));
        c.report(true, true, at(t0, 61.5));
        // The machine slept for an hour.
        c.report(true, true, at(t0, 3661.5));
        assert!((c.pending - 2.5).abs() < 0.01, "{}", c.pending);
    }

    #[test]
    fn batches_wait_until_due_unless_forced() {
        let mut c = Clock::new();
        c.pending = 10.0;
        assert_eq!(c.take(false), None);
        assert_eq!(c.take(true), Some(10.0));
        assert_eq!(c.take(true), None);
        c.pending = 31.0;
        assert_eq!(c.take(false), Some(31.0));
    }
}

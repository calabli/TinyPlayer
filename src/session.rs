//! Tracks the file being watched: saves its resume position and decides when
//! a play counts. All rules live here so the UI only forwards events.

use std::time::{Duration, Instant};

use crate::history::{self, Entry, Progress, ResumeMode, Saved, Settings, Store};
use crate::player::State;
use crate::replays::{Parts, Replays};
use crate::watch_time::Watcher;

/// Don't write a resume position until the viewer has actually watched this
/// long — otherwise opening a file and closing it again would wipe the
/// position saved last time.
const MIN_WATCH_BEFORE_SAVE: f64 = 5.0;
/// Positions closer than this to the start aren't worth resuming.
const MIN_RESUME_POS: f64 = 5.0;
const SAVE_EVERY_SECS: f64 = 10.0;
/// How soon a write the database was too busy for is tried again.
const RETRY_AFTER: Duration = Duration::from_secs(1);
/// Gaps longer than this between ticks (sleep, hung frame) aren't watch time.
const MAX_TICK: f64 = 1.0;
/// Between ticks, the position may move this much more than the time passed
/// accounts for and still be playback, not a seek.
const POSITION_SLACK: f64 = 0.25;
/// The file playing when TinyPlayer restarted to update, with when.
const REOPEN_KEY: &str = "reopen_after_update";
/// An update restart takes seconds; a value older than this is from a
/// relaunch that never happened, and isn't reopened on a later start.
const REOPEN_WITHIN_SECS: i64 = 600;
/// How long after start a reopened file still resumes without asking: if it
/// can't load by then (a drive not mounted yet), a later open asks as usual.
const RESUME_ONCE_FOR: Duration = Duration::from_secs(60);

/// On start: the file an update restart left to reopen, if that was just
/// now. Taken on every start, so it can't turn up on a later one.
pub fn take_reopen(store: &Store) -> Option<String> {
    let value = store.get_value(REOPEN_KEY).filter(|v| !v.is_empty())?;
    store.set_value(REOPEN_KEY, "");
    let (at, path) = value.split_once('\t')?;
    let age = at.parse::<i64>().ok().map(|at| history::now_secs() - at)?;
    ((0..REOPEN_WITHIN_SECS).contains(&age) && !path.is_empty()).then(|| path.to_owned())
}

/// What the UI should do right after a file loads.
pub enum Resume {
    None,
    /// Already seeked; tell the viewer.
    Resumed(f64),
    /// Ask the viewer first.
    Ask(f64),
}

struct Current {
    key: Option<String>,
    path: String,
    started_at: i64,
    watched: f64,
    event_id: Option<i64>,
    counted: bool,
    /// Seconds watched before counting the play is tried again.
    count_from: f64,
    since_save: f64,
    was_paused: bool,
    was_eof: bool,
    // Last known values for *this* file. mpv's state already describes the
    // next file by the time we save on a file change, so never read it then.
    title: String,
    position: f64,
    duration: f64,
    /// Play count for this file, cached so the UI doesn't query every frame.
    plays: i64,
    replays: Replays,
    /// What stands out of `replays`; None until it's worked out again.
    replayed: Option<Parts>,
}

pub struct Tracker {
    pub store: Option<Store>,
    /// There is no store, so nothing can be remembered; cleared once the viewer was told.
    pub store_failed: bool,
    pub settings: Settings,
    /// Session-only: nothing is written while this is on.
    pub incognito: bool,
    current: Option<Current>,
    last_tick: Option<Instant>,
    /// Settings the database was too busy to take, and when that was tried.
    unsaved_since: Option<Instant>,
    /// Files closed while the database was busy, oldest first.
    unsaved: Vec<Progress>,
    /// When it last was too busy for progress.
    busy_at: Option<Instant>,
    watch: Watcher,
    /// Reopened after an update restart, and since when: resumes without
    /// asking if it loads soon.
    resume_once: Option<(String, Instant)>,
}

fn is_finished(position: f64, duration: f64) -> bool {
    duration > 0.0 && position / duration >= history::FINISHED_FRACTION
}

impl Tracker {
    pub fn new() -> Self {
        let (store, store_failed) = match Store::open_default() {
            Ok(store) => (Some(store), false),
            Err(err) => {
                eprintln!("Nothing will be remembered: {err}");
                (None, true)
            }
        };
        let settings = store.as_ref().map(|s| s.load_settings()).unwrap_or_default();
        let tracker = Self { store_failed, ..Self::with(store, settings, false) };
        // If the app crashed last time, "clear on exit" never ran — do it now.
        // Not from a further window: that would wipe what the first one is using.
        if tracker.settings.clear_on_exit
            && !crate::single_instance::is_extra()
            && let Some(s) = &tracker.store {
                s.clear_history();
            }
        tracker
    }

    /// A tracker for an extra multi-view player: same rules and settings as
    /// the main one, but without the startup clean-up `new` does (that must
    /// run once per launch, not every time a pane opens).
    pub fn for_pane(settings: Settings, incognito: bool) -> Self {
        Self::with(Store::open_default().ok(), settings, incognito)
    }

    fn with(store: Option<Store>, settings: Settings, incognito: bool) -> Self {
        Self {
            store, store_failed: false, settings, incognito, current: None, last_tick: None, unsaved_since: None,
            unsaved: Vec::new(), busy_at: None, watch: Watcher::default(), resume_once: None,
        }
    }

    fn writes_enabled(&self) -> bool {
        !self.incognito && self.store.is_some()
    }

    pub fn set_incognito(&mut self, incognito: bool) {
        if self.incognito == incognito {
            return;
        }
        if incognito {
            self.save();
            self.watch.tick(false, self.store.as_ref(), true);
        }
        self.incognito = incognito;
        self.last_tick = None;
        if let Some(cur) = &mut self.current {
            cur.started_at = history::now_secs();
            cur.watched = 0.0;
            cur.event_id = None;
            cur.counted = false;
            cur.count_from = 0.0;
            cur.since_save = 0.0;
        }
    }

    /// Saves the settings without holding up the UI for long. If another
    /// window or a scan has the database, `tick` tries again a second later.
    pub fn save_settings(&mut self) {
        self.write_settings(history::UI_WAIT);
    }

    /// On exit: whatever is still unsaved goes in, waiting for the lock.
    pub fn flush_settings(&mut self) {
        if self.unsaved_since.is_some() {
            self.write_settings(history::BUSY_TIMEOUT);
        }
    }

    fn write_settings(&mut self, wait: Duration) {
        let Some(s) = &self.store else { return };
        self.unsaved_since = (!s.save_settings(&self.settings, wait)).then(Instant::now);
    }

    /// Before restarting into an update: the file to reopen on the next
    /// start. Not in private mode, which writes nothing, nor with "clear on
    /// exit", which leaves no trace of what was watched.
    pub fn reopen_after_update(&self, path: &str) {
        if let (Some(s), false) = (&self.store, self.incognito || self.settings.clear_on_exit) {
            s.set_value(REOPEN_KEY, &format!("{}\t{path}", history::now_secs()));
        }
    }

    /// This start reopens `path` after an update restart: when it loads, it
    /// picks up where it was without asking.
    pub fn resume_without_asking(&mut self, path: String) {
        self.resume_once = Some((path, Instant::now()));
    }

    /// Call when mpv reports a newly loaded file. Returns the resume action;
    /// the caller performs the seek for [`Resume::Resumed`].
    pub fn file_loaded(&mut self, state: &State) -> Resume {
        let reopened = self.resume_once.take()
            .is_some_and(|(p, at)| p == state.path && at.elapsed() < RESUME_ONCE_FOR);
        self.finish();
        let key = history::file_key(&state.path);
        let plays = match (&self.store, &key) {
            (Some(s), Some(k)) => s.play_count(k),
            _ => 0,
        };
        self.current = Some(Current {
            key: key.clone(),
            path: state.path.clone(),
            started_at: history::now_secs(),
            watched: 0.0,
            event_id: None,
            counted: false,
            count_from: 0.0,
            since_save: 0.0,
            was_paused: state.paused,
            was_eof: false,
            title: state.title.clone(),
            position: 0.0,
            duration: state.duration,
            plays,
            replays: match (&self.store, &key) {
                (Some(s), Some(k)) => Replays::load(s, k),
                _ => Replays::default(),
            },
            replayed: None,
        });
        self.last_tick = None;

        let (Some(store), Some(key)) = (&self.store, key) else { return Resume::None };
        if !self.settings.remember {
            return Resume::None;
        }
        // A position not written yet is the newer one.
        let unsaved = self.unsaved.iter().rev().filter(|p| p.key == key).find_map(|p| match p.position {
            Saved::Keep => None,
            Saved::Forget => Some(None),
            Saved::At { position, duration } => Some(Some((position, duration))),
        });
        let saved = unsaved.unwrap_or_else(|| store.position(&key).map(|Entry { position, duration, .. }| (position, duration)));
        let Some((position, duration)) = saved else { return Resume::None };
        // Kept although it was finished: starting at the end would only end it again.
        if position < MIN_RESUME_POS || is_finished(position, duration) {
            return Resume::None;
        }
        match self.settings.resume_mode {
            ResumeMode::Auto => Resume::Resumed(position),
            // Reopened after an update restart: carry on without asking.
            ResumeMode::Ask if reopened => Resume::Resumed(position),
            ResumeMode::Ask => Resume::Ask(position),
            ResumeMode::Start => Resume::None,
        }
    }

    /// Call every frame / wakeup with the latest state.
    pub fn tick(&mut self, state: &State) {
        let now = Instant::now();
        if self.unsaved_since.is_some_and(|t| now.duration_since(t) >= RETRY_AFTER) {
            self.save_settings();
        }
        if self.busy_at.is_some_and(|t| now.duration_since(t) >= RETRY_AFTER) {
            self.save();
        }
        let elapsed = self.last_tick.map(|t| now.duration_since(t).as_secs_f64());
        let dt = elapsed.map_or(0.0, |t| t.min(MAX_TICK));
        self.last_tick = Some(now);

        // Daily watch time: only that something played, never what.
        let on_file = self.current.as_ref().is_some_and(|c| c.path == state.path) && !state.idle;
        let counting = on_file && !state.paused && !state.eof && self.writes_enabled();
        self.watch.tick(counting, self.store.as_ref(), false);

        let Some(cur) = &mut self.current else { return };
        if self.incognito || state.path != cur.path || state.idle {
            return;
        }
        let from = std::mem::replace(&mut cur.position, state.position);
        cur.title.clone_from(&state.title);
        cur.duration = state.duration;
        let playing = !state.paused && !state.eof;
        if playing {
            // What was played, not how long it took: 2× speed for 10 s is 20 s
            // of the file. A bigger step is a seek past what's in between.
            let at_most = elapsed.map_or(0.0, |t| t * state.speed.max(1.0) * 1.5 + POSITION_SLACK);
            if self.settings.show_replays && cur.key.is_some() && state.position - from <= at_most {
                cur.replays.add(from, state.position, state.duration);
            }
            // Wall-clock time: 2× speed for 10 s still counts as 10 s watched.
            cur.watched += dt;
            cur.since_save += dt;
        }

        // Count the play once enough has been watched.
        if !cur.counted && state.duration > 0.0 {
            let needed = history::COUNT_AFTER_SECS.min(state.duration * 0.1).max(cur.count_from);
            if cur.watched >= needed {
                cur.counted = true;
                if let (Some(store), Some(key)) = (&self.store, &cur.key) {
                    match store.record_play(key, &cur.path, cur.started_at) {
                        Ok(event) => {
                            cur.event_id = event;
                            cur.plays += i64::from(event.is_some());
                        }
                        Err(history::NotWritten) => {
                            cur.counted = false;
                            cur.count_from = cur.watched + RETRY_AFTER.as_secs_f64();
                        }
                    }
                }
            }
        }

        let paused_now = state.paused && !cur.was_paused;
        let eof_now = state.eof && !cur.was_eof;
        cur.was_paused = state.paused;
        cur.was_eof = state.eof;
        if paused_now || eof_now || cur.since_save >= SAVE_EVERY_SECS {
            self.save();
        }
        // The length can come after the file is reported as loaded.
        if let Some(cur) = &mut self.current
            && cur.replayed.is_none() && state.duration > 0.0 {
                cur.replayed = Some(cur.replays.parts(state.duration));
            }
    }

    /// The parts of this file watched again and again. None in private mode,
    /// which hides what was watched, and when they're turned off.
    pub fn replayed(&self) -> Option<&Parts> {
        if self.incognito || !self.settings.show_replays {
            return None;
        }
        self.current.as_ref()?.replayed.as_ref()
    }

    /// Clears play counts and replayed parts, also those of the open file.
    /// Returns false if the database was busy.
    pub fn clear_play_stats(&mut self) -> bool {
        if self.store.as_ref().is_some_and(|s| !s.clear_play_stats()) {
            return false;
        }
        self.forget_replays();
        true
    }

    /// Clears resume positions. Returns false if the database was busy.
    pub fn clear_history(&mut self) -> bool {
        if self.store.as_ref().is_some_and(|s| !s.clear_history()) {
            return false;
        }
        self.forget_positions();
        true
    }

    /// Drops the positions of closed files that aren't written yet.
    pub fn forget_positions(&mut self) {
        for progress in &mut self.unsaved {
            progress.position = Saved::Keep;
        }
    }

    /// Drops what's counted for the open file but not written yet.
    pub fn forget_replays(&mut self) {
        for progress in &mut self.unsaved {
            progress.passes.clear();
            progress.watched = None;
        }
        if let Some(cur) = &mut self.current {
            cur.replays = Replays::default();
            cur.replayed = None;
        }
    }

    /// What the open file leaves behind as things stand, or None if nothing.
    fn progress(&self) -> Option<Progress> {
        let cur = self.current.as_ref().filter(|_| self.writes_enabled())?;
        let key = cur.key.clone()?;
        let (pos, duration) = (cur.position, cur.duration);
        let too_short = duration > 0.0 && duration < self.settings.min_duration as f64;
        let finished = cur.was_eof || is_finished(pos, duration);
        let position = if !self.settings.remember || cur.watched < MIN_WATCH_BEFORE_SAVE {
            Saved::Keep
        } else if too_short || (finished && self.settings.clear_finished) || pos < MIN_RESUME_POS {
            Saved::Forget
        } else {
            Saved::At { position: pos, duration }
        };
        let watched = cur.event_id.map(|id| (id, cur.watched));
        let passes = cur.replays.pending().to_vec();
        if position == Saved::Keep && watched.is_none() && passes.is_empty() {
            return None;
        }
        Some(Progress { key, path: cur.path.clone(), title: cur.title.clone(), position, watched, passes, at: history::now_secs() })
    }

    /// Writes how far the open file has come, and whatever had to wait. If
    /// the database is busy, `tick` tries again.
    fn save(&mut self) {
        if let Some(cur) = &mut self.current {
            cur.since_save = 0.0;
        }
        let progress = self.progress();
        self.write_progress(progress, false, history::UI_WAIT);
    }

    /// `closing`: the file won't be saved again, so what can't be written now is kept.
    fn write_progress(&mut self, progress: Option<Progress>, closing: bool, wait: Duration) {
        let open = progress.is_some();
        self.unsaved.extend(progress);
        self.busy_at = None;
        let Some(store) = self.store.as_ref().filter(|_| !self.unsaved.is_empty()) else { return };
        match store.save_progress(&self.unsaved, wait) {
            Ok(mut counts) => {
                self.unsaved.clear();
                if open && let (Some(Some(counts)), Some(cur)) = (counts.pop(), &mut self.current) {
                    cur.replays.written(counts);
                    cur.replayed = None;
                }
            }
            Err(history::NotWritten) => {
                self.busy_at = Some(Instant::now());
                if open && !closing {
                    // It has more to say by the next try.
                    self.unsaved.pop();
                }
            }
        }
    }

    /// Something waits for the database, so `tick` must run again soon.
    pub fn waits_for_database(&self) -> bool {
        self.busy_at.is_some() || self.unsaved_since.is_some()
    }

    /// Saves and closes the current session (file change).
    pub fn finish(&mut self) {
        self.close(history::UI_WAIT);
        self.watch.tick(false, self.store.as_ref(), true);
    }

    /// Like [`Self::finish`] when nothing can be tried again later: on exit,
    /// or before the file moves.
    pub fn finish_now(&mut self) {
        self.close(history::BUSY_TIMEOUT);
        // One long wait is enough; a database still busy then stays so.
        let wait = if self.busy_at.is_some() { Duration::ZERO } else { history::BUSY_TIMEOUT };
        self.watch.end(self.store.as_ref(), wait);
    }

    fn close(&mut self, wait: Duration) {
        let progress = self.progress();
        self.write_progress(progress, true, wait);
        self.current = None;
    }

    /// Call once on shutdown.
    pub fn shutdown(&mut self) {
        self.finish_now();
        // The window that ends the session clears; a further one closing
        // while the first plays on mustn't.
        if self.settings.clear_on_exit
            && !crate::single_instance::is_extra()
            && let Some(s) = &self.store {
                s.clear_history();
            }
    }

    pub fn recent(&self, n: usize) -> Vec<Entry> {
        self.store.as_ref().map(|s| s.recent(n)).unwrap_or_default()
    }

    /// (saved positions, total plays)
    pub fn stats(&self) -> (i64, i64) {
        self.store.as_ref().map_or((0, 0), |s| (s.history_count(), s.total_plays()))
    }

    pub fn current_play_count(&self) -> i64 {
        self.current.as_ref().map_or(0, |c| c.plays)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn the_file_playing_at_an_update_restart_reopens_where_it_was() {
        let dir = TestDir::new("reopen");
        let file = dir.join("video.mp4");
        std::fs::write(&file, b"sample").unwrap();
        let path = file.to_string_lossy().into_owned();
        let key = history::file_key(&path).unwrap();
        // Even when it would otherwise ask first.
        let settings = Settings { remember: true, resume_mode: ResumeMode::Ask, ..Settings::default() };
        let mut tracker = Tracker::with(Some(Store::open(std::path::Path::new(":memory:")).unwrap()), settings, false);
        tracker.store.as_ref().unwrap().save_position(&key, &path, "video", 90.0, 600.0);
        let reopen = |t: &Tracker| take_reopen(t.store.as_ref().unwrap());
        tracker.reopen_after_update(&path);

        assert_eq!(reopen(&tracker).as_deref(), Some(path.as_str()));
        assert_eq!(reopen(&tracker), None, "only once");
        tracker.resume_without_asking(path.clone());
        let state = State { path: path.clone(), duration: 600.0, ..Default::default() };
        assert!(matches!(tracker.file_loaded(&state), Resume::Resumed(p) if p == 90.0));
        // Opening it again later asks, as usual.
        assert!(matches!(tracker.file_loaded(&state), Resume::Ask(_)));

        // "Restart" (from the beginning) still wins.
        tracker.settings.resume_mode = ResumeMode::Start;
        tracker.resume_without_asking(path.clone());
        assert!(matches!(tracker.file_loaded(&state), Resume::None));
        tracker.settings.resume_mode = ResumeMode::Ask;

        // Another file loading first uses up the flag.
        tracker.resume_without_asking("elsewhere.mp4".into());
        assert!(matches!(tracker.file_loaded(&state), Resume::Ask(_)));
        // A reopen that couldn't load in time (a drive not mounted yet)
        // doesn't skip the question when the file is opened much later.
        tracker.resume_once = Some((path.clone(), Instant::now() - RESUME_ONCE_FOR - Duration::from_secs(1)));
        assert!(matches!(tracker.file_loaded(&state), Resume::Ask(_)));

        // A value left by a relaunch that never happened is too old.
        let s = tracker.store.as_ref().unwrap();
        s.set_value(REOPEN_KEY, &format!("{}\t{path}", history::now_secs() - REOPEN_WITHIN_SECS - 1));
        assert_eq!(reopen(&tracker), None);
        // Private mode and "clear on exit" leave nothing behind.
        tracker.incognito = true;
        tracker.reopen_after_update(&path);
        assert_eq!(reopen(&tracker), None);
        tracker.incognito = false;
        tracker.settings.clear_on_exit = true;
        tracker.reopen_after_update(&path);
        assert_eq!(reopen(&tracker), None);
    }

    /// Plays from `from` to `to` in ticks of a second, after a seek there.
    fn play(tracker: &mut Tracker, state: &mut State, from: u32, to: u32) {
        for t in from..=to {
            state.position = f64::from(t);
            tracker.last_tick = Some(Instant::now() - Duration::from_secs(1));
            tracker.tick(state);
        }
    }

    #[test]
    fn parts_played_again_and_again_are_counted_but_not_what_is_skipped() {
        let dir = TestDir::new("replayed");
        let file = dir.join("video.mp4");
        std::fs::write(&file, b"sample").unwrap();
        let path = file.to_string_lossy().into_owned();
        let key = history::file_key(&path).unwrap();
        let mut tracker = Tracker::with(Some(Store::open(std::path::Path::new(":memory:")).unwrap()), Settings::default(), false);
        let mut state = State { path, duration: 1200.0, speed: 1.0, ..Default::default() };
        let saved = |t: &Tracker, sec: usize| t.store.as_ref().unwrap().replays(&key).get(sec).copied().unwrap_or(0);
        let parts = |t: &Tracker| t.replayed().map_or(0, |p| p.list.len());

        tracker.file_loaded(&state);
        play(&mut tracker, &mut state, 300, 330);
        play(&mut tracker, &mut state, 300, 330);
        tracker.finish();
        assert_eq!((saved(&tracker, 310), saved(&tracker, 100), saved(&tracker, 340)), (200, 0, 0));

        // Counted on top of what was saved, and shown while it still plays.
        tracker.file_loaded(&state);
        play(&mut tracker, &mut state, 300, 330);
        state.paused = true;
        tracker.tick(&state);
        state.paused = false;
        assert_eq!((saved(&tracker, 310), parts(&tracker)), (300, 1));

        // Neither recorded nor shown in private mode or when turned off.
        tracker.set_incognito(true);
        play(&mut tracker, &mut state, 300, 330);
        assert!(tracker.replayed().is_none());
        tracker.set_incognito(false);
        tracker.settings.show_replays = false;
        play(&mut tracker, &mut state, 300, 330);
        assert!(tracker.replayed().is_none());
        tracker.settings.show_replays = true;
        tracker.finish();
        assert_eq!(saved(&tracker, 310), 300);

        // Clearing forgets the open file's too, also what isn't written yet.
        tracker.file_loaded(&state);
        play(&mut tracker, &mut state, 300, 305);
        tracker.clear_play_stats();
        tracker.tick(&state);
        assert_eq!(parts(&tracker), 0);
        tracker.finish();
        assert_eq!(saved(&tracker, 302), 0);
    }

    #[test]
    fn leaving_private_mode_does_not_save_private_progress() {
        let dir = TestDir::new("private");
        let file = dir.join("video.mp4");
        std::fs::write(&file, b"sample").unwrap();
        let path = file.to_string_lossy().into_owned();
        let key = history::file_key(&path).unwrap();
        let settings = Settings { remember: true, ..Settings::default() };
        let mut tracker = Tracker::with(Some(Store::open(std::path::Path::new(":memory:")).unwrap()), settings, false);
        tracker.set_incognito(true);
        let state = State { path, position: 90.0, duration: 600.0, ..Default::default() };
        tracker.file_loaded(&state);
        for _ in 0..6 {
            tracker.last_tick = Some(Instant::now() - Duration::from_secs(1));
            tracker.tick(&state);
        }
        tracker.set_incognito(false);
        tracker.finish();
        assert!(tracker.store.as_ref().unwrap().position(&key).is_none());
    }

    #[test]
    fn progress_waits_for_a_busy_database_and_then_goes_in() {
        let dir = TestDir::new("busy-progress");
        let files = ["a.mp4", "b.mp4"].map(|name| {
            let file = dir.join(name);
            std::fs::write(&file, name).unwrap();
            file.to_string_lossy().into_owned()
        });
        let keys = files.each_ref().map(|path| history::file_key(path).unwrap());
        let db = dir.join("t.db");
        let settings = Settings { remember: true, min_duration: 0, resume_mode: ResumeMode::Ask, ..Settings::default() };
        let mut tracker = Tracker::with(Some(Store::open(&db).unwrap()), settings, false);
        let position = |t: &Tracker, key: &str| t.store.as_ref().unwrap().position(key).map(|e| e.position);
        let mut state = State { path: files[0].clone(), duration: 1200.0, speed: 1.0, ..Default::default() };
        tracker.file_loaded(&state);
        play(&mut tracker, &mut state, 300, 320);

        let other = rusqlite::Connection::open(&db).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        tracker.finish();
        assert!(tracker.waits_for_database());
        let before = position(&tracker, &keys[0]);
        // Opened again before it could be written: still where it was left.
        assert!(matches!(tracker.file_loaded(&state), Resume::Ask(p) if p == 320.0));
        let mut next = State { path: files[1].clone(), duration: 1200.0, speed: 1.0, ..Default::default() };
        tracker.file_loaded(&next);
        play(&mut tracker, &mut next, 100, 108);
        assert_eq!(position(&tracker, &keys[0]), before);

        other.execute_batch("COMMIT").unwrap();
        tracker.finish();
        assert!(!tracker.waits_for_database());
        assert_eq!(position(&tracker, &keys[0]), Some(320.0));
        assert_eq!(position(&tracker, &keys[1]), Some(108.0));
        assert_eq!(tracker.store.as_ref().unwrap().replays(&keys[0])[310], 100);
    }

    #[test]
    fn a_finished_video_that_keeps_its_position_starts_over() {
        let dir = TestDir::new("finished");
        let file = dir.join("video.mp4");
        std::fs::write(&file, b"sample").unwrap();
        let path = file.to_string_lossy().into_owned();
        let key = history::file_key(&path).unwrap();
        let settings = Settings { remember: true, clear_finished: false, resume_mode: ResumeMode::Auto, ..Settings::default() };
        let mut tracker = Tracker::with(Some(Store::open(std::path::Path::new(":memory:")).unwrap()), settings, false);
        let state = State { path: path.clone(), duration: 600.0, ..Default::default() };
        let mut left_at = |position| {
            tracker.store.as_ref().unwrap().save_position(&key, &path, "video", position, 600.0);
            tracker.file_loaded(&state)
        };
        assert!(matches!(left_at(600.0), Resume::None));
        assert!(matches!(left_at(300.0), Resume::Resumed(p) if p == 300.0));
    }
}

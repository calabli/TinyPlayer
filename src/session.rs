//! Tracks the file being watched: saves its resume position and decides when
//! a play counts. All rules live here so the UI only forwards events.

use std::time::Instant;

use crate::history::{self, Entry, ResumeMode, Settings, Store};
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
const RESUME_ONCE_FOR: std::time::Duration = std::time::Duration::from_secs(60);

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
    pub settings: Settings,
    /// Session-only: nothing is written while this is on.
    pub incognito: bool,
    current: Option<Current>,
    last_tick: Option<Instant>,
    /// Settings the database was too busy to take, and when that was tried.
    unsaved_since: Option<Instant>,
    watch: Watcher,
    /// Reopened after an update restart, and since when: resumes without
    /// asking if it loads soon.
    resume_once: Option<(String, Instant)>,
}

impl Tracker {
    pub fn new() -> Self {
        let store = Store::open_default().ok();
        let settings = store.as_ref().map(|s| s.load_settings()).unwrap_or_default();
        let tracker = Self { store, settings, incognito: false, current: None, last_tick: None, unsaved_since: None, watch: Watcher::default(), resume_once: None };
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
        Self { store: Store::open_default().ok(), settings, incognito, current: None, last_tick: None, unsaved_since: None, watch: Watcher::default(), resume_once: None }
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
            cur.since_save = 0.0;
        }
    }

    /// Saves the settings without holding up the UI for long. If another
    /// window or a scan has the database, `tick` tries again a second later.
    pub fn save_settings(&mut self) {
        self.write_settings(history::SETTINGS_WAIT);
    }

    /// On exit: whatever is still unsaved goes in, waiting for the lock.
    pub fn flush_settings(&mut self) {
        if self.unsaved_since.is_some() {
            self.write_settings(history::BUSY_TIMEOUT);
        }
    }

    fn write_settings(&mut self, wait: std::time::Duration) {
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
        let Some(Entry { position, .. }) = store.position(&key) else { return Resume::None };
        if position < MIN_RESUME_POS {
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
        if self.unsaved_since.is_some_and(|t| now.duration_since(t).as_secs_f64() >= 1.0) {
            self.save_settings();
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
            let needed = history::COUNT_AFTER_SECS.min(state.duration * 0.1);
            if cur.watched >= needed {
                cur.counted = true;
                if let (Some(store), Some(key)) = (&self.store, &cur.key) {
                    cur.event_id = store.record_play(key, &cur.path, cur.started_at);
                    if cur.event_id.is_some() {
                        cur.plays += 1;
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
    pub fn clear_play_stats(&mut self) {
        if let Some(s) = &self.store {
            s.clear_play_stats();
        }
        self.forget_replays();
    }

    /// Drops what's counted for the open file but not written yet.
    pub fn forget_replays(&mut self) {
        if let Some(cur) = &mut self.current {
            cur.replays = Replays::default();
            cur.replayed = None;
        }
    }

    /// Writes the current position (or forgets it, per the settings).
    fn save(&mut self) {
        let writes = self.writes_enabled();
        let (remember, min_duration, clear_finished) =
            (self.settings.remember, self.settings.min_duration, self.settings.clear_finished);
        let Some(cur) = &mut self.current else { return };
        cur.since_save = 0.0;
        let (Some(store), true) = (&self.store, writes) else { return };
        if let Some(id) = cur.event_id {
            store.update_watched(id, cur.watched);
        }
        let Some(key) = &cur.key else { return };
        if cur.replays.save(store, key) {
            cur.replayed = None;
        }
        if !remember || cur.watched < MIN_WATCH_BEFORE_SAVE {
            return;
        }
        let (pos, dur) = (cur.position, cur.duration);
        let too_short = dur > 0.0 && dur < min_duration as f64;
        let finished = cur.was_eof || (dur > 0.0 && pos / dur >= history::FINISHED_FRACTION);
        if too_short || (finished && clear_finished) || pos < MIN_RESUME_POS {
            store.forget(key);
        } else {
            store.save_position(key, &cur.path, &cur.title, pos, dur);
        }
    }

    /// Saves and closes the current session (file change or exit).
    pub fn finish(&mut self) {
        if self.current.is_some() {
            self.save();
        }
        self.current = None;
        self.watch.tick(false, self.store.as_ref(), true);
    }

    /// Call once on shutdown.
    pub fn shutdown(&mut self) {
        self.finish();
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
        let mut tracker = Tracker {
            store: Some(Store::open(std::path::Path::new(":memory:")).unwrap()),
            // Even when it would otherwise ask first.
            settings: Settings { remember: true, resume_mode: ResumeMode::Ask, ..Settings::default() },
            incognito: false,
            current: None,
            last_tick: None,
            unsaved_since: None,
            watch: Watcher::default(),
            resume_once: None,
        };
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
        tracker.resume_once = Some((path.clone(), Instant::now() - RESUME_ONCE_FOR - std::time::Duration::from_secs(1)));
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
            tracker.last_tick = Some(Instant::now() - std::time::Duration::from_secs(1));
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
        let mut tracker = Tracker {
            store: Some(Store::open(std::path::Path::new(":memory:")).unwrap()),
            settings: Settings::default(),
            incognito: false,
            current: None,
            last_tick: None,
            unsaved_since: None,
            watch: Watcher::default(),
            resume_once: None,
        };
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
        let mut tracker = Tracker {
            store: Some(Store::open(std::path::Path::new(":memory:")).unwrap()),
            settings: Settings { remember: true, ..Settings::default() },
            incognito: false,
            current: None,
            last_tick: None,
            unsaved_since: None,
            watch: Watcher::default(),
            resume_once: None,
        };
        tracker.set_incognito(true);
        let state = State { path, position: 90.0, duration: 600.0, ..Default::default() };
        tracker.file_loaded(&state);
        for _ in 0..6 {
            tracker.last_tick = Some(Instant::now() - std::time::Duration::from_secs(1));
            tracker.tick(&state);
        }
        tracker.set_incognito(false);
        tracker.finish();
        assert!(tracker.store.as_ref().unwrap().position(&key).is_none());
    }
}

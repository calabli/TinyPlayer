//! Reads playlist sort keys, visible durations and the list's totals off the
//! UI thread.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::playlist::{Item, Playlist, natural_cmp};
use crate::probe::DurationProbe;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SortBy {
    Name,
    Size,
    Duration,
}

/// The whole list's length and size, from what has been measured so far.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Totals {
    pub(super) seconds: f64,
    pub(super) bytes: u64,
    /// Files whose duration or size isn't known (yet, or at all: streams,
    /// missing files, ones the probe can't read).
    pub(super) unknown: usize,
    /// Still measuring: the sums will grow.
    pub(super) measuring: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Sort {
    pub(super) by: SortBy,
    pub(super) descending: bool,
}

enum Measured {
    Bytes(Option<u64>),
    Seconds(Option<f64>),
}

struct Scan {
    rx: Receiver<(String, Measured)>,
    stop: Arc<AtomicBool>,
    sort: Option<(Sort, u64)>,
    /// Rows in view, measured ahead of the rest; None when the scan reads
    /// no durations.
    urgent: Option<Arc<Mutex<Vec<String>>>>,
}

impl Scan {
    fn hurry(&self, paths: Vec<String>) {
        if let Some(urgent) = &self.urgent {
            *urgent.lock().unwrap_or_else(|e| e.into_inner()) = paths;
        }
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }
}

/// A hover card's size older than this is read again, so a file that is still
/// being copied or was replaced shows its size now.
const HOVER_SIZE_FRESH: Duration = Duration::from_secs(5);

/// Reads file sizes for the hover card on a thread of its own: a stat on a
/// sleeping or vanished network share can block for seconds.
struct SizeReader {
    ask: Sender<String>,
    answers: Receiver<(String, Option<u64>)>,
}

impl SizeReader {
    fn spawn(ctx: &egui::Context) -> Option<Self> {
        let (ask, questions) = mpsc::channel::<String>();
        let (tell, answers) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::Builder::new().name("playlist-size".into()).spawn(move || {
            for path in questions {
                let size = std::fs::metadata(Path::new(&path)).ok().filter(|m| m.is_file()).map(|m| m.len());
                if tell.send((path, size)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        }).map_err(|e| eprintln!("Cannot start playlist metadata reader: {e}")).ok()?;
        Some(Self { ask, answers })
    }
}

#[derive(Default)]
pub(super) struct PlaylistMetadata {
    durations: HashMap<String, Option<f64>>,
    /// The hover card, totals and sorting share the same measurement.
    sizes: HashMap<String, (Option<u64>, Instant)>,
    /// Paths handed to the reader and not answered yet.
    hover_asked: HashSet<String>,
    reader: Option<SizeReader>,
    scan: Option<Scan>,
    generation: Option<u64>,
    occurrences: HashMap<String, usize>,
    sums: Totals,
    scheduled: bool,
}

impl PlaylistMetadata {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn set_playing_duration(&mut self, path: &str, secs: f64) {
        if secs.is_finite() && secs > 0.0 && self.duration(path) != Some(secs) {
            self.accept(path.to_owned(), Measured::Seconds(Some(secs)));
        }
    }

    pub(super) fn duration(&self, path: &str) -> Option<f64> {
        self.durations.get(path).copied().flatten()
    }

    /// The file's size for the top bar and hover card, as last read; None for streams,
    /// missing files and sizes not read yet. Reads it in the background when
    /// unknown or a few seconds old, and repaints when it's in.
    pub(super) fn size(&mut self, ctx: &egui::Context, path: &str) -> Option<u64> {
        if !crate::library_ui::is_local_file(path) {
            return None;
        }
        let known = self.sizes.get(path).copied();
        let fresh = known.is_some_and(|(_, at)| at.elapsed() < HOVER_SIZE_FRESH);
        if let Some((_, at)) = known && fresh {
            ctx.request_repaint_after(HOVER_SIZE_FRESH.saturating_sub(at.elapsed()));
        }
        if !fresh && !self.hover_asked.contains(path) {
            if self.reader.is_none() {
                self.reader = SizeReader::spawn(ctx);
            }
            if self.reader.as_ref().is_some_and(|r| r.ask.send(path.to_owned()).is_ok()) {
                self.hover_asked.insert(path.to_owned());
            }
        }
        known.and_then(|(size, _)| size)
    }

    /// Takes in the sizes the reader has answered.
    fn take_sizes(&mut self) {
        while let Some((path, size)) = self.reader.as_ref().and_then(|r| r.answers.try_recv().ok()) {
            self.hover_asked.remove(&path);
            self.accept(path, Measured::Bytes(size));
        }
    }

    pub(super) fn sorting(&self) -> bool {
        self.scan.as_ref().is_some_and(|scan| scan.sort.is_some())
    }

    pub(super) fn cancel_sort(&mut self) {
        if self.sorting() {
            self.scan = None;
            self.scheduled = false;
        }
    }

    /// Measures the rows in view first, then the rest of the list for its totals.
    pub(super) fn request_visible(&mut self, ctx: &egui::Context, visible: &[Item], all: &[Item]) {
        if self.scan.is_none() && self.scheduled {
            return;
        }
        let paths = visible.iter().filter(|i| !self.durations.contains_key(&i.path))
            .map(|i| i.path.clone()).collect::<Vec<_>>();
        if let Some(scan) = &self.scan {
            scan.hurry(paths);
            return;
        }
        if !paths.is_empty() {
            self.scan = start_scan(ctx, paths, Measure::DURATIONS, None);
            return;
        }
        let paths = all.iter()
            .filter(|i| !self.durations.contains_key(&i.path) || !self.sizes.contains_key(&i.path))
            .map(|i| i.path.clone()).collect::<Vec<_>>();
        if !paths.is_empty() {
            self.scan = start_scan(ctx, paths, Measure::BOTH, None);
            self.scheduled = self.scan.is_some();
        } else {
            self.scheduled = true;
        }
    }

    /// Rebuild once per queue edit, then update only the path that changed.
    pub(super) fn totals(&mut self, playlist: &Playlist) -> Totals {
        if self.generation != Some(playlist.generation()) {
            self.generation = Some(playlist.generation());
            self.scheduled = false;
            self.sums = Totals::default();
            self.occurrences.clear();
            for item in &playlist.items {
                *self.occurrences.entry(item.path.clone()).or_default() += 1;
                let (secs, bytes, unknown) = self.contribution(&item.path);
                self.sums.seconds += secs;
                self.sums.bytes += bytes;
                self.sums.unknown += unknown;
            }
        }
        Totals { measuring: self.scan.is_some(), ..self.sums }
    }

    fn contribution(&self, path: &str) -> (f64, u64, usize) {
        let seconds = self.duration(path);
        let bytes = self.sizes.get(path).and_then(|v| v.0);
        (seconds.unwrap_or_default(), bytes.unwrap_or_default(), usize::from(seconds.is_none() || bytes.is_none()))
    }

    fn accept(&mut self, path: String, value: Measured) {
        let old = self.contribution(&path);
        match value {
            Measured::Bytes(size) => { self.sizes.insert(path.clone(), (size, Instant::now())); }
            Measured::Seconds(seconds) => {
                if seconds.is_some() || !self.durations.contains_key(&path) {
                    self.durations.insert(path.clone(), seconds);
                }
            }
        }
        if let Some(&n) = self.occurrences.get(&path) {
            let new = self.contribution(&path);
            self.sums.seconds += (new.0 - old.0) * n as f64;
            self.sums.bytes = self.sums.bytes - old.1 * n as u64 + new.1 * n as u64;
            self.sums.unknown = self.sums.unknown - old.2 * n + new.2 * n;
        }
    }

    /// Returns true if the list was sorted immediately using known values.
    pub(super) fn sort(&mut self, ctx: &egui::Context, playlist: &mut Playlist, sort: Sort) -> bool {
        self.scan = None;
        self.scheduled = false;
        let paths = playlist.items.iter().filter(|i| match sort.by {
            SortBy::Name => false,
            SortBy::Size => !i.path.contains("://") && self.sizes.get(&i.path)
                .is_none_or(|(size, at)| size.is_none() || at.elapsed() >= HOVER_SIZE_FRESH),
            SortBy::Duration => !self.durations.contains_key(&i.path),
        }).map(|i| i.path.clone()).collect::<Vec<_>>();
        if paths.is_empty() {
            self.apply_sort(playlist, sort);
            return true;
        }
        let what = if sort.by == SortBy::Size { Measure::SIZES } else { Measure::DURATIONS };
        self.scan = start_scan(ctx, paths, what, Some((sort, playlist.generation())));
        false
    }

    /// Returns true when a background sort has been applied.
    pub(super) fn poll(&mut self, ctx: &egui::Context, playlist: &mut Playlist) -> bool {
        self.take_sizes();
        let Some(scan) = self.scan.take() else { return false };
        if scan.sort.is_some_and(|(_, generation)| generation != playlist.generation()) {
            self.scan = None;
            return false;
        }
        for _ in 0..512 {
            match scan.rx.try_recv() {
                Ok((path, value)) => self.accept(path, value),
                Err(TryRecvError::Empty) => {
                    self.scan = Some(scan);
                    return false;
                }
                Err(TryRecvError::Disconnected) => {
                    let sort = scan.sort.map(|(sort, _)| sort);
                    self.scan = None;
                    if let Some(sort) = sort {
                        self.apply_sort(playlist, sort);
                        return true;
                    }
                    return false;
                }
            }
        }
        self.scan = Some(scan);
        ctx.request_repaint();
        false
    }

    fn apply_sort(&self, playlist: &mut Playlist, sort: Sort) {
        playlist.sort(|a, b| {
            let direction = |order: Ordering| if sort.descending { order.reverse() } else { order };
            match sort.by {
                SortBy::Name => direction(natural_cmp(&a.title, &b.title)),
                SortBy::Size => compare_known(
                    self.sizes.get(&a.path).and_then(|v| v.0),
                    self.sizes.get(&b.path).and_then(|v| v.0), u64::cmp, direction,
                ),
                SortBy::Duration => compare_known(
                    self.duration(&a.path), self.duration(&b.path), f64::total_cmp, direction,
                ),
            }.then_with(|| natural_cmp(&a.title, &b.title))
        });
    }
}

fn compare_known<T>(
    a: Option<T>, b: Option<T>, cmp: impl Fn(&T, &T) -> Ordering, direction: impl Fn(Ordering) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => direction(cmp(&a, &b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// What a scan reads of each file.
#[derive(Clone, Copy)]
struct Measure {
    sizes: bool,
    durations: bool,
}

impl Measure {
    const SIZES: Self = Self { sizes: true, durations: false };
    const DURATIONS: Self = Self { sizes: false, durations: true };
    const BOTH: Self = Self { sizes: true, durations: true };
}

fn start_scan(ctx: &egui::Context, paths: Vec<String>, what: Measure, sort: Option<(Sort, u64)>) -> Option<Scan> {
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    let urgent = what.durations.then(|| Arc::new(Mutex::new(Vec::new())));
    let first = urgent.clone();
    let ctx = ctx.clone();
    std::thread::Builder::new().name("playlist-metadata".into()).spawn(move || {
        let mut prober = what.durations.then(DurationProbe::new).and_then(Result::ok);
        let mut last_repaint = Instant::now();
        let mut paths = paths.into_iter();
        let mut done = HashSet::new();
        while let Some(path) = next_path(first.as_deref(), &mut paths, &mut done) {
            if cancelled.load(AtomicOrdering::Relaxed) {
                break;
            }
            let file = if path.contains("://") { None } else { std::fs::metadata(Path::new(&path)).ok().filter(|m| m.is_file()) };
            if what.sizes && tx.send((path.clone(), Measured::Bytes(file.as_ref().map(|m| m.len())))).is_err() {
                break;
            }
            if what.durations {
                let secs = file.and_then(|_| prober.as_mut()?.duration(&path, &cancelled));
                if tx.send((path, Measured::Seconds(secs))).is_err() {
                    break;
                }
            }
            if last_repaint.elapsed() >= Duration::from_millis(100) {
                ctx.request_repaint();
                last_repaint = Instant::now();
            }
        }
        drop(tx);
        ctx.request_repaint();
    }).map_err(|e| eprintln!("Cannot start playlist metadata reader: {e}")).ok()?;
    Some(Scan { rx, stop, sort, urgent })
}

/// The next path to measure, each once: a row in view, else the next in line.
fn next_path(
    urgent: Option<&Mutex<Vec<String>>>, rest: &mut impl Iterator<Item = String>, done: &mut HashSet<String>,
) -> Option<String> {
    let seen = urgent.and_then(|u| {
        u.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|p| !done.contains(*p)).cloned()
    });
    let path = seen.or_else(|| rest.find(|p| !done.contains(p)))?;
    done.insert(path.clone());
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::LoopMode;

    #[test]
    fn duration_and_size_sort_keep_unknowns_last_in_both_directions() {
        let paths: Vec<String> = ["short.mp4", "unknown.mp4", "long.mp4"].map(str::to_owned).to_vec();
        let mut playlist = Playlist::new(LoopMode::Off, false);
        playlist.set_files(&paths, false);
        let metadata = PlaylistMetadata {
            durations: HashMap::from([(paths[0].clone(), Some(30.0)), (paths[2].clone(), Some(60.0))]),
            sizes: HashMap::from([(paths[0].clone(), (Some(500), Instant::now())), (paths[2].clone(), (Some(100), Instant::now()))]),
            ..PlaylistMetadata::default()
        };
        metadata.apply_sort(&mut playlist, Sort { by: SortBy::Duration, descending: true });
        assert_eq!(playlist.items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["long.mp4", "short.mp4", "unknown.mp4"]);
        metadata.apply_sort(&mut playlist, Sort { by: SortBy::Size, descending: true });
        assert_eq!(playlist.items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["short.mp4", "long.mp4", "unknown.mp4"]);
        metadata.apply_sort(&mut playlist, Sort { by: SortBy::Size, descending: false });
        assert_eq!(playlist.items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["long.mp4", "short.mp4", "unknown.mp4"]);
        assert_eq!(playlist.current, Some(1));
    }

    #[test]
    fn totals_sum_what_is_known_and_count_the_rest() {
        let paths: Vec<String> = ["a.mp4", "b.mp4", "c.mp4"].map(str::to_owned).to_vec();
        let mut playlist = Playlist::new(LoopMode::Off, false);
        playlist.set_files(&paths, false);
        let mut metadata = PlaylistMetadata {
            durations: HashMap::from([(paths[0].clone(), Some(30.0)), (paths[1].clone(), Some(90.5)), (paths[2].clone(), None)]),
            sizes: HashMap::from([(paths[0].clone(), (Some(500), Instant::now())), (paths[1].clone(), (Some(100), Instant::now()))]),
            ..PlaylistMetadata::default()
        };
        assert_eq!(metadata.totals(&playlist), Totals { seconds: 120.5, bytes: 600, unknown: 1, measuring: false });
        assert_eq!(PlaylistMetadata::default().totals(&playlist).unknown, 3);
    }

    #[test]
    fn rows_in_view_go_ahead_of_the_rest_and_nothing_is_read_twice() {
        let names = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let urgent = Mutex::new(Vec::new());
        let mut rest = names("a b c d e").into_iter();
        let mut done = HashSet::new();
        let mut next = |view: Option<&str>| {
            if let Some(view) = view {
                *urgent.lock().unwrap() = names(view);
            }
            next_path(Some(&urgent), &mut rest, &mut done)
        };
        let order = [next(None), next(Some("d e")), next(None), next(Some("c")), next(None), next(None)];
        assert_eq!(order.map(Option::unwrap_or_default), ["a", "d", "e", "c", "b", ""]);
    }

    #[test]
    fn hover_sizes_are_read_in_the_background_and_refreshed() {
        let dir = std::env::temp_dir().join(format!("tp-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.mp4");
        std::fs::write(&file, [0u8; 1234]).unwrap();
        let path = file.to_string_lossy().into_owned();
        let ctx = egui::Context::default();
        let mut metadata = PlaylistMetadata::default();
        // Asks until the reader answers; returns what the card then shows.
        let settle = |m: &mut PlaylistMetadata, p: &str| {
            for _ in 0..200 {
                m.take_sizes();
                if !m.hover_asked.contains(p) {
                    return m.size(&ctx, p);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no answer for {p}");
        };

        assert_eq!(metadata.size(&ctx, &path), None, "not read yet");
        assert_eq!(settle(&mut metadata, &path), Some(1234));
        // Fresh: kept, not asked again.
        std::fs::write(&file, [0u8; 10]).unwrap();
        assert_eq!(metadata.size(&ctx, &path), Some(1234));
        assert!(metadata.hover_asked.is_empty());
        // A few seconds old: read again, showing the old size meanwhile.
        metadata.sizes.get_mut(&path).unwrap().1 = Instant::now() - HOVER_SIZE_FRESH;
        assert_eq!(metadata.size(&ctx, &path), Some(1234));
        assert_eq!(settle(&mut metadata, &path), Some(10));

        let missing = dir.join("missing.mp4").to_string_lossy().into_owned();
        metadata.size(&ctx, &missing);
        assert_eq!(settle(&mut metadata, &missing), None);
        let folder = dir.to_string_lossy().into_owned();
        metadata.size(&ctx, &folder);
        assert_eq!(settle(&mut metadata, &folder), None);
        assert_eq!(metadata.size(&ctx, "https://example.com/a.mp4"), None);
        assert!(!metadata.hover_asked.contains("https://example.com/a.mp4"));
        let mut playlist = Playlist::new(LoopMode::Off, false);
        playlist.set_files(&[path, missing.clone()], false);
        assert_eq!(metadata.totals(&playlist).bytes, 10);
        std::fs::write(&missing, [0u8; 4]).unwrap();
        std::fs::write(&file, [0u8; 7]).unwrap();
        metadata.sizes.get_mut(&playlist.items[0].path).unwrap().1 = Instant::now() - HOVER_SIZE_FRESH;
        assert!(!metadata.sort(&ctx, &mut playlist, Sort { by: SortBy::Size, descending: false }));
        for _ in 0..200 {
            if metadata.poll(&ctx, &mut playlist) { break; }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(playlist.items[0].path, missing);
        assert_eq!(metadata.totals(&playlist).bytes, 11);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn totals_follow_measurements_and_edits_without_rescanning_completed_lists() {
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["a".into(), "b".into()], false);
        let mut m = PlaylistMetadata::default();
        assert_eq!(m.totals(&p).unknown, 2);
        m.accept("a".into(), Measured::Bytes(Some(42)));
        m.accept("a".into(), Measured::Seconds(Some(12.0)));
        m.accept("b".into(), Measured::Bytes(None));
        m.accept("b".into(), Measured::Seconds(None));
        m.request_visible(&egui::Context::default(), &p.items, &p.items);
        m.set_playing_duration("a", 14.0);
        assert_eq!(m.totals(&p), Totals { bytes: 42, seconds: 14.0, unknown: 1, measuring: false });
        assert!(m.scheduled);
        p.remove(0);
        assert_eq!(m.totals(&p).bytes, 0);
        assert!(!m.scheduled);
    }

}

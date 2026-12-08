//! Reads playlist sort keys and visible durations off the UI thread.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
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
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct PlaylistMetadata {
    durations: HashMap<String, Option<f64>>,
    sizes: HashMap<String, Option<u64>>,
    /// Sizes read for the hover card. Kept apart from `sizes`, so sorting by
    /// size still reads every file afresh.
    hover_sizes: HashMap<String, Option<u64>>,
    scan: Option<Scan>,
}

impl PlaylistMetadata {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn set_playing_duration(&mut self, path: &str, secs: f64) {
        if secs.is_finite() && secs > 0.0 && self.duration(path) != Some(secs) {
            self.durations.insert(path.to_owned(), Some(secs));
        }
    }

    pub(super) fn duration(&self, path: &str) -> Option<f64> {
        self.durations.get(path).copied().flatten()
    }

    /// The file's size for the hover card, read once and kept; None for
    /// streams and missing files. A size a sort has read is used as is.
    pub(super) fn size(&mut self, path: &str) -> Option<u64> {
        if let Some(size) = self.sizes.get(path).or_else(|| self.hover_sizes.get(path)) {
            return *size;
        }
        let size = (!path.contains("://"))
            .then(|| std::fs::metadata(Path::new(path)).ok().filter(|m| m.is_file()).map(|m| m.len()))
            .flatten();
        self.hover_sizes.insert(path.to_owned(), size);
        size
    }

    pub(super) fn sorting(&self) -> bool {
        self.scan.as_ref().is_some_and(|scan| scan.sort.is_some())
    }

    pub(super) fn cancel_sort(&mut self) {
        if self.sorting() {
            self.scan = None;
        }
    }

    pub(super) fn request_visible(&mut self, ctx: &egui::Context, items: &[Item]) {
        if self.scan.is_some() {
            return;
        }
        let paths = items.iter().filter(|i| !self.durations.contains_key(&i.path))
            .map(|i| i.path.clone()).collect::<Vec<_>>();
        if !paths.is_empty() {
            self.scan = start_scan(ctx, paths, SortBy::Duration, None);
        }
    }

    /// Returns true if the list was sorted immediately using known values.
    pub(super) fn sort(&mut self, ctx: &egui::Context, playlist: &mut Playlist, sort: Sort) -> bool {
        self.scan = None;
        let paths = playlist.items.iter().filter(|i| match sort.by {
            SortBy::Name => false,
            SortBy::Size => !self.sizes.contains_key(&i.path),
            SortBy::Duration => !self.durations.contains_key(&i.path),
        }).map(|i| i.path.clone()).collect::<Vec<_>>();
        if paths.is_empty() {
            self.apply_sort(playlist, sort);
            return true;
        }
        self.scan = start_scan(ctx, paths, sort.by, Some((sort, playlist.generation())));
        false
    }

    /// Returns true when a background sort has been applied.
    pub(super) fn poll(&mut self, ctx: &egui::Context, playlist: &mut Playlist) -> bool {
        let Some(scan) = &self.scan else { return false };
        if scan.sort.is_some_and(|(_, generation)| generation != playlist.generation()) {
            self.scan = None;
            return false;
        }
        for _ in 0..512 {
            match scan.rx.try_recv() {
                Ok((path, Measured::Bytes(size))) => { self.sizes.insert(path, size); }
                Ok((path, Measured::Seconds(secs))) => {
                    // The foreground player may have reported it while the probe ran.
                    if secs.is_some() || !self.durations.contains_key(&path) {
                        self.durations.insert(path, secs);
                    }
                }
                Err(TryRecvError::Empty) => return false,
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
        ctx.request_repaint();
        false
    }

    fn apply_sort(&self, playlist: &mut Playlist, sort: Sort) {
        playlist.sort(|a, b| {
            let direction = |order: Ordering| if sort.descending { order.reverse() } else { order };
            match sort.by {
                SortBy::Name => direction(natural_cmp(&a.title, &b.title)),
                SortBy::Size => compare_known(
                    self.sizes.get(&a.path).copied().flatten(),
                    self.sizes.get(&b.path).copied().flatten(), u64::cmp, direction,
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

fn start_scan(ctx: &egui::Context, paths: Vec<String>, by: SortBy, sort: Option<(Sort, u64)>) -> Option<Scan> {
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    let ctx = ctx.clone();
    std::thread::Builder::new().name("playlist-metadata".into()).spawn(move || {
        let mut prober = (by == SortBy::Duration).then(DurationProbe::new).and_then(Result::ok);
        let mut last_repaint = Instant::now();
        for path in paths {
            if cancelled.load(AtomicOrdering::Relaxed) {
                break;
            }
            let file = if path.contains("://") { None } else { std::fs::metadata(Path::new(&path)).ok().filter(|m| m.is_file()) };
            let value = match by {
                SortBy::Size => Measured::Bytes(file.map(|m| m.len())),
                SortBy::Duration => Measured::Seconds(file.and_then(|_| prober.as_mut()?.duration(&path, &cancelled))),
                SortBy::Name => break,
            };
            if tx.send((path, value)).is_err() {
                break;
            }
            if last_repaint.elapsed() >= Duration::from_millis(100) {
                ctx.request_repaint();
                last_repaint = Instant::now();
            }
        }
        drop(tx);
        ctx.request_repaint();
    }).ok()?;
    Some(Scan { rx, stop, sort })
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
            sizes: HashMap::from([(paths[0].clone(), Some(500)), (paths[2].clone(), Some(100))]),
            hover_sizes: HashMap::new(),
            scan: None,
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
    fn size_is_read_once_and_is_none_for_streams_and_missing_files() {
        let dir = std::env::temp_dir().join(format!("tp-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.mp4");
        std::fs::write(&file, [0u8; 1234]).unwrap();
        let path = file.to_string_lossy().into_owned();
        let mut metadata = PlaylistMetadata::default();
        assert_eq!(metadata.size(&path), Some(1234));
        // Kept: a later change on disk doesn't show until the list is reset.
        std::fs::write(&file, [0u8; 10]).unwrap();
        assert_eq!(metadata.size(&path), Some(1234));
        assert_eq!(metadata.size(&dir.join("missing.mp4").to_string_lossy()), None);
        assert_eq!(metadata.size(&dir.to_string_lossy()), None);
        assert_eq!(metadata.size("https://example.com/a.mp4"), None);
        // Hovering doesn't spare a size sort from reading the file.
        assert!(metadata.sizes.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

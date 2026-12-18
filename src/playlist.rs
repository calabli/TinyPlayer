//! The play queue. Owned by the app (not mpv's internal playlist) so that
//! loop/shuffle rules, reordering and folder auto-fill stay under our control.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "flv", "wmv", "m4v", "ts", "m2ts", "mpg", "mpeg", "3gp",
    "ogv", "rmvb", "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoopMode {
    /// Stop after the last item.
    Off,
    /// Wrap around to the first item.
    All,
    /// Repeat the current item.
    One,
}

impl LoopMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::One => "one",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "all" => Some(Self::All),
            "one" => Some(Self::One),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: String,
    pub title: String,
}

impl Item {
    pub fn new(path: impl Into<String>) -> Self {
        let path = path.into();
        let title = Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        Self { path, title }
    }
}

#[derive(Debug)]
pub struct Playlist {
    pub items: Vec<Item>,
    pub current: Option<usize>,
    next_up: Option<usize>,
    /// Repeat-one returns to this entry after the inserted item finishes.
    repeat_after_insert: Option<usize>,
    repeat_queue: std::collections::VecDeque<usize>,
    pub loop_mode: LoopMode,
    shuffle: bool,
    /// Play order when shuffling: a permutation of item indices.
    order: Vec<usize>,
    rng: u64,
    /// Bumped whenever the queue is replaced or edited, so a background
    /// folder scan that finishes late can tell its result is stale.
    generation: u64,
    /// Folder scan requested by the last `set_files`: (generation, dir, file name).
    pending_fill: Option<(u64, PathBuf, String)>,
}

/// Subtitle files mpv can load onto a video.
pub const SUBTITLE_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "sup", "idx"];

pub fn is_subtitle(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SUBTITLE_EXTS.iter().any(|m| m.eq_ignore_ascii_case(e)))
}

pub fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| MEDIA_EXTS.iter().any(|m| m.eq_ignore_ascii_case(e)))
}

/// `paths` with each folder replaced by the media files in it.
fn expand(paths: &[String]) -> Vec<String> {
    let mut items = Vec::new();
    for p in paths {
        let path = Path::new(p);
        if path.is_dir() {
            items.extend(scan_dir(path));
        } else {
            items.push(p.clone());
        }
    }
    items
}

/// What makes two paths the same file in the list: on Windows and macOS
/// names ignore case, and Windows takes either slash.
fn path_key(p: &str) -> String {
    if p.contains("://") {
        return p.to_owned();
    }
    if cfg!(target_os = "windows") {
        p.replace('/', "\\").to_lowercase()
    } else if cfg!(target_os = "macos") {
        p.to_lowercase()
    } else {
        p.to_owned()
    }
}

/// `paths` with later copies of the same path left out.
fn dedup(mut paths: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    paths.retain(|p| seen.insert(path_key(p)));
    paths
}

/// Media files directly inside `dir`, in natural order ("Lesson 2" before "Lesson 10").
/// Uses the directory entry's own file type (no extra stat per file), which
/// matters on network drives and big folders.
pub fn scan_dir(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| is_media(p))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    files.sort_by(|a, b| natural_cmp(file_name(a), file_name(b)));
    files
}

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// Orders names as the system's file manager does (see [`crate::name_order`]).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    crate::name_order::cmp(a, b)
}

impl Playlist {
    pub fn new(loop_mode: LoopMode, shuffle: bool) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9, |d| d.as_nanos() as u64)
            | 1;
        Self {
            items: Vec::new(),
            current: None,
            next_up: None,
            repeat_after_insert: None,
            repeat_queue: Default::default(),
            loop_mode,
            shuffle,
            order: Vec::new(),
            rng: seed,
            generation: 0,
            pending_fill: None,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn next_up(&self) -> Option<usize> {
        self.next_up
    }

    /// A single priority slot. Selecting it again cancels the request.
    pub fn queue_next(&mut self, i: usize) {
        if i < self.items.len() && self.current != Some(i) {
            self.next_up = (self.next_up != Some(i)).then_some(i);
        }
    }

    /// Replaces the queue with `paths` and returns the index to play first.
    ///
    /// Never blocks on a folder scan for a single file: the queue starts with
    /// just that file so playback begins at once, and when `fill_folder` is
    /// set a scan of its folder is left in [`Self::take_pending_fill`] for the
    /// caller to run in the background and hand back to [`Self::merge_folder`].
    /// A folder path is expanded right away (there's nothing to play otherwise).
    pub fn set_files(&mut self, paths: &[String], fill_folder: bool) -> Option<usize> {
        let items = expand(paths);
        if items.is_empty() {
            return None;
        }
        self.generation += 1;
        self.pending_fill = None;
        self.repeat_queue.clear();
        self.next_up = None;
        self.repeat_after_insert = None;
        if let [single] = paths {
            let p = Path::new(single);
            if fill_folder && !single.contains("://") && !p.is_dir() && is_media(p)
                && let (Some(dir), Some(name)) = (p.parent(), p.file_name()) {
                    let name = name.to_string_lossy().into_owned();
                    self.pending_fill = Some((self.generation, dir.to_path_buf(), name));
                }
        }
        self.items = dedup(items).into_iter().map(Item::new).collect();
        self.current = Some(0);
        self.reshuffle();
        self.current
    }

    /// The folder scan requested by the last [`Self::set_files`], if any:
    /// (generation, folder, name of the playing file).
    pub fn take_pending_fill(&mut self) -> Option<(u64, PathBuf, String)> {
        self.pending_fill.take()
    }

    /// Adopts a finished folder scan: the queue becomes the folder's media
    /// files with the playing file selected. Ignored if the queue changed in
    /// the meantime (another file opened, items reordered/removed).
    /// Returns true if the queue was updated.
    pub fn merge_folder(&mut self, generation: u64, playing_name: &str, siblings: Vec<String>) -> bool {
        if generation != self.generation || self.items.len() != 1 || siblings.len() < 2 {
            return false;
        }
        let same = |s: &str| {
            let n = Path::new(s).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if cfg!(any(target_os = "windows", target_os = "macos")) {
                n.to_lowercase() == playing_name.to_lowercase()
            } else {
                n == playing_name
            }
        };
        let Some(i) = siblings.iter().position(|s| file_name(s) == playing_name)
            .or_else(|| siblings.iter().position(|s| same(s))) else { return false };
        // Keep the exact path string mpv is playing for the current item.
        let current_path = self.items[0].path.clone();
        self.items = siblings.into_iter().map(Item::new).collect();
        self.items[i] = Item::new(current_path);
        self.current = Some(i);
        self.generation += 1;
        self.reshuffle();
        true
    }

    pub fn select(&mut self, i: usize) -> Option<usize> {
        if i < self.items.len() {
            if self.current != Some(i) {
                self.repeat_queue.clear();
                self.repeat_after_insert = None;
            }
            self.current = Some(i);
            if self.next_up == Some(i) {
                self.next_up = None;
            }
        }
        self.current
    }

    /// Next item to play. `auto` is true when the current item ended on its
    /// own (as opposed to the user pressing "next").
    pub fn next(&mut self, auto: bool) -> Option<usize> {
        let cur = self.current?;
        if self.loop_mode != LoopMode::One {
            self.repeat_queue.clear();
        }
        if let Some(queued) = self.next_up.take() {
            self.repeat_queue.retain(|&i| i != queued);
            if self.loop_mode == LoopMode::One {
                self.repeat_after_insert = self.repeat_after_insert.or(Some(cur));
            } else {
                self.repeat_after_insert = None;
            }
            return Some(self.insert_next(cur, queued));
        }
        if let Some(queued) = self.repeat_queue.pop_front() {
            self.repeat_after_insert.get_or_insert(cur);
            self.current = Some(queued);
            return self.current;
        }
        let repeat = self.repeat_after_insert.take();
        if auto && self.loop_mode == LoopMode::One {
            self.current = Some(repeat.unwrap_or(cur));
            return self.current;
        }
        let pos = self.order_pos(cur);
        let n = self.items.len();
        let next_pos = if pos + 1 < n {
            pos + 1
        } else if self.loop_mode == LoopMode::All || (!auto && n > 1 && self.loop_mode == LoopMode::One) {
            if self.shuffle {
                self.reshuffle_from_scratch();
            }
            0
        } else {
            return None;
        };
        self.current = Some(self.order_at(next_pos));
        self.current
    }

    pub fn prev(&mut self) -> Option<usize> {
        let cur = self.current?;
        let pos = self.order_pos(cur);
        let n = self.items.len();
        let prev_pos = if pos > 0 {
            pos - 1
        } else if self.loop_mode != LoopMode::Off && n > 1 {
            n - 1
        } else {
            return None;
        };
        self.repeat_queue.clear();
        self.current = Some(self.order_at(prev_pos));
        self.repeat_after_insert = None;
        self.current
    }

    /// Whether [`Self::prev`] would move (used to grey out the button).
    pub fn has_prev(&self) -> bool {
        let Some(cur) = self.current else { return false };
        self.order_pos(cur) > 0 || (self.loop_mode != LoopMode::Off && self.items.len() > 1)
    }

    /// Whether a manual [`Self::next`] would move.
    pub fn has_next(&self) -> bool {
        let Some(cur) = self.current else { return false };
        self.next_up.is_some() || !self.repeat_queue.is_empty()
            || self.order_pos(cur) + 1 < self.items.len()
            || (self.loop_mode != LoopMode::Off && self.items.len() > 1)
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        self.reshuffle();
    }

    /// Removes item `i`. Returns true if the playing item was removed.
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.items.len() {
            return false;
        }
        self.generation += 1;
        self.items.remove(i);
        let after_remove = |entry| match entry {
            Some(next) if next == i => None,
            Some(next) if next > i => Some(next - 1),
            other => other,
        };
        self.next_up = after_remove(self.next_up);
        self.repeat_after_insert = after_remove(self.repeat_after_insert);
        self.repeat_queue = self.repeat_queue.iter().filter_map(|&i| after_remove(Some(i))).collect();
        let removed_current = self.current == Some(i);
        self.current = match self.current {
            Some(c) if c == i => {
                if self.items.is_empty() { None } else { Some(i.min(self.items.len() - 1)) }
            }
            Some(c) if c > i => Some(c - 1),
            other => other,
        };
        if removed_current && self.shuffle && self.current.is_some() {
            // Sidebar removal does not advance first, unlike remove_current.
            let pos = self.order_pos(i);
            self.current = self.order.get(pos + 1).or_else(|| self.order.get(pos.saturating_sub(1)))
                .and_then(|&entry| after_remove(Some(entry)));
        }
        self.order.retain(|&entry| entry != i);
        for entry in &mut self.order {
            *entry -= usize::from(*entry > i);
        }
        removed_current
    }

    /// Takes the playing item out and moves on as Next would: a queued item
    /// first, then shuffle order, wrapping with list loop. Returns the index
    /// the item had when it was taken out, and where the item that plays now
    /// is, or None when nothing is left to play.
    pub fn remove_current(&mut self) -> Option<(usize, Option<usize>)> {
        let cur = self.current?;
        // Playing a queued item from before the current one moves the current one up.
        let moved_up = !self.shuffle && self.next_up.is_some_and(|q| q < cur);
        let mut next = self.next(false);
        let old = if moved_up { cur - 1 } else { cur };
        // Wrapping around in shuffle deals a new order, which can start with
        // the very item being taken out: the one after it plays instead.
        if next == Some(old) && self.shuffle && self.items.len() > 1 {
            let pos = (self.order_pos(old) + 1) % self.items.len();
            next = Some(self.order_at(pos));
            self.current = next;
        }
        self.remove(old);
        let playing = match next {
            Some(n) if n != old => self.current,
            _ => None,
        };
        Some((old, playing))
    }

    /// A background move may finish after a different queue was opened.
    pub fn restore_item(&mut self, generation: u64, index: usize, path: String) -> Option<usize> {
        (self.generation == generation).then(|| self.insert(index, Item::new(path)))
    }

    /// Puts `item` back at index `i` (or at the end), such as a video taken
    /// back from the recycle bin. Returns where it went.
    pub fn insert(&mut self, i: usize, item: Item) -> usize {
        let key = path_key(&item.path);
        if let Some(existing) = self.items.iter().position(|row| path_key(&row.path) == key) {
            return existing;
        }
        let i = i.min(self.items.len());
        self.generation += 1;
        self.items.insert(i, item);
        let shift = |entry: Option<usize>| entry.map(|e| if e >= i { e + 1 } else { e });
        self.next_up = shift(self.next_up);
        self.repeat_after_insert = shift(self.repeat_after_insert);
        for index in &mut self.repeat_queue { *index += usize::from(*index >= i); }
        self.current = shift(self.current);
        if self.shuffle {
            for entry in &mut self.order { *entry += usize::from(*entry >= i); }
            let at = self.current.map_or(self.order.len(), |c| self.order_pos(c));
            self.order.insert(at, i);
        }
        i
    }

    /// Puts `paths` (folders opened up) right after the current item, in this
    /// order, so they play once it ends; when shuffling too. With nothing
    /// current they go at the end. Returns how many went in.
    ///
    /// A path already in the list moves to its new place instead of
    /// appearing twice; the playing item stays where it is.
    pub fn insert_after_current(&mut self, paths: &[String]) -> usize {
        let mut new = dedup(expand(paths));
        if let Some(c) = self.current {
            let playing = path_key(&self.items[c].path);
            new.retain(|p| path_key(p) != playing);
        }
        let n = new.len();
        if n == 0 {
            return 0;
        }
        self.generation += 1;
        let keys: HashSet<String> = new.iter().map(|p| path_key(p)).collect();
        self.retain_items(|item| !keys.contains(&path_key(&item.path)));
        let at = self.current.map_or(self.items.len(), |c| c + 1);
        self.items.splice(at..at, new.into_iter().map(Item::new));
        let shift = |e: usize| if e >= at { e + n } else { e };
        self.current = self.current.map(shift);
        self.next_up = self.next_up.map(shift);
        self.repeat_after_insert = self.repeat_after_insert.map(shift);
        for index in &mut self.repeat_queue { *index = shift(*index); }
        if self.current.is_some() && self.loop_mode == LoopMode::One {
            for index in (at..at + n).rev() {
                self.repeat_queue.push_front(index);
            }
        }
        if self.shuffle {
            for i in &mut self.order {
                *i = shift(*i);
            }
            let pos = self.current.map_or(self.order.len(), |c| self.order_pos(c) + 1);
            self.order.splice(pos..pos, at..at + n);
        }
        n
    }

    /// Drops the items `keep` says no to, never the playing one, and keeps
    /// every index (and the shuffle order) pointing at the same items. A
    /// queued item that goes is no longer queued.
    fn retain_items(&mut self, mut keep: impl FnMut(&Item) -> bool) {
        let mut new_index = Vec::with_capacity(self.items.len());
        let mut kept = 0;
        let mut i = 0;
        let current = self.current;
        self.items.retain(|item| {
            let stay = current == Some(i) || keep(item);
            new_index.push(stay.then_some(kept));
            kept += usize::from(stay);
            i += 1;
            stay
        });
        let map = |e: Option<usize>| e.and_then(|e| new_index[e]);
        self.current = map(self.current);
        self.next_up = map(self.next_up);
        self.repeat_after_insert = map(self.repeat_after_insert);
        self.repeat_queue = self.repeat_queue.iter().filter_map(|&i| new_index[i]).collect();
        self.order = self.order.iter().filter_map(|&e| new_index[e]).collect();
    }

    /// Moves item `from` so it ends up at index `to`.
    pub fn move_item(&mut self, from: usize, to: usize) {
        let n = self.items.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.generation += 1;
        self.relocate(from, to);
    }

    fn relocate(&mut self, from: usize, to: usize) {
        let item = self.items.remove(from);
        self.items.insert(to, item);
        let remap = |c| {
            if c == from {
                to
            } else if from < c && c <= to {
                c - 1
            } else if to <= c && c < from {
                c + 1
            } else {
                c
            }
        };
        self.current = self.current.map(remap);
        self.next_up = self.next_up.map(remap);
        self.repeat_after_insert = self.repeat_after_insert.map(remap);
        for i in &mut self.repeat_queue { *i = remap(*i); }
        for i in &mut self.order { *i = remap(*i); }
    }

    /// Sort the displayed queue while retaining the current entry, queued
    /// override and the existing randomized traversal by entry identity.
    pub fn sort(&mut self, mut compare: impl FnMut(&Item, &Item) -> Ordering) {
        if self.items.len() < 2 {
            return;
        }
        self.generation += 1;
        let mut items: Vec<_> = self.items.drain(..).enumerate().collect();
        items.sort_by(|(_, a), (_, b)| compare(a, b));
        let mut new_index = vec![0; items.len()];
        self.items.extend(items.into_iter().enumerate().map(|(new, (old, item))| {
            new_index[old] = new;
            item
        }));
        self.current = self.current.map(|i| new_index[i]);
        self.next_up = self.next_up.map(|i| new_index[i]);
        self.repeat_after_insert = self.repeat_after_insert.map(|i| new_index[i]);
        for i in &mut self.repeat_queue { *i = new_index[*i]; }
        for i in &mut self.order {
            *i = new_index[*i];
        }
    }

    /// Promotes the override directly after the current entry so the
    /// ordinary successor follows it once, without another replay later.
    fn insert_next(&mut self, current: usize, queued: usize) -> usize {
        let next = if self.shuffle {
            let at = self.order_pos(queued);
            self.order.remove(at);
            let after = self.order_pos(current) + 1;
            self.order.insert(after, queued);
            queued
        } else {
            let to = if queued < current { current } else { current + 1 };
            if queued != to {
                self.relocate(queued, to);
            }
            to
        };
        self.current = Some(next);
        next
    }

    // ---- Shuffle order ----

    fn order_pos(&self, idx: usize) -> usize {
        if self.shuffle {
            self.order.iter().position(|&i| i == idx).unwrap_or(0)
        } else {
            idx
        }
    }

    fn order_at(&self, pos: usize) -> usize {
        if self.shuffle { self.order[pos] } else { pos }
    }

    /// New random order with the current item first, so the rest of the
    /// list plays exactly once before anything repeats.
    fn reshuffle(&mut self) {
        if !self.shuffle {
            self.order.clear();
            return;
        }
        let n = self.items.len();
        let mut rest: Vec<usize> = (0..n).filter(|&i| Some(i) != self.current).collect();
        for i in (1..rest.len()).rev() {
            let j = (self.rand() % (i as u64 + 1)) as usize;
            rest.swap(i, j);
        }
        self.order = self.current.into_iter().chain(rest).collect();
    }

    fn reshuffle_from_scratch(&mut self) {
        let keep = self.current;
        self.current = None;
        self.reshuffle();
        self.current = keep;
    }

    fn rand(&mut self) -> u64 {
        // xorshift64 — plenty for shuffling a playlist.
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_the_current_item_moves_on_like_next() {
        let names = |p: &Playlist| p.items.iter().map(|i| i.path.clone()).collect::<Vec<_>>();
        // Plain order: the one after it.
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["a".into(), "b".into(), "c".into()], false);
        p.select(1);
        assert_eq!(p.remove_current(), Some((1, Some(1))));
        assert_eq!(p.items[1].path, "c");
        // The last one: nothing, or the first with list loop.
        assert_eq!(p.remove_current(), Some((1, None)));
        let mut p = Playlist::new(LoopMode::All, false);
        p.set_files(&["a".into(), "b".into(), "c".into()], false);
        p.select(2);
        assert_eq!(p.remove_current(), Some((2, Some(0))));
        assert_eq!(names(&p), ["a", "b"]);
        // A queued item comes first, also one from before the current one.
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["a".into(), "b".into(), "c".into(), "d".into()], false);
        p.select(2);
        p.next_up = Some(0);
        let (old, i) = p.remove_current().unwrap();
        assert_eq!(old, 1, "c moved up when a was played");
        assert_eq!(p.items[i.unwrap()].path, "a");
        assert_eq!(names(&p).len(), 3);
        assert!(!names(&p).contains(&"c".to_string()));
        // Only one item, even looping: nothing left.
        let mut p = Playlist::new(LoopMode::All, false);
        p.set_files(&["a".into()], false);
        p.select(0);
        assert_eq!(p.remove_current(), Some((0, None)));
        assert!(p.items.is_empty());
        // Shuffle with list loop, from the last in the order: something else
        // always plays, whatever the new order deals first.
        for seed in 1..200u64 {
            let mut p = Playlist::new(LoopMode::All, true);
            p.rng = seed;
            p.set_files(&["a".into(), "b".into(), "c".into(), "d".into(), "e".into()], false);
            p.select(0);
            let last = *p.order.last().unwrap();
            p.select(last);
            p.order.retain(|&i| i != last);
            p.order.push(last);
            let deleted = p.items[last].path.clone();
            let (_, next) = p.remove_current().unwrap();
            let next = next.unwrap_or_else(|| panic!("seed {seed}: nothing plays"));
            assert_ne!(p.items[next].path, deleted);
            assert_eq!(p.items.len(), 4);
        }
    }

    #[test]
    fn an_inserted_item_keeps_the_current_one_in_place() {
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["a".into(), "b".into(), "c".into()], false);
        p.select(2);
        assert_eq!(p.insert(1, Item::new("x")), 1);
        let names: Vec<&str> = p.items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(names, ["a", "x", "b", "c"]);
        assert_eq!(p.current, Some(3));
        assert_eq!(p.insert(99, Item::new("y")), 4);
    }

    fn list(n: usize, mode: LoopMode) -> Playlist {
        let mut p = Playlist::new(mode, false);
        p.items = (0..n).map(|i| Item::new(format!("/v/{i}.mp4"))).collect();
        p.current = Some(0);
        p
    }

    #[test]
    fn inserted_after_current_plays_next_in_order() {
        let names = |p: &Playlist| p.items.iter().map(|i| i.path.clone()).collect::<Vec<_>>();
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["a".into(), "b".into(), "c".into()], false);
        p.select(1);
        assert_eq!(p.insert_after_current(&["x".into(), "y".into()]), 2);
        assert_eq!(names(&p), ["a", "b", "x", "y", "c"]);
        assert_eq!(p.current, Some(1));
        assert_eq!(p.next(true), Some(2));
        assert_eq!(p.next(true), Some(3));
        assert_eq!(p.next(true), Some(4));

        // Shuffling: still next, then the rest of the shuffled order.
        let mut p = list(6, LoopMode::Off);
        p.set_shuffle(true);
        let cur = p.current.unwrap();
        p.insert_after_current(&["x".into(), "y".into()]);
        let cur = p.current.unwrap_or(cur);
        assert_eq!(p.items[cur + 1].path, "x");
        let first = p.next(true).unwrap();
        let second = p.next(true).unwrap();
        assert_eq!((p.items[first].path.as_str(), p.items[second].path.as_str()), ("x", "y"));
        let mut seen = vec![cur, first, second];
        while let Some(i) = p.next(true) {
            seen.push(i);
        }
        seen.sort();
        assert_eq!(seen, (0..8).collect::<Vec<_>>());

        // Nothing playing: at the end.
        let mut p = Playlist::new(LoopMode::Off, false);
        p.insert_after_current(&["x".into()]);
        assert_eq!(names(&p), ["x"]);
    }

    #[test]
    fn dropped_again_moves_instead_of_repeating() {
        let names = |p: &Playlist| p.items.iter().map(|i| i.path.clone()).collect::<Vec<_>>();
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        // Replacing the list keeps the first copy of each path.
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&s(&["a", "b", "a", "c", "b"]), false);
        assert_eq!(names(&p), ["a", "b", "c"]);

        // Added later: the old entries go, the new place wins.
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&s(&["a", "b", "c", "d", "e"]), false);
        p.select(2);
        p.queue_next(4);
        assert_eq!(p.insert_after_current(&s(&["a", "e", "x", "x"])), 3);
        assert_eq!(names(&p), ["b", "c", "a", "e", "x", "d"]);
        assert_eq!(p.current, Some(1));
        assert_eq!(p.next_up(), None);

        // The playing item stays put and isn't added again.
        assert_eq!(p.insert_after_current(&s(&["c"])), 0);
        assert_eq!(p.insert_after_current(&s(&["c", "b"])), 1);
        assert_eq!(names(&p), ["c", "b", "a", "e", "x", "d"]);
        assert_eq!(p.current, Some(0));

        // Shuffling: every item still plays exactly once.
        let mut p = list(6, LoopMode::Off);
        p.set_shuffle(true);
        p.insert_after_current(&s(&["/v/3.mp4", "y"]));
        assert_eq!(p.len(), 7);
        let first = p.next(true).unwrap();
        assert_eq!(p.items[first].path, "/v/3.mp4");
        let mut seen = vec![0, first];
        while let Some(i) = p.next(true) {
            seen.push(i);
        }
        seen.sort();
        assert_eq!(seen, (0..7).collect::<Vec<_>>());
    }

    #[test]
    fn loop_off_stops_at_end() {
        let mut p = list(2, LoopMode::Off);
        assert_eq!(p.next(true), Some(1));
        assert_eq!(p.next(true), None);
        assert_eq!(p.current, Some(1));
    }

    #[test]
    fn loop_all_wraps_and_one_repeats() {
        let mut p = list(2, LoopMode::All);
        p.current = Some(1);
        assert_eq!(p.next(true), Some(0));
        p.loop_mode = LoopMode::One;
        assert_eq!(p.next(true), Some(0));
        // Pressing "next" still moves on in repeat-one.
        assert_eq!(p.next(false), Some(1));
    }

    #[test]
    fn shuffle_plays_everything_once() {
        let mut p = list(6, LoopMode::Off);
        p.set_shuffle(true);
        let mut seen = vec![p.current.unwrap()];
        while let Some(i) = p.next(true) {
            seen.push(i);
        }
        seen.sort();
        assert_eq!(seen, (0..6).collect::<Vec<_>>());
    }

    #[test]
    fn folder_fill_is_deferred_and_merged() {
        let dir = std::env::temp_dir().join(format!("tp-fill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["\u{7B2C}1\u{8BB2}.mp4", "\u{7B2C}2\u{8BB2}.mp4", "\u{7B2C}10\u{8BB2}.mp4", "notes.txt"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let file = dir.join("\u{7B2C}2\u{8BB2}.mp4").to_string_lossy().into_owned();
        let mut p = Playlist::new(LoopMode::Off, false);

        // Plays immediately with just the opened file.
        assert_eq!(p.set_files(std::slice::from_ref(&file), true), Some(0));
        assert_eq!(p.len(), 1);
        let (generation, folder, name) = p.take_pending_fill().expect("scan requested");

        // Background scan result merges in, keeping the playing file current.
        assert!(p.merge_folder(generation, &name, scan_dir(&folder)));
        let titles: Vec<_> = p.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["\u{7B2C}1\u{8BB2}.mp4", "\u{7B2C}2\u{8BB2}.mp4", "\u{7B2C}10\u{8BB2}.mp4"]);
        assert_eq!(p.current, Some(1));

        // A stale result (another file opened since) is ignored.
        p.set_files(std::slice::from_ref(&file), true);
        let (g2, ..) = p.take_pending_fill().unwrap();
        p.set_files(std::slice::from_ref(&file), true);
        assert!(!p.merge_folder(g2, &name, scan_dir(&folder)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_and_remove_keep_current() {
        let mut p = list(4, LoopMode::Off);
        p.current = Some(2);
        p.move_item(0, 3); // [1,2,3,0] → current item "2" is now at 1
        assert_eq!(p.current, Some(1));
        assert_eq!(p.items[1].title, "2.mp4");
        assert!(!p.remove(0)); // [2,3,0]
        assert_eq!(p.current, Some(0));
        assert!(p.remove(0)); // removed playing item → next one takes its place
        assert_eq!(p.items[p.current.unwrap()].title, "3.mp4");
    }

    #[test]
    fn priority_play_resumes_the_list_after_the_original_track() {
        let mut p = list(5, LoopMode::Off);
        p.current = Some(1);
        p.queue_next(4);
        assert_eq!(p.current, Some(1));
        assert_eq!(p.next(true), Some(2));
        assert_eq!(p.items[2].title, "4.mp4");
        assert_eq!(p.next_up(), None);
        assert_eq!(p.next(true), Some(3));
        assert_eq!(p.items[3].title, "2.mp4");
        assert_eq!(p.next(true), Some(4));
        assert_eq!(p.next(true), None);
    }

    #[test]
    fn a_priority_item_behind_the_current_row_plays_then_returns_to_repeat() {
        let mut p = list(4, LoopMode::One);
        p.current = Some(2);
        p.queue_next(0);
        assert_eq!(p.next(true), Some(2));
        assert_eq!(p.items[2].title, "0.mp4");
        assert_eq!(p.next(true), Some(1));
        assert_eq!(p.items[1].title, "2.mp4");
        assert_eq!(p.next(true), Some(1));
    }

    #[test]
    fn queue_next_keeps_the_remaining_shuffle_order() {
        let mut p = list(5, LoopMode::Off);
        p.set_shuffle(true);
        let original = p.order.clone();
        p.queue_next(original[3]);
        assert_eq!(p.next(false), Some(original[3]));
        assert_eq!(p.next(true), Some(original[1]));
        assert_eq!(p.next(true), Some(original[2]));
        assert_eq!(p.next(true), Some(original[4]));
        assert_eq!(p.next(true), None);
    }

    #[test]
    fn sort_and_remove_preserve_the_current_and_priority_entries() {
        let mut p = list(5, LoopMode::Off);
        p.current = Some(1);
        p.queue_next(4);
        p.sort(|a, b| b.title.cmp(&a.title));
        assert_eq!(p.current, Some(3));
        assert_eq!(p.next_up(), Some(0));
        p.move_item(0, 2);
        assert_eq!(p.next_up(), Some(2));
        assert!(!p.remove(2));
        assert_eq!(p.next_up(), None);
        assert_eq!(p.items[p.current.unwrap()].title, "1.mp4");
    }

    #[test]
    fn an_empty_folder_keeps_the_playing_queue_and_shuffle_indices() {
        let dir = std::env::temp_dir().join(format!("tp-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = list(3, LoopMode::Off);
        p.set_shuffle(true);
        assert_eq!(p.set_files(&[dir.display().to_string()], false), None);
        p.insert_after_current(&["extra.mp4".into()]);
        let next = p.next(true).unwrap();
        assert_eq!(p.items[next].path, "extra.mp4");
        assert_eq!(p.len(), 4);
    }

    #[test]
    fn repeat_one_returns_after_manual_or_automatic_insertions() {
        for shuffle in [false, true] {
            for auto in [false, true] {
                let mut p = list(3, LoopMode::One);
                p.set_shuffle(shuffle);
                p.queue_next(2);
                p.next(auto);
                assert_eq!(p.current.map(|i| p.items[i].title.as_str()), Some("2.mp4"));
                p.next(true);
                assert_eq!(p.current, Some(0));
                p.insert_after_current(&["x".into(), "y".into()]);
                for name in ["x", "y", "0.mp4", "0.mp4"] {
                    let i = p.next(true).unwrap();
                    assert_eq!(p.items[i].title, name);
                }
            }
        }
    }

    #[test]
    fn removing_and_reordering_does_not_restart_shuffle() {
        let mut p = list(4, LoopMode::Off);
        p.shuffle = true;
        p.order = vec![0, 1, 2, 3];
        p.current = Some(1);
        assert_eq!(p.remove_current(), Some((1, Some(1))));
        p.move_item(0, 2);
        let next = p.next(true).unwrap();
        assert_eq!(p.items[next].path, "/v/3.mp4");
        assert_eq!(p.next(true), None);
    }

    #[test]
    fn urls_keep_case_sensitive_paths_and_tokens() {
        let mut p = list(1, LoopMode::Off);
        let urls = ["https://cdn.example/A.mp4", "https://cdn.example/a.mp4",
            "https://cdn.example/a?sig=A", "https://cdn.example/a?sig=a"].map(str::to_owned);
        p.set_files(&urls, false);
        assert_eq!(p.len(), 4);
        assert_eq!(p.insert(0, Item::new(urls[2].clone())), 2);
        assert_eq!(p.len(), 4);
    }

    #[test]
    fn sidebar_removal_uses_the_shuffled_successor() {
        let mut p = list(4, LoopMode::Off);
        p.shuffle = true;
        p.order = vec![2, 1, 0, 3];
        p.current = Some(1);
        assert!(p.remove(1));
        assert_eq!(p.current, Some(0));
        assert_eq!(p.order, [1, 0, 2]);
        assert_eq!(p.next(true), Some(2));
        assert_eq!(p.next(true), None);
    }

    #[test]
    fn undo_does_not_insert_into_a_different_queue() {
        let mut p = list(3, LoopMode::Off);
        p.remove_current();
        let generation = p.generation();
        p.set_files(&["other.mp4".into()], false);
        assert_eq!(p.restore_item(generation, 0, "/v/0.mp4".into()), None);
        assert_eq!(p.len(), 1);
        assert_eq!(p.items[0].path, "other.mp4");
    }

}

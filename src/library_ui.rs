//! Library home screen, shown whenever nothing is playing:
//! - top bar: search, Library/Folders mode switch, add folder, open file, settings
//! - nav: views (all / continue / recent / most played), collections, tags, folders
//! - content: a virtualized thumbnail grid, or a folder browser with breadcrumbs

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, StrokeKind, TextureHandle, pos2, vec2,
};

use crate::app::fmt_time;
use crate::i18n::{tf, tr};
use crate::icons::{self, Icon};
use crate::library::{Collection, Folder, Library, Video};
use crate::library_manage::{self, Manager};
use crate::playlist::natural_cmp;
use crate::scrolled::scrolled;
use crate::theme::{self, ACCENT, TEXT};

mod top_bar;
mod nav;
mod grid;
mod cards;
mod folders;
pub(crate) mod thumbs;
mod popups;
use top_bar::*;
use grid::*;
use cards::*;
use thumbs::*;
use popups::*;
pub(crate) use nav::nav_item;

const TOP_H: f32 = 56.0;
const NAV_W: f32 = 188.0;
const CARD_MIN_W: f32 = 200.0;
const GAP: f32 = 16.0;
const META_H: f32 = 54.0;
/// Thumbnails the loader may have waiting at once.
const THUMB_QUEUE: usize = 12;
const FINISHED: f32 = crate::history::FINISHED_FRACTION as f32;
/// Thumbnail textures kept in memory (~0.5 MB each at 480 px). The least
/// recently shown ones are dropped beyond this and reloaded on demand.
const MAX_THUMBS: usize = 160;

#[derive(Clone, Copy, PartialEq)]
enum View {
    All,
    Continue,
    Recent,
    MostPlayed,
    /// None = every favorited video.
    Favorites(Option<i64>),
    /// Taken out of the library, to put back.
    Removed,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Grid,
    Folders,
    Manage,
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Added,
    Name,
    Duration,
    Played,
    Plays,
}

pub enum Action {
    None,
    Play(String),
    /// Play from this moment: a favorite noted where it was favorited.
    PlayAt(String, f64),
    /// Queue these files in order and start with the first.
    PlayAll(Vec<String>),
    AddFolder,
    OpenFile,
    Settings,
    /// Back to the player's start page.
    Home,
    Lock,
}

/// What one grid cell shows.
#[derive(Clone)]
enum Cell {
    Video(i64),
    /// A sub-folder in folder mode: display name and its location.
    Folder { name: String, loc: FolderLoc },
}

/// A place in the folder browser: a watched root plus sub-directories.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FolderLoc {
    root: i64,
    parts: Vec<String>,
}

/// What decides the grid's contents; the list is rebuilt when this changes.
#[derive(PartialEq)]
struct GridKey {
    revision: u64,
    view: View,
    sort: Sort,
    search: String,
    tags: Vec<String>,
    folder: Option<i64>,
}

/// A folder's cells and play-all list, for a library revision and location.
type CachedFolder = (u64, Option<FolderLoc>, Rc<Vec<Cell>>, Rc<Vec<String>>);
/// The nav's counts for a library revision: continue / recent / played, and each tag's.
type NavCounts = (u64, [usize; 3], Vec<(String, usize)>);
/// A folder card's cover videos, video count, total length and watched count.
type FolderStats = (Vec<i64>, usize, f64, usize);

/// Sorting and counting thousands of videos on every frame would make the
/// page sluggish, so the results are kept until the library or view changes.
#[derive(Default)]
struct Cached {
    grid: Option<(GridKey, Rc<Vec<Cell>>, f64)>,
    folder: Option<CachedFolder>,
    folder_stats: HashMap<FolderLoc, FolderStats>,
    nav: Option<NavCounts>,
    /// Private mode was on for `folder_stats`.
    hidden: bool,
}

/// Background work on the library, for the progress bar.
#[derive(Default)]
struct Work {
    scanned: Option<usize>,
    probing: Option<(usize, usize)>,
    failed: bool,
    /// When thumbnails started and how many were done then, for the estimate.
    started: Option<(Instant, usize)>,
}

pub struct LibraryView {
    /// Position of each video in `videos`, and after those in `hidden`.
    index: HashMap<i64, usize>,
    cached: Cached,
    work: Work,
    maintenance_warning: Option<&'static str>,
    lib: Option<Library>,
    videos: Vec<Video>,
    /// Videos the viewer took out of the library.
    hidden: Vec<Video>,
    folders: Vec<Folder>,
    collections: Vec<Collection>,
    dirty: bool,
    view: View,
    mode: Mode,
    sort: Sort,
    search: String,
    tags_sel: Vec<String>,
    folder_sel: Option<i64>,
    /// Folder browser location; None = list of watched roots.
    folder_loc: Option<FolderLoc>,
    thumbs: Thumbs,
    manager: Manager,
    /// Counts reloads of `videos`.
    revision: u64,
    /// A disk came or went, so the folders need scanning again.
    rescan: bool,
    /// The library has a password, so it can be locked again.
    pub lockable: bool,
    /// Private mode: leaves out what was watched and how often.
    pub hide_history: bool,
    popups: Popups,
    /// Name typed for a new collection (nav "+" or the picker).
    new_collection: Option<String>,
}

impl LibraryView {
    pub fn new() -> Self {
        Self {
            lib: Library::open(&Library::db_path()).ok(),
            videos: Vec::new(),
            hidden: Vec::new(),
            folders: Vec::new(),
            collections: Vec::new(),
            dirty: true,
            view: View::All,
            mode: Mode::Grid,
            sort: Sort::Added,
            search: String::new(),
            tags_sel: Vec::new(),
            folder_sel: None,
            folder_loc: None,
            thumbs: Thumbs::default(),
            manager: Manager::new(),
            revision: 0,
            rescan: false,
            lockable: false,
            hide_history: false,
            popups: Popups::default(),
            new_collection: None,
            index: HashMap::new(),
            cached: Cached::default(),
            work: Work::default(),
            maintenance_warning: None,
        }
    }

    pub fn maintenance_status(&mut self, recovery: bool, cleanup: bool) {
        self.maintenance_warning = match (recovery, cleanup) {
            (true, _) => Some("Recycle bin recovery pending. Rescan to retry."),
            (_, true) => Some("Recycle bin cleanup incomplete. Rescan to retry."),
            _ => None,
        };
    }

    pub fn scanned(&mut self, found: usize) {
        self.work.failed = false;
        self.work.scanned = Some(found);
    }

    pub fn probed(&mut self, done: usize, total: usize) {
        self.work.scanned = None;
        self.work.probing = Some((done, total));
        self.work.started.get_or_insert((Instant::now(), done));
    }

    pub fn scan_finished(&mut self) {
        self.work = Work::default();
    }

    pub fn scan_failed(&mut self) {
        self.work = Work { failed: true, ..Work::default() };
    }

    /// Forgets every folder, video, tag, collection and set. Files stay.
    /// Returns false, with everything kept, if the database couldn't be cleared.
    pub fn clear(&mut self) -> bool {
        // Cleared first: a busy database must not cost a move in progress.
        if let Some(lib) = &self.lib
            && !lib.clear() {
                return false;
            }
        self.manager.shut_down(self.lib.as_ref());
        // The recycle bin still shows its own.
        if let Some(lib) = &self.lib {
            lib.delete_unused_thumbs(std::time::Duration::ZERO);
        }
        self.manager = Manager::new();
        self.mode = Mode::Grid;
        self.search.clear();
        self.tags_sel.clear();
        self.folder_sel = None;
        self.folder_loc = None;
        self.dirty = true;
        true
    }

    /// The catalog, if it opened.
    pub fn lib(&self) -> Option<&Library> {
        self.lib.as_ref()
    }

    pub fn shut_down(&mut self) {
        self.manager.shut_down(self.lib.as_ref());
    }

    /// True once when the folders should be scanned again.
    pub fn take_rescan(&mut self) -> bool {
        std::mem::take(&mut self.rescan)
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn has_folders(&mut self) -> bool {
        self.reload_if_dirty();
        !self.folders.is_empty()
    }

    pub fn add_folder(&mut self, path: &str) -> bool {
        let added = self.lib.as_ref().and_then(|l| l.add_folder(path)).is_some();
        self.dirty = true;
        added
    }

    /// Whether the file at `path` is favorited; None if it isn't in the library.
    pub fn is_favorite_path(&self, path: &str) -> Option<bool> {
        let lib = self.lib.as_ref()?;
        let id = lib.video_id_for_path(path)?;
        Some(lib.is_favorite(id))
    }

    /// Quick favorite for the player, noting the moment `at`. Returns the
    /// new state, or None if the file isn't in the library.
    pub fn toggle_favorite_path(&mut self, path: &str, at: Option<f64>) -> Option<bool> {
        let lib = self.lib.as_ref()?;
        let id = lib.video_id_for_path(path)?;
        let on = lib.toggle_favorite(id, at);
        self.dirty = true;
        Some(on)
    }

    fn reload_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.revision += 1;
        if let Some(lib) = &self.lib {
            self.videos = lib.videos();
            self.hidden = lib.hidden_videos();
            self.index = self.videos.iter().chain(&self.hidden).enumerate().map(|(i, v)| (v.id, i)).collect();
            self.folders = lib.folders();
            self.collections = lib.collections();
        }
        // Thumbnails may have been regenerated for changed files.
        let current: HashMap<i64, Option<&String>> = self.videos.iter().chain(&self.hidden).map(|v| (v.id, v.thumb.as_ref())).collect();
        self.thumbs.cache.retain(|id, (path, _, _)| current.get(id).copied().flatten() == Some(&*path));
        self.thumbs.failed.retain(|id| current.contains_key(id));
        if self.folder_sel.is_some_and(|f| !self.folders.iter().any(|x| x.id == f)) {
            self.folder_sel = None;
        }
        if self.folder_loc.as_ref().is_some_and(|l| !self.folders.iter().any(|x| x.id == l.root)) {
            self.folder_loc = None;
        }
        if let View::Favorites(Some(c)) = self.view
            && !self.collections.iter().any(|x| x.id == c) {
                self.view = View::Favorites(None);
            }
        if self.view == View::Removed && self.hidden.is_empty() {
            self.view = View::All;
        }
    }

    fn video(&self, id: i64) -> Option<&Video> {
        find_video(&self.index, &self.videos, &self.hidden, id)
    }

    /// Drains background move updates even when the library view isn't on
    /// screen, so finished moves are recorded in the database right away.
    pub fn poll_background(&mut self, ctx: &egui::Context) {
        if self.manager.poll(ctx, self.lib.as_ref()) {
            self.dirty = true;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect) -> Action {
        self.rescan |= self.manager.watch_disks(ui.ctx(), &self.folders);
        self.reload_if_dirty();
        self.receive_thumbs(ui.ctx());
        if self.cached.hidden != self.hide_history {
            self.cached.hidden = self.hide_history;
            self.cached.folder_stats.clear();
        }
        if self.hide_history {
            if matches!(self.view, View::Continue | View::MostPlayed) {
                self.view = View::All;
            }
            if matches!(self.sort, Sort::Played | Sort::Plays) {
                self.sort = Sort::Added;
            }
        }
        let mut action = Action::None;
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, theme::bg());

        let top = Rect::from_min_size(rect.min, vec2(rect.width(), TOP_H));
        if let Some(a) = self.top_bar(ui, &p, top) {
            action = a;
        }
        let nav = Rect::from_min_max(pos2(rect.left(), top.bottom()), pos2(rect.left() + NAV_W, rect.bottom()));
        let status = self.status_bar(ui, &p, rect);
        let content = Rect::from_min_max(pos2(nav.right(), top.bottom()), pos2(rect.right(), rect.bottom() - status));
        if self.mode == Mode::Manage && !self.folders.is_empty() {
            if let Some(a) = self.manage(ui, &p, nav, content) {
                action = a;
            }
            return action;
        }
        self.nav(ui, &p, nav);

        // A library with no folders yet explains how to start one.
        let content_action = if self.folders.is_empty() {
            empty_library(ui, &p, content)
        } else if self.mode == Mode::Folders {
            self.folder_browser(ui, &p, content)
        } else {
            self.grid_view(ui, &p, content)
        };
        if !matches!(content_action, Action::None) {
            action = content_action;
        }
        self.tag_editor(ui);
        self.favorite_picker(ui);
        self.folder_removal_dialog(ui);
        action
    }

    fn manage(&mut self, ui: &mut egui::Ui, p: &egui::Painter, nav: Rect, content: Rect) -> Option<Action> {
        self.cached.folder_stats.clear();
        let mut thumbs = HashMap::new();
        for id in self.manager.visible() {
            self.ensure_thumb(ui.ctx(), id);
            if let Some(texture) = self.use_thumb(id) {
                thumbs.insert(id, texture);
            }
        }
        self.evict_thumbs();
        let lib = self.lib.as_ref()?;
        let data = library_manage::Data {
            lib,
            videos: &self.videos,
            hidden: &self.hidden,
            folders: &self.folders,
            search: &self.search,
            revision: self.revision,
            index: &self.index,
            collections: &self.collections,
            thumbs: &thumbs,
        };
        self.manager.nav(ui, p, nav, &data);
        let out = self.manager.show(ui, p, content, &data);
        if self.manager.take_changed() {
            self.dirty = true;
        }
        if out.clear_search {
            self.search.clear();
        }
        out.play.map(Action::Play)
    }

    // ---- Top bar -------------------------------------------------------

    // ---- Nav -----------------------------------------------------------

    // ---- Grid view -----------------------------------------------------

    // ---- Folder browser ------------------------------------------------

    // ---- Shared grid ---------------------------------------------------

    // ---- Popups --------------------------------------------------------

}

/// The video `index` points at, in `videos` or after them in `hidden`.
fn find_video<'a>(index: &HashMap<i64, usize>, videos: &'a [Video], hidden: &'a [Video], id: i64) -> Option<&'a Video> {
    let at = *index.get(&id)?;
    videos.get(at).or_else(|| hidden.get(at.checked_sub(videos.len())?))
}

pub(crate) fn base_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

pub(crate) fn placeholder_color(id: i64) -> Color32 {
    const C: [(u8, u8, u8); 6] = [(15, 34, 51), (42, 26, 46), (19, 38, 28), (43, 33, 19), (26, 31, 51), (16, 40, 42)];
    let (r, g, b) = C[(id.unsigned_abs() % C.len() as u64) as usize];
    Color32::from_rgb(r, g, b)
}

impl ThumbLoader {
    fn start(ctx: egui::Context) -> Self {
        let (jobs, todo) = mpsc::channel::<(i64, String)>();
        let (done, results) = mpsc::channel();
        // It ends when this loader, and so `jobs`, is dropped.
        let spawned = std::thread::Builder::new().name("thumb-loader".into()).spawn(move || {
            for (id, path) in todo {
                let image = decode_thumb(&path);
                if done.send((id, path, image)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        if let Err(e) = spawned {
            eprintln!("thumbnail loader: {e}");
        }
        Self { jobs, results, waiting: HashSet::new() }
    }

    /// Queues a thumbnail unless it's queued already or the queue is full:
    /// what scrolls past quickly shouldn't keep the loader busy afterwards.
    fn request(&mut self, id: i64, path: String) {
        if self.waiting.len() >= THUMB_QUEUE || self.waiting.contains(&id) {
            return;
        }
        if self.jobs.send((id, path)).is_ok() {
            self.waiting.insert(id);
        }
    }

    fn take(&mut self) -> Vec<ThumbResult> {
        let out: Vec<ThumbResult> = self.results.try_iter().collect();
        for (id, ..) in &out {
            self.waiting.remove(id);
        }
        out
    }
}

/// Truncates `text` with "…" so it fits in `max_w`.
pub(crate) fn elide(p: &egui::Painter, text: &str, font: FontId, max_w: f32) -> String {
    let fits = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), theme::text()).size().x <= max_w;
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let t: String = chars[..mid].iter().collect::<String>() + "…";
        if fits(&t) { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

/// Whether `path` is a file on this computer (not a network stream), which
/// the file manager can show.
pub(crate) fn is_local_file(path: &str) -> bool {
    !path.is_empty() && !path.contains("://")
}

/// Shows the folder holding the playing file, with the file selected, or
/// says why not. Returns the OSD text.
pub(crate) fn reveal_playing(path: &str) -> &'static str {
    if is_local_file(path) {
        reveal_in_file_manager(path);
        tr("Showing in folder")
    } else {
        tr("Not a file on this computer")
    }
}

pub(crate) fn reveal_in_file_manager(path: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.replace('/', "\\"))).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").args(["-R", path]).spawn();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(dir) = Path::new(path).parent() {
            let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_files_can_be_shown_in_a_folder() {
        assert!(is_local_file("/Users/me/Movies/a.mp4"));
        assert!(is_local_file(r"C:\Videos\a.mp4"));
        assert!(is_local_file(r"\\nas\media\a.mp4"));
        assert!(!is_local_file("https://example.com/a.m3u8"));
        assert!(!is_local_file(""));
    }
}

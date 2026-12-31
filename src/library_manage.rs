//! The library's Manage page: videos by folder set, search across folders and
//! videos, moving files, and checking for likely duplicates.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::app::fmt_time;
use crate::duplicates::{self, Group, Item, Level, Options, Progress as Comparing};
use crate::file_move::{self, FolderJob, Job, Mover, Msg, Task};
use crate::i18n::{tf, tr};
use crate::library::{Collection, Folder, FolderSet, Library, Video};
use crate::library_ui::{base_name, elide, nav_item, placeholder_color, reveal_in_file_manager};
use crate::playlist::natural_cmp;
use crate::scrolled::scrolled;
use crate::theme::{self, ACCENT};

mod moves;
mod videos;
mod dup_page;
mod dialogs;
mod trashing;
mod widgets;
use videos::*;
use dialogs::*;
use widgets::*;
use dup_page::Duplicates;
use moves::Moves;
use trashing::Trashing;

const ROW_H: f32 = 44.0;
const BAR_H: f32 = 48.0;
const COL_DURATION: f32 = 76.0;
const COL_SIZE: f32 = 76.0;
const COL_DATE: f32 = 88.0;
/// Where a row's picture and text start.
const THUMB_X: f32 = 30.0;
const TEXT_X: f32 = 84.0;
const DISK_CHECK_SECS: f64 = 5.0;
const TOAST_SECS: f64 = 8.0;
/// Limits on what the folder picker lists, so a huge disk can't stall it.
const MAX_PICKER_DIRS: usize = 3000;
const MAX_PICKER_DEPTH: usize = 8;
const MAX_GROUPS_SHOWN: usize = 300;
pub(crate) const MARKED: Color32 = Color32::from_rgb(0xF0, 0x71, 0x67);

const LEVELS: [(Level, &str); 3] = [(Level::Strict, "Strict"), (Level::Normal, "Normal"), (Level::Loose, "Loose")];

impl Data<'_> {
    fn video(&self, id: i64) -> Option<&Video> {
        self.videos.get(*self.index.get(&id)?)
    }
}

pub struct Data<'a> {
    pub lib: &'a Library,
    pub videos: &'a [Video],
    /// Taken out of the library by the viewer. They still move with their folder.
    pub hidden: &'a [Video],
    pub folders: &'a [Folder],
    pub search: &'a str,
    /// Changes whenever `videos` is reloaded.
    pub revision: u64,
    /// Position of each video in `videos`.
    pub index: &'a HashMap<i64, usize>,
    pub collections: &'a [Collection],
    /// Thumbnails loaded for the videos that were on screen.
    pub thumbs: &'a HashMap<i64, egui::TextureId>,
}

#[derive(Default)]
pub struct Outcome {
    pub play: Option<String>,
    pub clear_search: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Videos,
    Duplicates,
}

#[derive(Clone, Copy, PartialEq)]
enum Col {
    Name,
    Duration,
    Size,
    Date,
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    All,
    Strong,
    Weak,
}

/// What decides the list's rows.
#[derive(PartialEq)]
struct RowsKey {
    revision: u64,
    set: Option<i64>,
    cwd: Option<PathBuf>,
    search: String,
    col: Col,
    descending: bool,
    offline: HashSet<i64>,
}

#[derive(Default, Clone, Copy)]
struct Stats {
    count: usize,
    duration: f64,
    size: i64,
    mtime: i64,
}

enum Row {
    Header(String),
    Folder { path: PathBuf, stats: Stats, parent: Option<String>, offline: bool, root: bool },
    Video { id: i64, with_path: bool },
}

/// What a duplicate search was run on: the options, the library's revision,
/// the folder set, the number of videos and the folder it was limited to.
type Searched = (Options, u64, Option<i64>, usize, Option<PathBuf>);

#[derive(Default)]
struct Progress {
    name: String,
    done: u64,
    total: u64,
    verifying: bool,
    moved: usize,
    failed: usize,
    partial: usize,
    no_undo: usize,
    jobs: usize,
}

struct Toast {
    text: String,
    at: f64,
    undo: bool,
}

/// The watched folders that couldn't be reached at the last look.
struct Disks {
    offline: HashSet<i64>,
    /// Asked at this time; the next look isn't before [`DISK_CHECK_SECS`].
    checked_at: f64,
    looking: Option<Receiver<HashSet<i64>>>,
}

impl Default for Disks {
    fn default() -> Self {
        Self { offline: HashSet::new(), checked_at: f64::NEG_INFINITY, looking: None }
    }
}

enum Undo {
    Moves,
    Ignored(String),
}

pub struct Manager {
    page: Page,
    set: Option<i64>,
    sets: Vec<FolderSet>,
    sets_dirty: bool,
    cwd: Option<PathBuf>,
    col: Col,
    descending: bool,
    selected: HashSet<i64>,
    selected_dirs: HashSet<PathBuf>,
    rows: Option<(RowsKey, Rc<Vec<Row>>)>,
    /// Videos drawn last frame, whose thumbnails are wanted.
    visible: Vec<i64>,
    disks: Disks,
    dialog: Option<Dialog>,
    moves: Moves,
    trashing: Option<Trashing>,
    undo: Option<Undo>,
    toast: Option<Toast>,
    dup: Duplicates,
    changed: bool,
}

impl Manager {
    pub fn new() -> Self {
        Self {
            page: Page::Videos,
            set: None,
            sets: Vec::new(),
            sets_dirty: true,
            cwd: None,
            col: Col::Date,
            descending: true,
            selected: HashSet::new(),
            selected_dirs: HashSet::new(),
            rows: None,
            visible: Vec::new(),
            disks: Disks::default(),
            dialog: None,
            moves: Moves::default(),
            trashing: None,
            undo: None,
            toast: None,
            dup: Duplicates::default(),
            changed: false,
        }
    }

    fn say(&mut self, ctx: &egui::Context, text: String, undo: Option<Undo>) {
        self.undo = undo;
        self.toast = Some(Toast { undo: self.undo.is_some(), text, at: ctx.input(|i| i.time) });
    }

    fn root_ids(&self, folders: &[Folder]) -> Vec<i64> {
        let chosen = self.set.and_then(|id| self.sets.iter().find(|s| s.id == id));
        match chosen {
            Some(s) => s.folders.iter().copied().filter(|f| folders.iter().any(|x| x.id == *f)).collect(),
            None => folders.iter().map(|f| f.id).collect(),
        }
    }

    // ---- Moving --------------------------------------------------------

    /// Looks now and then for disks coming and going, without blocking the
    /// UI on one that's gone. Returns true when one did, for a new scan.
    pub fn watch_disks(&mut self, ctx: &egui::Context, folders: &[Folder]) -> bool {
        let now = ctx.input(|i| i.time);
        let mut changed = false;
        if let Some(rx) = &self.disks.looking {
            match rx.try_recv() {
                Ok(offline) => {
                    self.disks.looking = None;
                    changed = offline != self.disks.offline;
                    self.disks.offline = offline;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.disks.looking = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        } else if now - self.disks.checked_at >= DISK_CHECK_SECS {
            self.disks.checked_at = now;
            let roots: Vec<(i64, PathBuf)> = folders.iter().map(|f| (f.id, PathBuf::from(&f.path))).collect();
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            let started = std::thread::Builder::new().name("disk-check".into()).spawn(move || {
                let offline = roots.into_iter().filter(|(_, p)| !p.is_dir()).map(|(id, _)| id).collect();
                let _ = tx.send(offline);
                wake.request_repaint();
            });
            self.disks.looking = started.is_ok().then_some(rx);
        }
        ctx.request_repaint_after_secs(DISK_CHECK_SECS as f32);
        changed
    }

    // ---- Navigation ----------------------------------------------------

    pub fn nav(&mut self, ui: &mut egui::Ui, p: &egui::Painter, nav: Rect, d: &Data) {
        if self.sets_dirty {
            self.sets = d.lib.folder_sets();
            self.sets_dirty = false;
        }
        p.line_segment([nav.right_top(), nav.right_bottom()], Stroke::new(0.5, theme::line()));
        scrolled(ui, nav, "manage_nav", |ui, nav| self.nav_items(ui, nav, d));
    }

    /// Everything in the nav, from the top of `nav`. Returns the y after it.
    fn nav_items(&mut self, ui: &mut egui::Ui, nav: Rect, d: &Data) -> f32 {
        let np = ui.painter().clone();
        let mut y = nav.top() + 12.0;
        np.text(pos2(nav.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, "FOLDER SETS", FontId::monospace(10.0), theme::text_3());
        let plus = Rect::from_center_size(pos2(nav.right() - 20.0, y + 8.0), vec2(22.0, 22.0));
        let pr = ui.interact(plus, ui.scope_id().with("new_set"), Sense::click());
        np.text(plus.center(), Align2::CENTER_CENTER, "+", FontId::proportional(15.0), if pr.hovered() { ACCENT } else { theme::text_3() });
        if pr.clicked() {
            self.dialog = Some(Dialog::NewSet { name: String::new(), picked: Vec::new(), error: None });
        }
        y += 22.0;

        let videos_page = self.page == Page::Videos;
        let r = Rect::from_min_size(pos2(nav.left(), y), vec2(nav.width(), 30.0));
        if nav_item(ui, &np, r, "set_all", tr("All folders"), Some(d.videos.len()), videos_page && self.set.is_none()) {
            self.choose_set(None);
        }
        y += 30.0;
        let mut delete = None;
        for set in self.sets.clone() {
            let r = Rect::from_min_size(pos2(nav.left(), y), vec2(nav.width(), 30.0));
            let count = d.videos.iter().filter(|v| set.folders.contains(&v.folder_id)).count();
            if nav_item(ui, &np, r, ("set", set.id), &set.name, Some(count), videos_page && self.set == Some(set.id)) {
                self.choose_set(Some(set.id));
            }
            ui.interact(r, ui.scope_id().with(("set_menu", set.id)), Sense::click()).context_menu(|ui| {
                if ui.button(tr("Delete set")).clicked() {
                    delete = Some(set.id);
                    ui.close();
                }
            });
            y += 30.0;
        }
        if let Some(id) = delete {
            d.lib.delete_folder_set(id);
            self.sets_dirty = true;
            if self.set == Some(id) {
                self.choose_set(None);
            }
        }

        y += 12.0;
        np.text(pos2(nav.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, "TOOLS", FontId::monospace(10.0), theme::text_3());
        y += 22.0;
        let r = Rect::from_min_size(pos2(nav.left(), y), vec2(nav.width(), 30.0));
        if nav_item(ui, &np, r, "dups", tr("Possible duplicates"), None, !videos_page) {
            self.dup.scope = None;
            self.page = Page::Duplicates;
            self.clear_selection();
        }
        y + 42.0
    }

    fn choose_set(&mut self, set: Option<i64>) {
        self.set = set;
        self.page = Page::Videos;
        self.cwd = None;
        self.clear_selection();
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.selected_dirs.clear();
    }

    // ---- Content -------------------------------------------------------

    pub fn show(&mut self, ui: &mut egui::Ui, p: &egui::Painter, rect: Rect, d: &Data) -> Outcome {
        let mut out = Outcome::default();
        self.visible.clear();
        match self.page {
            Page::Videos => self.videos_page(ui, p, rect, d, &mut out),
            Page::Duplicates => self.duplicates_page(ui, p, rect, d, &mut out),
        }
        self.dialogs(ui, d);
        self.progress_dialog(ui);
        self.trash_progress(ui);
        self.draw_toast(ui, p, rect, d);
        out
    }

    /// The thumbnails to load for the next frame.
    pub fn visible(&self) -> Vec<i64> {
        self.visible.clone()
    }

    /// The same check, from outside this page: any library folder can be
    /// asked for, whichever set was open here.
    pub fn check_library_folder(&mut self, path: PathBuf) {
        self.set = None;
        self.cwd = None;
        self.check_folder(path);
    }

    // ---- Duplicates ----------------------------------------------------

    // ---- Dialogs -------------------------------------------------------

    /// True once after a dialog changed the library.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use super::dup_page::in_scope;

    #[test]
    fn a_folder_check_includes_subfolders_only() {
        let dir = Path::new("/v/\u{7535}\u{5F71}");
        assert!(in_scope("/v/\u{7535}\u{5F71}/a.mp4", Some(dir)));
        assert!(in_scope("/v/\u{7535}\u{5F71}/\u{79D1}\u{5E7B}/a.mp4", Some(dir)));
        assert!(!in_scope("/v/\u{7535}\u{5F71}\u{4E8C}/a.mp4", Some(dir)));
        assert!(!in_scope("/v/a.mp4", Some(dir)));
        assert!(in_scope("/v/a.mp4", None));
    }

    #[test]
    fn names_must_work_on_every_system() {
        assert!(valid_name("\u{7B2C} 2 \u{96C6}"));
        assert!(!valid_name("  "));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("a:b"));
        assert!(!valid_name(".hidden"));
    }

    #[test]
    fn renaming_keeps_the_extension_and_refuses_a_clash() {
        let dir = TestDir::new("rename");
        let from = dir.join("a.mp4");
        std::fs::write(&from, b"x").unwrap();
        std::fs::write(dir.join("b.mp4"), b"y").unwrap();
        assert_eq!(rename_video(&from, "b"), Err("That name is already taken"));
        assert_eq!(rename_video(&from, "a"), Ok(from.clone()));
        let to = rename_video(&from, "c").unwrap();
        assert_eq!(to, dir.join("c.mp4"));
        assert!(to.exists() && !from.exists());
    }

    #[test]
    fn dates_read_in_utc() {
        assert_eq!(format_date(0), "—");
        assert_eq!(format_date(1), "1970-01-01");
        assert_eq!(format_date(1_709_164_800), "2024-02-29");
        assert_eq!(format_date(1_735_689_599), "2024-12-31");
    }

    #[test]
    fn sizes_pick_a_readable_unit() {
        assert_eq!(format_size(58_200_000_000), "58.2 GB");
        assert_eq!(format_size(350_000_000), "350 MB");
    }
}

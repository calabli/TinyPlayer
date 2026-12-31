//! Dialogs (move, rename, trash, folder sets), move progress, and the toast with undo.

use super::*;

pub(super) struct Dir {
    pub(super) root: i64,
    pub(super) path: PathBuf,
    pub(super) depth: usize,
}

pub(super) enum Dialog {
    NewSet { name: String, picked: Vec<i64>, error: Option<&'static str> },
    Move(Box<MovePicker>),
    /// `from_marks`: chosen on the Duplicates page, so one of each group must stay.
    Trash { ids: Vec<i64>, from_marks: bool },
    Rename { id: i64, stem: String, error: Option<&'static str> },
    Tag { ids: Vec<i64>, name: String, error: Option<&'static str> },
    Collect { ids: Vec<i64>, picked: Vec<i64> },
}

pub(super) struct MovePicker {
    ids: Vec<i64>,
    folders: Vec<PathBuf>,
    targets: MoveTargets,
    filter: String,
    pick: Option<usize>,
    new_name: String,
    error: Option<&'static str>,
    shown: Option<(String, Vec<usize>)>,
    check: Option<(usize, bool, bool)>,
}

enum MoveTargets {
    Loading(DirectorySearch),
    Ready(Vec<Dir>),
    Failed,
}

impl MoveTargets {
    fn poll(&mut self) {
        if let Self::Loading(search) = self {
            match search.rx.try_recv() {
                Ok(dirs) => *self = Self::Ready(dirs),
                Err(mpsc::TryRecvError::Disconnected) => *self = Self::Failed,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
}

struct DirectorySearch {
    rx: Receiver<Vec<Dir>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for DirectorySearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl MovePicker {
    pub(super) fn new(ids: Vec<i64>, folders: Vec<PathBuf>, mut roots: Vec<(i64, PathBuf)>, ctx: &egui::Context) -> Self {
        roots.truncate(MAX_PICKER_DIRS);
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let wake = ctx.clone();
        let worker = std::thread::Builder::new().name("move-folders".into()).spawn(move || {
            let mut dirs = Vec::new();
            let mut roots = roots.into_iter();
            while let Some((root, path)) = roots.next() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Reserve one entry for every remaining watched root.
                let limit = MAX_PICKER_DIRS - roots.len();
                walk(root, &path, 0, limit, &mut dirs, &stop);
            }
            let _ = tx.send(dirs);
            wake.request_repaint();
        });
        let targets = if worker.is_ok() {
            MoveTargets::Loading(DirectorySearch { rx, cancel })
        } else {
            MoveTargets::Failed
        };
        Self {
            ids, folders, targets, filter: String::new(), pick: None, new_name: String::new(),
            error: None, shown: None, check: None,
        }
    }
}

fn walk(root: i64, dir: &Path, depth: usize, limit: usize, out: &mut Vec<Dir>, stop: &std::sync::atomic::AtomicBool) {
    if out.len() >= limit || stop.load(Ordering::Relaxed) {
        return;
    }
    out.push(Dir { root, path: dir.to_path_buf(), depth });
    if depth >= MAX_PICKER_DEPTH || out.len() >= limit {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut subs: Vec<PathBuf> = entries
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .take(limit - out.len())
        .map(|e| e.path())
        .collect();
    subs.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    for sub in subs {
        if out.len() >= limit || stop.load(Ordering::Relaxed) {
            break;
        }
        walk(root, &sub, depth + 1, limit, out, stop);
    }
}

fn draw_move_folders(
    ui: &mut egui::Ui,
    dirs: &[Dir],
    filter: &mut String,
    pick: &mut Option<usize>,
    error: &mut Option<&'static str>,
    shown: &mut Option<(String, Vec<usize>)>,
) {
    ui.add(egui::TextEdit::singleline(filter).hint_text(tr("Search folders")).desired_width(f32::INFINITY));
    ui.add_space(6.0);
    if shown.as_ref().is_none_or(|(text, _)| text != filter) {
        let needle = filter.to_lowercase();
        let matching = dirs.iter().enumerate().filter(|(_, dir)| dir.path.to_string_lossy().to_lowercase().contains(&needle));
        *shown = Some((filter.clone(), matching.map(|(i, _)| i).collect()));
    }
    let rows: &[usize] = shown.as_ref().map_or(&[], |(_, rows)| rows);
    let row_h = ui.spacing().interact_size.y;
    // Only the rows in view are laid out: a library can have thousands of folders.
    egui::ScrollArea::vertical().max_height(240.0).auto_shrink([false, true]).show_rows(ui, row_h, rows.len(), |ui, range| {
        for &i in &rows[range] {
            let dir = &dirs[i];
            ui.horizontal(|ui| {
                ui.add_space(dir.depth as f32 * 14.0);
                if ui.selectable_label(*pick == Some(i), base_name(&dir.path.to_string_lossy())).clicked() {
                    *pick = Some(i);
                    *error = None;
                }
            });
        }
    });
}

fn move_jobs(dir: Option<&Dir>, videos: &[&Video], folders: &[PathBuf]) -> Result<Vec<Task>, &'static str> {
    let dir = dir.ok_or("Choose a folder")?;
    if folders.iter().any(|f| dir.path.starts_with(f)) {
        return Err("A folder can't move into itself");
    }
    // Moving a parent already moves any selected descendant.
    let top: Vec<&PathBuf> = folders.iter()
        .filter(|f| !folders.iter().any(|other| other != *f && f.starts_with(other)))
        .collect();
    let mut jobs: Vec<Task> = top.iter()
        .filter(|f| f.parent() != Some(dir.path.as_path()))
        .map(|f| Task::Folder(FolderJob { expected: None, from: (*f).clone(), to_dir: dir.path.clone(), to_name: None, folder_id: dir.root }))
        .collect();
    jobs.extend(videos.iter()
        .filter(|v| Path::new(&v.path).parent() != Some(dir.path.as_path()))
        .filter(|v| !top.iter().any(|f| Path::new(&v.path).starts_with(f)))
        .map(|v| Task::File(Job { expected: None, id: v.id, from: PathBuf::from(&v.path), to_dir: dir.path.clone(), to_name: None, folder_id: dir.root })));
    if jobs.is_empty() { Err("The videos are already here") } else { Ok(jobs) }
}

/// Names that work on both Windows and macOS.
pub(super) fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !name.starts_with('.') && !name.chars().any(|c| "/\\:*?\"<>|".contains(c) || c.is_control())
}

/// Renames a file, keeping its extension. `stem` is the new name without it.
pub(super) fn rename_video(from: &Path, stem: &str) -> Result<PathBuf, &'static str> {
    if !valid_name(stem) {
        return Err("Enter a name without special characters");
    }
    let mut name = stem.trim().to_string();
    if let Some(ext) = from.extension() {
        name = format!("{name}.{}", ext.to_string_lossy());
    }
    let to = from.with_file_name(name);
    if to == from {
        return Ok(to);
    }
    // On a case-insensitive disk, a new case of the same name exists already.
    let same_file = matches!((std::fs::canonicalize(from), std::fs::canonicalize(&to)), (Ok(a), Ok(b)) if a == b);
    if to.exists() && !same_file {
        return Err("That name is already taken");
    }
    let renamed = if same_file { std::fs::rename(from, &to) } else { crate::file_move::rename_exclusive(from, &to) };
    renamed.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists { "That name is already taken" } else { "Couldn't rename this file" }
    })?;
    Ok(to)
}

pub(super) fn to_trash(path: &str) -> bool {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        // The default goes through Finder, which asks for a permission first.
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context.delete(path).is_ok()
}

impl Manager {
    pub(super) fn dialogs(&mut self, ui: &mut egui::Ui, d: &Data) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let ctx = ui.ctx().clone();
        let mut close = false;
        egui::Modal::new(ui.scope_id().with("manage_dialog")).show(&ctx, |ui| {
            ui.set_width(420.0);
            close = match &dialog {
                Dialog::NewSet { .. } => self.new_set_dialog(ui, d, &mut dialog),
                Dialog::Move(_) => self.move_dialog(ui, &ctx, d, &mut dialog),
                Dialog::Trash { .. } => self.trash_dialog(ui, &ctx, d, &mut dialog),
                Dialog::Rename { .. } => self.rename_dialog(ui, d, &mut dialog),
                Dialog::Tag { .. } => self.tag_dialog(ui, &ctx, d, &mut dialog),
                Dialog::Collect { .. } => self.collect_dialog(ui, &ctx, d, &mut dialog),
            };
        });
        // Only Esc: the click that opened a dialog would count as one outside.
        if !close && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dialog = Some(dialog);
        }
    }

    /// Naming a new folder set and picking its folders.
    fn new_set_dialog(&mut self, ui: &mut egui::Ui, d: &Data, dialog: &mut Dialog) -> bool {
        let Dialog::NewSet { name, picked, error } = dialog else { return false };
        let mut close = false;
        ui.label(tr("New folder set"));
        ui.add_space(6.0);
        ui.add(egui::TextEdit::singleline(name).hint_text(tr("Set name, like Work footage")).desired_width(f32::INFINITY));
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            for f in d.folders {
                let mut on = picked.contains(&f.id);
                if ui.checkbox(&mut on, f.path.as_str()).changed() {
                    if on {
                        picked.push(f.id);
                    } else {
                        picked.retain(|x| *x != f.id);
                    }
                }
            }
        });
        if let Some(e) = error {
            ui.colored_label(MARKED, tr(e));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
            if ui.button(tr("Create set")).clicked() {
                if name.trim().is_empty() {
                    *error = Some("Enter a set name");
                } else if picked.is_empty() {
                    *error = Some("Choose at least one folder");
                } else {
                    self.set = d.lib.create_folder_set(name.trim(), picked);
                    self.sets_dirty = true;
                    self.page = Page::Videos;
                    self.cwd = None;
                    close = true;
                }
            }
        });
        close
    }

    /// Picking a folder (or making one) to move videos into.
    fn move_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, d: &Data, dialog: &mut Dialog) -> bool {
        let Dialog::Move(picker) = dialog else { return false };
        let MovePicker { ids, folders, targets, filter, pick, new_name, error, shown, check } = picker.as_mut();
        targets.poll();
        let dirs = match targets {
            MoveTargets::Ready(dirs) => dirs,
            MoveTargets::Loading(_) => {
                ui.spinner();
                ui.label(tr("Loading folders…"));
                return ui.button(tr("Cancel")).clicked();
            }
            MoveTargets::Failed => {
                ui.label(tr("Couldn't list folders"));
                return ui.button(tr("OK")).clicked();
            }
        };
        let mut close = false;
        ui.label(tf("Move {} items to", &[&(ids.len() + folders.len())]));
        ui.add_space(6.0);
        draw_move_folders(ui, dirs, filter, pick, error, shown);
        let chosen = |ids: &[i64]| -> Vec<&Video> {
            let ids: HashSet<i64> = ids.iter().copied().collect();
            d.videos.iter().filter(|v| ids.contains(&v.id)).collect()
        };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(new_name).hint_text(tr("New folder name")).desired_width(280.0));
            if ui.button(tr("New folder")).clicked() {
                match pick.and_then(|i| dirs.get(i)).map(|dir| (dir.root, dir.depth, dir.path.clone())) {
                    None => *error = Some("Choose a folder"),
                    Some(_) if !valid_name(new_name) => *error = Some("Enter a name without special characters"),
                    Some((root, depth, parent)) => {
                        let path = parent.join(new_name.trim());
                        if path.exists() {
                            *error = Some("That name is already taken");
                        } else if std::fs::create_dir(&path).is_ok() {
                            let at = pick.map_or(dirs.len(), |i| i + 1);
                            dirs.insert(at, Dir { root, path, depth: depth + 1 });
                            *pick = Some(at);
                            *shown = None;
                            *check = None;
                            new_name.clear();
                            *error = None;
                        } else {
                            *error = Some("Couldn't create a folder here");
                        }
                    }
                }
            }
        });
        if let Some((at, dir)) = pick.and_then(|i| dirs.get(i).map(|dir| (i, dir))) {
            ui.add_space(6.0);
            ui.label(dir.path.to_string_lossy());
            let (_, other_disk, clash) = *check.filter(|(i, ..)| *i == at).get_or_insert_with(|| {
                let chosen = chosen(ids);
                let other_disk = chosen.iter().any(|v| !file_move::same_disk(Path::new(&v.path), &dir.path))
                    || folders.iter().any(|f| !file_move::same_disk(f, &dir.path));
                let clash = chosen
                    .iter()
                    .any(|v| dir.path.join(base_name(&v.path)).exists() && Path::new(&v.path).parent() != Some(dir.path.as_path()));
                (at, other_disk, clash)
            });
            *check = Some((at, other_disk, clash));
            if other_disk {
                ui.colored_label(theme::text_2(), tr("This is another disk: files are copied and checked before the originals go"));
            }
            if clash {
                ui.colored_label(theme::text_2(), tr("A file with this name exists. Both are kept and the new one is renamed."));
            }
        }
        if let Some(e) = error {
            ui.colored_label(MARKED, tr(e));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
            if ui.button(tr("Move here")).clicked() {
                match move_jobs(pick.and_then(|i| dirs.get(i)), &chosen(ids), folders) {
                    Ok(jobs) => {
                        self.start_moves(ctx, jobs, d.videos.iter().chain(d.hidden));
                        close = true;
                    }
                    Err(message) => *error = Some(message),
                }
            }
        });
        close
    }

    /// Confirming videos go to the trash.
    fn trash_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, d: &Data, dialog: &mut Dialog) -> bool {
        let Dialog::Trash { ids, from_marks } = dialog else { return false };
        let mut close = false;
        if *from_marks {
            // The library may have changed since the question came up.
            self.prune_marks(d);
            ids.retain(|id| self.dup.marked.contains(id));
        }
        let chosen: Vec<&Video> = d.videos.iter().filter(|v| ids.contains(&v.id)).collect();
        let size: i64 = chosen.iter().map(|v| v.size).sum();
        ui.label(tf("Move {} videos to the Trash?", &[&chosen.len()]));
        ui.add_space(4.0);
        ui.colored_label(theme::text_2(), tf("{} in total. You can restore them from the Trash; space is freed when it's emptied.", &[&format_size(size)]));
        ui.add_space(6.0);
        let row_h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().max_height(200.0).auto_shrink([false, true]).show_rows(ui, row_h, chosen.len(), |ui, range| {
            for v in &chosen[range] {
                ui.add(egui::Label::new(base_name(&v.path)).truncate()).on_hover_text(&v.path);
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
            if ui.add_enabled(!chosen.is_empty(), egui::Button::new(tr("Move to Trash"))).clicked() {
                let files = chosen.iter().map(|v| (v.id, v.path.clone())).collect();
                let wake = ctx.clone();
                self.trashing = Trashing::start(files, Library::db_path(), to_trash, move || wake.request_repaint());
                if self.trashing.is_none() {
                    self.say(ctx, tf("{} moved to the Trash, {} failed", &[&0, &chosen.len()]), None);
                }
                close = true;
            }
        });
        close
    }

    /// Takes in what the Trash worker did. Returns true if videos left the library.
    pub(super) fn poll_trash(&mut self, ctx: &egui::Context) -> bool {
        let Some(trashing) = &mut self.trashing else { return false };
        let step = trashing.poll();
        for id in &step.gone {
            self.dup.marked.remove(id);
            self.selected.remove(id);
        }
        if step.finished {
            let (moved, failed) = (trashing.moved, trashing.failed);
            self.trashing = None;
            let text = if failed > 0 {
                tf("{} moved to the Trash, {} failed", &[&moved, &failed])
            } else {
                tf("Moved {} videos to the Trash", &[&moved])
            };
            self.say(ctx, text, None);
        }
        // Once at the end: reloading a big library after each file isn't free.
        step.finished
    }

    pub(super) fn trash_progress(&mut self, ui: &mut egui::Ui) {
        let Some(trashing) = &self.trashing else { return };
        let done = trashing.moved + trashing.failed;
        egui::Modal::new(ui.scope_id().with("manage_trashing")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.label(tf("Moving to the Trash: {} of {}", &[&(done + 1).min(trashing.total), &trashing.total]));
            ui.add_space(6.0);
            ui.add(egui::ProgressBar::new(done as f32 / trashing.total.max(1) as f32).desired_height(6.0));
            ui.add_space(6.0);
            if ui.button(tr("Cancel")).clicked() {
                trashing.cancel();
            }
        });
    }

    /// Renaming one video file.
    fn rename_dialog(&mut self, ui: &mut egui::Ui, d: &Data, dialog: &mut Dialog) -> bool {
        let Dialog::Rename { id, stem, error } = dialog else { return false };
        let mut close = false;
        ui.label(tr("Rename"));
        ui.add_space(6.0);
        let edit = ui.add(egui::TextEdit::singleline(stem).desired_width(f32::INFINITY));
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.colored_label(theme::text_2(), tr("Renames the file on disk. Progress, favorites, and tags stay."));
        if let Some(e) = error {
            ui.colored_label(MARKED, tr(e));
        }
        ui.add_space(6.0);
        let mut go = enter;
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
            go |= ui.button(tr("Rename")).clicked();
        });
        if let (true, Some(v)) = (go, d.video(*id)) {
            match rename_video(Path::new(&v.path), stem) {
                Err(e) => *error = Some(e),
                Ok(to) => {
                    let moved = crate::library::MoveSource::from(v).moved(&to, v.folder_id);
                    self.moves.queue(moved, ui.ctx());
                    self.changed = true;
                    close = true;
                }
            }
        }
        close
    }

    /// Adding a tag to several videos.
    fn tag_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, d: &Data, dialog: &mut Dialog) -> bool {
        let Dialog::Tag { ids, name, error } = dialog else { return false };
        let mut close = false;
        ui.label(tf("Tag {} videos", &[&ids.len()]));
        ui.add_space(6.0);
        ui.add(egui::TextEdit::singleline(name).hint_text(tr("Tag name")).desired_width(f32::INFINITY));
        if let Some(e) = error {
            ui.colored_label(MARKED, tr(e));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
            if ui.button(tr("Add tag")).clicked() {
                if name.trim().is_empty() {
                    *error = Some("Enter a tag name");
                } else {
                    for id in ids.iter() {
                        d.lib.add_tag(*id, name.trim());
                    }
                    self.say(ctx, tf("Tagged {} videos", &[&ids.len()]), None);
                    self.selected.clear();
                    self.changed = true;
                    close = true;
                }
            }
        });
        close
    }

    /// Adding videos to collections.
    fn collect_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, d: &Data, dialog: &mut Dialog) -> bool {
        let Dialog::Collect { ids, picked } = dialog else { return false };
        let mut close = false;
        ui.label(tf("Add {} videos to favorites", &[&ids.len()]));
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            for c in d.collections {
                let mut on = picked.contains(&c.id);
                if ui.checkbox(&mut on, crate::library::collection_label(&c.name)).changed() {
                    if on {
                        picked.push(c.id);
                    } else {
                        picked.retain(|x| *x != c.id);
                    }
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
            if ui.button(tr("Add to favorites")).clicked() && !picked.is_empty() {
                for collection in picked.iter() {
                    for id in ids.iter() {
                        d.lib.set_in_collection(*collection, *id, true);
                    }
                }
                self.say(ctx, tf("Added {} videos to favorites", &[&ids.len()]), None);
                self.selected.clear();
                self.changed = true;
                close = true;
            }
        });
        close
    }

    pub(super) fn progress_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.moves.active() {
            return;
        }
        let ctx = ui.ctx().clone();
        let copying = self.moves.progress.total > 0;
        let fraction = if copying { self.moves.progress.done as f32 / self.moves.progress.total as f32 } else { 0.0 };
        egui::Modal::new(ui.scope_id().with("manage_progress")).show(&ctx, |ui| {
            ui.set_width(380.0);
            let index = (self.moves.progress.moved + self.moves.progress.failed + self.moves.progress.partial + 1).min(self.moves.progress.jobs.max(1));
            ui.label(tf("Moving {} of {}", &[&index, &self.moves.progress.jobs]));
            ui.colored_label(theme::text_2(), self.moves.progress.name.as_str());
            ui.add_space(6.0);
            ui.add(egui::ProgressBar::new(fraction).desired_height(6.0));
            if self.moves.progress.verifying {
                ui.colored_label(theme::text_2(), tr("Checking the copy"));
            }
            ui.add_space(6.0);
            if ui.button(tr("Cancel")).clicked() {
                self.moves.cancel();
            }
        });
    }

    pub(super) fn draw_toast(&mut self, ui: &mut egui::Ui, p: &egui::Painter, rect: Rect, d: &Data) {
        let Some(toast) = &self.toast else { return };
        let now = ui.input(|i| i.time);
        if now - toast.at > TOAST_SECS {
            self.toast = None;
            self.undo = None;
            return;
        }
        ui.ctx().request_repaint_after_secs((TOAST_SECS - (now - toast.at)) as f32);
        let font = FontId::proportional(13.0);
        let undo = tr("Undo");
        let text_w = p.layout_no_wrap(toast.text.clone(), font.clone(), theme::text()).size().x;
        let undo_w = if toast.undo { p.layout_no_wrap(undo.to_string(), font.clone(), ACCENT).size().x + 14.0 } else { 0.0 };
        let r = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 74.0), vec2(text_w + undo_w + 28.0, 32.0));
        p.rect_filled(r, 7.0, theme::panel());
        p.rect_stroke(r, 7.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
        p.text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, &toast.text, font.clone(), theme::text());
        if toast.undo {
            let area = Rect::from_min_max(pos2(r.right() - undo_w - 6.0, r.top()), r.max);
            let resp = ui.interact(area, ui.scope_id().with("toast_undo"), Sense::click());
            p.text(pos2(r.right() - 14.0, r.center().y), Align2::RIGHT_CENTER, undo, font, ACCENT);
            if resp.clicked() {
                self.undo_last(ui.ctx(), d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::time::Duration;

    #[test]
    fn move_picker_is_open_while_the_worker_loads_folders() {
        let root = TestDir::new("move-picker");
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        let picker = MovePicker::new(vec![1], vec![], vec![(3, root.to_path_buf())], &egui::Context::default());
        let MoveTargets::Loading(search) = picker.targets else { panic!("picker did not start loading") };
        let dirs = search.rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(dirs.iter().map(|d| (d.root, d.path.as_path())).collect::<Vec<_>>(),
            [(3, &*root), (3, child.as_path())]);
    }
}

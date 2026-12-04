//! Moving files in the background, undoing a move, and recording moves in the library.

use super::*;

/// Moves running in the background, and what undoing them needs.
#[derive(Default)]
pub(super) struct Moves {
    pub(super) mover: Option<Mover>,
    pub(super) progress: Progress,
    /// Each moved video's previous folder, for undo.
    pub(super) origins: HashMap<i64, i64>,
    /// Moves that undo the last batch.
    pub(super) undo_tasks: Vec<Task>,
    /// Moves done on disk whose library record waits for the database to be
    /// free (a scan holding it): (video, new path, folder).
    pub(super) unrecorded: Vec<(i64, PathBuf, i64)>,
    pub(super) last_record_try: f64,
}

impl Manager {
    /// Records moves that found the database busy, trying about once a
    /// second. Returns true if any went in.
    pub(super) fn retry_records(&mut self, ctx: &egui::Context, lib: Option<&Library>) -> bool {
        let Some(lib) = lib else { return false };
        if self.moves.unrecorded.is_empty() {
            return false;
        }
        let now = ctx.input(|i| i.time);
        if now - self.moves.last_record_try < 1.0 {
            ctx.request_repaint_after_secs(1.0);
            return false;
        }
        self.moves.last_record_try = now;
        let before = self.moves.unrecorded.len();
        // In order, stopping at the first one the database is still too busy
        // for: one MOVE_WAIT per try, however many are queued.
        let mut busy = false;
        self.moves.unrecorded.retain(|(id, to, folder)| {
            if busy || !lib.record_move(*id, to, *folder, crate::library::MOVE_WAIT) {
                busy = true;
                return true;
            }
            false
        });
        if !self.moves.unrecorded.is_empty() {
            ctx.request_repaint_after_secs(1.0);
        }
        self.moves.unrecorded.len() < before
    }

    /// On exit: records what's still waiting, waiting for the lock if needed.
    pub fn flush_records(&mut self, lib: Option<&Library>) {
        if let Some(lib) = lib {
            self.moves.unrecorded.retain(|(id, to, folder)| !lib.record_move(*id, to, *folder, crate::library::BUSY_TIMEOUT));
        }
    }

    /// Applies finished work. Returns true if the library changed.
    pub fn poll(&mut self, ctx: &egui::Context, lib: Option<&Library>, videos: &[Video]) -> bool {
        let mut changed = self.retry_records(ctx, lib);
        let Some(mover) = &self.moves.mover else { return changed };
        let mut later: Vec<(i64, PathBuf, i64)> = Vec::new();
        // Once the database turns out busy, the rest wait their turn without
        // each holding up the window for another MOVE_WAIT.
        let mut busy = !self.moves.unrecorded.is_empty();
        let mut record = |id: i64, to: PathBuf, folder: i64| {
            let Some(lib) = lib else { return };
            if busy || !lib.record_move(id, &to, folder, crate::library::MOVE_WAIT) {
                busy = true;
                later.push((id, to, folder));
            }
        };
        let mut finished = false;
        loop {
            match mover.rx.try_recv() {
                Ok(Msg::Started { name }) => {
                    self.moves.progress.name = name;
                    self.moves.progress.done = 0;
                    self.moves.progress.total = 0;
                    self.moves.progress.verifying = false;
                }
                Ok(Msg::Copied { done, total }) => (self.moves.progress.done, self.moves.progress.total) = (done, total),
                Ok(Msg::Verifying) => self.moves.progress.verifying = true,
                Ok(Msg::Moved { job, to, source_left }) => {
                    if source_left {
                        self.moves.progress.partial += 1;
                    } else {
                        record(job.id, to.clone(), job.folder_id);
                        if let (Some(dir), Some(folder)) = (job.from.parent(), self.moves.origins.get(&job.id)) {
                            self.moves.undo_tasks.push(Task::File(Job {
                                id: job.id, from: to, to_dir: dir.to_path_buf(),
                                to_name: job.from.file_name().map(Into::into), folder_id: *folder,
                            }));
                        }
                        self.moves.progress.moved += 1;
                    }
                    changed = true;
                }
                Ok(Msg::FolderMoved { job, to, source_left }) => {
                    let mut origin = job.folder_id;
                    for v in videos {
                        if let Ok(rest) = Path::new(&v.path).strip_prefix(&job.from) {
                            let dest = to.join(rest);
                            if source_left && (Path::new(&v.path).symlink_metadata().is_ok() || !dest.is_file()) {
                                continue;
                            }
                            origin = v.folder_id;
                            record(v.id, dest, job.folder_id);
                        }
                    }
                    if source_left {
                        self.moves.progress.partial += 1;
                    } else {
                        if let Some(dir) = job.from.parent() {
                            self.moves.undo_tasks.push(Task::Folder(FolderJob {
                                from: to, to_dir: dir.to_path_buf(),
                                to_name: job.from.file_name().map(Into::into), folder_id: origin,
                            }));
                        }
                        self.moves.progress.moved += 1;
                    }
                    changed = true;
                }
                Ok(Msg::Failed) => self.moves.progress.failed += 1,
                Ok(Msg::Finished) | Err(mpsc::TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        self.moves.unrecorded.append(&mut later);
        if finished {
            self.moves.mover = None;
            self.selected.clear();
            self.selected_dirs.clear();
            let (moved, failed) = (self.moves.progress.moved, self.moves.progress.failed);
            let partial = self.moves.progress.partial;
            let text = if partial > 0 {
                tf("Moved {}, {} failed, {} copied with originals left behind.", &[&moved, &failed, &partial])
            } else if failed > 0 {
                tf("Moved {}, {} failed. Failed items stayed where they were.", &[&moved, &failed])
            } else if moved > 0 {
                tf("Moved {} items", &[&moved])
            } else {
                tr("Cancelled. The originals are unchanged.").to_string()
            };
            let undo = (!self.moves.undo_tasks.is_empty()).then_some(Undo::Moves);
            self.say(ctx, text, undo);
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after_secs(0.1);
        }
        changed
    }

    pub(super) fn start_moves(&mut self, ctx: &egui::Context, jobs: Vec<Task>, videos: &[Video]) {
        self.moves.origins = videos.iter().map(|v| (v.id, v.folder_id)).collect();
        self.moves.undo_tasks.clear();
        self.moves.progress = Progress { jobs: jobs.len(), ..Progress::default() };
        let wake = ctx.clone();
        self.moves.mover = Some(Mover::start(jobs, move || wake.request_repaint()));
    }

    pub(super) fn undo_last(&mut self, ctx: &egui::Context, d: &Data) {
        match self.undo.take() {
            Some(Undo::Moves) => {
                let mut jobs = std::mem::take(&mut self.moves.undo_tasks);
                jobs.reverse();
                self.start_moves(ctx, jobs, d.videos);
            }
            Some(Undo::Ignored(key)) => {
                d.lib.ignore_duplicate(&key, false);
                self.dup.ignored = None;
            }
            None => {}
        }
        self.toast = None;
    }

    pub(super) fn open_move(&mut self, ids: Vec<i64>, folders: Vec<PathBuf>, d: &Data) {
        let mut dirs = Vec::new();
        for folder in d.folders.iter().filter(|f| !self.disks.offline.contains(&f.id)) {
            walk(folder.id, Path::new(&folder.path), 0, &mut dirs);
        }
        self.dialog = Some(Dialog::Move { ids, folders, dirs, filter: String::new(), pick: None, new_name: String::new(), error: None, shown: None, check: None });
    }

    /// Stops any move and records the files that had already got there.
    pub fn shut_down(&mut self, ctx: &egui::Context, lib: Option<&Library>, videos: &[Video]) {
        if let Some(mover) = &mut self.moves.mover {
            mover.finish();
        }
        self.poll(ctx, lib, videos);
    }
}

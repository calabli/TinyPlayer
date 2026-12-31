//! Coordinates disk moves, catalog writes, retries and undo.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::library::{MOVE_WAIT, MoveRecord, MoveSource, display_path, move_journal};

use super::*;

#[derive(Default)]
pub(super) struct Moves {
    mover: Option<Mover>,
    pub(super) progress: Progress,
    sources: HashMap<i64, MoveSource>,
    undo_tasks: Vec<Task>,
    pending: VecDeque<MoveRecord>,
    last_record_try: Option<f64>,
}

impl Moves {
    pub(super) fn active(&self) -> bool {
        self.mover.is_some()
    }

    pub(super) fn cancel(&self) {
        if let Some(mover) = &self.mover {
            mover.cancel();
        }
    }

    pub(super) fn queue(&mut self, record: MoveRecord, ctx: &egui::Context) {
        self.pending.push_back(record);
        ctx.request_repaint();
    }

    fn record_ready(&mut self, ctx: &egui::Context, lib: Option<&Library>) -> bool {
        let Some(lib) = lib else { return false };
        let now = ctx.input(|i| i.time);
        if self.pending.is_empty() {
            return false;
        }
        if let Some(last) = self.last_record_try
            && now - last < 1.0 {
                ctx.request_repaint_after_secs((1.0 - (now - last)) as f32);
                return false;
            }
        let deadline = Instant::now() + Duration::from_millis(8);
        let before = self.pending.len();
        while let Some(record) = self.pending.front()
            && let Some(wait) = deadline.checked_duration_since(Instant::now()) {
            if !lib.record_move(record, wait) {
                self.last_record_try = Some(now);
                break;
            }
            self.pending.pop_front();
        }
        if !self.pending.is_empty() {
            if self.last_record_try == Some(now) {
                ctx.request_repaint_after_secs(1.0);
            } else {
                ctx.request_repaint();
            }
        }
        before != self.pending.len()
    }

    fn completed_file(&mut self, job: Job, to: PathBuf, source_left: bool, snapshot: Option<crate::file_identity::Snapshot>) {
        if source_left {
            self.progress.partial += 1;
            return;
        }
        if let Some(src) = self.sources.get(&job.id)
            && src.path == display_path(&job.from) {
                self.pending.push_back(src.moved(&to, job.folder_id));
                if let (Some(dir), Some(expected)) = (job.from.parent(), snapshot) {
                    self.undo_tasks.push(Task::File(Job {
                        expected: Some(expected), id: job.id, from: to, to_dir: dir.to_path_buf(),
                        to_name: job.from.file_name().map(Into::into), folder_id: src.folder_id,
                    }));
                }
            }
        self.progress.moved += 1;
    }

    fn completed_folder(&mut self, job: FolderJob, to: PathBuf, source_left: bool, snapshot: Option<crate::file_identity::Snapshot>) {
        if snapshot.is_none() && !source_left { self.progress.no_undo += 1; }
        let mut origin = None;
        let canonical = std::fs::canonicalize(&to).unwrap_or_else(|_| to.clone());
        for src in self.sources.values() {
            if let Ok(rest) = Path::new(&src.path).strip_prefix(&job.from) {
                let dest = to.join(rest);
                if source_left && (Path::new(&src.path).symlink_metadata().is_ok() || !dest.is_file()) {
                    continue;
                }
                origin.get_or_insert(src.folder_id);
                let record = match snapshot.as_ref().and_then(|s| s.size(rest)) {
                    Some(size) => src.moved_with_folder(&dest, &canonical.join(rest), size, job.folder_id),
                    None => src.moved(&dest, job.folder_id),
                };
                self.pending.push_back(record);
            }
        }
        if source_left {
            self.progress.partial += 1;
            return;
        }
        if let (Some(dir), Some(expected)) = (job.from.parent(), snapshot) {
            self.undo_tasks.push(Task::Folder(FolderJob {
                expected: Some(expected), from: to, to_dir: dir.to_path_buf(), to_name: job.from.file_name().map(Into::into),
                folder_id: origin.unwrap_or(job.folder_id),
            }));
        }
        self.progress.moved += 1;
    }

    fn drain(&mut self) -> (bool, bool) {
        let mut changed = false;
        let Some(mover) = self.mover.take() else { return (false, false) };
        loop {
            match mover.rx.try_recv() {
                Ok(Msg::Started { name }) => {
                    self.progress.name = name;
                    self.progress.done = 0;
                    self.progress.total = 0;
                    self.progress.verifying = false;
                }
                Ok(Msg::Copied { done, total }) => (self.progress.done, self.progress.total) = (done, total),
                Ok(Msg::Verifying) => self.progress.verifying = true,
                Ok(Msg::Moved { job, to, source_left, snapshot }) => {
                    self.completed_file(job, to, source_left, snapshot);
                    changed = true;
                }
                Ok(Msg::FolderMoved { job, to, source_left, snapshot }) => {
                    self.completed_folder(job, to, source_left, snapshot);
                    changed = true;
                }
                Ok(Msg::Failed) => self.progress.failed += 1,
                Ok(Msg::Finished) | Err(mpsc::TryRecvError::Disconnected) => return (changed, true),
                Err(mpsc::TryRecvError::Empty) => {
                    self.mover = Some(mover);
                    return (changed, false);
                }
            }
        }
    }

    fn finish(&mut self, lib: Option<&Library>, journal: &Path) {
        self.cancel();
        self.drain();
        // A subsequent job can be waiting for a slow disk. Protect earlier
        // completions before waiting for its worker to acknowledge cancellation.
        if self.mover.is_some() && !self.pending.is_empty() && move_journal::save(journal, &self.pending).is_ok() {
            self.pending.clear();
        }
        if let Some(mover) = &mut self.mover {
            mover.finish();
        }
        self.drain();
        // Persist the complete queue before a busy catalog can consume the exit budget.
        match move_journal::save(journal, &self.pending) {
            Ok(()) => {
                self.pending.clear();
                if let Some(lib) = lib && let Err(err) = move_journal::recover(journal, lib) {
                    eprintln!("Pending moves will be retried at startup: {err}");
                }
            }
            Err(err) => {
                eprintln!("Couldn't save pending library moves: {err}");
                if let Some(lib) = lib {
                    while let Some(record) = self.pending.front() {
                        if !lib.record_move(record, MOVE_WAIT) { break; }
                        self.pending.pop_front();
                    }
                }
            }
        }
    }
}

impl Manager {
    /// Drains disk completions, then gives catalog writes one slice of the frame.
    pub fn poll(&mut self, ctx: &egui::Context, lib: Option<&Library>) -> bool {
        let trashed = self.poll_trash(ctx);
        let (changed, finished) = self.moves.drain();
        if finished {
            self.selected.clear();
            self.selected_dirs.clear();
            let Progress { moved, failed, partial, .. } = self.moves.progress;
            let mut text = if partial > 0 {
                tf("Moved {}, {} failed, {} copied with originals left behind.", &[&moved, &failed, &partial])
            } else if failed > 0 {
                tf("Moved {}, {} failed. Failed items stayed where they were.", &[&moved, &failed])
            } else if moved > 0 {
                tf("Moved {} items", &[&moved])
            } else {
                tr("Cancelled. The originals are unchanged.").to_string()
            };
            if self.moves.progress.no_undo > 0 {
                text.push_str(" · ");
                text.push_str(&tf("Undo unavailable for {} folders", &[&self.moves.progress.no_undo]));
            }
            let undo = (!self.moves.undo_tasks.is_empty()).then_some(Undo::Moves);
            self.say(ctx, text, undo);
        } else if self.moves.active() {
            ctx.request_repaint_after_secs(0.1);
        }
        self.moves.record_ready(ctx, lib) || changed || trashed
    }

    pub(super) fn start_moves<'a>(&mut self, ctx: &egui::Context, jobs: Vec<Task>, videos: impl Iterator<Item = &'a Video>) {
        self.moves.sources = videos.map(|v| (v.id, MoveSource::from(v))).collect();
        for record in &self.moves.pending {
            if let Some(source) = self.moves.sources.get_mut(&record.id) {
                source.apply(record);
            }
        }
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
                self.start_moves(ctx, jobs, d.videos.iter().chain(d.hidden));
            }
            Some(Undo::Ignored(key)) => {
                d.lib.ignore_duplicate(&key, false);
                self.dup.ignored = None;
            }
            None => {}
        }
        self.toast = None;
    }

    pub(super) fn open_move(&mut self, ids: Vec<i64>, folders: Vec<PathBuf>, d: &Data, ctx: &egui::Context) {
        let roots = d.folders.iter()
            .filter(|f| !self.disks.offline.contains(&f.id))
            .map(|f| (f.id, PathBuf::from(&f.path)))
            .collect();
        self.dialog = Some(Dialog::Move(Box::new(MovePicker::new(ids, folders, roots, ctx))));
    }

    pub fn shut_down(&mut self, lib: Option<&Library>) {
        self.moves.finish(lib, &move_journal::path());
        if let Some(mut trashing) = self.trashing.take() {
            trashing.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use crate::history::{Store, file_key};

    #[test]
    fn shutdown_journals_disk_completions_while_the_catalog_is_locked() {
        let root = TestDir::new("move-journal");
        let source = root.join("source");
        let dest = root.join("dest");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let db = root.join("library.db");
        let journal = root.join("moves.db");
        let store = Store::open(&db).unwrap();
        let lib = Library::open(&db).unwrap();
        let src_root = lib.add_folder(source.to_str().unwrap()).unwrap();
        let dest_root = lib.add_folder(dest.to_str().unwrap()).unwrap();
        let folder = lib.folders().into_iter().find(|f| f.id == src_root).unwrap();
        let from = Path::new(&folder.path).join("clip.mp4");
        let to = dest.join("clip.mp4");
        std::fs::write(&from, b"sample").unwrap();
        lib.write_scan_batch(&folder, &[(from.clone(), 6, 1)]).unwrap();
        let videos = lib.videos();
        let old_key = file_key(from.to_str().unwrap()).unwrap();
        store.save_position(&old_key, from.to_str().unwrap(), "clip", 31.0, 600.0);

        let mut moves = Moves::default();
        moves.sources.insert(videos[0].id, MoveSource::from(&videos[0]));
        let (tx, rx) = mpsc::channel();
        moves.mover = Some(Mover::start(vec![Task::File(Job {
            expected: None, id: videos[0].id, from, to_dir: dest, to_name: None, folder_id: dest_root,
        })], move || {
            let _ = tx.send(());
        }));
        while !to.exists() {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        moves.finish(Some(&lib), &journal);
        assert!(moves.pending.is_empty());
        assert!(store.position(&old_key).is_some());

        writer.execute_batch("ROLLBACK").unwrap();
        assert!(move_journal::recover(&journal, &lib).unwrap());
        assert!(store.position(&old_key).is_none());
        let new_key = file_key(to.to_str().unwrap()).unwrap();
        assert_eq!(store.position(&new_key).unwrap().position, 31.0);
        assert_eq!(lib.videos()[0].path, display_path(&to));
        assert!(move_journal::recover(&journal, &lib).unwrap());
    }
}

//! One cancellable batch at a time, each item using its own database transaction.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;

use super::*;

#[derive(Default)]
struct Progress {
    completed: AtomicUsize,
    cancel: AtomicBool,
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Restore,
    Purge,
}

pub(super) struct Batch {
    worker: Option<JoinHandle<Result<(usize, usize), String>>>,
    progress: Arc<Progress>,
    total: usize,
    op: Operation,
}

fn run_batch(lib: &Library, ids: Vec<i64>, op: Operation, status: &Progress) -> (usize, usize) {
    let mut done = 0;
    let mut failed = 0;
    for id in ids {
        if status.cancel.load(Ordering::Relaxed) {
            break;
        }
        match op {
            Operation::Restore => match lib.restore_from_bin(id) {
                Ok(_) => done += 1,
                Err(err) => {
                    eprintln!("Cannot restore bin entry {id}: {err}");
                    failed += 1;
                }
            },
            Operation::Purge => {
                let (deleted, errors) = lib.purge_from_bin(&[id]);
                done += deleted;
                failed += errors;
            }
        }
        status.completed.fetch_add(1, Ordering::Relaxed);
    }
    (done, failed)
}

impl Batch {
    fn start(ids: Vec<i64>, op: Operation, ctx: egui::Context) -> std::io::Result<Self> {
        let total = ids.len();
        let progress = Arc::new(Progress::default());
        let status = progress.clone();
        let worker = std::thread::Builder::new().name("bin-batch".into()).spawn(move || {
            let lib = Library::open(&Library::db_path()).map_err(|err| err.to_string())?;
            let counts = run_batch(&lib, ids, op, &status);
            ctx.request_repaint();
            Ok(counts)
        })?;
        Ok(Self { worker: Some(worker), progress, total, op })
    }

    pub(super) fn draw(&self, ui: &mut egui::Ui, p: &egui::Painter, panel: Rect) {
        let done = self.progress.completed.load(Ordering::Relaxed);
        let label = match self.op {
            Operation::Restore => tr("Restore"),
            Operation::Purge => tr("Delete permanently"),
        };
        p.text(
            panel.center(),
            Align2::CENTER_CENTER,
            format!("{label}  {done} / {}", self.total),
            FontId::proportional(14.0),
            theme::text(),
        );
        let mut x = panel.center().x + 36.0;
        if button(
            ui,
            p,
            &mut x,
            panel.center().y + 40.0,
            "bin_cancel",
            tr("Cancel"),
            Style::Plain,
            !self.progress.cancel.load(Ordering::Relaxed),
        ) {
            self.progress.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl BinState {
    pub(super) fn start_batch(&mut self, ctx: &egui::Context, ids: Vec<i64>, op: Operation, now: f64) {
        if self.batch.is_some() || ids.is_empty() {
            return;
        }
        match Batch::start(ids, op, ctx.clone()) {
            Ok(batch) => self.batch = Some(batch),
            Err(err) => self.say(err.to_string(), now),
        }
        ctx.request_repaint();
    }

    pub(crate) fn poll_batch(&mut self, ctx: &egui::Context) -> bool {
        let Some(batch) = &self.batch else { return false };
        if !batch.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            ctx.request_repaint_after_secs(0.1);
            return false;
        }
        let Some(mut batch) = self.batch.take() else { return false };
        let Some(worker) = batch.worker.take() else { return false };
        let text = match worker.join() {
            Ok(Ok((done, failed))) => {
                let result = match (batch.op, failed) {
                    (Operation::Restore, 0) => tf("Restored {} to where they were", &[&done]),
                    (Operation::Restore, _) => tf("Restored {}, {} couldn't be restored", &[&done, &failed]),
                    (Operation::Purge, 0) => tf("Deleted {} for good", &[&done]),
                    (Operation::Purge, _) => tf("Deleted {}, {} couldn't be deleted", &[&done, &failed]),
                };
                if batch.progress.completed.load(Ordering::Relaxed) < batch.total {
                    format!("{} · {result}", tr("Cancelled"))
                } else {
                    result
                }
            }
            Ok(Err(err)) => err,
            Err(_) => tr("Recycle bin task failed").to_owned(),
        };
        self.loaded_at = None;
        self.say(text, ctx.input(|i| i.time));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_leaves_unprocessed_items_in_the_bin() {
        let root = std::env::temp_dir().join(format!("tiny-batch-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let lib = Library::open(&root.join("batch.db")).unwrap();
        let file = root.join("batch.mp4");
        std::fs::write(&file, b"test").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        let status = Progress::default();
        status.cancel.store(true, Ordering::Relaxed);
        assert_eq!(run_batch(&lib, vec![entry.id], Operation::Purge, &status), (0, 0));
        assert_eq!(status.completed.load(Ordering::Relaxed), 0);
        status.cancel.store(false, Ordering::Relaxed);
        assert_eq!(run_batch(&lib, vec![entry.id], Operation::Restore, &status), (1, 0));
        assert_eq!(std::fs::read(file).unwrap(), b"test");
        drop(lib);
        let _ = std::fs::remove_dir_all(root);
    }
}

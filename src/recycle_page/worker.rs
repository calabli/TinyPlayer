//! One cancellable batch at a time, each item using its own database transaction.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;

use super::*;
use crate::library::trash::PurgeOutcome;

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
    worker: Option<JoinHandle<Result<Outcome, String>>>,
    progress: Arc<Progress>,
    total: usize,
    op: Operation,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Failure {
    Cleanup,
    Changed,
    Legacy,
    Missing,
    Denied,
    Busy,
    Database,
    Other,
}

impl Failure {
    fn classify(error: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        if let Some(sql) = error.get_ref().and_then(|e| e.downcast_ref::<rusqlite::Error>()) {
            return match sql.sqlite_error_code() {
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => Self::Busy,
                _ => Self::Database,
            };
        }
        match error.kind() {
            ErrorKind::InvalidData | ErrorKind::InvalidInput => Self::Changed,
            ErrorKind::Unsupported => Self::Legacy,
            ErrorKind::WouldBlock => Self::Busy,
            ErrorKind::NotFound => Self::Missing,
            ErrorKind::PermissionDenied => Self::Denied,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Cleanup => tr("File deleted. Library cleanup pending."),
            Self::Changed => tr("The file changed. Check it before continuing."),
            Self::Legacy => tr("File identity unavailable. Restore and check the file first."),
            Self::Missing => tr("Item missing or disk disconnected"),
            Self::Denied => tr("Permission denied or file in use"),
            Self::Busy => tr("Library busy. Try again shortly."),
            Self::Database => tr("Could not save library changes"),
            Self::Other => tr("Recycle bin task failed"),
        }
    }
}

#[derive(Default)]
struct Outcome {
    done: usize,
    failures: Vec<(i64, Failure)>,
}

pub(super) struct Report {
    title: String,
    rows: Vec<(i64, String, Failure)>,
    op: Operation,
}

impl Report {
    pub(super) fn legacy() -> Self {
        Self { title: Failure::Legacy.label().into(), rows: Vec::new(), op: Operation::Purge }
    }

    pub(super) fn draw(self, state: &mut BinState, ui: &mut egui::Ui, panel: Rect, nav: f32, now: f64) {
        let area = Rect::from_min_max(pos2(nav + 20.0, panel.top() + 54.0), panel.max - vec2(20.0, 20.0));
        let mut retry = false;
        let mut close = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.label(&self.title);
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height((area.height() - 100.0).max(40.0)).show_rows(
                ui,
                40.0,
                self.rows.len(),
                |ui, range| {
                    for (_, name, reason) in &self.rows[range] {
                        ui.add(egui::Label::new(name).truncate()).on_hover_text(name);
                        ui.small(reason.label());
                    }
                },
            );
            ui.horizontal(|ui| {
                close = ui.button(tr("OK")).clicked();
                retry = !self.rows.is_empty() && ui.button(tr("Retry")).clicked();
            });
        });
        if retry {
            let ids = self.rows.iter().map(|r| r.0).collect::<Vec<_>>();
            match self.op {
                Operation::Purge => state.confirm_purge(ids.into_iter().collect()),
                Operation::Restore => state.start_batch(ui.ctx(), ids, self.op, now),
            }
        } else if !close {
            state.report = Some(self);
        }
    }
}

fn run_batch(lib: &Library, ids: Vec<i64>, op: Operation, status: &Progress) -> Outcome {
    let mut outcome = Outcome::default();
    for id in ids {
        if status.cancel.load(Ordering::Relaxed) {
            break;
        }
        let result = match op {
            Operation::Restore => lib.restore_from_bin(id).map(|_| PurgeOutcome::Deleted),
            Operation::Purge => lib.purge_one(id),
        };
        match result {
            Ok(PurgeOutcome::CleanupPending) => outcome.failures.push((id, Failure::Cleanup)),
            Ok(PurgeOutcome::Deleted) => outcome.done += 1,
            Ok(PurgeOutcome::Missing) => outcome.failures.push((id, Failure::Missing)),
            Err(error) => {
                eprintln!("Recycle bin entry {id}: {error}");
                outcome.failures.push((id, Failure::classify(&error)));
            }
        }
        status.completed.fetch_add(1, Ordering::Relaxed);
    }
    outcome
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
    pub(crate) fn finish_batch(&mut self) { self.batch.take(); }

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
            Ok(Ok(Outcome { done, failures })) => {
                let failed = failures.len();
                let pending = failures.iter().filter(|(_, reason)| *reason == Failure::Cleanup).count();
                let result = match (batch.op, failed) {
                    (Operation::Purge, _) if pending > 0 => tf("Deleted {} · cleanup pending {} · failed {}", &[&(done + pending), &pending, &(failed - pending)]),
                    (Operation::Restore, 0) => tf("Restored {} to where they were", &[&done]),
                    (Operation::Restore, _) => tf("Restored {}, {} couldn't be restored", &[&done, &failed]),
                    (Operation::Purge, 0) => tf("Deleted {} for good", &[&done]),
                    (Operation::Purge, _) => tf("Deleted {}, {} couldn't be deleted", &[&done, &failed]),
                };
                let title = if batch.progress.completed.load(Ordering::Relaxed) < batch.total {
                    format!("{} · {result}", tr("Cancelled"))
                } else {
                    result
                };
                if failed > 0 {
                    let names: std::collections::HashMap<_, _> =
                        self.entries.iter().map(|e| (e.id, &e.original)).collect();
                    let rows = failures
                        .into_iter()
                        .map(|(id, reason)| {
                            let name = names.get(&id).copied().cloned().unwrap_or_else(|| format!("#{id}"));
                            (id, name, reason)
                        })
                        .collect();
                    self.report = Some(Report { title: title.clone(), rows, op: batch.op });
                }
                title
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
        assert_eq!(run_batch(&lib, vec![entry.id], Operation::Purge, &status).done, 0);
        assert_eq!(status.completed.load(Ordering::Relaxed), 0);
        status.cancel.store(false, Ordering::Relaxed);
        assert_eq!(run_batch(&lib, vec![entry.id], Operation::Restore, &status).done, 1);
        assert_eq!(std::fs::read(file).unwrap(), b"test");
        drop(lib);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn failure_reasons_distinguish_identity_and_disk_errors() {
        use std::io::ErrorKind;
        assert_eq!(Failure::classify(&ErrorKind::Unsupported.into()), Failure::Legacy);
        assert_eq!(Failure::classify(&ErrorKind::InvalidData.into()), Failure::Changed);
        assert_eq!(Failure::classify(&ErrorKind::NotFound.into()), Failure::Missing);
        assert_eq!(Failure::classify(&ErrorKind::PermissionDenied.into()), Failure::Denied);
    }
}

//! Moving videos to the system's Trash, on a thread of its own: a slow disk
//! or a long list would hold up the interface.

use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

use super::*;

pub(super) struct Trashing {
    /// Each video when it's done, and whether it went.
    rx: Receiver<(i64, bool)>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    pub(super) total: usize,
    pub(super) moved: usize,
    pub(super) failed: usize,
}

/// What one look at the worker found.
pub(super) struct Progressed {
    pub(super) gone: Vec<i64>,
    pub(super) finished: bool,
}

impl Trashing {
    /// Moves `files` (id and path) with `trash`, dropping the row of each one
    /// that went from the catalog at `db`.
    pub(super) fn start(files: Vec<(i64, String)>, db: PathBuf, trash: impl Fn(&str) -> bool + Send + 'static, wake: impl Fn() + Send + 'static) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let total = files.len();
        let worker = std::thread::Builder::new().name("system-trash".into()).spawn(move || {
            let lib = Library::open(&db).inspect_err(|e| eprintln!("Trashed videos stay listed until a scan: {e}")).ok();
            for (id, path) in files {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let went = trash(&path);
                if went && let Some(lib) = &lib {
                    lib.forget_video(id);
                }
                if tx.send((id, went)).is_err() {
                    break;
                }
                wake();
            }
            drop(tx);
            wake();
        });
        let worker = worker.inspect_err(|e| eprintln!("Trash worker: {e}")).ok()?;
        Some(Self { rx, cancel, worker: Some(worker), total, moved: 0, failed: 0 })
    }

    pub(super) fn poll(&mut self) -> Progressed {
        let mut gone = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok((id, true)) => {
                    self.moved += 1;
                    gone.push(id);
                }
                Ok((_, false)) => self.failed += 1,
                Err(mpsc::TryRecvError::Empty) => return Progressed { gone, finished: false },
                Err(mpsc::TryRecvError::Disconnected) => return Progressed { gone, finished: true },
            }
        }
    }

    /// Stops after the file it's on.
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Stops, and waits until the file it's on is dealt with.
    pub(super) fn finish(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() && worker.join().is_err() {
            eprintln!("The Trash worker ended unexpectedly");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn only_videos_that_went_leave_the_catalog() {
        let dir = TestDir::new("trashing");
        let media = dir.join("media");
        std::fs::create_dir(&media).unwrap();
        let db = dir.join("t.db");
        let lib = Library::open(&db).unwrap();
        let root = lib.add_folder(media.to_str().unwrap()).unwrap();
        let folder = lib.folders().into_iter().find(|f| f.id == root).unwrap();
        let files: Vec<_> = ["a.mp4", "b.mp4", "c.mp4"].iter().map(|n| (Path::new(&folder.path).join(n), 1, 1)).collect();
        lib.write_scan_batch(&folder, &files).unwrap();
        let videos: Vec<(i64, String)> = lib.videos().into_iter().map(|v| (v.id, v.path)).collect();
        let stays = videos.iter().find(|(_, path)| path.ends_with("b.mp4")).unwrap().0;

        let mut trashing = Trashing::start(videos, db, |path| !path.ends_with("b.mp4"), || {}).unwrap();
        let mut gone = Vec::new();
        loop {
            let step = trashing.poll();
            gone.extend(step.gone);
            if step.finished {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        trashing.finish();
        assert_eq!((trashing.total, trashing.moved, trashing.failed), (3, 2, 1));
        assert!(gone.len() == 2 && !gone.contains(&stays));
        assert_eq!(lib.videos().iter().map(|v| v.id).collect::<Vec<_>>(), [stays]);
    }
}

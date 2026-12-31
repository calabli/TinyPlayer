//! Background worker: walks watched folders into the library, then probes
//! new files for duration/resolution/thumbnail. Never touches the UI thread
//! except to send short status messages and ask for a repaint.

mod maintenance;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use eframe::egui;
use sha2::{Digest, Sha256};

use crate::library::{self, Folder, Library, ProbeJob};
use crate::playlist::is_media;
use crate::probe::{Info, Prober};

/// More would mostly fight over the disk.
const MAX_PROBERS: usize = 3;
const REPORT_EVERY: Duration = Duration::from_millis(250);
const COMMIT_EVERY: Duration = Duration::from_secs(1);
const RELOAD_EVERY: Duration = Duration::from_secs(5);
const WRITE_BATCH: usize = 500;
/// Unused thumbnails this new are left for a later scan: another window may
/// be about to record them.
const THUMB_GRACE: Duration = Duration::from_secs(60 * 60);

pub enum Cmd {
    ScanAll,
    Quit,
}

#[derive(Debug)]
pub enum Msg {
    /// Library rows changed; reload them.
    Changed,
    /// Walking the folders: files seen so far.
    Scanning(usize),
    /// Thumbnail progress: (done, total).
    Probing(usize, usize),
    Maintenance { recovery_pending: bool, cleanup_failed: bool },
    Failed,
    Idle,
}

pub struct Scanner {
    tx: Sender<Cmd>,
    policy: Option<Arc<AtomicU32>>,
    maintenance: Option<std::thread::JoinHandle<()>>,
    pub rx: Receiver<Msg>,
    quit: Arc<AtomicBool>,
}

impl Scanner {
    pub fn spawn(ctx: egui::Context, retention: Option<u32>) -> Self {
        let (tx, requests) = mpsc::channel();
        let (scans, cmd_rx) = mpsc::channel();
        let (msg_tx, rx) = mpsc::channel();
        let quit = Arc::new(AtomicBool::new(false));
        let policy = retention.map(|days| Arc::new(AtomicU32::new(days)));
        let maintenance = {
            let (out, wake, stop, days) = (msg_tx.clone(), ctx.clone(), quit.clone(), policy.clone());
            std::thread::Builder::new().name("bin-maintenance".into())
                .spawn(move || maintenance::run(requests, scans, out, wake, stop, days))
                .map_err(|err| {
                    eprintln!("Cannot start recovery: {err}");
                    let _ = msg_tx.send(Msg::Maintenance { recovery_pending: true, cleanup_failed: false });
                }).ok()
        };
        let stop = Arc::clone(&quit);
        std::thread::Builder::new()
            .name("library-scanner".into())
            .spawn(move || worker(cmd_rx, msg_tx, ctx, stop))
            .expect("spawn scanner");
        Self { tx, rx, quit, policy, maintenance }
    }

    pub fn set_retention(&self, days: u32) {
        if let Some(policy) = &self.policy { policy.store(days, Ordering::Release); }
    }

    pub fn scan(&self) {
        let _ = self.tx.send(Cmd::ScanAll);
    }

    pub fn quit(&mut self) {
        self.set_retention(0);
        self.quit.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Cmd::Quit);
        if let Some(worker) = self.maintenance.take() && worker.join().is_err() {
            eprintln!("Recovery worker terminated unexpectedly");
        }
    }
}

fn worker(cmds: Receiver<Cmd>, out: Sender<Msg>, ctx: egui::Context, quit: Arc<AtomicBool>) {
    let send = |m: Msg| {
        let _ = out.send(m);
        ctx.request_repaint();
    };
    let mut library = None;

    'requests: while let Ok(cmd) = cmds.recv() {
        if matches!(cmd, Cmd::Quit) || quit.load(Ordering::Relaxed) {
            return;
        }
        if library.is_none() {
            match open_catalog(&quit) {
                Ok(Some(lib)) => library = Some(lib),
                Ok(None) => return,
                Err(err) => {
                    eprintln!("Couldn't open the library for scanning: {err}");
                    send(Msg::Failed);
                    continue;
                }
            }
        }
        let Some(lib) = &library else { return };
        let mut again = true;
        while again {
            again = false;
            let protected = match lib.pending_bin_paths() {
                Ok(paths) => paths,
                Err(err) => {
                    eprintln!("Cannot determine recovery paths: {err}");
                    send(Msg::Failed);
                    continue 'requests;
                }
            };
            match recover_moves(lib, &quit).and_then(|()| walk_all(lib, &send, &quit, &protected)) {
                Ok(true) => return,
                Ok(false) => {}
                Err(err) => {
                    eprintln!("Library scan failed: {err}");
                    send(Msg::Changed);
                    send(Msg::Failed);
                    continue 'requests;
                }
            }
            send(Msg::Changed);
            let pending = lib.pending_probe();
            if !pending.is_empty() && probe_all(lib, pending, &cmds, &send, &mut again, &quit) {
                return;
            }
            send(Msg::Changed);
        }
        lib.delete_unused_thumbs(THUMB_GRACE);
        send(Msg::Idle);
    }
}

fn database_busy(err: &rusqlite::Error) -> bool {
    matches!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked))
}

fn open_catalog(quit: &AtomicBool) -> rusqlite::Result<Option<Library>> {
    while !quit.load(Ordering::Relaxed) {
        match Library::open(&Library::db_path()) {
            Ok(lib) => return Ok(Some(lib)),
            Err(err) if database_busy(&err) => std::thread::sleep(Duration::from_millis(50)),
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

/// A journal that can't be read is set aside so scans go on. Any other
/// failure keeps it and fails this scan, before the walk could forget the
/// moved videos' rows.
fn recover_moves(lib: &Library, quit: &AtomicBool) -> rusqlite::Result<()> {
    let path = library::move_journal::path();
    while !quit.load(Ordering::Relaxed) {
        match library::move_journal::recover(&path, lib) {
            Ok(true) => break,
            Ok(false) => {}
            Err(err) if err.busy() => {}
            Err(err) if err.journal_damaged() => {
                eprintln!("Couldn't read pending library moves: {err}");
                library::move_journal::set_aside(&path);
                break;
            }
            Err(library::move_journal::Failure::Journal(err) | library::move_journal::Failure::Catalog(err)) => return Err(err),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Probes files on a few threads, each with its own mpv instance, which is
/// released when done (tens of MB each). If libmpv can't start, scanning still
/// works; files just have no thumbnail or duration yet. Results are written
/// here, on one connection. Returns true if the app is quitting.
fn probe_all(lib: &Library, pending: Vec<ProbeJob>, cmds: &Receiver<Cmd>, send: &dyn Fn(Msg), again: &mut bool, quit: &AtomicBool) -> bool {
    let total = pending.len();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, MAX_PROBERS);
    let thumbs = Library::thumbs_dir();
    let queue = Mutex::new(VecDeque::from(pending));
    let (tx, results) = mpsc::channel();
    let data = crate::history::data_dir();

    std::thread::scope(|scope| {
        for n in 0..workers {
            let (tx, queue, thumbs, work_dir) = (tx.clone(), &queue, &thumbs, data.join(format!("probe{}-{n}", crate::single_instance::work_tag())));
            scope.spawn(move || {
                let Ok(mut prober) = Prober::new(&work_dir) else {
                    let _ = std::fs::remove_dir_all(&work_dir);
                    return;
                };
                loop {
                    crate::background::wait(quit);
                    if quit.load(Ordering::Relaxed) {
                        break;
                    }
                    let next = queue.lock().ok().and_then(|mut q| q.pop_front());
                    let Some(job) = next else { break };
                    // A late probe must never overwrite the thumbnail for a
                    // different file or revision that reused this row ID.
                    let mut hash = Sha256::new();
                    hash.update(job.size.to_le_bytes());
                    hash.update(job.mtime.to_le_bytes());
                    hash.update(job.path.as_bytes());
                    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
                    let thumb = thumbs.join(format!("{}-{hash}.jpg", job.id));
                    let info = prober.probe(Path::new(&job.path), &thumb);
                    if tx.send((job, info)).is_err() {
                        break;
                    }
                }
                drop(prober);
                let _ = std::fs::remove_dir_all(&work_dir);
            });
        }
        drop(tx);

        let mut done = 0;
        let mut unsaved = Vec::new();
        let (mut last_commit, mut last_report, mut last_reload) = (Instant::now(), Instant::now(), Instant::now());
        loop {
            match results.recv_timeout(Duration::from_millis(200)) {
                Ok(result) => {
                    unsaved.push(result);
                    done += 1;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            loop {
                match cmds.try_recv() {
                    Ok(Cmd::Quit) | Err(TryRecvError::Disconnected) => {
                        quit.store(true, Ordering::Relaxed);
                        if let Ok(mut q) = queue.lock() {
                            q.clear();
                        }
                        break;
                    }
                    Ok(Cmd::ScanAll) => *again = true,
                    Err(TryRecvError::Empty) => break,
                }
            }
            if last_report.elapsed() >= REPORT_EVERY {
                send(Msg::Probing(done, total));
                last_report = Instant::now();
            }
            if last_commit.elapsed() >= COMMIT_EVERY {
                save_probes(lib, &mut unsaved);
                last_commit = Instant::now();
                // Reloading a big library isn't free, so it's kept occasional.
                if last_reload.elapsed() >= RELOAD_EVERY {
                    send(Msg::Changed);
                    last_reload = Instant::now();
                }
            }
        }
        save_probes(lib, &mut unsaved);
        send(Msg::Probing(done, total));
    });
    quit.load(Ordering::Relaxed)
}

/// Writes in one short burst: holding the database between files would keep
/// the UI's own writes waiting.
fn save_probes(lib: &Library, results: &mut Vec<(ProbeJob, Option<Info>)>) {
    if results.is_empty() || !lib.begin() {
        return;
    }
    let mut unused = Vec::new();
    for (job, info) in results.drain(..) {
        unused.extend(lib.set_probe_result(&job, info.as_ref()));
    }
    // Rolled back, the rows still show the old files.
    if lib.commit() {
        for path in unused {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn walk_all(lib: &Library, send: &dyn Fn(Msg), quit: &AtomicBool, protected: &HashSet<String>) -> rusqlite::Result<bool> {
    lib.remove_orphans();
    let mut count = 0;
    let mut last_report = Instant::now();
    for folder in lib.folders() {
        if quit.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        walk(Path::new(&folder.path), 0, quit, &mut |path, meta| {
            if !protected.is_empty() && protected.contains(&library::display_path(path)) {
                seen.insert(library::display_path(path));
                return Ok(());
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            seen.insert(library::display_path(path));
            found.push((path.to_path_buf(), meta.len(), mtime));
            count += 1;
            if found.len() >= WRITE_BATCH {
                save_files(lib, &folder, &mut found, quit)?;
            }
            if last_report.elapsed() >= REPORT_EVERY {
                send(Msg::Scanning(count));
                last_report = Instant::now();
            }
            Ok(())
        })?;
        if quit.load(Ordering::Relaxed) {
            return Ok(true);
        }
        save_files(lib, &folder, &mut found, quit)?;
        lib.mark_missing(&folder, &seen);
    }
    lib.remove_orphans();
    send(Msg::Scanning(count));
    Ok(false)
}

fn save_files(lib: &Library, folder: &Folder, found: &mut Vec<(PathBuf, u64, i64)>, quit: &AtomicBool) -> rusqlite::Result<()> {
    if found.is_empty() {
        return Ok(());
    }
    while !quit.load(Ordering::Relaxed) {
        match lib.write_scan_batch(folder, found) {
            Ok(()) => {
                found.clear();
                break;
            }
            Err(err) if database_busy(&err) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn walk_after_recovery(lib: &Library) {
    let protected = lib.pending_bin_paths().unwrap();
    walk_all(lib, &|_| {}, &AtomicBool::new(false), &protected).unwrap();
}

const MAX_DEPTH: usize = 12;

fn walk(dir: &Path, depth: usize, quit: &AtomicBool, f: &mut dyn FnMut(&Path, &std::fs::Metadata) -> rusqlite::Result<()>) -> rusqlite::Result<()> {
    if depth > MAX_DEPTH || quit.load(Ordering::Relaxed) {
        return Ok(());
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(()) };
    for entry in rd.flatten() {
        crate::background::wait(quit);
        if quit.load(Ordering::Relaxed) {
            return Ok(());
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name.starts_with('$') || name == "System Volume Information" {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            walk(&path, depth + 1, quit, f)?;
        } else if meta.is_file() && is_media(&path) {
            f(&path, &meta)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn a_busy_database_retries_the_same_scan_batch() {
        let dir = TestDir::new("scan-retry");
        let db = dir.join("library.db");
        let lib = Library::open(&db).unwrap();
        lib.add_folder(dir.to_str().unwrap()).unwrap();
        let folder = lib.folders().remove(0);
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            writer.execute_batch("COMMIT").unwrap();
        });
        let mut found = vec![(Path::new(&folder.path).join("clip.mp4"), 5, 1)];
        save_files(&lib, &folder, &mut found, &AtomicBool::new(false)).unwrap();
        release.join().unwrap();
        assert!(found.is_empty());
        assert_eq!(lib.videos()[0].title, "clip");
    }
}

//! Moves video files on a background thread. Within a disk that's a rename.
//! Across disks the file is copied under a temporary name and read back; the
//! original goes only after the copy is known to be good.

mod metadata;
mod staging;

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use crate::file_identity::Snapshot;
use sha2::{Digest, Sha256};
use staging::Staging;
pub use staging::clear_leftovers;

const CHUNK: usize = 1 << 20;

#[derive(Clone, Debug)]
pub struct Job {
    pub id: i64,
    pub from: PathBuf,
    pub expected: Option<Snapshot>,
    pub to_dir: PathBuf,
    pub to_name: Option<OsString>,
    /// The library folder `to_dir` is in.
    pub folder_id: i64,
}

/// A whole folder, with everything in it.
#[derive(Clone, Debug)]
pub struct FolderJob {
    pub from: PathBuf,
    pub expected: Option<Snapshot>,
    pub to_dir: PathBuf,
    pub to_name: Option<OsString>,
    pub folder_id: i64,
}

#[derive(Clone, Debug)]
pub enum Task {
    File(Job),
    Folder(FolderJob),
}

#[derive(Debug)]
pub enum Msg {
    Started { name: String },
    Copied { done: u64, total: u64 },
    Verifying,
    Moved { job: Job, to: PathBuf, source_left: bool, snapshot: Option<Snapshot> },
    FolderMoved { job: FolderJob, to: PathBuf, source_left: bool, snapshot: Option<Snapshot> },
    Failed,
    Finished,
}

/// Try the requested filename, then numbered alternatives. The OS reserves
/// each candidate atomically by refusing a rename over an existing entry.
pub(crate) fn rename_into(from: &Path, dir: &Path, name: &OsStr) -> io::Result<PathBuf> {
    rename_available(from, dir, name, |_| Ok(true))
}

pub(crate) fn rename_available(from: &Path, dir: &Path, name: &OsStr, available: impl Fn(&Path) -> io::Result<bool>) -> io::Result<PathBuf> {
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or(name);
    for n in 1.. {
        let mut candidate = name.to_os_string();
        if n > 1 {
            candidate = stem.to_os_string();
            candidate.push(format!(" ({n})"));
            if let Some(ext) = path.extension() {
                candidate.push(".");
                candidate.push(ext);
            }
        }
        let to = dir.join(candidate);
        if !available(&to)? { continue; }
        match rename_exclusive(from, &to) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists
                || (e.kind() != io::ErrorKind::CrossesDevices && to.symlink_metadata().is_ok()) => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_from = CString::new(from.as_os_str().as_bytes())?;
    let c_to = CString::new(to.as_os_str().as_bytes())?;
    // Both paths are NUL-terminated and live through the system call.
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(c_from.as_ptr(), c_to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::renameat2(libc::AT_FDCWD, c_from.as_ptr(), libc::AT_FDCWD, c_to.as_ptr(), libc::RENAME_NOREPLACE)
    };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    // exFAT, FAT and some network shares don't offer the exclusive flag
    // (ENOTSUP on macOS, EINVAL on Linux), and old Linux kernels or seccomp
    // sandboxes lack renameat2 (ENOSYS). Those get a check, then a plain
    // rename: a name taken in between is the only gap, as before 0.1.39.
    if matches!(err.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL | libc::ENOSYS)) {
        if to.symlink_metadata().is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        return fs::rename(from, to);
    }
    Err(err)
}

#[cfg(windows)]
pub(crate) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::PCWSTR;

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let path = std::path::absolute(path)?;
        let mut chars: Vec<u16> = path.as_os_str().encode_wide().collect();
        if chars.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let verbatim = match prefix.kind() {
                Prefix::Disk(_) => Some((r"\\?\", 0)),
                Prefix::UNC(..) => Some((r"\\?\UNC\", 2)),
                _ => None,
            };
            if let Some((prefix, skip)) = verbatim {
                chars = prefix.encode_utf16().chain(chars.into_iter().skip(skip)).collect();
            }
        }
        chars.push(0);
        Ok(chars)
    }

    let from = wide(from)?;
    let to = wide(to)?;
    // No replace or copy flags: a collision or cross-volume move must fail.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), MOVE_FILE_FLAGS(0)) }
        .map_err(|e| {
            let code = e.code().0 as u32;
            if code & 0xffff_0000 == 0x8007_0000 {
                io::Error::from_raw_os_error((code & 0xffff) as i32)
            } else {
                io::Error::other(e)
            }
        })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn rename_exclusive(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Whether moving between these is a rename rather than a copy.
pub fn same_disk(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((fs::metadata(a), fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev())
    }
    #[cfg(not(unix))]
    {
        let root = |p: &Path| {
            let norm = crate::library::display_path(p);
            Path::new(&norm)
                .components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        };
        matches!((root(a), root(b)), (Some(x), Some(y)) if x == y)
    }
}

fn hash_file(path: &Path, cancel: &AtomicBool) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        crate::background::wait(cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hasher.finalize().to_vec());
        }
        hasher.update(&buf[..n]);
    }
}

fn copy_then_verify(from: &Path, part: &Path, cancel: &AtomicBool, tx: &Sender<Msg>) -> io::Result<Metadata> {
    let mut src = File::open(from)?;
    let meta = src.metadata()?;
    let mut dst = OpenOptions::new().write(true).create_new(true).open(part)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0;
    loop {
        crate::background::wait(cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        done += n as u64;
        let _ = tx.send(Msg::Copied { done, total: meta.len() });
    }
    dst.sync_all()?;
    drop(dst);
    let _ = tx.send(Msg::Verifying);
    if hash_file(part, cancel)? != hasher.finalize().to_vec() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if done != meta.len() || !same_source(from, &meta) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(meta)
}

/// The original entry still names the regular file we read and its contents
/// haven't been changed since we opened it.
fn same_source(path: &Path, copied: &Metadata) -> bool {
    let Ok(current) = fs::symlink_metadata(path) else { return false };
    if !current.is_file() || current.len() != copied.len()
        || !copied.modified().is_ok_and(|mtime| current.modified().ok() == Some(mtime)) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        current.dev() == copied.dev()
            && current.ino() == copied.ino()
            && current.ctime() == copied.ctime()
            && current.ctime_nsec() == copied.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        current.created().ok() == copied.created().ok()
    }
}

fn destination_name<'a>(from: &'a Path, name: Option<&'a OsStr>) -> io::Result<&'a OsStr> {
    name.or_else(|| from.file_name()).ok_or(io::ErrorKind::InvalidInput.into())
}

fn move_file(from: &Path, to_dir: &Path, to_name: Option<&OsStr>, cancel: &AtomicBool, tx: &Sender<Msg>) -> io::Result<(PathBuf, bool)> {
    let name = destination_name(from, to_name)?;
    match rename_into(from, to_dir, name) {
        Ok(to) => return Ok((to, false)),
        Err(e) if e.kind() != io::ErrorKind::CrossesDevices => return Err(e),
        Err(_) => {}
    }
    let staging = Staging::new(to_dir)?;
    let part = staging.join("file");
    let copied = copy_then_verify(from, &part, cancel, tx)?;
    metadata::keep_file(from, &part, &copied);
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let to = rename_into(&part, to_dir, name)?;
    let source_left = !same_source(from, &copied) || fs::remove_file(from).is_err();
    Ok((to, source_left))
}

#[derive(Default)]
struct CopiedTree {
    files: Vec<(PathBuf, Metadata)>,
    dirs: Vec<PathBuf>,
}

impl CopiedTree {
    /// Only remove the verified files and then empty directories. New entries
    /// and changed originals are left in place for the viewer.
    fn remove_originals(self) -> bool {
        let mut source_left = false;
        for (path, metadata) in self.files {
            // On exFAT the "._" file with a video's tags goes along with it.
            if path.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                continue;
            }
            if !same_source(&path, &metadata) || fs::remove_file(path).is_err() {
                source_left = true;
            }
        }
        for dir in self.dirs {
            if fs::remove_dir(dir).is_err() {
                source_left = true;
            }
        }
        source_left
    }
}

fn copy_tree(from: &Path, to: &Path, cancel: &AtomicBool, tx: &Sender<Msg>, copied: &mut CopiedTree) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let folder = fs::metadata(from)?;
    let first = copied.files.len();
    let (mut targets, mut dirs) = (Vec::new(), Vec::new());
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            dirs.push((entry.path(), target));
        } else if kind.is_file() {
            let _ = tx.send(Msg::Started { name: entry.file_name().to_string_lossy().into_owned() });
            let metadata = copy_then_verify(&entry.path(), &target, cancel, tx)?;
            copied.files.push((entry.path(), metadata));
            targets.push(target);
        } else {
            // A link's target could be anywhere, so it can't be moved safely.
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    // Once all files are there: exFAT keeps a video's tags in a "._" file
    // beside it, which may be one of those copied.
    for ((source, metadata), target) in copied.files[first..].iter().zip(&targets) {
        metadata::keep_file(source, target, metadata);
    }
    for (source, target) in dirs {
        copy_tree(&source, &target, cancel, tx, copied)?;
    }
    metadata::keep_folder(from, to, &folder);
    copied.dirs.push(from.to_path_buf());
    Ok(())
}

fn move_folder(from: &Path, to_dir: &Path, to_name: Option<&OsStr>, expected: Option<&Snapshot>, cancel: &AtomicBool, tx: &Sender<Msg>) -> io::Result<(PathBuf, bool, Option<Snapshot>)> {
    let name = destination_name(from, to_name)?;
    // Capture before publishing the rename. Once the source disappears,
    // no recursive scan may delay delivery to the catalog or exit journal.
    let snapshot = match Snapshot::capture(from, cancel) {
        Ok(snapshot) => Some(snapshot),
        Err(err) if expected.is_none() && matches!(err.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported)
            && fs::symlink_metadata(from)?.is_dir() => {
            eprintln!("Directory undo unavailable: {err}");
            None
        }
        Err(err) => return Err(err),
    };
    if cancel.load(Ordering::Relaxed) { return Err(io::ErrorKind::Interrupted.into()); }
    if expected.is_some() && expected != snapshot.as_ref() {
        return Err(io::Error::other("Directory changed after the original move"));
    }
    match rename_into(from, to_dir, name) {
        Ok(to) => return Ok((to, false, snapshot)),
        Err(e) if e.kind() != io::ErrorKind::CrossesDevices => return Err(e),
        Err(_) => {}
    }
    drop(snapshot);
    let staging = Staging::new(to_dir)?;
    let part = staging.join("folder");
    let mut copied = CopiedTree::default();
    copy_tree(from, &part, cancel, tx, &mut copied)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let snapshot = Snapshot::capture(&part, cancel)?;
    let to = rename_into(&part, to_dir, name)?;
    Ok((to, copied.remove_originals(), Some(snapshot)))
}

pub struct Mover {
    pub rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

fn undo_snapshot(to: &Path, source_left: bool, cancel: &AtomicBool) -> Option<Snapshot> {
    if source_left { return None; }
    Snapshot::capture(to, cancel).map_err(|err| eprintln!("Move cannot be undone: {err}")).ok()
}

impl Mover {
    pub fn start(tasks: Vec<Task>, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let failure_tx = tx.clone();
        let job_count = tasks.len();
        let worker = std::thread::Builder::new()
            .name("file-move".into())
            .spawn(move || {
                for task in tasks {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let (from, expected) = match &task {
                        Task::File(job) => (&job.from, &job.expected),
                        Task::Folder(job) => (&job.from, &None),
                    };
                    let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let _ = tx.send(Msg::Started { name });
                    wake();
                    if let Some(snapshot) = expected && let Err(err) = snapshot.verify(from, &stop) {
                        eprintln!("Refusing move undo: {err}");
                        let _ = tx.send(Msg::Failed);
                        wake();
                        continue;
                    }
                    let done = match task {
                        Task::File(job) => move_file(&job.from, &job.to_dir, job.to_name.as_deref(), &stop, &tx)
                            .map(|(to, source_left)| Msg::Moved { job, snapshot: undo_snapshot(&to, source_left, &stop), to, source_left }),
                        Task::Folder(job) => move_folder(&job.from, &job.to_dir, job.to_name.as_deref(), job.expected.as_ref(), &stop, &tx)
                            .map(|(to, source_left, snapshot)| Msg::FolderMoved { job, snapshot, to, source_left }),
                    };
                    match done {
                        Ok(msg) => {
                            let _ = tx.send(msg);
                        }
                        Err(_) if stop.load(Ordering::Relaxed) => {}
                        Err(err) => {
                            eprintln!("File move failed: {err}");
                            let _ = tx.send(Msg::Failed);
                        }
                    }
                    wake();
                }
                let _ = tx.send(Msg::Finished);
                wake();
            })
            .map_err(|e| {
                eprintln!("Could not start file mover: {e}");
                for _ in 0..job_count { let _ = failure_tx.send(Msg::Failed); }
            }).ok();
        Self { rx, cancel, worker }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Stops after the current step and waits for it.
    pub fn finish(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Quitting mid-copy shouldn't leave a partial file behind.
impl Drop for Mover {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    /// Point `TINYPLAYER_MOVE_TEST_DIR` at a folder on an exFAT or FAT drive,
    /// which has no exclusive rename, and run with `--ignored`.
    #[test]
    #[ignore]
    fn renames_keep_both_files_without_an_exclusive_rename() {
        let Ok(root) = std::env::var("TINYPLAYER_MOVE_TEST_DIR") else { return };
        let dir = TestDir::within(Path::new(&root), "excl");
        fs::write(dir.join("a.mp4"), b"old").unwrap();
        fs::write(dir.join("new"), b"new").unwrap();
        assert_eq!(rename_exclusive(&dir.join("new"), &dir.join("a.mp4")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(rename_into(&dir.join("new"), &dir, OsStr::new("a.mp4")).unwrap(), dir.join("a (2).mp4"));
        assert_eq!(fs::read(dir.join("a.mp4")).unwrap(), b"old");
        assert_eq!(fs::read(dir.join("a (2).mp4")).unwrap(), b"new");
    }

    /// Point `TINYPLAYER_OTHER_DISK` at a folder on another disk, exFAT if
    /// possible, and run with `--ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs a folder on another disk"]
    fn a_folder_goes_to_another_disk_and_back_with_its_tags() {
        let Ok(root) = std::env::var("TINYPLAYER_OTHER_DISK") else { return };
        let (here, there) = (TestDir::new("here"), TestDir::within(Path::new(&root), "there"));
        let from = here.join("trip");
        fs::create_dir_all(from.join("day 1")).unwrap();
        for name in ["a.mp4", "day 1/b.mp4", "plain.mp4"] {
            fs::write(from.join(name), name).unwrap();
        }
        for name in ["", "a.mp4", "day 1/b.mp4"] {
            metadata::set_attribute(&from.join(name), "com.example.tag", name.as_bytes());
        }
        let created = fs::metadata(from.join("a.mp4")).unwrap().created().unwrap();
        let (tx, _rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let (moved, left, snapshot) = move_folder(&from, &there, None, None, &cancel, &tx).unwrap();
        assert!(!left && !from.exists());
        assert_eq!(fs::read_dir(&*there).unwrap().filter(|e| !e.as_ref().unwrap().file_name().to_string_lossy().starts_with("._")).count(), 1);
        let (back, left, _) = move_folder(&moved, &here, None, snapshot.as_ref(), &cancel, &tx).unwrap();
        assert!(!left && !moved.exists());
        for name in ["", "a.mp4", "day 1/b.mp4"] {
            assert_eq!(metadata::attribute(&back.join(name), "com.example.tag").as_deref(), Some(name.as_bytes()), "{name}");
        }
        assert_eq!(fs::read(back.join("day 1/b.mp4")).unwrap(), b"day 1/b.mp4");
        // exFAT may only count every other second.
        let kept = fs::metadata(back.join("a.mp4")).unwrap().created().unwrap();
        assert!(created.duration_since(kept).unwrap_or_default().as_millis() < 2000);

        metadata::set_attribute(&back.join("a.mp4"), "com.example.tag", b"again");
        let (file, left) = move_file(&back.join("a.mp4"), &there, None, &cancel, &tx).unwrap();
        assert!(!left && !back.join("a.mp4").exists());
        assert_eq!(metadata::attribute(&file, "com.example.tag").as_deref(), Some(&b"again"[..]));
    }

    #[test]
    fn concurrent_renames_keep_both_files() {
        let dir = TestDir::new("concurrent");
        let first = dir.join("first");
        let second = dir.join("second");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for file in [&first, &second] {
                let dir = &dir;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    rename_into(file, dir, OsStr::new("a.mp4")).unwrap();
                });
            }
        });
        let mut contents = [fs::read(dir.join("a.mp4")).unwrap(), fs::read(dir.join("a (2).mp4")).unwrap()];
        contents.sort();
        assert_eq!(contents, [b"first".to_vec(), b"second".to_vec()]);
    }

    #[test]
    fn a_copy_is_read_back() {
        let dir = TestDir::new("copy");
        let (from, part) = (dir.join("a.mp4"), dir.join("a.part"));
        fs::write(&from, vec![7u8; CHUNK + 5]).unwrap();
        let (tx, rx) = mpsc::channel();
        copy_then_verify(&from, &part, &AtomicBool::new(false), &tx).unwrap();
        assert_eq!(fs::read(&part).unwrap().len(), CHUNK + 5);
        assert!(rx.try_iter().any(|m| matches!(m, Msg::Verifying)));
    }

    #[test]
    fn cancelling_a_copy_keeps_the_original() {
        let dir = TestDir::new("cancel");
        let (from, to_dir) = (dir.join("a.mp4"), dir.join("t"));
        fs::create_dir(&to_dir).unwrap();
        fs::write(&from, b"data").unwrap();
        let part = to_dir.join("a.part");
        let (tx, _rx) = mpsc::channel();
        assert!(copy_then_verify(&from, &part, &AtomicBool::new(true), &tx).is_err());
        assert_eq!(fs::read(&from).unwrap(), b"data");
    }

    #[test]
    fn a_folder_tree_copies_with_everything_in_it() {
        let dir = TestDir::new("tree");
        let from = dir.join("trip");
        fs::create_dir_all(from.join("day 1")).unwrap();
        fs::write(from.join("a.mp4"), b"video").unwrap();
        fs::write(from.join("a.srt"), b"subs").unwrap();
        fs::write(from.join("day 1/b.mp4"), b"more").unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_100_000_000);
        for path in ["day 1/b.mp4", "a.mp4"] {
            OpenOptions::new().write(true).open(from.join(path)).unwrap().set_modified(old).unwrap();
        }
        let to = dir.join("copy");
        let (tx, _rx) = mpsc::channel();
        copy_tree(&from, &to, &AtomicBool::new(false), &tx, &mut CopiedTree::default()).unwrap();
        assert_eq!(fs::read(to.join("a.srt")).unwrap(), b"subs");
        assert_eq!(fs::read(to.join("day 1/b.mp4")).unwrap(), b"more");
        let time = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!((time(&to.join("a.mp4")), time(&to.join("day 1/b.mp4"))), (old, old));
        assert_eq!(time(&to.join("day 1")), time(&from.join("day 1")));
        assert_eq!(time(&to), time(&from));
    }

    #[test]
    fn a_folder_moves_on_one_disk() {
        let dir = TestDir::new("folder");
        let from = dir.join("trip");
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("a.mp4"), b"video").unwrap();
        fs::create_dir(dir.join("t")).unwrap();
        fs::create_dir(dir.join("t/trip")).unwrap();
        let (tx, _rx) = mpsc::channel();
        let (to, source_left, _) = move_folder(&from, &dir.join("t"), None, None, &AtomicBool::new(false), &tx).unwrap();
        assert!(!source_left);
        assert_eq!(to, dir.join("t/trip (2)"));
        assert!(to.join("a.mp4").exists());
        assert!(!from.exists());
    }

    #[test]
    fn a_rename_moves_and_avoids_a_clash() {
        let dir = TestDir::new("rename");
        let (from, to_dir) = (dir.join("a.mp4"), dir.join("t"));
        fs::create_dir(&to_dir).unwrap();
        fs::write(&from, b"new").unwrap();
        fs::write(to_dir.join("a.mp4"), b"old").unwrap();
        let (tx, _rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let (to, source_left) = move_file(&from, &to_dir, None, &cancel, &tx).unwrap();
        assert!(!source_left);
        assert_eq!(to, to_dir.join("a (2).mp4"));
        assert_eq!(fs::read(to_dir.join("a.mp4")).unwrap(), b"old");
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
        let (restored, _) = move_file(&to, &dir, from.file_name(), &cancel, &tx).unwrap();
        assert_eq!(restored, from);
        assert_eq!(fs::read(restored).unwrap(), b"new");
    }

    #[test]
    fn cross_disk_cleanup_keeps_new_entries_and_changed_files() {
        let dir = TestDir::new("cleanup");
        let from = dir.join("source");
        let to = dir.join("target");
        fs::create_dir_all(from.join("sub")).unwrap();
        fs::write(from.join("unchanged.mp4"), b"video").unwrap();
        fs::write(from.join("sub/changed.mp4"), b"old").unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut copied = CopiedTree::default();
        copy_tree(&from, &to, &AtomicBool::new(false), &tx, &mut copied).unwrap();
        fs::write(from.join("sub/new.mp4"), b"new").unwrap();
        fs::write(from.join("sub/changed.mp4"), b"edited").unwrap();
        assert!(copied.remove_originals());
        assert!(!from.join("unchanged.mp4").exists());
        assert_eq!(fs::read(from.join("sub/new.mp4")).unwrap(), b"new");
        assert_eq!(fs::read(from.join("sub/changed.mp4")).unwrap(), b"edited");
        assert_eq!(fs::read(to.join("sub/changed.mp4")).unwrap(), b"old");
        assert_eq!(fs::read(to.join("unchanged.mp4")).unwrap(), b"video");
    }

    #[test]
    fn undo_rejects_new_folder_contents_and_same_size_replacements() {
        let dir = TestDir::new("undo-guard");
        let folder = dir.join("folder");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("a.mp4");
        fs::write(&file, b"real").unwrap();
        let cancel = AtomicBool::new(false);
        let before = Snapshot::capture(&file, &cancel).unwrap();
        let tree = Snapshot::capture(&folder, &cancel).unwrap();
        fs::write(folder.join("new.mp4"), b"new").unwrap();
        assert!(tree.verify(&folder, &cancel).is_err());
        fs::rename(&file, dir.join("elsewhere")).unwrap();
        fs::write(&file, b"fake").unwrap();
        let mover = Mover::start(vec![Task::File(Job {
            id: 1, from: file.clone(), expected: Some(before), to_dir: dir.to_path_buf(), to_name: None, folder_id: 1,
        })], || {});
        assert!(mover.rx.iter().any(|msg| matches!(msg, Msg::Failed)));
        assert_eq!(fs::read(file).unwrap(), b"fake");
        assert!(!dir.join("a.mp4").exists());
    }

    #[cfg(unix)]
    #[test]
    fn folder_snapshot_keeps_links_without_following_them() {
        let dir = TestDir::new("link-undo");
        let from = dir.join("src");
        let dest = dir.join("dest");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&dest).unwrap();
        std::os::unix::fs::symlink("missing", from.join("link")).unwrap();
        let cancel = AtomicBool::new(false);
        let (tx, _) = mpsc::channel();
        let (to, _, snapshot) = move_folder(&from, &dest, None, None, &cancel, &tx).unwrap();
        let snapshot = snapshot.unwrap();
        snapshot.verify(&to, &cancel).unwrap();
        fs::remove_file(to.join("link")).unwrap();
        std::os::unix::fs::symlink("other", to.join("link")).unwrap();
        assert!(move_folder(&to, &dir, None, Some(&snapshot), &cancel, &tx).is_err());
        assert!(to.exists());
    }

    #[test]
    fn cancelled_snapshot_does_not_publish_a_directory() {
        let dir = TestDir::new("cancel-snapshot");
        let from = dir.join("src");
        let dest = dir.join("dest");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&dest).unwrap();
        let (tx, _) = mpsc::channel();
        let err = move_folder(&from, &dest, None, None, &AtomicBool::new(true), &tx).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(from.exists());
        assert!(!dest.join("src").exists());
    }

    #[cfg(unix)]
    #[test]
    fn special_file_allows_rename_without_unsafe_undo() {
        // sockaddr_un limits the entire path, including TMPDIR.
        let dir = TestDir::within(Path::new("/tmp"), "socket");
        let from = dir.join("src");
        let dest = dir.join("to");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&dest).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(from.join("sock")).unwrap();
        let (tx, _) = mpsc::channel();
        let (to, _, snapshot) = move_folder(&from, &dest, None, None, &false.into(), &tx).unwrap();
        assert!(snapshot.is_none());
        assert!(to.join("sock").exists());
    }

}

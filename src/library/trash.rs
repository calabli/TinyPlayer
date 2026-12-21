//! The recycle bin. A video deleted from the player is renamed into a bin
//! folder on its own disk, so moving it there and back is instant and gives
//! back exactly the same file; its space returns only once it's emptied.
//!
//! A library video keeps its row while it's in the bin, marked [`IN_BIN`] and
//! pointing at the file there, so restoring it brings back its tags,
//! favorites and progress. Scans don't see bin folders: their names start
//! with a dot, or they sit in the data folder.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
mod purge;
mod rename_log;
use rename_log::RenameLog;
pub(crate) use purge::PurgeOutcome;

#[derive(Default)]
pub(crate) struct Recovery {
    pub pending: bool,
    pub retry: bool,
}

impl Recovery {
    fn defer(&mut self, err: &std::io::Error) {
        use std::io::ErrorKind;
        self.pending = true;
        self.retry |= !matches!(err.kind(), ErrorKind::InvalidData | ErrorKind::InvalidInput
            | ErrorKind::AlreadyExists | ErrorKind::PermissionDenied | ErrorKind::Unsupported);
    }
}

use rusqlite::{OptionalExtension, params};

use super::{BUSY_TIMEOUT, Library, display_path, now_secs};

pub(super) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS trash (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    video_id   INTEGER,
    original   TEXT NOT NULL,
    stored     TEXT NOT NULL UNIQUE,
    size       INTEGER NOT NULL,
    duration   REAL NOT NULL DEFAULT 0,
    thumb      TEXT,
    deleted_at INTEGER NOT NULL
)";

pub(super) fn initialize(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    let sql: String = db.query_row("SELECT sql FROM sqlite_master WHERE name='trash' AND type='table'", [], |r| r.get(0))?;
    if !sql.to_ascii_uppercase().contains("AUTOINCREMENT") {
        let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        let sql: String = tx.query_row("SELECT sql FROM sqlite_master WHERE name='trash' AND type='table'", [], |r| r.get(0))?;
        if !sql.to_ascii_uppercase().contains("AUTOINCREMENT") {
            tx.execute_batch("ALTER TABLE trash RENAME TO trash_legacy")?;
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch("INSERT INTO trash SELECT * FROM trash_legacy; DROP TABLE trash_legacy")?;
        }
        tx.commit()?;
    }
    // Library can also be opened by itself, before the history store.
    db.execute_batch("CREATE TABLE IF NOT EXISTS trash_identity (
        id INTEGER PRIMARY KEY, identity TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS bin_directories(id INTEGER PRIMARY KEY, device INTEGER NOT NULL, inode INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS bin_protection (id INTEGER PRIMARY KEY, recovered_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS deleted_purge (id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS purge_attempts (id INTEGER PRIMARY KEY, attempt INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS staged_purge (id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS pending_purge (
        id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS bookmarks (
        id INTEGER PRIMARY KEY, key TEXT NOT NULL, path TEXT NOT NULL, time REAL NOT NULL,
        label TEXT NOT NULL, created_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS settings (k TEXT PRIMARY KEY, v TEXT NOT NULL);")
}

/// `videos.missing` for a video whose file is in the recycle bin. Every
/// query that shows videos already skips rows that aren't 0.
pub(super) const IN_BIN: i64 = 2;

/// The bin folder on the disk that holds the data folder.
const BIN_IN_DATA: &str = "recycle-bin";
/// The bin folder at the root of any other disk.
const BIN_ON_DISK: &str = ".TinyPlayer-Trash";

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: i64,
    /// Where the file was, and where a restore puts it back.
    pub original: String,
    /// Where it is now.
    pub stored: String,
    pub size: i64,
    pub duration: f64,
    pub thumb: Option<String>,
    pub deleted_at: i64,
    pub recovered_at: Option<i64>,
    pub verified: bool,
}

impl Entry {
    pub fn name(&self) -> String {
        Path::new(&self.original).file_name().map_or_else(|| self.original.clone(), |n| n.to_string_lossy().into_owned())
    }

    pub fn folder(&self) -> String {
        Path::new(&self.original).parent().map(display_path).unwrap_or_default()
    }

    /// The file was removed from the bin by something else, on a disk that's here.
    pub fn gone(&self) -> bool {
        let stored = Path::new(&self.stored);
        stored.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            && stored.parent().is_some_and(Path::is_dir)
    }

    /// False when the original folder is gone; a restore makes it again.
    pub fn folder_exists(&self) -> bool {
        Path::new(&self.original).parent().is_some_and(Path::is_dir)
    }
}

fn to_io(err: rusqlite::Error) -> io::Error {
    io::Error::other(err)
}

/// Keep the original handle open across player shutdown and all retries.
/// Never follow the last component when deciding whether deletion is allowed.
pub(crate) fn bin_source(path: &Path) -> io::Result<same_file::Handle> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Only regular files can be recycled"));
    }
    same_file::Handle::from_path(path)
}

pub(crate) fn verify_source(path: &Path, expected: &same_file::Handle) -> io::Result<()> {
    bin_source(path)?;
    if !crate::file_identity::is_open_file(path, expected)? {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "File changed before deletion"));
    }
    Ok(())
}

impl Library {
    /// Moves `path` into the recycle bin. `duration` is used when the file
    /// isn't in the library, which would otherwise know it.
    #[cfg(test)]
    pub fn move_to_bin(&self, path: &Path, duration: f64) -> io::Result<Entry> {
        self.move_checked(path, duration, &bin_source(path)?)
    }

    pub(crate) fn move_checked(&self, path: &Path, duration: f64, expected: &same_file::Handle) -> io::Result<Entry> {
        let _guard = self.purge_lock()?;
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let log = RenameLog::open(self)?;
        let meta = expected.as_file().metadata()?;
        let absolute = std::path::absolute(path)?;
        let parent = absolute.parent().ok_or(io::ErrorKind::InvalidInput)?;
        // Not a link, so resolving all of it gives the name as it is on the
        // disk, in the letter case the library knows it by.
        verify_source(&absolute, expected)?;
        let resolved = std::fs::canonicalize(&absolute)?;
        let canon = std::fs::canonicalize(parent)?.join(resolved.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        let original = display_path(&canon);
        let name = canon.file_name().unwrap_or(OsStr::new("video")).to_string_lossy().into_owned();
        let tag = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());

        let mut first_err = None;
        let data = self.db.path().filter(|p| !p.is_empty()).and_then(|p| Path::new(p).parent().map(Path::to_path_buf));
        for dir in bin_dirs(&canon, data.as_deref()) {
            if let Err(err) = std::fs::create_dir_all(&dir) {
                first_err.get_or_insert(err);
                continue;
            }
            let stored = dir.join(format!("{tag:x}-{name}"));
            verify_source(&canon, expected)?;
            let operation = log.prepare(&stored, &canon, &crate::file_identity::file(&canon)?, false)?;
            if let Err(err) = crate::file_move::rename_exclusive(&canon, &stored) {
                log.forget(operation);
                first_err.get_or_insert(err);
                continue;
            }
            // A replacement between the check and rename must be put back too.
            let result = verify_source(&stored, expected).and_then(|()| {
                let identity = crate::file_identity::file(&stored)?;
                let entry = self.record_in_bin(&original, &stored, meta.len() as i64, duration,
                    &format!("{}|{}", canon.display(), meta.len())).map_err(to_io)?;
                tx.execute("INSERT INTO trash_identity VALUES (?1, ?2)", params![entry.id, identity]).map_err(to_io)?;
                tx.commit().map_err(to_io)?;
                Ok(entry)
            });
            return match result {
                Ok(entry) => { log.forget(operation); Ok(entry) },
                Err(err) => {
                    // Without a record nobody could find it again.
                    // A file created at the old path during the operation must survive.
                    let parent = canon.parent().ok_or(io::ErrorKind::InvalidInput)?;
                    let back = crate::file_move::rename_into(&stored, parent, OsStr::new(&name))?;
                    log.forget(operation);
                    if back != canon {
                        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("Restored to {}", back.display())));
                    }
                    Err(err)
                }
            };
        }
        Err(first_err.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
    }

    fn record_in_bin(&self, original: &str, stored: &Path, size: i64, duration: f64, source: &str) -> rusqlite::Result<Entry> {
        let stored = display_path(stored);
        let tx = &self.db;
        // The row may still be marked missing from when its disk was away.
        let video: Option<(i64, f64, Option<String>)> = tx.query_row(
            "SELECT id, duration, thumb FROM videos WHERE path = ?1 AND missing != ?2",
            params![original, IN_BIN],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        let (video_id, duration, thumb) = match video {
            Some((id, d, thumb)) => (Some(id), if d > 0.0 { d } else { duration }, thumb),
            None => (None, duration, None),
        };
        let deleted_at = now_secs();
        tx.execute(
            "INSERT INTO trash (video_id, original, stored, size, duration, thumb, deleted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![video_id, original, stored, size, duration, thumb, deleted_at],
        )?;
        let id = tx.last_insert_rowid();
        let bin_key = format!("bin:{stored}");
        if let Some(video) = video_id {
            tx.execute("UPDATE videos SET path = ?2, missing = ?3, key = ?4 WHERE id = ?1", params![video, stored, IN_BIN, bin_key])?;
        }
        // Isolate the history even when a replacement has exactly the same size.
        let title = Path::new(original).file_stem().unwrap_or_default().to_string_lossy();
        Self::transfer_history(tx, source, &bin_key, "", &title)?;
        Ok(Entry { id, original: original.to_owned(), stored, size, duration, thumb, deleted_at, recovered_at: None, verified: true })
    }

    /// Everything in the bin, most recently deleted first.
    pub fn bin_entries(&self) -> rusqlite::Result<Vec<Entry>> {
        let mut stmt = self.db.prepare(
            "SELECT id, original, stored, size, duration, thumb, deleted_at, EXISTS(SELECT 1 FROM trash_identity i WHERE i.id=trash.id), (SELECT recovered_at FROM bin_protection b WHERE b.id=trash.id) FROM trash ORDER BY deleted_at DESC, id DESC",
        )?;
        stmt.query_map([], |r| Ok(Entry {
            id: r.get(0)?, original: r.get(1)?, stored: r.get(2)?, size: r.get(3)?,
            duration: r.get(4)?, thumb: r.get(5)?, deleted_at: r.get(6)?, verified: r.get(7)?, recovered_at: r.get(8)?,
        }))?.collect()
    }

    #[cfg(test)]
    fn bin_count(&self) -> i64 {
        self.db.query_row("SELECT COUNT(*) FROM trash", [], |r| r.get(0)).unwrap_or(0)
    }

    fn bin_entry(&self, id: i64) -> rusqlite::Result<Option<(Entry, Option<i64>)>> {
        self.db.query_row(
            "SELECT id, original, stored, size, duration, thumb, deleted_at, video_id, EXISTS(SELECT 1 FROM trash_identity i WHERE i.id=trash.id), (SELECT recovered_at FROM bin_protection b WHERE b.id=trash.id) FROM trash WHERE id = ?1",
            [id],
            |r| Ok((Entry {
                id: r.get(0)?, original: r.get(1)?, stored: r.get(2)?, size: r.get(3)?,
                duration: r.get(4)?, thumb: r.get(5)?, deleted_at: r.get(6)?, verified: r.get(8)?, recovered_at: r.get(9)?,
            }, r.get(7)?)),
        ).optional()
    }

    fn verify_stored(&self, entry: &Entry, path: &Path, deleting: bool) -> io::Result<String> {
        let saved: Option<String> = self.db.query_row(
            "SELECT identity FROM trash_identity WHERE id=?1", [entry.id], |r| r.get(0)
        ).optional().map_err(to_io)?;
        if deleting && saved.is_none() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "Unverified legacy entry"));
        }
        let actual = crate::file_identity::file(path)?;
        // v0.1.62 stored volume, file ID, kind, size and mtime. A timestamp
        // change alone need not block a non-overwriting restore.
        let matches = saved.is_none_or(|saved| {
            crate::file_identity::same(&saved, &actual) || (!deleting && crate::file_identity::same_except_mtime(&saved, &actual))
        });
        if !matches || std::fs::symlink_metadata(path)?.len() as i64 != entry.size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "File in recycle bin has changed"));
        }
        Ok(actual)
    }

    /// Puts a video back where it was, making its folder again if needed. A
    /// file that took its name meanwhile keeps it; this one becomes
    /// "name (2)". Returns where it went.
    pub fn restore_from_bin(&self, id: i64) -> io::Result<PathBuf> {
        let _guard = self.purge_lock()?;
        // A manual restore may arrive before a deferred startup retry.
        if self.db.query_row("SELECT EXISTS(SELECT 1 FROM pending_purge WHERE id=?1)", [id], |r| r.get::<_,bool>(0)).map_err(to_io)? {
            self.reconcile_purge(id)?;
        }
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let (entry, video_id) = self.bin_entry(id).map_err(to_io)?.ok_or(io::ErrorKind::NotFound)?;
        let original = Path::new(&entry.original);
        let dir = original.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = original.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let stored = Path::new(&entry.stored);
        let expected = self.verify_stored(&entry, stored, false)?;
        // A replacement can still own the catalog path after disappearing from disk.
        // Reserve its metadata and restore under a numbered name instead.
        let log = RenameLog::open(self)?;
        let operation = std::cell::Cell::new(None);
        let restored = crate::file_move::rename_available(stored, dir, name, |candidate| {
            let available: bool = self.db.query_row("SELECT NOT EXISTS(SELECT 1 FROM videos WHERE path=?1)",
                [display_path(candidate)], |r| r.get(0)).map_err(to_io)?;
            if available && !candidate.try_exists()? {
                if let Some(id) = operation.take() { log.forget(id); }
                operation.set(Some(log.prepare(stored, candidate, &expected, true)?));
                return Ok(true);
            }
            Ok(false)
        });
        let restored = restored.inspect_err(|_| {
            if let Some(id) = operation.take() { log.forget(id); }
        })?;
        let operation = operation.get().ok_or(io::ErrorKind::InvalidData)?;
        let result = self.verify_stored(&entry, &restored, false).and_then(|actual| {
            if actual != expected {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.record_restore(&entry, video_id, &restored).and_then(|()| tx.commit()).map_err(to_io)
        });
        if let Err(err) = result {
            crate::file_move::rename_exclusive(&restored, stored)?;
            log.forget(operation);
            return Err(err);
        }
        log.forget(operation);
        Ok(restored)
    }

    fn record_restore(&self, entry: &Entry, video_id: Option<i64>, restored: &Path) -> rusqlite::Result<()> {
        let path = display_path(restored);
        let tx = &self.db;
        let title = restored.file_stem().map_or_else(|| path.clone(), |s| s.to_string_lossy().into_owned());
        let key = crate::history::file_key(&path).ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        if let Some(video) = video_id {
            let source = tx.query_row(
                "SELECT key FROM videos WHERE id = ?1 AND path = ?2 AND missing = ?3",
                params![video, entry.stored, IN_BIN], |r| r.get::<_, String>(0),
            ).optional()?;
            if let Some(old) = source {
                tx.execute(
                    "UPDATE videos SET path = ?2, title = ?3, key = ?4, missing = 0 WHERE id = ?1 AND path = ?5 AND missing = ?6",
                    params![video, path, title, key, entry.stored, IN_BIN],
                )?;
                // Entries created before the bin had its own history keys.
                if old != key && !old.starts_with("bin:") {
                    Self::transfer_history(tx, &old, &key, &path, &title)?;
                }
            }
        }
        Self::transfer_history(tx, &format!("bin:{}", entry.stored), &key, &path, &title)?;
        tx.execute("DELETE FROM trash_identity WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM bin_protection WHERE id=?1", [entry.id])?;
        tx.execute("DELETE FROM purge_attempts WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM staged_purge WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM pending_purge WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM trash WHERE id = ?1 AND stored = ?2", params![entry.id, entry.stored])?;
        Ok(())
    }
}

/// Where a file can go, best first: a folder on its own disk, so the move is
/// only a rename. `data` is the folder of the library's database.
fn bin_dirs(file: &Path, data: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = disk_bin(file, data) {
        dirs.push(dir);
    }
    // A disk whose root can't be written to: beside the file.
    if let Some(parent) = file.parent() {
        let beside = parent.join(BIN_ON_DISK);
        if !dirs.contains(&beside) {
            dirs.push(beside);
        }
    }
    dirs
}

#[cfg(unix)]
fn disk_bin(file: &Path, data: Option<&Path>) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(file).ok()?.dev();
    if let Some(data) = data
        && std::fs::metadata(data).is_ok_and(|m| m.dev() == dev) {
            // Resolved, so the path matches what a scan of a folder holding it sees.
            let data = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
            return Some(data.join(BIN_IN_DATA));
        }
    // The disk's mount point: the highest folder still on it.
    let mut root = file.parent()?;
    while let Some(up) = root.parent() {
        if !std::fs::metadata(up).is_ok_and(|m| m.dev() == dev) {
            break;
        }
        root = up;
    }
    Some(root.join(BIN_ON_DISK))
}

#[cfg(windows)]
fn disk_bin(file: &Path, data: Option<&Path>) -> Option<PathBuf> {
    use std::path::Component;
    let root_of = |p: &Path| -> PathBuf { p.components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).collect() };
    let root = root_of(file);
    if root.as_os_str().is_empty() {
        return None;
    }
    if let Some(data) = data {
        let data = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
        if root_of(&data).as_os_str().eq_ignore_ascii_case(root.as_os_str()) {
            return Some(data.join(BIN_IN_DATA));
        }
    }
    Some(root.join(BIN_ON_DISK))
}

#[cfg(not(any(unix, windows)))]
fn disk_bin(_file: &Path, _data: Option<&Path>) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn setup(name: &str) -> (Library, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tp-bin-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("media")).unwrap();
        // Without Windows' `\\?\` prefix, like the paths the library stores.
        let dir = PathBuf::from(display_path(&std::fs::canonicalize(&dir).unwrap()));
        (Library::open(&dir.join("t.db")).unwrap(), dir)
    }

    #[test]
    fn a_library_video_comes_back_with_its_row() {
        let (lib, dir) = setup("library");
        let media = dir.join("media");
        let file = media.join("clip.mp4");
        std::fs::write(&file, b"video").unwrap();
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &file, 5, 1).unwrap();
        let id = lib.videos()[0].id;
        lib.add_tag(id, "keep");

        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        assert!(!file.exists());
        assert!(Path::new(&entry.stored).exists());
        assert!(lib.videos().is_empty(), "a video in the bin is hidden");
        assert_eq!(lib.bin_entries().unwrap(), std::slice::from_ref(&entry));
        assert_eq!(entry.original, display_path(&file));
        // A scan of a folder that holds the bin leaves it there.
        assert!(!lib.upsert_file(folder, Path::new(&entry.stored), 5, 1).unwrap());
        assert!(lib.videos().is_empty(), "a scan doesn't bring it back");

        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
        assert_eq!(std::fs::read(&file).unwrap(), b"video");
        let back = lib.videos();
        assert_eq!((back.len(), back[0].id), (1, id));
        assert_eq!(back[0].tags, ["keep"]);
        assert_eq!(lib.bin_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_taken_meanwhile_is_kept_and_the_restored_file_renamed() {
        let (lib, dir) = setup("clash");
        let file = dir.join("media").join("a.mp4");
        std::fs::write(&file, b"old").unwrap();
        let entry = lib.move_to_bin(&file, 12.0).unwrap();
        assert_eq!(entry.duration, 12.0);
        std::fs::write(&file, b"new").unwrap();
        let restored = lib.restore_from_bin(entry.id).unwrap();
        assert_eq!(restored, dir.join("media").join("a (2).mp4"));
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read(&restored).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_folder_is_made_again_on_restore() {
        let (lib, dir) = setup("folder");
        let sub = dir.join("media").join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("b.mp4");
        std::fs::write(&file, b"b").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::remove_dir(&sub).unwrap();
        assert!(!lib.bin_entries().unwrap()[0].folder_exists());
        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
        assert!(file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn purging_deletes_the_file_and_the_library_row() {
        let (lib, dir) = setup("purge");
        let media = dir.join("media");
        let file = media.join("c.mp4");
        std::fs::write(&file, b"c").unwrap();
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &file, 1, 1).unwrap();
        let video = lib.videos()[0].id;
        lib.add_tag(video, "gone");
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        assert_eq!(lib.purge_from_bin(&[entry.id]), (1, 0));
        assert_eq!(lib.purge_from_bin(&[entry.id]), (0, 0), "already gone");
        assert!(!Path::new(&entry.stored).exists());
        assert_eq!(lib.bin_count(), 0);
        let rows: i64 = lib.db.query_row("SELECT COUNT(*) FROM videos", [], |r| r.get(0)).unwrap();
        let tags: i64 = lib.db.query_row("SELECT COUNT(*) FROM video_tags", [], |r| r.get(0)).unwrap();
        assert_eq!((rows, tags), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_entries_older_than_the_limit_expire() {
        let (lib, dir) = setup("expire");
        let media = dir.join("media");
        for name in ["old.mp4", "new.mp4"] {
            std::fs::write(media.join(name), name).unwrap();
        }
        let old = lib.move_to_bin(&media.join("old.mp4"), 0.0).unwrap();
        lib.move_to_bin(&media.join("new.mp4"), 0.0).unwrap();
        lib.db.execute("UPDATE trash SET deleted_at = deleted_at - 31 * 86400 WHERE id = ?1", [old.id]).unwrap();
        assert_eq!(lib.purge_expired(0), 0);
        assert_eq!(lib.bin_count(), 2, "0 days keeps everything");
        lib.purge_expired(30);
        let left = lib.bin_entries().unwrap();
        assert_eq!((left.len(), left[0].name().as_str()), (1, "new.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_never_walk_into_a_bin_folder() {
        assert!(BIN_ON_DISK.starts_with('.'));
    }
    #[test]
    fn legacy_ids_are_preserved_and_never_reused_across_windows() {
        let (lib, dir) = setup("legacy-ids");
        lib.db.execute_batch("DROP TABLE trash").unwrap();
        lib.db.execute_batch(&SCHEMA.replace(" AUTOINCREMENT", "")).unwrap();
        let a = dir.join("media/a.mp4");
        let b = dir.join("media/b.mp4");
        std::fs::write(&a, b"first").unwrap();
        std::fs::write(&b, b"second").unwrap();
        let old = lib.move_to_bin(&a, 0.0).unwrap();
        let other = Library::open(&dir.join("t.db")).unwrap();
        assert_eq!(other.bin_entries().unwrap(), std::slice::from_ref(&old));
        other.restore_from_bin(old.id).unwrap();
        let new = other.move_to_bin(&b, 0.0).unwrap();
        assert_ne!(old.id, new.id);
        assert_eq!(lib.purge_from_bin(&[old.id]), (0, 0));
        assert_eq!(std::fs::read(new.stored).unwrap(), b"second");
    }

    #[test]
    fn clearing_the_library_cannot_reassign_a_binned_row() {
        let (lib, dir) = setup("clear-identity");
        let media = dir.join("media");
        let add = |name: &str| {
            let id = lib.add_folder(media.to_str().unwrap()).unwrap();
            let file = media.join(name);
            std::fs::write(&file, b"video").unwrap();
            lib.upsert_file(id, &file, 5, 1).unwrap();
            lib.add_tag(lib.videos()[0].id, name);
            lib.move_to_bin(&file, 0.0).unwrap()
        };
        let old = add("a.mp4");
        assert!(lib.clear());
        let new = add("b.mp4");
        lib.restore_from_bin(old.id).unwrap();
        assert!(lib.videos().is_empty());
        lib.restore_from_bin(new.id).unwrap();
        assert_eq!(lib.videos()[0].tags, ["b.mp4"]);
    }

    #[test]
    fn a_conflicting_restore_preserves_the_original_history_only() {
        let (lib, dir) = setup("collision-history");
        let store = crate::history::Store::open(&dir.join("t.db")).unwrap();
        let path = dir.join("media/a.mp4");
        std::fs::write(&path, b"old").unwrap();
        let path_str = path.to_str().unwrap();
        let old = crate::history::file_key(path_str).unwrap();
        store.save_position(&old, path_str, "a", 60.0, 600.0);
        store.add_bookmark(&old, path_str, 30.0, "point");
        store.record_play(&old, path_str, 100);
        store.set_value(&format!("vr:{old}"), "180");
        let entry = lib.move_to_bin(&path, 0.0).unwrap();
        std::fs::write(&path, b"new").unwrap();
        let restored = lib.restore_from_bin(entry.id).unwrap();
        let new = crate::history::file_key(restored.to_str().unwrap()).unwrap();
        assert!(store.position(&old).is_none());
        assert_eq!(store.position(&new).unwrap().position, 60.0);
        assert_eq!(store.bookmarks(&new).len(), 1);
        assert_eq!(store.play_count(&new), 1);
        assert_eq!(store.get_value(&format!("vr:{new}")).as_deref(), Some("180"));
    }

    #[test]
    fn failed_writes_leave_the_file_in_its_previous_location() {
        let (lib, dir) = setup("rollback");
        let path = dir.join("media/a.mp4");
        std::fs::write(&path, b"original").unwrap();
        lib.db.execute_batch("CREATE TRIGGER fail_bin BEFORE INSERT ON trash BEGIN SELECT RAISE(ABORT, 'failed'); END").unwrap();
        assert!(lib.move_to_bin(&path, 0.0).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        lib.db.execute_batch("DROP TRIGGER fail_bin").unwrap();
        let entry = lib.move_to_bin(&path, 0.0).unwrap();
        lib.db.execute_batch("CREATE TRIGGER fail_restore BEFORE DELETE ON trash BEGIN SELECT RAISE(ABORT, 'failed'); END").unwrap();
        assert!(lib.restore_from_bin(entry.id).is_err());
        assert_eq!(std::fs::read(&entry.stored).unwrap(), b"original");
        assert!(!path.exists());
        assert_eq!(lib.bin_count(), 1);
        lib.db.execute_batch("DROP TRIGGER fail_restore").unwrap();
        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), path);
    }

    #[cfg(unix)]
    #[test]
    fn recycling_a_symlink_leaves_its_target_in_place() {
        let (lib, dir) = setup("symlink");
        let file = dir.join("media/real.mp4");
        let link = dir.join("media/link.mp4");
        std::fs::write(&file, b"real").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(lib.move_to_bin(&link, 0.0).is_err());
        assert_eq!(std::fs::read(link).unwrap(), b"real");
        assert_eq!(lib.bin_count(), 0);
    }

    #[test]
    fn a_retry_cannot_move_a_replacement_with_the_same_size() {
        let (lib, dir) = setup("replaced");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let source = bin_source(&file).unwrap();
        std::fs::rename(&file, dir.join("elsewhere.mp4")).unwrap();
        std::fs::write(&file, b"fake").unwrap();
        assert!(lib.move_checked(&file, 0.0, &source).is_err());
        assert_eq!(std::fs::read(file).unwrap(), b"fake");
        assert_eq!(lib.bin_count(), 0);
    }

    #[test]
    fn a_failed_purge_statement_keeps_the_file_restorable() {
        let (lib, dir) = setup("purge-failed");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute_batch("CREATE TRIGGER fail_purge BEFORE DELETE ON trash BEGIN SELECT RAISE(ABORT, 'failed'); END").unwrap();
        assert_eq!(lib.purge_from_bin(&[entry.id]), (0, 1));
        lib.recover_purges();
        assert_eq!(std::fs::read(&entry.stored).unwrap(), b"real");
        lib.db.execute_batch("DROP TRIGGER fail_purge").unwrap();
        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
        assert_eq!(std::fs::read(file).unwrap(), b"real");
    }

    #[test]
    fn recovery_finishes_only_the_purges_that_already_unlinked() {
        let (lib, dir) = setup("purge-restart");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"first").unwrap();
        let first = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::write(&file, b"second").unwrap();
        let second = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute("INSERT INTO pending_purge SELECT id FROM trash", []).unwrap();
        lib.stage_purge(first.id).unwrap();
        std::fs::remove_file(Library::purge_stage(&first)).unwrap();
        lib.db.execute("INSERT INTO deleted_purge VALUES (?1)", [first.id]).unwrap();
        drop(lib);
        let lib = Library::open(&dir.join("t.db")).unwrap();
        lib.recover_purges();
        assert_eq!(lib.bin_entries().unwrap(), std::slice::from_ref(&second));
        assert_eq!(std::fs::read(second.stored).unwrap(), b"second");
    }

    #[test]
    fn a_consumed_bin_id_never_returns_the_replacement_file() {
        let (lib, dir) = setup("consumed");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::write(&file, b"fake").unwrap();
        let other = Library::open(&dir.join("t.db")).unwrap();
        let restored = other.restore_from_bin(entry.id).unwrap();
        assert_eq!(std::fs::read(restored).unwrap(), b"real");
        assert_eq!(lib.restore_from_bin(entry.id).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(std::fs::read(file).unwrap(), b"fake");
    }

    #[test]
    fn failed_commit_after_unlink_is_reconciled_on_restart() {
        let (lib, dir) = setup("commit-failed");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        // A deferred constraint fails at COMMIT, after every statement succeeded.
        lib.db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE blocker (id INTEGER REFERENCES trash(id) DEFERRABLE INITIALLY DEFERRED);
            INSERT INTO blocker SELECT id FROM trash;").unwrap();
        assert_eq!(lib.purge_one(entry.id).unwrap(), PurgeOutcome::CleanupPending);
        assert!(!Path::new(&entry.stored).exists());
        assert_eq!(lib.bin_count(), 1);
        lib.db.execute_batch("DROP TABLE blocker").unwrap();
        drop(lib);
        let lib = Library::open(&dir.join("t.db")).unwrap();
        lib.recover_purges();
        assert_eq!(lib.bin_count(), 0);
    }

    #[test]
    fn replacing_the_stored_file_blocks_restore_purge_and_expiry() {
        let (lib, dir) = setup("bin-replaced");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::rename(&e.stored, dir.join("elsewhere")).unwrap();
        std::fs::write(&e.stored, b"fake").unwrap();
        lib.db.execute("UPDATE trash SET deleted_at=0", []).unwrap();
        drop(lib);
        let lib = Library::open(&dir.join("t.db")).unwrap();
        assert_eq!(lib.purge_expired(1), 0);
        assert_eq!(lib.purge_from_bin(&[e.id]), (0, 1));
        assert!(lib.restore_from_bin(e.id).is_err());
        assert_eq!(std::fs::read(&e.stored).unwrap(), b"fake");
        assert_eq!(lib.bin_count(), 1);
    }

    #[test]
    fn legacy_entries_require_manual_cleanup() {
        let (lib, dir) = setup("legacy-identity");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute_batch("DELETE FROM trash_identity; UPDATE trash SET deleted_at=0").unwrap();
        assert_eq!(lib.purge_expired(1), 0);
        assert_eq!(lib.restore_from_bin(e.id).unwrap(), file);
    }

    #[test]
    fn interrupted_staging_recovers_without_unlinking() {
        let (lib, dir) = setup("stage-recovery");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute("INSERT INTO pending_purge VALUES (?1)", [e.id]).unwrap();
        std::fs::rename(&e.stored, Library::purge_stage(&e)).unwrap();
        lib.recover_purges();
        assert_eq!(std::fs::read(e.stored).unwrap(), b"real");
        assert_eq!(lib.bin_count(), 1);
    }

    #[test]
    fn stale_catalog_path_preserves_both_video_records() {
        let (lib, dir) = setup("stale-restore");
        let media = dir.join("media");
        let file = media.join("a.mp4");
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        std::fs::write(&file, b"real").unwrap();
        lib.upsert_file(folder, &file, 4, 1).unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::write(&file, b"second").unwrap();
        lib.upsert_file(folder, &file, 6, 2).unwrap();
        std::fs::remove_file(&file).unwrap();
        let restored = lib.restore_from_bin(e.id).unwrap();
        assert_ne!(restored, file);
        assert_eq!(std::fs::read(restored).unwrap(), b"real");
        assert_eq!(lib.videos().len(), 2);
    }

    #[test]
    fn failed_identity_check_cannot_authorize_cleanup_on_restart() {
        let (lib, dir) = setup("failed-intent");
        let file = dir.join("media/test.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::rename(&entry.stored, dir.join("real")).unwrap();
        std::fs::write(&entry.stored, b"fake").unwrap();
        assert!(lib.purge_one(entry.id).is_err());
        std::fs::remove_file(&entry.stored).unwrap();
        // Also exercise an ambiguous intent left behind by v0.1.62.
        lib.db.execute("INSERT INTO pending_purge VALUES (?1)", [entry.id]).unwrap();
        let other = Library::open(&dir.join("t.db")).unwrap();
        other.recover_purges();
        assert_eq!(other.bin_count(), 1);
    }

    #[test]
    fn legacy_replacement_survives_manual_purge() {
        let (lib, dir) = setup("legacy-purge");
        let file = dir.join("media/test.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute("DELETE FROM trash_identity", []).unwrap();
        std::fs::rename(&entry.stored, dir.join("real")).unwrap();
        std::fs::write(&entry.stored, b"fake").unwrap();
        assert_eq!(lib.purge_from_bin(&[entry.id]), (0, 1));
        assert_eq!(std::fs::read(entry.stored).unwrap(), b"fake");
    }

    #[test]
    fn timestamp_change_allows_restore_but_blocks_deletion() {
        let (lib, dir) = setup("touch");
        let file = dir.join("media/test.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        std::fs::File::options().write(true).open(&entry.stored).unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1700000000)).unwrap();
        assert!(lib.purge_one(entry.id).is_err());
        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
        assert_eq!(std::fs::read(file).unwrap(), b"real");
    }

    #[test]
    fn unconfirmed_disappearance_preserves_staged_metadata() {
        let (lib, dir) = setup("lost-stage");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        lib.stage_purge(e.id).unwrap();
        std::fs::rename(Library::purge_stage(&e), dir.join("elsewhere")).unwrap();
        lib.recover_purges();
        assert_eq!(lib.bin_entries().unwrap(), [e]);
    }

    #[test]
    fn another_window_cannot_take_over_active_purge() {
        let (lib, dir) = setup("active-stage");
        let other = Library::open(&dir.join("t.db")).unwrap();
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        let guard = lib.purge_lock().unwrap();
        lib.stage_purge(e.id).unwrap();
        assert!(other.purge_one(e.id).is_err());
        other.recover_purges();
        assert!(Library::purge_stage(&e).exists());
        drop(guard);
        other.recover_purges();
        assert_eq!(std::fs::read(e.stored).unwrap(), b"real");
    }

    #[test]
    fn interrupted_renames_follow_committed_catalog_state() {
        let (lib, dir) = setup("rename-recovery");
        let file = dir.join("media/a.mp4");
        let staged = dir.join("target");
        std::fs::write(&file, b"real").unwrap();
        let log = RenameLog::open(&lib).unwrap();
        let identity = crate::file_identity::file(&file).unwrap();
        log.prepare(&staged, &file, &identity, false).unwrap();
        std::fs::rename(&file, &staged).unwrap();
        lib.recover_bin().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"real");
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        log.prepare(Path::new(&e.stored), &file, &identity, true).unwrap();
        std::fs::rename(&e.stored, &file).unwrap();
        lib.recover_bin().unwrap();
        assert_eq!(std::fs::read(&e.stored).unwrap(), b"real");
        assert!(!file.exists());
    }

    #[test]
    fn folder_move_uses_snapshot_size_not_stale_index() {
        let (lib, dir) = setup("move-size");
        let media = dir.join("media");
        let file = media.join("a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &file, 4, 1).unwrap();
        let src = crate::library::MoveSource::from(&lib.videos()[0]);
        std::fs::write(&file, b"longer").unwrap();
        let snapshot = crate::file_identity::Snapshot::capture(&media, &false.into()).unwrap();
        let dest = dir.join("new");
        std::fs::rename(media, &dest).unwrap();
        let to = dest.join("a.mp4");
        let size = snapshot.size(Path::new("a.mp4")).unwrap();
        let canonical = std::fs::canonicalize(&to).unwrap();
        assert_eq!(src.moved_with_folder(&to, &canonical, size, folder).target_key, src.moved(&to, folder).target_key);
    }

    #[test]
    fn interrupted_restore_survives_expiry_and_scan_without_a_duplicate() {
        let (lib, dir) = setup("expired-restore");
        let media = dir.join("media");
        let file = media.join("a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &file, 4, 1).unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute("UPDATE trash SET deleted_at=0", []).unwrap();
        let stored = Path::new(&entry.stored);
        RenameLog::open(&lib).unwrap().prepare(stored, &file, &crate::file_identity::file(stored).unwrap(), true).unwrap();
        std::fs::rename(stored, &file).unwrap();
        drop(lib);
        let lib = Library::open(&dir.join("t.db")).unwrap();
        assert!(lib.recover_bin().unwrap());
        assert!(!file.exists());
        crate::scanner::walk_after_recovery(&lib);
        assert_eq!(lib.purge_expired(7), 0);
        assert_eq!(std::fs::read(stored).unwrap(), b"real");
        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
        assert_eq!(lib.videos().len(), 1);
    }

    #[test]
    fn manual_restore_reconciles_after_lock_contention() {
        let (lib, dir) = setup("busy-startup");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        lib.stage_purge(e.id).unwrap();
        let other = Library::open(&dir.join("t.db")).unwrap();
        let held = other.purge_lock().unwrap();
        assert_eq!(lib.recover_bin().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(held);
        assert_eq!(lib.restore_from_bin(e.id).unwrap(), file);
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_never_removes_a_preexisting_directory() {
        let (lib, dir) = setup("foreign-dir");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let e = lib.move_to_bin(&file, 0.0).unwrap();
        let private = Library::purge_stage(&e).with_extension("private");
        std::fs::create_dir(&private).unwrap();
        assert!(lib.purge_one(e.id).is_err());
        assert!(private.is_dir());
        assert_eq!(std::fs::read(&e.stored).unwrap(), b"real");
        assert_eq!(lib.purge_one(e.id).unwrap(), PurgeOutcome::Deleted);
        assert!(private.is_dir());
    }

    #[test]
    fn legacy_log_is_migrated_without_replacing_unresolved_operations() {
        let (lib, dir) = setup("old-log");
        let path = dir.join("t.bin-renames.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE renames(stored TEXT PRIMARY KEY, original TEXT, identity TEXT, restoring INTEGER);
            INSERT INTO renames VALUES ('stored','original','identity',1)").unwrap();
        let log = RenameLog::open(&lib).unwrap();
        assert!(log.prepare(Path::new("stored"), Path::new("different"), "new", true).is_err());
        assert!(lib.pending_bin_paths().unwrap().contains("original"));
    }

    #[test]
    fn pending_rename_excludes_an_expired_entry_even_before_recovery() {
        let (lib, dir) = setup("pending-expiry");
        let file = dir.join("media/a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        lib.db.execute("UPDATE trash SET deleted_at=0", []).unwrap();
        let stored = Path::new(&entry.stored);
        RenameLog::open(&lib).unwrap().prepare(stored, &file, &crate::file_identity::file(stored).unwrap(), true).unwrap();
        assert_eq!(lib.purge_expired(7), 0);
        assert!(stored.exists());
    }

    #[test]
    fn deferred_restore_is_excluded_from_scan_and_retried_when_disk_returns() {
        let (lib, dir) = setup("deferred-scan");
        let media = dir.join("media");
        let file = media.join("a.mp4");
        std::fs::write(&file, b"real").unwrap();
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &file, 4, 1).unwrap();
        let entry = lib.move_to_bin(&file, 0.0).unwrap();
        let stored = Path::new(&entry.stored);
        RenameLog::open(&lib).unwrap().prepare(stored, &file, &crate::file_identity::file(stored).unwrap(), true).unwrap();
        std::fs::rename(stored, &file).unwrap();
        std::fs::write(stored, b"other").unwrap();
        assert!(!lib.recover_bin().unwrap());
        crate::scanner::walk_after_recovery(&lib);
        assert!(lib.videos().is_empty());
        assert_eq!(std::fs::read(stored).unwrap(), b"other");
        std::fs::remove_file(stored).unwrap();
        assert!(lib.recover_bin().unwrap());
        assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
    }
}

#[cfg(test)]
mod recovery_tests;

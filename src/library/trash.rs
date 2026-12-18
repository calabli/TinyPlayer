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
use std::time::Duration;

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
    db.execute_batch("CREATE TABLE IF NOT EXISTS pending_purge (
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
}

impl Entry {
    pub fn name(&self) -> String {
        Path::new(&self.original).file_name().map_or_else(|| self.original.clone(), |n| n.to_string_lossy().into_owned())
    }

    pub fn folder(&self) -> String {
        Path::new(&self.original).parent().map(display_path).unwrap_or_default()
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

fn verify_source(path: &Path, expected: &same_file::Handle) -> io::Result<()> {
    if &bin_source(path)? != expected {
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
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let meta = expected.as_file().metadata()?;
        let absolute = std::path::absolute(path)?;
        let parent = absolute.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let canon = std::fs::canonicalize(parent)?.join(absolute.file_name().ok_or(io::ErrorKind::InvalidInput)?);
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
            if let Err(err) = crate::file_move::rename_exclusive(&canon, &stored) {
                first_err.get_or_insert(err);
                continue;
            }
            // A replacement between the check and rename must be put back too.
            let result = verify_source(&stored, expected).and_then(|()| {
                self.record_in_bin(&original, &stored, meta.len() as i64, duration, &format!("{}|{}", canon.display(), meta.len()))
                    .and_then(|entry| tx.commit().map(|_| entry)).map_err(to_io)
            });
            return match result {
                Ok(entry) => Ok(entry),
                Err(err) => {
                    // Without a record nobody could find it again.
                    // A file created at the old path during the operation must survive.
                    let parent = canon.parent().ok_or(io::ErrorKind::InvalidInput)?;
                    let back = crate::file_move::rename_into(&stored, parent, OsStr::new(&name))?;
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
        let video: Option<(i64, f64, Option<String>)> = tx.query_row(
            "SELECT id, duration, thumb FROM videos WHERE path = ?1 AND missing = 0",
            [original],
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
        Ok(Entry { id, original: original.to_owned(), stored, size, duration, thumb, deleted_at })
    }

    /// Everything in the bin, most recently deleted first.
    pub fn bin_entries(&self) -> Vec<Entry> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT id, original, stored, size, duration, thumb, deleted_at FROM trash ORDER BY deleted_at DESC, id DESC",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok(Entry {
            id: r.get(0)?, original: r.get(1)?, stored: r.get(2)?, size: r.get(3)?,
            duration: r.get(4)?, thumb: r.get(5)?, deleted_at: r.get(6)?,
        }))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    #[cfg(test)]
    fn bin_count(&self) -> i64 {
        self.db.query_row("SELECT COUNT(*) FROM trash", [], |r| r.get(0)).unwrap_or(0)
    }

    fn bin_entry(&self, id: i64) -> rusqlite::Result<Option<(Entry, Option<i64>)>> {
        self.db.query_row(
            "SELECT id, original, stored, size, duration, thumb, deleted_at, video_id FROM trash WHERE id = ?1",
            [id],
            |r| Ok((Entry {
                id: r.get(0)?, original: r.get(1)?, stored: r.get(2)?, size: r.get(3)?,
                duration: r.get(4)?, thumb: r.get(5)?, deleted_at: r.get(6)?,
            }, r.get(7)?)),
        ).optional()
    }

    /// Puts a video back where it was, making its folder again if needed. A
    /// file that took its name meanwhile keeps it; this one becomes
    /// "name (2)". Returns where it went.
    pub fn restore_from_bin(&self, id: i64) -> io::Result<PathBuf> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let (entry, video_id) = self.bin_entry(id).map_err(to_io)?.ok_or(io::ErrorKind::NotFound)?;
        let original = Path::new(&entry.original);
        let dir = original.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = original.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let stored = Path::new(&entry.stored);
        let restored = crate::file_move::rename_into(stored, dir, name)?;
        let result = self.record_restore(&entry, video_id, &restored).and_then(|()| tx.commit());
        if let Err(err) = result {
            crate::file_move::rename_exclusive(&restored, stored)?;
            return Err(to_io(err));
        }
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
                if let Some(stale) = tx.query_row(
                    "SELECT id FROM videos WHERE path = ?1 AND id != ?2 AND missing = 1",
                    params![path, video], |r| r.get::<_, i64>(0),
                ).optional()? {
                    tx.execute("DELETE FROM video_tags WHERE video_id = ?1", [stale])?;
                    tx.execute("DELETE FROM collection_items WHERE video_id = ?1", [stale])?;
                    tx.execute("DELETE FROM videos WHERE id = ?1", [stale])?;
                }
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
        tx.execute("DELETE FROM pending_purge WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM trash WHERE id = ?1 AND stored = ?2", params![entry.id, entry.stored])?;
        Ok(())
    }

    /// Deletes these videos for good, with their library rows. Returns how
    /// many were deleted and how many couldn't be, such as on a disk that's
    /// unplugged. Ones no longer in the bin count as neither.
    pub fn purge_from_bin(&self, ids: &[i64]) -> (usize, usize) {
        let mut deleted = 0;
        let mut failed = 0;
        for &id in ids {
            // Persist intent before unlinking. Recovery only reconciles missing
            // files, never retries a destructive operation on a reused path.
            match self.db.execute("INSERT OR REPLACE INTO pending_purge SELECT id FROM trash WHERE id = ?1", [id]) {
                Ok(0) => continue,
                Err(_) => { failed += 1; continue; }
                _ => {}
            }
            let entry = match self.finish_purge(id, true) {
                Ok(Some(entry)) => entry,
                Ok(None) => continue,
                Err(err) => {
                    eprintln!("Couldn't purge recycle bin item {id}: {err}");
                    failed += 1;
                    continue;
                }
            };
            deleted += 1;
            if let Some(thumb) = entry.thumb.as_deref()
                && self.thumb_unused(thumb) {
                    let _ = std::fs::remove_file(thumb);
                }
        }
        (deleted, failed)
    }

    fn finish_purge(&self, id: i64, unlink: bool) -> io::Result<Option<Entry>> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let Some((entry, video_id)) = self.bin_entry(id).map_err(to_io)? else { return Ok(None) };
        let stored = Path::new(&entry.stored);
        if !unlink {
            match std::fs::symlink_metadata(stored) {
                Err(e) if e.kind() == io::ErrorKind::NotFound && stored.parent().is_some_and(Path::is_dir) => {}
                Err(e) => return Err(e),
                Ok(_) => return Ok(None),
            }
        }
        // Run all fallible SQL first. An unlink error rolls these changes back.
        self.forget_purged(&entry, video_id).map_err(to_io)?;
        if unlink {
            match std::fs::remove_file(stored) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound && stored.parent().is_some_and(Path::is_dir) => {}
                Err(e) => return Err(e),
            }
        }
        if let Err(err) = tx.commit() {
            // The physical deletion succeeded. The durable marker survives rollback.
            eprintln!("Purge {id} needs database cleanup: {err}");
        }
        Ok(Some(entry))
    }

    fn recover_purges(&self) {
        let ids: Vec<i64> = self.db.prepare("SELECT id FROM pending_purge")
            .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_default();
        for id in ids {
            if let Err(err) = self.finish_purge(id, false) {
                eprintln!("Couldn't reconcile purge {id}: {err}");
            }
        }
    }

    fn forget_purged(&self, entry: &Entry, video_id: Option<i64>) -> rusqlite::Result<()> {
        let tx = &self.db;
        tx.execute("DELETE FROM pending_purge WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM trash WHERE id = ?1 AND stored = ?2", params![entry.id, entry.stored])?;
        if let Some(video) = video_id {
            let removed = tx.execute("DELETE FROM videos WHERE id = ?1 AND missing = ?2 AND path = ?3",
                params![video, IN_BIN, entry.stored])?;
            if removed > 0 {
                tx.execute("DELETE FROM video_tags WHERE video_id = ?1", [video])?;
                tx.execute("DELETE FROM collection_items WHERE video_id = ?1", [video])?;
            }
        }
        let key = format!("bin:{}", entry.stored);
        for table in ["history", "bookmarks"] {
            tx.execute(&format!("DELETE FROM {table} WHERE key = ?1"), [&key])?;
        }
        tx.execute("DELETE FROM settings WHERE k = ?1", [format!("vr:{key}")])?;
        Ok(())
    }

    /// Empties what has been in the bin longer than `days` (0 keeps it all).
    pub fn purge_expired(&self, days: u32) -> usize {
        if days == 0 {
            return 0;
        }
        let cutoff = now_secs() - i64::from(days) * 86_400;
        let ids: Vec<i64> = self.db.prepare("SELECT id FROM trash WHERE deleted_at < ?1")
            .and_then(|mut q| q.query_map([cutoff], |r| r.get(0))?.collect())
            .unwrap_or_default();
        self.purge_from_bin(&ids).0
    }
}

/// Empties expired videos in the background, on a connection of its own.
pub fn purge_expired_in_background(days: u32) {
    let _ = std::thread::Builder::new().name("recycle-bin".into()).spawn(move || {
        // Startup has enough to do first.
        std::thread::sleep(Duration::from_secs(5));
        if let Ok(lib) = Library::open(&Library::db_path()) {
            lib.recover_purges();
            lib.purge_expired(days);
        }
    });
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

    fn setup(name: &str) -> (Library, PathBuf) {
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
        assert_eq!(lib.bin_entries(), std::slice::from_ref(&entry));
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
        assert!(!lib.bin_entries()[0].folder_exists());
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
        let left = lib.bin_entries();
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
        assert_eq!(other.bin_entries(), std::slice::from_ref(&old));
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
        std::fs::remove_file(first.stored).unwrap();
        drop(lib);
        let lib = Library::open(&dir.join("t.db")).unwrap();
        lib.recover_purges();
        assert_eq!(lib.bin_entries(), std::slice::from_ref(&second));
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
        assert_eq!(lib.purge_from_bin(&[entry.id]), (1, 0));
        assert!(!Path::new(&entry.stored).exists());
        assert_eq!(lib.bin_count(), 1);
        lib.db.execute_batch("DROP TABLE blocker").unwrap();
        drop(lib);
        let lib = Library::open(&dir.join("t.db")).unwrap();
        lib.recover_purges();
        assert_eq!(lib.bin_count(), 0);
    }

}

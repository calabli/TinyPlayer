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
    id         INTEGER PRIMARY KEY,
    video_id   INTEGER,
    original   TEXT NOT NULL,
    stored     TEXT NOT NULL UNIQUE,
    size       INTEGER NOT NULL,
    duration   REAL NOT NULL DEFAULT 0,
    thumb      TEXT,
    deleted_at INTEGER NOT NULL
)";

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

impl Library {
    /// Moves `path` into the recycle bin. `duration` is used when the file
    /// isn't in the library, which would otherwise know it.
    pub fn move_to_bin(&self, path: &Path, duration: f64) -> io::Result<Entry> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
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
            if let Err(err) = crate::file_move::rename_exclusive(&canon, &stored) {
                first_err.get_or_insert(err);
                continue;
            }
            return match self.record_in_bin(&original, &stored, meta.len() as i64, duration) {
                Ok(entry) => Ok(entry),
                Err(err) => {
                    // Without a record nobody could find it again.
                    let _ = std::fs::rename(&stored, &canon);
                    Err(to_io(err))
                }
            };
        }
        Err(first_err.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
    }

    fn record_in_bin(&self, original: &str, stored: &Path, size: i64, duration: f64) -> rusqlite::Result<Entry> {
        let stored = display_path(stored);
        let tx = self.write_transaction(BUSY_TIMEOUT)?;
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
        if let Some(video) = video_id {
            tx.execute("UPDATE videos SET path = ?2, missing = ?3 WHERE id = ?1", params![video, stored, IN_BIN])?;
        }
        tx.commit()?;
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

    fn bin_entry(&self, id: i64) -> Option<(Entry, Option<i64>)> {
        self.db.query_row(
            "SELECT id, original, stored, size, duration, thumb, deleted_at, video_id FROM trash WHERE id = ?1",
            [id],
            |r| Ok((Entry {
                id: r.get(0)?, original: r.get(1)?, stored: r.get(2)?, size: r.get(3)?,
                duration: r.get(4)?, thumb: r.get(5)?, deleted_at: r.get(6)?,
            }, r.get(7)?)),
        ).optional().ok().flatten()
    }

    /// Puts a video back where it was, making its folder again if needed. A
    /// file that took its name meanwhile keeps it; this one becomes
    /// "name (2)". Returns where it went.
    pub fn restore_from_bin(&self, id: i64) -> io::Result<PathBuf> {
        let (entry, video_id) = self.bin_entry(id).ok_or(io::ErrorKind::NotFound)?;
        let original = Path::new(&entry.original);
        let dir = original.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = original.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let restored = crate::file_move::rename_into(Path::new(&entry.stored), dir, name)?;
        // The file is back either way; a failed write here only means a
        // later scan finds it as a new video.
        if let Err(err) = self.record_restore(id, video_id, &restored) {
            eprintln!("Couldn't record a restored video: {err}");
            let _ = self.db.execute("DELETE FROM trash WHERE id = ?1", [id]);
        }
        Ok(restored)
    }

    fn record_restore(&self, id: i64, video_id: Option<i64>, restored: &Path) -> rusqlite::Result<()> {
        let path = display_path(restored);
        let tx = self.write_transaction(BUSY_TIMEOUT)?;
        if let Some(video) = video_id {
            // A row left by a file that was once at this path.
            tx.execute("DELETE FROM videos WHERE path = ?1 AND id != ?2 AND missing != 0", params![path, video])?;
            let title = restored.file_stem().map_or_else(|| path.clone(), |s| s.to_string_lossy().into_owned());
            let key = crate::history::file_key(&path).unwrap_or_else(|| path.clone());
            tx.execute(
                "UPDATE videos SET path = ?2, title = ?3, key = ?4, missing = 0 WHERE id = ?1 AND missing = ?5",
                params![video, path, title, key, IN_BIN],
            )?;
        }
        tx.execute("DELETE FROM trash WHERE id = ?1", [id])?;
        tx.commit()
    }

    /// Deletes these videos for good, with their library rows. Returns how
    /// many were deleted and how many couldn't be, such as on a disk that's
    /// unplugged. Ones no longer in the bin count as neither.
    pub fn purge_from_bin(&self, ids: &[i64]) -> (usize, usize) {
        let mut deleted = 0;
        let mut failed = 0;
        for &id in ids {
            let Some((entry, video_id)) = self.bin_entry(id) else { continue };
            let stored = Path::new(&entry.stored);
            match std::fs::remove_file(stored) {
                Ok(()) => {}
                // Gone already, from a disk that's here: just forget it.
                Err(err) if err.kind() == io::ErrorKind::NotFound && stored.parent().is_some_and(Path::is_dir) => {}
                Err(err) => {
                    eprintln!("Couldn't delete {}: {err}", entry.stored);
                    failed += 1;
                    continue;
                }
            }
            deleted += 1;
            if let Err(err) = self.forget_purged(id, video_id, entry.thumb.as_deref()) {
                eprintln!("Couldn't forget a deleted video: {err}");
            }
        }
        (deleted, failed)
    }

    fn forget_purged(&self, id: i64, video_id: Option<i64>, thumb: Option<&str>) -> rusqlite::Result<()> {
        let tx = self.write_transaction(BUSY_TIMEOUT)?;
        tx.execute("DELETE FROM trash WHERE id = ?1", [id])?;
        if let Some(video) = video_id {
            let removed = tx.execute("DELETE FROM videos WHERE id = ?1 AND missing = ?2", params![video, IN_BIN])?;
            if removed > 0 {
                tx.execute("DELETE FROM video_tags WHERE video_id = ?1", [video])?;
                tx.execute("DELETE FROM collection_items WHERE video_id = ?1", [video])?;
            }
        }
        tx.commit()?;
        if let Some(thumb) = thumb
            && self.thumb_unused(thumb) {
                let _ = std::fs::remove_file(thumb);
            }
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
    if days == 0 {
        return;
    }
    let _ = std::thread::Builder::new().name("recycle-bin".into()).spawn(move || {
        // Startup has enough to do first.
        std::thread::sleep(Duration::from_secs(5));
        if let Ok(lib) = Library::open(&Library::db_path()) {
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
}

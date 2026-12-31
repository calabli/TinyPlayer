//! Media library: watched folders, the videos found in them, and tags.
//! Shares the SQLite file with `history.rs` (separate connection, WAL mode).
//!
//! Search uses `LIKE` rather than FTS5: SQLite's FTS tokenizers don't split
//! Chinese text, so a two-character word wouldn't match inside a longer title. Filtering a few thousand
//! rows in memory is well under a frame anyway.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::history::now_secs;

pub(crate) mod move_journal;
pub(crate) mod trash;

#[derive(Clone, Debug)]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub count: i64,
    /// Videos that couldn't be found, such as on an unplugged disk.
    pub missing: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProbeJob {
    pub id: i64,
    pub path: String,
    pub size: i64,
    pub mtime: i64,
}

#[derive(Clone, Debug)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub count: i64,
}

#[derive(Clone, Debug)]
pub struct Video {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub folder_id: i64,
    key: String,
    pub duration: f64,
    pub width: i64,
    pub height: i64,
    pub thumb: Option<String>,
    pub added_at: i64,
    /// Saved resume position, if any (from `history`).
    pub position: Option<f64>,
    pub last_played: Option<i64>,
    pub plays: i64,
    pub tags: Vec<String>,
    /// Ids of the collections (favorites lists) this video is in.
    pub collections: Vec<i64>,
    pub size: i64,
    pub mtime: i64,
    /// Where it was playing when favorited from the player; playing it from
    /// the favorites starts there.
    pub favorite_at: Option<f64>,
    /// Taken out of the library by the viewer; it can be put back.
    pub hidden: bool,
}

impl Video {
    pub fn progress(&self) -> Option<f32> {
        match self.position {
            Some(p) if self.duration > 0.0 => Some((p / self.duration).clamp(0.0, 1.0) as f32),
            _ => None,
        }
    }
}

/// The indexed identity captured before a filesystem operation starts.
#[derive(Clone)]
pub(crate) struct MoveSource {
    pub id: i64,
    pub path: String,
    key: String,
    pub folder_id: i64,
    size: i64,
}

#[derive(Clone)]
pub(crate) struct MoveRecord {
    pub id: i64,
    pub from: String,
    pub source_key: String,
    pub to: String,
    pub target_key: String,
    pub folder_id: i64,
}

impl MoveSource {
    pub fn moved(&self, to: &Path, folder_id: i64) -> MoveRecord {
        let path = display_path(to);
        let key = crate::history::file_key(&path).unwrap_or_else(|| format!("{path}|{}", self.size));
        MoveRecord { id: self.id, from: self.path.clone(), source_key: self.key.clone(), to: path, target_key: key, folder_id }
    }

    /// A completed directory rename preserves each member's size. Avoid
    /// a stat and canonicalization per video while draining exit messages.
    pub fn moved_with_folder(&self, to: &Path, canonical: &Path, size: u64, folder_id: i64) -> MoveRecord {
        MoveRecord {
            id: self.id, from: self.path.clone(), source_key: self.key.clone(),
            to: display_path(to), target_key: format!("{}|{}", canonical.display(), size), folder_id,
        }
    }

    /// Overlay a completed move that has not made it to the database yet.
    pub fn apply(&mut self, moved: &MoveRecord) {
        if self.id == moved.id && self.path == moved.from && self.key == moved.source_key {
            self.path.clone_from(&moved.to);
            self.key.clone_from(&moved.target_key);
            self.folder_id = moved.folder_id;
        }
    }
}

impl From<&Video> for MoveSource {
    fn from(v: &Video) -> Self {
        Self { id: v.id, path: v.path.clone(), key: v.key.clone(), folder_id: v.folder_id, size: v.size }
    }
}

/// A named group of watched folders.
#[derive(Clone, Debug)]
pub struct FolderSet {
    pub id: i64,
    pub name: String,
    pub folders: Vec<i64>,
}

/// How long a write waits for another connection (a scan, another window).
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a move record waits on the UI thread before trying again later.
pub const MOVE_WAIT: Duration = Duration::from_millis(200);

pub struct Library {
    db: Connection,
}

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS folders (
        id       INTEGER PRIMARY KEY,
        path     TEXT NOT NULL UNIQUE,
        added_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS videos (
        id        INTEGER PRIMARY KEY,
        folder_id INTEGER NOT NULL,
        path      TEXT NOT NULL UNIQUE,
        key       TEXT NOT NULL,
        title     TEXT NOT NULL,
        size      INTEGER NOT NULL,
        mtime     INTEGER NOT NULL,
        duration  REAL NOT NULL DEFAULT 0,
        width     INTEGER NOT NULL DEFAULT 0,
        height    INTEGER NOT NULL DEFAULT 0,
        thumb     TEXT,
        probed    INTEGER NOT NULL DEFAULT 0,   -- 0 = pending, 1 = done, 2 = failed
        missing   INTEGER NOT NULL DEFAULT 0,
        added_at  INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS videos_folder ON videos(folder_id);
    CREATE INDEX IF NOT EXISTS videos_key ON videos(key);
    CREATE TABLE IF NOT EXISTS tags (
        id   INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE
    );
    CREATE TABLE IF NOT EXISTS collections (
        id         INTEGER PRIMARY KEY,
        name       TEXT NOT NULL,
        sort_order INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS collection_items (
        collection_id INTEGER NOT NULL,
        video_id      INTEGER NOT NULL,
        added_at      INTEGER NOT NULL,
        PRIMARY KEY (collection_id, video_id)
    );
    -- `videos()` asks for each video's collections; without this every video
    -- scans the whole table (seconds for a big library with many favorites).
    CREATE INDEX IF NOT EXISTS collection_items_video ON collection_items(video_id);
    CREATE TABLE IF NOT EXISTS folder_sets (
        id         INTEGER PRIMARY KEY,
        name       TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS folder_set_items (
        set_id    INTEGER NOT NULL,
        folder_id INTEGER NOT NULL,
        PRIMARY KEY (set_id, folder_id)
    );
    CREATE TABLE IF NOT EXISTS dup_ignored (key TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS video_tags (
        video_id INTEGER NOT NULL,
        tag_id   INTEGER NOT NULL,
        PRIMARY KEY (video_id, tag_id)
    );
";

/// Every video with its progress, plays, tags and collections.
const VIDEOS_SQL: &str = "SELECT v.id, v.path, v.title, v.folder_id, v.duration, v.width, v.height, v.thumb, v.added_at,
                    h.position, h.updated_at,
                    (SELECT COUNT(*) FROM play_events p WHERE p.key = v.key),
                    (SELECT GROUP_CONCAT(t.name, char(31)) FROM video_tags vt JOIN tags t ON t.id = vt.tag_id
                      WHERE vt.video_id = v.id),
                    (SELECT GROUP_CONCAT(ci.collection_id) FROM collection_items ci WHERE ci.video_id = v.id),
                    v.size, v.mtime, v.key,
                    (SELECT MAX(ci.position) FROM collection_items ci WHERE ci.video_id = v.id), v.hidden
             FROM videos v LEFT JOIN history h ON h.key = v.key
             WHERE v.missing = 0 AND v.hidden = ?1 AND v.folder_id IN (SELECT id FROM folders)";

fn file_key_or(path: &str, size: u64) -> String {
    crate::history::file_key(path).unwrap_or_else(|| format!("{path}|{size}"))
}

impl Library {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        // history.rs owns these tables; make sure they exist for the joins below.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS history (key TEXT PRIMARY KEY, path TEXT NOT NULL,
                 title TEXT NOT NULL, position REAL NOT NULL, duration REAL NOT NULL,
                 updated_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS play_events (id INTEGER PRIMARY KEY, key TEXT NOT NULL,
                 path TEXT NOT NULL, started_at INTEGER NOT NULL, watched_secs REAL NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS replays (key TEXT PRIMARY KEY, passes BLOB NOT NULL);",
        )?;
        db.execute_batch(SCHEMA)?;
        trash::initialize(&db)?;
        // Added in 0.1.54: the moment a video was favorited at. Fails, and is
        // ignored, once the column exists.
        let _ = db.execute("ALTER TABLE collection_items ADD COLUMN position REAL", []);
        // Added in 0.1.73, the same way: videos taken out of the library.
        let _ = db.execute("ALTER TABLE videos ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0", []);
        // Before 0.1.21 the first collection was stored under its Chinese
        // name; it's keyed by its English name now, and translated when shown.
        let _ = db.execute("UPDATE collections SET name = 'Favorites' WHERE name = ?1", ["\u{9ED8}\u{8BA4}\u{6536}\u{85CF}"]);
        Ok(Self { db })
    }

    pub fn db_path() -> PathBuf {
        crate::history::data_dir().join("tinyplayer.db")
    }

    pub fn thumbs_dir() -> PathBuf {
        crate::history::data_dir().join("thumbs")
    }

    // ---- Folders ----

    /// Groups writes until [`Self::commit`], which is far faster than
    /// committing each of thousands on its own.
    pub fn begin(&self) -> bool {
        self.db.execute_batch("BEGIN IMMEDIATE").is_ok()
    }

    /// Returns false if the commit failed and the writes were rolled back.
    pub fn commit(&self) -> bool {
        if self.db.execute_batch("COMMIT").is_err() {
            self.rollback();
            return false;
        }
        true
    }

    pub fn rollback(&self) {
        let _ = self.db.execute_batch("ROLLBACK");
    }

    /// Forgets the whole library, in one step. Play history stays.
    /// Returns false if the database stayed busy or failed, with nothing removed.
    pub fn clear(&self) -> bool {
        let clear = || -> rusqlite::Result<()> {
            let tx = self.write_transaction(BUSY_TIMEOUT)?;
            tx.execute("UPDATE trash SET video_id = NULL", [])?;
            for table in ["video_tags", "tags", "collection_items", "collections", "folder_set_items", "folder_sets", "dup_ignored", "videos", "folders"] {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
            }
            tx.commit()
        };
        clear().is_ok()
    }

    /// Drops rows a scan added for a folder that's since been removed.
    pub fn remove_orphans(&self) {
        let _ = self.db.execute_batch(
            "BEGIN IMMEDIATE;
             DELETE FROM videos WHERE folder_id NOT IN (SELECT id FROM folders);
             DELETE FROM collection_items WHERE video_id NOT IN (SELECT id FROM videos);
             DELETE FROM video_tags WHERE video_id NOT IN (SELECT id FROM videos);
             COMMIT;",
        ).inspect_err(|_| { let _ = self.db.execute_batch("ROLLBACK"); });
    }

    /// Adds a watched folder. Returns its id (existing id if already added).
    pub fn add_folder(&self, path: &str) -> Option<i64> {
        let canon = std::fs::canonicalize(path).ok()?;
        let p = display_path(&canon);
        let _ = self.db.execute(
            "INSERT OR IGNORE INTO folders (path, added_at) VALUES (?1, ?2)",
            params![p, now_secs()],
        );
        self.db.query_row("SELECT id FROM folders WHERE path = ?1", [&p], |r| r.get(0)).ok()
    }

    /// The watched folders other than `id`, deepest first.
    fn other_roots(&self, id: i64) -> rusqlite::Result<Vec<(i64, PathBuf)>> {
        let mut stmt = self.db.prepare("SELECT id, path FROM folders WHERE id != ?1")?;
        let mut roots = stmt.query_map([id], |r| Ok((r.get::<_, i64>(0)?, PathBuf::from(r.get::<_, String>(1)?))))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        roots.sort_by_key(|(_, root)| std::cmp::Reverse(root.components().count()));
        Ok(roots)
    }

    /// What removing a folder would take along: how many videos leave the
    /// library, and how many lose tags or favorites. Those another watched
    /// folder holds as well stay.
    pub fn folder_removal(&self, id: i64) -> rusqlite::Result<(usize, usize)> {
        let roots = self.other_roots(id)?;
        let mut stmt = self.db.prepare(
            "SELECT path, missing = 0 AND hidden = 0,
                    EXISTS(SELECT 1 FROM video_tags t WHERE t.video_id = videos.id)
                    OR EXISTS(SELECT 1 FROM collection_items c WHERE c.video_id = videos.id)
             FROM videos WHERE folder_id = ?1",
        )?;
        let rows = stmt.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?)))?;
        let (mut shown, mut marked) = (0, 0);
        for row in rows {
            let (path, visible, has_marks) = row?;
            if !roots.iter().any(|(_, root)| Path::new(&path).starts_with(root)) {
                shown += usize::from(visible);
                marked += usize::from(has_marks);
            }
        }
        Ok((shown, marked))
    }

    /// Removes a folder and its videos from the library (files are untouched).
    pub fn remove_folder(&self, id: i64) -> rusqlite::Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate)?;
        let roots = self.other_roots(id)?;

        {
            let mut stmt = tx.prepare("SELECT id, path FROM videos WHERE folder_id = ?1")?;
            let videos = stmt.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut reassign = tx.prepare("UPDATE videos SET folder_id = ?1 WHERE id = ?2")?;
            for (video, path) in videos {
                if let Some((replacement, _)) = roots.iter().find(|(_, root)| Path::new(&path).starts_with(root)) {
                    reassign.execute(params![replacement, video])?;
                }
            }
        }
        for table in ["video_tags", "collection_items"] {
            tx.execute(&format!("DELETE FROM {table} WHERE video_id IN (SELECT id FROM videos WHERE folder_id = ?1)"), [id])?;
        }
        tx.execute("UPDATE trash SET video_id = NULL WHERE video_id IN (SELECT id FROM videos WHERE folder_id = ?1)", [id])?;
        tx.execute("DELETE FROM videos WHERE folder_id = ?1", [id])?;
        tx.execute("DELETE FROM folder_set_items WHERE folder_id = ?1", [id])?;
        tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        tx.commit()
    }

    pub fn folder_sets(&self) -> Vec<FolderSet> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT s.id, s.name, (SELECT GROUP_CONCAT(i.folder_id) FROM folder_set_items i WHERE i.set_id = s.id)
             FROM folder_sets s ORDER BY s.created_at, s.id",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            let folders: Option<String> = r.get(2)?;
            Ok(FolderSet {
                id: r.get(0)?,
                name: r.get(1)?,
                folders: folders.map(|f| f.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn create_folder_set(&self, name: &str, folders: &[i64]) -> Option<i64> {
        self.db.execute("INSERT INTO folder_sets (name, created_at) VALUES (?1, ?2)", params![name, now_secs()]).ok()?;
        let id = self.db.last_insert_rowid();
        for folder in folders {
            let _ = self.db.execute("INSERT OR IGNORE INTO folder_set_items VALUES (?1, ?2)", params![id, folder]);
        }
        Some(id)
    }

    pub fn delete_folder_set(&self, id: i64) {
        let _ = self.db.execute("DELETE FROM folder_set_items WHERE set_id = ?1", [id]);
        let _ = self.db.execute("DELETE FROM folder_sets WHERE id = ?1", [id]);
    }

    /// Groups the viewer said aren't duplicates, by `duplicates::Group::key`.
    pub fn ignored_duplicates(&self) -> HashSet<String> {
        let Ok(mut stmt) = self.db.prepare("SELECT key FROM dup_ignored") else {
            return Default::default();
        };
        stmt.query_map([], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn ignore_duplicate(&self, key: &str, ignored: bool) {
        let sql = if ignored { "INSERT OR IGNORE INTO dup_ignored VALUES (?1)" } else { "DELETE FROM dup_ignored WHERE key = ?1" };
        let _ = self.db.execute(sql, [key]);
    }

    /// Starts a write transaction, waiting at most `wait` for another
    /// connection to let go of the lock.
    fn write_transaction(&self, wait: Duration) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        self.db.busy_timeout(wait)?;
        let tx = rusqlite::Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate);
        self.db.busy_timeout(BUSY_TIMEOUT)?;
        tx
    }

    /// Applies a completed filesystem move if the original row still matches.
    /// Returns false on a database error, so the record can be retried.
    pub(crate) fn record_move(&self, moved: &MoveRecord, wait: Duration) -> bool {
        self.apply_move(moved, wait).is_ok()
    }

    fn apply_move(&self, moved: &MoveRecord, wait: Duration) -> rusqlite::Result<()> {
        let tx = self.write_transaction(wait)?;
        let old = tx.query_row(
            "SELECT 1 FROM videos WHERE id = ?1 AND path = ?2 AND key = ?3",
            params![moved.id, moved.from, moved.source_key],
            |_| Ok(()),
        ).optional()?;
        if old.is_none() {
            return Ok(());
        }

        let to = Path::new(&moved.to);
        let title = to.file_stem().map_or_else(|| moved.to.clone(), |s| s.to_string_lossy().into_owned());
        // The history key has the canonical path even when the displayed
        // path has an alias (for example /var on macOS).
        let canonical = moved.target_key.rsplit_once('|').map(|(path, _)| display_path(Path::new(path)));
        let contains_target = |root: &str| {
            to.starts_with(root) || canonical.as_ref().is_some_and(|path| Path::new(path).starts_with(root))
        };
        let selected = tx.query_row("SELECT path FROM folders WHERE id = ?1", [moved.folder_id],
            |r| r.get::<_, String>(0)).optional()?;
        let folder_id = if selected.as_deref().is_some_and(contains_target) {
            Some(moved.folder_id)
        } else {
            let mut stmt = tx.prepare("SELECT id, path FROM folders")?;
            let folders = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            folders.into_iter().filter(|(_, root)| {
                contains_target(root)
            })
                .max_by_key(|(_, root)| Path::new(root).components().count())
                .map(|(id, _)| id)
        };
        let Some(folder_id) = folder_id else { return Ok(()) };
        if let Some(stale) = tx.query_row(
            "SELECT id FROM videos WHERE path = ?1 AND id != ?2",
            params![moved.to, moved.id],
            |r| r.get::<_, i64>(0),
        ).optional()? {
            tx.execute("DELETE FROM video_tags WHERE video_id = ?1", [stale])?;
            tx.execute("DELETE FROM collection_items WHERE video_id = ?1", [stale])?;
            tx.execute("DELETE FROM videos WHERE id = ?1", [stale])?;
        }
        tx.execute(
            "UPDATE videos SET path = ?2, key = ?3, title = ?4, folder_id = ?5, missing = 0 WHERE id = ?1",
            params![moved.id, moved.to, moved.target_key, title, folder_id],
        )?;
        Self::transfer_history(&tx, &moved.source_key, &moved.target_key, &moved.to, &title)?;
        tx.commit()
    }

    fn transfer_history(tx: &Connection, source: &str, target: &str, path: &str, title: &str) -> rusqlite::Result<()> {
        tx.execute(
            "UPDATE OR REPLACE history SET key = ?1, path = ?2, title = ?3 WHERE key = ?4",
            params![target, path, title, source],
        )?;
        for table in ["play_events", "bookmarks"] {
            tx.execute(
                &format!("UPDATE {table} SET key = ?1, path = ?2 WHERE key = ?3"),
                params![target, path, source],
            )?;
        }
        tx.execute("UPDATE OR REPLACE replays SET key = ?1 WHERE key = ?2", [target, source])?;
        tx.execute(
            "UPDATE OR REPLACE settings SET k = ?1 WHERE k = ?2",
            params![format!("vr:{}", target), format!("vr:{}", source)],
        )?;
        Ok(())
    }

    pub fn folders(&self) -> Vec<Folder> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT f.id, f.path, (SELECT COUNT(*) FROM videos v WHERE v.folder_id = f.id AND v.missing = 0 AND v.hidden = 0),
                    (SELECT COUNT(*) FROM videos v WHERE v.folder_id = f.id AND v.missing = 1 AND v.hidden = 0)
             FROM folders f ORDER BY f.path",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok(Folder { id: r.get(0)?, path: r.get(1)?, count: r.get(2)?, missing: r.get(3)? }))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn folder_is_current(&self, folder: &Folder) -> bool {
        self.db.query_row("SELECT 1 FROM folders WHERE id = ?1 AND path = ?2", params![folder.id, folder.path], |_| Ok(())).is_ok()
    }

    // ---- Videos ----

    /// What identifies a file found by the scanner, if the library doesn't
    /// have it as it is now. Reads the disk, so not while holding a lock.
    fn new_file_key(&self, path: &Path, size: u64, mtime: i64) -> rusqlite::Result<Option<String>> {
        let p = display_path(path);
        let known: Option<(i64, i64)> = self.db
            .query_row("SELECT size, mtime FROM videos WHERE path = ?1", [&p], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let unchanged = known == Some((size as i64, mtime));
        Ok((!unchanged).then(|| file_key_or(&p, size)))
    }

    /// Inserts or refreshes a file found by the scanner. Returns true if the
    /// file is new or changed (and so needs probing).
    fn write_file(&self, folder_id: i64, path: &Path, size: u64, mtime: i64, key: Option<String>) -> rusqlite::Result<bool> {
        let p = display_path(path);
        // A file waiting in the recycle bin, in a watched folder that holds
        // the bin (such as the user folder): it isn't back until restored.
        if self.db.query_row("SELECT 1 FROM trash WHERE stored = ?1", [&p], |_| Ok(())).optional()?.is_some() {
            return Ok(false);
        }
        // Another window changed the row since it was worked out: once more.
        let key = || key.unwrap_or_else(|| file_key_or(&p, size));
        let existing: Option<(i64, i64, i64, i64, i64)> = self
            .db
            .query_row("SELECT id, size, mtime, missing, folder_id FROM videos WHERE path = ?1", [&p], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        match existing {
            Some((id, s, m, missing, old_folder)) if s == size as i64 && m == mtime => {
                if missing != 0 || old_folder != folder_id {
                    self.db.execute("UPDATE videos SET missing = 0, folder_id = ?2 WHERE id = ?1", params![id, folder_id])?;
                }
                Ok(false)
            }
            Some((id, ..)) => {
                self.db.execute(
                    "UPDATE videos SET folder_id = ?2, size = ?3, mtime = ?4, key = ?5, probed = 0, missing = 0 WHERE id = ?1",
                    params![id, folder_id, size as i64, mtime, key()],
                )?;
                Ok(true)
            }
            None => {
                let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
                self.db.execute(
                    "INSERT INTO videos (folder_id, path, key, title, size, mtime, added_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![folder_id, p, key(), title, size as i64, mtime, now_secs()],
                )?;
                Ok(true)
            }
        }
    }

    /// Writes a complete scan batch, or leaves it untouched for the scanner
    /// to retry. An old scan may finish after its watched folder was removed.
    pub fn write_scan_batch(&self, folder: &Folder, files: &[(PathBuf, u64, i64)]) -> rusqlite::Result<()> {
        // Before the lock: on a slow disk the whole app would wait for these.
        let mut keys = Vec::with_capacity(files.len());
        for (path, size, mtime) in files {
            keys.push(self.new_file_key(path, *size, *mtime)?);
        }
        let tx = self.write_transaction(MOVE_WAIT)?;
        let exists = tx.query_row(
            "SELECT 1 FROM folders WHERE id = ?1 AND path = ?2",
            params![folder.id, folder.path],
            |_| Ok(()),
        ).optional()?.is_some();
        if exists {
            for ((path, size, mtime), key) in files.iter().zip(keys) {
                self.write_file(folder.id, path, *size, *mtime, key)?;
            }
        }
        tx.commit()
    }

    /// Flags unseen videos as missing while the scan still owns this folder.
    pub fn mark_missing(&self, folder: &Folder, seen: &HashSet<String>) {
        let Ok(mut stmt) = self.db.prepare("SELECT id, path FROM videos WHERE folder_id = ?1 AND missing = 0") else {
            return;
        };
        let missing: Vec<(i64, String)> = stmt
            .query_map([folder.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map(|it| it.flatten().filter(|(_, path)| !seen.contains(path)).collect())
            .unwrap_or_default();
        drop(stmt);
        if missing.is_empty() || !self.begin() {
            return;
        }
        if !self.folder_is_current(folder) {
            self.rollback();
            return;
        }
        for (id, path) in missing {
            let _ = self.db.execute(
                "UPDATE videos SET missing = 1 WHERE id = ?1 AND path = ?2 AND folder_id = ?3",
                params![id, path, folder.id],
            );
        }
        self.commit();
    }

    /// Videos still waiting for duration/thumbnail, newest first.
    pub fn pending_probe(&self) -> Vec<ProbeJob> {
        let Ok(mut stmt) = self
            .db
            .prepare("SELECT id, path, size, mtime FROM videos WHERE probed = 0 AND missing = 0 ORDER BY added_at DESC, id DESC")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok(ProbeJob { id: r.get(0)?, path: r.get(1)?, size: r.get(2)?, mtime: r.get(3)? }))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    /// Stores a probe if the row is still the file that was probed. Returns
    /// thumbnail files nothing uses any more, to delete once this commits:
    /// the one a changed file replaced, or the new one if the row moved on.
    pub fn set_probe_result(&self, job: &ProbeJob, info: Option<&crate::probe::Info>) -> Vec<PathBuf> {
        let mut unused = Vec::new();
        match info {
            Some(i) => {
                let thumb = i.thumb.as_ref().map(|t| t.to_string_lossy().into_owned());
                let old: Option<String> = self.db.query_row(
                    "SELECT thumb FROM videos WHERE id = ?1 AND path = ?2 AND size = ?3 AND mtime = ?4 AND probed = 0 AND missing = 0",
                    params![job.id, job.path, job.size, job.mtime],
                    |r| r.get(0),
                ).optional().ok().flatten().flatten();
                // Still waiting for a thumbnail that timed out: probed again
                // on the next scan, keeping what was read meanwhile.
                let probed = if i.timed_out && thumb.is_none() { 0 } else { 1 };
                let stored = self.db.execute(
                    "UPDATE videos SET duration = ?5, width = ?6, height = ?7, thumb = ?8, probed = ?9
                     WHERE id = ?1 AND path = ?2 AND size = ?3 AND mtime = ?4 AND probed = 0 AND missing = 0",
                    params![job.id, job.path, job.size, job.mtime, i.duration, i.width, i.height, thumb, probed],
                ).is_ok_and(|n| n > 0);
                let candidate = if stored { old.filter(|old| Some(old) != thumb.as_ref()) } else { thumb };
                if let Some(path) = candidate
                    && self.thumb_unused(&path) {
                        unused.push(PathBuf::from(path));
                    }
            }
            None => {
                let _ = self.db.execute(
                    "UPDATE videos SET probed = 2 WHERE id = ?1 AND path = ?2 AND size = ?3 AND mtime = ?4 AND probed = 0 AND missing = 0",
                    params![job.id, job.path, job.size, job.mtime],
                );
            }
        }
        unused
    }

    /// No row shows this file, and it is one of ours.
    fn thumb_unused(&self, path: &str) -> bool {
        Path::new(path).parent() == Some(Self::thumbs_dir().as_path())
            && self.db.query_row("SELECT 1 FROM videos WHERE thumb = ?1 UNION SELECT 1 FROM trash WHERE thumb = ?1", [path], |_| Ok(())).optional().is_ok_and(|r| r.is_none())
    }

    /// Deletes thumbnails no video and nothing in the recycle bin shows any
    /// more. Files newer than `keep_newer` stay: another window may have
    /// written one it hasn't recorded yet.
    pub fn delete_unused_thumbs(&self, keep_newer: Duration) -> usize {
        self.delete_unused_thumbs_in(&Self::thumbs_dir(), keep_newer)
    }

    fn delete_unused_thumbs_in(&self, dir: &Path, keep_newer: Duration) -> usize {
        let used: rusqlite::Result<Vec<String>> = self.db
            .prepare("SELECT thumb FROM videos WHERE thumb IS NOT NULL UNION SELECT thumb FROM trash WHERE thumb IS NOT NULL")
            .and_then(|mut stmt| stmt.query_map([], |r| r.get(0))?.collect());
        // Not knowing what's in use, nothing may go.
        let (Ok(used), Ok(files)) = (used, std::fs::read_dir(dir)) else { return 0 };
        let used: HashSet<&std::ffi::OsStr> = used.iter().filter_map(|p| Path::new(p).file_name()).collect();
        let mut deleted = 0;
        for file in files.flatten() {
            let path = file.path();
            if used.contains(file.file_name().as_os_str()) || path.extension().is_none_or(|e| e != "jpg") {
                continue;
            }
            // A time in the future counts as new.
            let age = file.metadata().and_then(|m| m.modified()).ok().map(|at| at.elapsed().unwrap_or_default());
            if age.is_some_and(|age| age >= keep_newer) && std::fs::remove_file(&path).is_ok() {
                deleted += 1;
            }
        }
        deleted
    }

    /// Takes a video out of the library, or puts it back. Its tags and
    /// favorites stay, and scans leave it alone. Returns false if the
    /// database was busy.
    pub fn set_hidden(&self, id: i64, hidden: bool) -> bool {
        self.db.execute("UPDATE videos SET hidden = ?2 WHERE id = ?1", params![id, hidden]).is_ok()
    }

    /// Drops the row of a video whose file is gone, in one step. Returns
    /// false if the database was busy; a scan then finds the file missing.
    pub fn forget_video(&self, id: i64) -> bool {
        let forget = || -> rusqlite::Result<()> {
            let tx = self.write_transaction(BUSY_TIMEOUT)?;
            for sql in ["DELETE FROM video_tags WHERE video_id = ?1", "DELETE FROM collection_items WHERE video_id = ?1", "DELETE FROM videos WHERE id = ?1"] {
                tx.execute(sql, [id])?;
            }
            tx.commit()
        };
        forget().is_ok()
    }

    /// Every present video with its tags, resume position and play count.
    pub fn videos(&self) -> Vec<Video> {
        self.list_videos(false)
    }

    /// The videos the viewer took out of the library, as [`Self::videos`].
    pub fn hidden_videos(&self) -> Vec<Video> {
        self.list_videos(true)
    }

    fn list_videos(&self, hidden: bool) -> Vec<Video> {
        let Ok(mut stmt) = self.db.prepare(VIDEOS_SQL) else {
            return Vec::new();
        };
        stmt.query_map([hidden], |r| {
            let tags: Option<String> = r.get(12)?;
            Ok(Video {
                id: r.get(0)?,
                path: r.get(1)?,
                title: r.get(2)?,
                folder_id: r.get(3)?,
                duration: r.get(4)?,
                width: r.get(5)?,
                height: r.get(6)?,
                thumb: r.get(7)?,
                added_at: r.get(8)?,
                position: r.get(9)?,
                last_played: r.get(10)?,
                plays: r.get(11)?,
                tags: tags
                    .map(|t| t.split('\u{1f}').map(str::to_string).collect())
                    .unwrap_or_default(),
                collections: r
                    .get::<_, Option<String>>(13)?
                    .map(|c| c.split(',').filter_map(|x| x.parse().ok()).collect())
                    .unwrap_or_default(),
                size: r.get(14)?,
                mtime: r.get(15)?,
                key: r.get(16)?,
                favorite_at: r.get(17)?,
                hidden: r.get(18)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    /// Library id for a file path, if the file is in the library.
    pub fn video_id_for_path(&self, path: &str) -> Option<i64> {
        let canon = std::fs::canonicalize(path).ok().map(|p| display_path(&p));
        let p = canon.as_deref().unwrap_or(path);
        self.db.query_row("SELECT id FROM videos WHERE path = ?1 AND missing = 0 AND hidden = 0", [p], |r| r.get(0)).ok()
    }

    // ---- Collections (favorites) ----

    /// All collections; creates "Favorites" the first time so there's always one.
    pub fn collections(&self) -> Vec<Collection> {
        let n: i64 = self.db.query_row("SELECT COUNT(*) FROM collections", [], |r| r.get(0)).unwrap_or(0);
        if n == 0 {
            self.create_collection("Favorites");
        }
        let Ok(mut stmt) = self.db.prepare(
            "SELECT c.id, c.name,
                    (SELECT COUNT(*) FROM collection_items ci JOIN videos v ON v.id = ci.video_id
                      WHERE ci.collection_id = c.id AND v.missing = 0 AND v.hidden = 0)
             FROM collections c ORDER BY c.sort_order, c.id",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok(Collection { id: r.get(0)?, name: r.get(1)?, count: r.get(2)? }))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn create_collection(&self, name: &str) -> Option<i64> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        self.db
            .execute(
                "INSERT INTO collections (name, sort_order, created_at)
                 VALUES (?1, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM collections), ?2)",
                params![name, now_secs()],
            )
            .ok()?;
        Some(self.db.last_insert_rowid())
    }

    /// Deletes a collection (the videos stay in the library).
    pub fn delete_collection(&self, id: i64) {
        let _ = self.db.execute("DELETE FROM collection_items WHERE collection_id = ?1", [id]);
        let _ = self.db.execute("DELETE FROM collections WHERE id = ?1", [id]);
    }

    pub fn set_in_collection(&self, collection_id: i64, video_id: i64, on: bool) {
        if on {
            let _ = self.db.execute(
                "INSERT OR IGNORE INTO collection_items (collection_id, video_id, added_at) VALUES (?1, ?2, ?3)",
                params![collection_id, video_id, now_secs()],
            );
        } else {
            let _ = self.db.execute(
                "DELETE FROM collection_items WHERE collection_id = ?1 AND video_id = ?2",
                params![collection_id, video_id],
            );
        }
    }

    pub fn is_favorite(&self, video_id: i64) -> bool {
        self.db
            .query_row("SELECT 1 FROM collection_items WHERE video_id = ?1 LIMIT 1", [video_id], |_| Ok(()))
            .is_ok()
    }

    /// Quick favorite (player star / Ctrl+D): adds to the first collection,
    /// noting the moment `at` it was playing at, or removes from every
    /// collection if already favorited. Returns the new state.
    pub fn toggle_favorite(&self, video_id: i64, at: Option<f64>) -> bool {
        if self.is_favorite(video_id) {
            let _ = self.db.execute("DELETE FROM collection_items WHERE video_id = ?1", [video_id]);
            false
        } else if let Some(first) = self.collections().first() {
            let _ = self.db.execute(
                "INSERT OR IGNORE INTO collection_items (collection_id, video_id, added_at, position) VALUES (?1, ?2, ?3, ?4)",
                params![first.id, video_id, now_secs(), at],
            );
            true
        } else {
            false
        }
    }

    // ---- Tags ----

    pub fn add_tag(&self, video_id: i64, name: &str) {
        let name = name.trim().trim_start_matches('#').trim();
        if name.is_empty() {
            return;
        }
        let _ = self.db.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [name]);
        let _ = self.db.execute(
            "INSERT OR IGNORE INTO video_tags (video_id, tag_id) SELECT ?1, id FROM tags WHERE name = ?2",
            params![video_id, name],
        );
    }

    pub fn remove_tag(&self, video_id: i64, name: &str) {
        let _ = self.db.execute(
            "DELETE FROM video_tags WHERE video_id = ?1 AND tag_id = (SELECT id FROM tags WHERE name = ?2)",
            params![video_id, name],
        );
        // Drop tags nobody uses any more.
        let _ = self.db.execute("DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM video_tags)", []);
    }
}

/// A collection's name to show. Only the built-in "Favorites" is translated;
/// names the viewer typed are shown as typed.
pub fn collection_label(name: &str) -> &str {
    if name == "Favorites" { crate::i18n::tr(name) } else { name }
}

/// Paths are stored without Windows' `\\?\` prefix so they match what the
/// rest of the app (and mpv) uses.
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    impl Library {
        pub(super) fn upsert_file(&self, folder_id: i64, path: &Path, size: u64, mtime: i64) -> rusqlite::Result<bool> {
            self.write_file(folder_id, path, size, mtime, None)
        }
    }

    /// Each per-video lookup in the library's main query has to use an
    /// index: a scan there repeats for every video, and took seconds.
    #[test]
    fn the_video_list_never_scans_a_table_per_video() {
        let dir = TestDir::new("lib-plan");
        let db = dir.join("t.db");
        // history.rs owns the play tables and their index.
        let _store = crate::history::Store::open(&db).unwrap();
        // A library from before the index existed gets it on opening.
        {
            let lib = Library::open(&db).unwrap();
            lib.db.execute_batch("DROP INDEX collection_items_video").unwrap();
        }
        let lib = Library::open(&db).unwrap();
        let mut stmt = lib.db.prepare(&format!("EXPLAIN QUERY PLAN {VIDEOS_SQL}")).unwrap();
        let plan: Vec<String> = stmt.query_map([false], |r| r.get::<_, String>(3)).unwrap().flatten().collect();
        let nested = plan.iter().skip_while(|step| !step.contains("SUBQUERY")).filter(|step| step.contains("SCAN")).collect::<Vec<_>>();
        assert!(nested.is_empty(), "{plan:#?}");
        assert!(plan.iter().any(|step| step.contains("collection_items_video")), "{plan:#?}");
    }

    #[test]
    fn moving_a_file_keeps_its_records() {
        let dir = TestDir::new("lib-move");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let db = dir.join("t.db");
        let store = crate::history::Store::open(&db).unwrap();
        let lib = Library::open(&db).unwrap();

        let from = dir.join("a/film.mp4");
        std::fs::write(&from, b"12345").unwrap();
        let folder = lib.add_folder(dir.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &from, 5, 1).unwrap();
        let old = crate::history::file_key(from.to_str().unwrap()).unwrap();
        let id = lib.videos()[0].id;
        store.save_position(&old, from.to_str().unwrap(), "film", 12.0, 60.0);
        store.record_play(&old, from.to_str().unwrap(), 1).unwrap();
        assert!(store.add_bookmark(&old, from.to_str().unwrap(), 3.0, "x"));
        store.add_replays(&old, &[1.0]).unwrap();
        store.set_value(&format!("vr:{old}"), "360");
        lib.add_tag(id, "keep");

        let to = dir.join("b/film (2).mp4");
        std::fs::rename(&from, &to).unwrap();
        let moved = MoveSource::from(&lib.videos()[0]).moved(&to, folder);
        assert_eq!(id, moved.id);
        assert!(lib.record_move(&moved, BUSY_TIMEOUT));

        let new = crate::history::file_key(to.to_str().unwrap()).unwrap();
        let v = &lib.videos()[0];
        assert_eq!(v.id, id);
        assert_eq!(v.title, "film (2)");
        assert_eq!(v.position, Some(12.0));
        assert_eq!(store.recent(1)[0].title, "film (2)");
        assert_eq!(v.plays, 1);
        assert_eq!(v.tags, ["keep"]);
        assert_eq!(store.bookmarks(&new).len(), 1);
        assert_eq!(store.replays(&new)[0], 100);
        assert!(store.replays(&old).is_empty());
        assert_eq!(store.get_value(&format!("vr:{new}")).as_deref(), Some("360"));
        assert_eq!(store.get_value(&format!("vr:{old}")), None);
    }

    #[test]
    fn clearing_forgets_the_library_but_not_the_files() {
        let dir = TestDir::new("lib-clear");
        let lib = Library::open(&dir.join("t.db")).unwrap();
        let file = dir.join("a.mp4");
        std::fs::write(&file, b"x").unwrap();
        let folder = lib.add_folder(dir.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &file, 1, 1).unwrap();
        lib.add_tag(lib.videos()[0].id, "t");
        lib.create_collection("Watch later");
        lib.create_folder_set("s", &[folder]);
        assert!(lib.clear());
        assert!(lib.videos().is_empty());
        assert!(lib.folders().is_empty());
        assert!(lib.folder_sets().is_empty());
        let colls = lib.collections();
        assert_eq!(colls.len(), 1);
        assert_eq!(colls[0].name, "Favorites");
        assert!(file.exists());

        // A scan still running when the library was cleared.
        lib.upsert_file(folder, &file, 1, 1).unwrap();
        assert!(lib.videos().is_empty());
        lib.remove_orphans();
        lib.upsert_file(99, &file, 1, 1).unwrap();
        lib.remove_orphans();
        assert!(lib.pending_probe().is_empty());
    }

    #[test]
    fn move_onto_a_stale_row_keeps_history() {
        let dir = TestDir::new("lib-clash");
        let db = dir.join("t.db");
        let store = crate::history::Store::open(&db).unwrap();
        let lib = Library::open(&db).unwrap();

        let a = dir.join("a.mp4");
        let b = dir.join("b.mp4");
        std::fs::write(&a, b"12345").unwrap();
        std::fs::write(&b, b"67890").unwrap();
        let folder = lib.add_folder(dir.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &a, 5, 1).unwrap();
        lib.upsert_file(folder, &b, 5, 1).unwrap();
        let videos = lib.videos();
        let id_a = videos.iter().find(|v| v.title == "a").unwrap().id;
        let old = crate::history::file_key(a.to_str().unwrap()).unwrap();
        store.save_position(&old, a.to_str().unwrap(), "a", 20.0, 60.0);
        assert!(store.add_bookmark(&old, a.to_str().unwrap(), 5.0, "m"));
        store.set_value(&format!("vr:{old}"), "180");

        // A row for b.mp4 is left over, but the moved file is there now: the
        // stale row goes and the history follows the file.
        let moved = MoveSource::from(videos.iter().find(|v| v.id == id_a).unwrap()).moved(&b, folder);
        assert!(lib.record_move(&moved, BUSY_TIMEOUT));

        let new = crate::history::file_key(b.to_str().unwrap()).unwrap();
        assert!(store.position(&old).is_none());
        assert!(store.position(&new).is_some());
        assert_eq!(store.bookmarks(&new).len(), 1);
        assert_eq!(store.get_value(&format!("vr:{new}")).as_deref(), Some("180"));
        let videos = lib.videos();
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].id, id_a);
    }

    #[test]
    fn move_waits_for_a_busy_database_without_half_writing() {
        let dir = TestDir::new("lib-busy");
        let db = dir.join("t.db");
        let store = crate::history::Store::open(&db).unwrap();
        let lib = Library::open(&db).unwrap();
        let a = dir.join("a.mp4");
        let b = dir.join("b.mp4");
        std::fs::write(&a, b"12345").unwrap();
        let folder = lib.add_folder(dir.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &a, 5, 1).unwrap();
        let id = lib.videos()[0].id;
        let old = crate::history::file_key(a.to_str().unwrap()).unwrap();
        store.save_position(&old, a.to_str().unwrap(), "a", 20.0, 60.0);
        std::fs::rename(&a, &b).unwrap();

        // Another connection (a scan) holds the write lock.
        let other = Connection::open(&db).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let moved = MoveSource::from(&lib.videos()[0]).moved(&b, folder);
        assert_eq!(id, moved.id);
        assert!(!lib.record_move(&moved, MOVE_WAIT));
        assert_eq!(lib.videos()[0].path, display_path(&a));
        assert!(store.position(&old).is_some());

        other.execute_batch("COMMIT").unwrap();
        assert!(lib.record_move(&moved, MOVE_WAIT));
        assert_eq!(lib.videos()[0].path, display_path(&b));
        assert!(store.position(&old).is_none());
    }

    #[test]
    fn display_path_strips_windows_prefixes_and_keeps_unc() {
        assert_eq!(display_path(Path::new(r"\\?\C:\Videos\a.mp4")), r"C:\Videos\a.mp4");
        assert_eq!(display_path(Path::new(r"\\?\UNC\nas\media\a.mp4")), r"\\nas\media\a.mp4");
        assert_eq!(display_path(Path::new("/tmp/a.mp4")), "/tmp/a.mp4");
    }

    #[test]
    fn folder_sets_and_ignored_groups_are_kept() {
        let dir = TestDir::new("lib-sets");
        let lib = Library::open(&dir.join("t.db")).unwrap();
        let folder = lib.add_folder(dir.to_str().unwrap()).unwrap();
        let set = lib.create_folder_set("Films", &[folder]).unwrap();
        assert_eq!(lib.folder_sets()[0].folders, [folder]);
        lib.remove_folder(folder).unwrap();
        assert!(lib.folder_sets()[0].folders.is_empty());
        lib.delete_folder_set(set);
        assert!(lib.folder_sets().is_empty());

        lib.ignore_duplicate("1-2", true);
        assert!(lib.ignored_duplicates().contains("1-2"));
        lib.ignore_duplicate("1-2", false);
        assert!(lib.ignored_duplicates().is_empty());
    }

    #[test]
    fn a_clear_that_cannot_get_the_lock_reports_it_and_keeps_everything() {
        let (dir, lib) = temp_lib("busy-clear");
        let media = dir.join("media");
        lib.add_folder(media.to_str().unwrap()).unwrap();
        let other = Connection::open(dir.join("t.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!lib.clear());
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(lib.folders().len(), 1);
        assert!(lib.clear());
        assert!(lib.folders().is_empty());
    }

    #[test]
    fn replaced_and_rejected_thumbnails_are_handed_back_for_deletion() {
        let (dir, lib) = temp_lib("thumbs");
        let media = dir.join("media");
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        let file = media.join("clip.mp4");
        let thumb = |name: &str| crate::probe::Info { thumb: Some(Library::thumbs_dir().join(name)), ..Default::default() };
        lib.upsert_file(folder, &file, 1, 1).unwrap();
        let first = lib.pending_probe().remove(0);
        assert!(lib.set_probe_result(&first, Some(&thumb("a.jpg"))).is_empty());

        lib.upsert_file(folder, &file, 2, 2).unwrap();
        let second = lib.pending_probe().remove(0);
        assert_eq!(lib.set_probe_result(&second, Some(&thumb("b.jpg"))), [Library::thumbs_dir().join("a.jpg")]);
        // A late result for the old revision: its new file is the unused one.
        assert_eq!(lib.set_probe_result(&first, Some(&thumb("c.jpg"))), [Library::thumbs_dir().join("c.jpg")]);
        // Only files in the thumbnail folder are ever offered.
        let outside = crate::probe::Info { thumb: Some(dir.join("elsewhere.jpg")), ..Default::default() };
        assert!(lib.set_probe_result(&first, Some(&outside)).is_empty());
        assert_eq!(lib.videos()[0].thumb.as_deref(), Some(Library::thumbs_dir().join("b.jpg").to_str().unwrap()));
    }

    fn temp_lib(name: &str) -> (TestDir, Library) {
        let dir = TestDir::new(name);
        std::fs::create_dir(dir.join("media")).unwrap();
        let lib = Library::open(&dir.join("t.db")).unwrap();
        (dir, lib)
    }

    #[test]
    fn scan_tag_and_remove() {
        let (dir, lib) = temp_lib("scan");
        let media = dir.join("media");
        let file = media.join("\u{7B2C}1\u{8BB2}.mp4");
        std::fs::write(&file, b"x").unwrap();
        let fid = lib.add_folder(&media.to_string_lossy()).unwrap();
        assert_eq!(lib.add_folder(&media.to_string_lossy()), Some(fid), "adding twice is a no-op");

        let canon = std::fs::canonicalize(&file).unwrap();
        assert!(lib.upsert_file(fid, &canon, 1, 100).unwrap(), "new file needs probing");
        assert!(!lib.upsert_file(fid, &canon, 1, 100).unwrap(), "unchanged file is skipped");
        assert!(lib.upsert_file(fid, &canon, 2, 200).unwrap(), "changed file is re-probed");

        let v = &lib.videos()[0];
        assert_eq!(v.title, "\u{7B2C}1\u{8BB2}");
        lib.add_tag(v.id, "#\u{8BFE}\u{7A0B}");
        lib.add_tag(v.id, "Rust");
        let mut tags = lib.videos()[0].tags.clone();
        tags.sort();
        assert_eq!(tags, ["Rust", "\u{8BFE}\u{7A0B}"]);
        lib.remove_tag(v.id, "Rust");
        assert_eq!(lib.videos()[0].tags, ["\u{8BFE}\u{7A0B}"]);

        // Collections: a default one exists, quick-favorite toggles it.
        let cols = lib.collections();
        assert_eq!(cols[0].name, "Favorites");
        assert!(lib.toggle_favorite(v.id, None));
        assert_eq!(lib.videos()[0].collections, [cols[0].id]);
        let watch = lib.create_collection("Watch later").unwrap();
        lib.set_in_collection(watch, v.id, true);
        assert_eq!(lib.collections().iter().map(|c| c.count).collect::<Vec<_>>(), [1, 1]);
        assert!(!lib.toggle_favorite(v.id, None), "toggling again removes from all");
        assert!(lib.videos()[0].collections.is_empty());
        // Favorited from the player: the moment is kept, and goes with the favorite.
        assert!(lib.toggle_favorite(v.id, Some(754.5)));
        assert_eq!(lib.videos()[0].favorite_at, Some(754.5));
        lib.set_in_collection(watch, v.id, true);
        assert_eq!(lib.videos()[0].favorite_at, Some(754.5), "another collection keeps it");
        assert!(!lib.toggle_favorite(v.id, None));
        assert!(lib.toggle_favorite(v.id, None));
        assert_eq!(lib.videos()[0].favorite_at, None, "favorited again without a moment");
        assert!(!lib.toggle_favorite(v.id, None));
        assert_eq!(lib.video_id_for_path(&canon.to_string_lossy()), Some(v.id));

        lib.mark_missing(&lib.folders()[0], &Default::default());
        assert!(lib.videos().is_empty(), "missing files are hidden");

        lib.remove_folder(fid).unwrap();
        assert!(lib.folders().is_empty());
    }

    #[test]
    fn removing_overlapping_roots_keeps_the_video_and_then_clears_its_favorite() {
        let (dir, lib) = temp_lib("overlap");
        let parent = dir.join("media");
        let child = parent.join("child");
        std::fs::create_dir(&child).unwrap();
        let parent_id = lib.add_folder(parent.to_str().unwrap()).unwrap();
        let child_id = lib.add_folder(child.to_str().unwrap()).unwrap();
        let old = child.canonicalize().unwrap().join("old.mp4");
        lib.upsert_file(child_id, &old, 1, 1).unwrap();
        let old_id = lib.videos()[0].id;
        assert!(lib.toggle_favorite(old_id, None));

        lib.remove_folder(child_id).unwrap();
        assert_eq!(lib.videos()[0].folder_id, parent_id);
        assert_eq!(lib.videos()[0].id, old_id);
        assert!(lib.is_favorite(old_id));

        lib.remove_folder(parent_id).unwrap();
        assert!(!lib.is_favorite(old_id));
        let new_id = lib.add_folder(child.to_str().unwrap()).unwrap();
        lib.upsert_file(new_id, &child.join("new.mp4"), 2, 2).unwrap();
        assert!(lib.videos()[0].collections.is_empty());
    }

    #[test]
    fn a_hidden_video_keeps_its_tags_and_stays_out_until_put_back() {
        let (dir, lib) = temp_lib("hidden");
        let media = dir.join("media");
        let file = media.join("a.mp4");
        std::fs::write(&file, b"x").unwrap();
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        let file = file.canonicalize().unwrap();
        lib.upsert_file(folder, &file, 1, 1).unwrap();
        let id = lib.videos()[0].id;
        lib.add_tag(id, "keep");
        assert!(lib.toggle_favorite(id, None));

        assert!(lib.set_hidden(id, true));
        // Neither a scan nor a change of the file brings it back.
        lib.upsert_file(folder, &file, 1, 1).unwrap();
        lib.upsert_file(folder, &file, 2, 2).unwrap();
        assert!(lib.videos().is_empty());
        assert_eq!(lib.video_id_for_path(file.to_str().unwrap()), None);
        assert_eq!((lib.folders()[0].count, lib.collections()[0].count), (0, 0));
        assert!(lib.hidden_videos()[0].hidden);

        assert!(lib.set_hidden(id, false));
        assert!(lib.hidden_videos().is_empty());
        let video = &lib.videos()[0];
        assert_eq!((video.id, video.hidden), (id, false));
        assert_eq!(video.tags, ["keep"]);
        assert_eq!(video.collections.len(), 1);
    }

    #[test]
    fn removing_a_folder_says_what_goes_with_it() {
        let (dir, lib) = temp_lib("removal");
        let parent = dir.join("media").canonicalize().unwrap();
        let child = parent.join("child");
        std::fs::create_dir(&child).unwrap();
        let folder = lib.add_folder(parent.to_str().unwrap()).unwrap();
        for (path, tagged) in [(parent.join("a.mp4"), true), (parent.join("b.mp4"), false), (child.join("c.mp4"), true)] {
            std::fs::write(&path, b"x").unwrap();
            lib.upsert_file(folder, &path, 1, 1).unwrap();
            if tagged {
                lib.add_tag(lib.video_id_for_path(path.to_str().unwrap()).unwrap(), "t");
            }
        }
        assert_eq!(lib.folder_removal(folder).unwrap(), (3, 2));
        // Its videos move over to the inner folder, tags and all.
        lib.add_folder(child.to_str().unwrap()).unwrap();
        assert_eq!(lib.folder_removal(folder).unwrap(), (2, 1));
        lib.remove_folder(folder).unwrap();
        assert_eq!(lib.videos().iter().map(|v| v.tags.len()).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn only_thumbnails_nothing_shows_are_deleted() {
        let (dir, lib) = temp_lib("thumb-sweep");
        let thumbs = dir.join("thumbs");
        std::fs::create_dir(&thumbs).unwrap();
        for name in ["video.jpg", "bin.jpg", "gone.jpg", "notes.txt"] {
            std::fs::write(thumbs.join(name), b"x").unwrap();
        }
        let folder = lib.add_folder(dir.join("media").to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &dir.join("media/a.mp4"), 1, 1).unwrap();
        lib.db.execute("UPDATE videos SET thumb = ?1", [thumbs.join("video.jpg").to_str().unwrap()]).unwrap();
        lib.db.execute("INSERT INTO trash (original, stored, size, thumb, deleted_at) VALUES ('o', 's', 1, ?1, 1)",
            [thumbs.join("bin.jpg").to_str().unwrap()]).unwrap();

        assert_eq!(lib.delete_unused_thumbs_in(&thumbs, Duration::from_secs(3600)), 0, "too new to be sure about");
        assert_eq!(lib.delete_unused_thumbs_in(&thumbs, Duration::ZERO), 1);
        let mut left: Vec<_> = std::fs::read_dir(&thumbs).unwrap().flatten().map(|f| f.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["bin.jpg", "notes.txt", "video.jpg"]);
    }

    #[test]
    fn a_late_probe_cannot_change_a_reused_video_id() {
        let (dir, lib) = temp_lib("late-probe");
        let media = dir.join("media");
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &media.join("old.mp4"), 1, 1).unwrap();
        let stale = lib.pending_probe().remove(0);
        assert!(lib.clear());
        let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
        lib.upsert_file(folder, &media.join("new.mp4"), 2, 2).unwrap();
        let current = lib.pending_probe().remove(0);
        assert_eq!(stale.id, current.id);

        lib.set_probe_result(&stale, None);
        lib.set_probe_result(&stale, Some(&crate::probe::Info { duration: 99.0, ..Default::default() }));
        assert_eq!(lib.videos()[0].duration, 0.0);
        assert_eq!(lib.pending_probe(), [current]);
    }


    #[test]
    fn a_late_move_cannot_take_an_unrelated_videos_reused_id() {
        let (dir, lib) = temp_lib("late-move");
        let store = crate::history::Store::open(&dir.join("t.db")).unwrap();
        let old_root = dir.join("media");
        let new_root = dir.join("replacement");
        std::fs::create_dir(&new_root).unwrap();
        let old_root_id = lib.add_folder(old_root.to_str().unwrap()).unwrap();
        let new_root_id = lib.add_folder(new_root.to_str().unwrap()).unwrap();
        let from = old_root.join("old.mp4");
        let to = new_root.join("old.mp4");
        std::fs::write(&from, b"old").unwrap();
        lib.upsert_file(old_root_id, &from, 3, 1).unwrap();
        let original = MoveSource::from(&lib.videos()[0]);
        std::fs::rename(from, &to).unwrap();
        let move_record = original.moved(&to, new_root_id);

        lib.remove_folder(old_root_id).unwrap();
        let unrelated = new_root.join("unrelated.mp4");
        std::fs::write(&unrelated, b"unrelated").unwrap();
        lib.upsert_file(new_root_id, &unrelated, 9, 2).unwrap();
        let key = crate::history::file_key(unrelated.to_str().unwrap()).unwrap();
        store.save_position(&key, unrelated.to_str().unwrap(), "unrelated", 30.0, 600.0);
        assert_eq!(lib.videos()[0].id, move_record.id);
        assert!(lib.toggle_favorite(move_record.id, None));

        assert!(lib.record_move(&move_record, MOVE_WAIT));
        assert_eq!(lib.videos()[0].path, display_path(&unrelated));
        assert!(lib.is_favorite(move_record.id));
        assert_eq!(store.position(&key).unwrap().position, 30.0);
    }


    #[test]
    fn a_library_from_before_favorite_moments_gains_the_column() {
        let dir = TestDir::new("fav-moment");
        let path = dir.join("old.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch("CREATE TABLE collection_items (collection_id INTEGER NOT NULL, video_id INTEGER NOT NULL,
            added_at INTEGER NOT NULL, PRIMARY KEY (collection_id, video_id));
            INSERT INTO collection_items VALUES (1, 7, 0);").unwrap();
        drop(old);
        let lib = Library::open(&path).unwrap();
        assert!(lib.toggle_favorite(8, Some(30.0)) || lib.collections().is_empty());
        let moments: Vec<Option<f64>> = lib.db.prepare("SELECT position FROM collection_items ORDER BY video_id").unwrap()
            .query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(moments, [None, Some(30.0)]);
        // Opening again doesn't fail on the column that's there now.
        drop(lib);
        assert!(Library::open(&path).is_ok());
    }
}

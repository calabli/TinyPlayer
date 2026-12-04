//! Completed filesystem moves that the catalog could not take before exit.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, TransactionBehavior, params};

use super::{Library, MOVE_WAIT, MoveRecord};

const REPLAY_BATCH: usize = 128;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pending (
    seq INTEGER PRIMARY KEY, video_id INTEGER NOT NULL,
    source_path TEXT NOT NULL, source_key TEXT NOT NULL,
    target_path TEXT NOT NULL, target_key TEXT NOT NULL,
    folder_id INTEGER NOT NULL
)";

fn busy(err: &rusqlite::Error) -> bool {
    matches!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked))
}

/// The file itself is bad, not just unavailable for now.
fn damaged(err: &rusqlite::Error) -> bool {
    matches!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase))
        || matches!(err, rusqlite::Error::FromSqlConversionFailure(..) | rusqlite::Error::InvalidColumnType(..))
}

/// The catalog refuses this record itself, so trying again won't help.
fn rejected(err: &rusqlite::Error) -> bool {
    matches!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::ConstraintViolation))
        || matches!(err, rusqlite::Error::FromSqlConversionFailure(..) | rusqlite::Error::InvalidColumnType(..))
}

/// What stopped a replay, and whose database it came from.
#[derive(Debug)]
pub(crate) enum Failure {
    Journal(rusqlite::Error),
    Catalog(rusqlite::Error),
}

impl Failure {
    pub(crate) fn busy(&self) -> bool {
        match self {
            Failure::Journal(err) | Failure::Catalog(err) => busy(err),
        }
    }

    /// Only a journal that can't be read is worth giving up; anything else
    /// (a full disk, a read-only folder) keeps it for a later try.
    pub(crate) fn journal_damaged(&self) -> bool {
        matches!(self, Failure::Journal(err) if damaged(err))
    }
}

/// Errors from the journal's own connection.
impl From<rusqlite::Error> for Failure {
    fn from(err: rusqlite::Error) -> Self {
        Failure::Journal(err)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Journal(err) => write!(f, "pending moves: {err}"),
            Failure::Catalog(err) => write!(f, "library: {err}"),
        }
    }
}

pub(crate) fn path() -> PathBuf {
    Library::db_path().with_file_name("pending-moves.db")
}

pub(crate) fn save(path: &Path, records: &VecDeque<MoveRecord>) -> rusqlite::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    // A separate database can accept completions while the main catalog is locked.
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(1))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    for r in records {
        tx.execute(
            "INSERT INTO pending (video_id, source_path, source_key, target_path, target_key, folder_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![r.id, r.from, r.source_key, r.to, r.target_key, r.folder_id],
        )?;
    }
    tx.commit()
}

/// Moves an unreadable journal aside, so scanning can go on without it.
/// SQLite's side files go with it: a leftover rollback journal would be
/// played into the next journal created under this name.
pub(crate) fn set_aside(path: &Path) {
    let aside = path.with_extension(format!("db.bad-{}", crate::history::now_secs()));
    if let Err(err) = std::fs::rename(path, &aside) {
        eprintln!("Couldn't move the pending library moves aside: {err}");
        return;
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        let side = with_suffix(path, suffix);
        if side.exists() && std::fs::rename(&side, with_suffix(&aside, suffix)).is_err() {
            let _ = std::fs::remove_file(&side);
        }
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Replays in order before scanning the destination paths. A record already
/// applied before a crash is harmless because its source identity has changed.
pub(crate) fn recover(path: &Path, lib: &Library) -> Result<bool, Failure> {
    if !path.exists() {
        return Ok(true);
    }
    let mut db = Connection::open(path)?;
    db.busy_timeout(MOVE_WAIT)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // A save cut short (a full disk, a killed process) can leave the file
    // without its table: that just means nothing is pending.
    tx.execute_batch(SCHEMA)?;
    let records = {
        let mut q = tx.prepare(
            "SELECT seq, video_id, source_path, source_key, target_path, target_key, folder_id
             FROM pending ORDER BY seq LIMIT ?1",
        )?;
        q.query_map([REPLAY_BATCH as i64], |row| Ok((row.get::<_, i64>(0)?, MoveRecord {
            id: row.get(1)?, from: row.get(2)?, source_key: row.get(3)?,
            to: row.get(4)?, target_key: row.get(5)?, folder_id: row.get(6)?,
        })))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut finished = records.len() < REPLAY_BATCH;
    let deadline = Instant::now() + Duration::from_millis(25);
    for (seq, record) in records {
        if Instant::now() >= deadline {
            finished = false;
            break;
        }
        match lib.apply_move(&record, MOVE_WAIT) {
            Ok(()) => {}
            Err(err) if busy(&err) => {
                finished = false;
                break;
            }
            // One record the catalog won't take mustn't hold up the rest, or
            // every later scan. The next scan finds the file where it is.
            Err(err) if rejected(&err) => eprintln!("Dropping a pending library move that can't be applied: {err}"),
            // A full disk or a read-only library: keep every record (the
            // transaction rolls back) and try again with a later scan.
            Err(err) => return Err(Failure::Catalog(err)),
        }
        tx.execute("DELETE FROM pending WHERE seq = ?1", [seq])?;
    }
    tx.commit()?;
    Ok(finished)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_damaged_journal_is_given_up() {
        let err = |code| rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None);
        assert!(Failure::Journal(err(rusqlite::ffi::SQLITE_NOTADB)).journal_damaged());
        assert!(Failure::Journal(err(rusqlite::ffi::SQLITE_CORRUPT)).journal_damaged());
        // A full disk or a damaged catalog keeps the journal for a later try.
        assert!(!Failure::Journal(err(rusqlite::ffi::SQLITE_FULL)).journal_damaged());
        assert!(!Failure::Catalog(err(rusqlite::ffi::SQLITE_CORRUPT)).journal_damaged());
        assert!(Failure::Catalog(err(rusqlite::ffi::SQLITE_BUSY)).busy());
        assert!(rejected(&err(rusqlite::ffi::SQLITE_CONSTRAINT)));
        assert!(!rejected(&err(rusqlite::ffi::SQLITE_FULL)));
        assert!(!rejected(&err(rusqlite::ffi::SQLITE_READONLY)));
    }

    #[test]
    fn a_journal_without_its_table_is_treated_as_empty() {
        let dir = std::env::temp_dir().join(format!("tinyplayer-journal-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lib = Library::open(&dir.join("library.db")).unwrap();
        let journal = dir.join("pending-moves.db");
        std::fs::write(&journal, b"").unwrap();
        assert!(recover(&journal, &lib).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_journal_can_be_set_aside() {
        let dir = std::env::temp_dir().join(format!("tinyplayer-journal-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lib = Library::open(&dir.join("library.db")).unwrap();
        let journal = dir.join("pending-moves.db");
        std::fs::write(&journal, b"this is not a database file, just some text").unwrap();
        std::fs::write(dir.join("pending-moves.db-journal"), b"stale").unwrap();
        assert!(recover(&journal, &lib).unwrap_err().journal_damaged());
        set_aside(&journal);
        assert!(!dir.join("pending-moves.db-journal").exists());
        assert!(!journal.exists());
        assert!(recover(&journal, &lib).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

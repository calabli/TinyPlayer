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

/// Replays in order before scanning the destination paths. A record already
/// applied before a crash is harmless because its source identity has changed.
/// Moves an unreadable journal aside, so scanning can go on without it.
pub(crate) fn set_aside(path: &Path) {
    let aside = path.with_extension(format!("db.bad-{}", crate::history::now_secs()));
    if let Err(err) = std::fs::rename(path, &aside) {
        eprintln!("Couldn't move the pending library moves aside: {err}");
    }
}

pub(crate) fn recover(path: &Path, lib: &Library) -> rusqlite::Result<bool> {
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
            Err(err) => eprintln!("Dropping a pending library move that can't be applied: {err}"),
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
        assert!(recover(&journal, &lib).is_err());
        set_aside(&journal);
        assert!(!journal.exists());
        assert!(recover(&journal, &lib).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

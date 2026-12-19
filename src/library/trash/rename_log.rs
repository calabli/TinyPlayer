//! A durable row covers the interval between a disk rename and catalog commit.
//! Only retire operations after the catalog transaction has committed.
use super::*;

pub(super) struct RenameLog(rusqlite::Connection);

impl RenameLog {
    pub(super) fn open(lib: &Library) -> io::Result<Self> {
        let db = lib.db.path().filter(|s| !s.is_empty()).ok_or(io::ErrorKind::InvalidInput)?;
        let mut log = rusqlite::Connection::open(Path::new(db).with_extension("bin-renames.db")).map_err(to_io)?;
        let tx = log.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(to_io)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS operations (
            id INTEGER PRIMARY KEY AUTOINCREMENT, stored TEXT NOT NULL UNIQUE,
            original TEXT NOT NULL, identity TEXT NOT NULL, restoring INTEGER NOT NULL,
            created_at INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT
        )",
        )
        .map_err(to_io)?;
        if tx.table_exists(None, "renames").map_err(to_io)? {
            tx.execute_batch(
                "INSERT INTO operations(stored,original,identity,restoring,created_at)
                SELECT stored,original,identity,restoring,0 FROM renames;
                DROP TABLE renames;",
            )
            .map_err(to_io)?;
        }
        tx.commit().map_err(to_io)?;
        Ok(Self(log))
    }

    pub(super) fn prepare(
        &self,
        stored: &Path,
        original: &Path,
        identity: &str,
        restoring: bool,
    ) -> io::Result<i64> {
        self.0
            .execute(
                "INSERT INTO operations(stored,original,identity,restoring,created_at) VALUES (?1,?2,?3,?4,?5)",
                params![display_path(stored), display_path(original), identity, restoring, now_secs()],
            )
            .map_err(to_io)?;
        Ok(self.0.last_insert_rowid())
    }

    pub(super) fn pending(&self, stored: &str) -> io::Result<bool> {
        self.0
            .query_row("SELECT EXISTS(SELECT 1 FROM operations WHERE stored=?1)", [stored], |r| r.get(0))
            .map_err(to_io)
    }

    pub(super) fn forget(&self, id: i64) {
        if let Err(err) = self.0.execute("DELETE FROM operations WHERE id=?1", [id]) {
            eprintln!("Cannot retire bin operation {id}: {err}");
        }
    }
}

impl Library {
    pub(crate) fn pending_bin_paths(&self) -> io::Result<std::collections::HashSet<String>> {
        let log = RenameLog::open(self)?;
        log.0
            .prepare("SELECT original FROM operations")
            .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
            .map_err(to_io)
    }

    // Caller owns the cross-window lock. Keep a failed operation for a later scan.
    pub(super) fn recover_renames_locked(&self) -> io::Result<bool> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let log = RenameLog::open(self)?;
        let rows = log
            .0
            .prepare("SELECT id,stored,original,identity,restoring FROM operations ORDER BY id")
            .map_err(to_io)?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            })
            .map_err(to_io)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(to_io)?;
        let mut retired = Vec::new();
        let mut complete = true;
        for (id, stored, original, identity, restoring) in rows {
            let in_bin: bool = tx
                .query_row("SELECT EXISTS(SELECT 1 FROM trash WHERE stored=?1)", [&stored], |r| r.get(0))
                .map_err(to_io)?;
            if in_bin && restoring {
                // A rolled-back restore represents a new retention period, even
                // if the file was already expired before the user restored it.
                tx.execute("UPDATE trash SET deleted_at=?1 WHERE stored=?2", params![now_secs(), stored])
                    .map_err(to_io)?;
            }
            let (stored, original) = (Path::new(&stored), Path::new(&original));
            if in_bin == restoring {
                let (from, to) = if restoring { (original, stored) } else { (stored, original) };
                if !crate::file_identity::file(to).is_ok_and(|actual| actual == identity) {
                    let result = crate::file_identity::file(from).and_then(|actual| {
                        if actual != identity {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        crate::file_move::rename_exclusive(from, to)
                    });
                    if let Err(err) = result {
                        complete = false;
                        log.0
                            .execute(
                                "UPDATE operations SET attempts=attempts+1,last_error=?1 WHERE id=?2",
                                params![err.to_string(), id],
                            )
                            .map_err(to_io)?;
                        eprintln!("Bin operation {id} deferred: {err}");
                        continue;
                    }
                }
            }
            retired.push(id);
        }
        tx.commit().map_err(to_io)?;
        for id in retired {
            log.forget(id);
        }
        Ok(complete)
    }
}

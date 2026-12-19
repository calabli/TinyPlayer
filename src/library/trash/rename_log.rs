//! Independent log for the gap between a filesystem rename and catalog commit.
//! Always acquire the catalog write transaction before accessing this log.
use super::*;

pub(super) struct RenameLog(rusqlite::Connection);

impl RenameLog {
    pub(super) fn open(lib: &Library) -> io::Result<Self> {
        let db = lib.db.path().filter(|s| !s.is_empty()).ok_or(io::ErrorKind::InvalidInput)?;
        let log = rusqlite::Connection::open(Path::new(db).with_extension("bin-renames.db")).map_err(to_io)?;
        log.execute_batch(
            "CREATE TABLE IF NOT EXISTS renames (
            stored TEXT PRIMARY KEY, original TEXT NOT NULL, identity TEXT NOT NULL, restoring INTEGER NOT NULL
        )",
        )
        .map_err(to_io)?;
        Ok(Self(log))
    }

    pub(super) fn prepare(
        &self,
        stored: &Path,
        original: &Path,
        identity: &str,
        restoring: bool,
    ) -> io::Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO renames VALUES (?1,?2,?3,?4)",
                params![display_path(stored), display_path(original), identity, restoring],
            )
            .map_err(to_io)?;
        Ok(())
    }

    pub(super) fn forget(&self, stored: &Path) {
        if let Err(err) = self.0.execute("DELETE FROM renames WHERE stored=?1", [display_path(stored)]) {
            eprintln!("Cannot clear completed bin rename: {err}");
        }
    }
}

impl Library {
    pub(super) fn recover_renames(&self) -> io::Result<()> {
        let _lock = self.purge_lock()?;
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let log = RenameLog::open(self)?;
        let rows = log
            .0
            .prepare("SELECT stored,original,identity,restoring FROM renames")
            .map_err(to_io)?
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, bool>(3)?))
            })
            .map_err(to_io)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(to_io)?;
        for (stored, original, identity, restoring) in rows {
            let in_bin: bool = tx
                .query_row("SELECT EXISTS(SELECT 1 FROM trash WHERE stored=?1)", [&stored], |r| r.get(0))
                .map_err(to_io)?;
            let (stored, original) = (Path::new(&stored), Path::new(&original));
            if in_bin == restoring {
                let (from, to) = if restoring { (original, stored) } else { (stored, original) };
                if !crate::file_identity::file(to).is_ok_and(|id| id == identity) {
                    if !crate::file_identity::file(from).is_ok_and(|id| id == identity) {
                        continue;
                    }
                    if let Err(err) = crate::file_move::rename_exclusive(from, to) {
                        eprintln!("Bin rename recovery deferred: {err}");
                        continue;
                    }
                }
            }
            log.forget(stored);
        }
        tx.commit().map_err(to_io)
    }
}

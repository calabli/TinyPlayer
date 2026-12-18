//! Permanent deletion and reconciliation after an interrupted purge.
use super::*;
use std::time::Duration;

impl Library {
    /// Deletes these videos for good, with their library rows. Returns how
    /// many were deleted and how many couldn't be, such as on a disk that's
    /// unplugged. Ones no longer in the bin count as neither.
    pub fn purge_from_bin(&self, ids: &[i64]) -> (usize, usize) {
        let mut deleted = 0;
        let mut failed = 0;
        for &id in ids {
            // Persist intent before unlinking. Recovery only reconciles missing
            // files, never retries a destructive operation on a reused path.
            match self.db.execute("INSERT OR REPLACE INTO pending_purge SELECT id FROM trash WHERE id = ?1", [id])
            {
                Ok(0) => continue,
                Err(e) => {
                    eprintln!("Cannot journal purge {id}: {e}");
                    failed += 1;
                    continue;
                }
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
                && self.thumb_unused(thumb)
            {
                let _ = std::fs::remove_file(thumb);
            }
        }
        (deleted, failed)
    }

    // The pending marker is durable before this rename. An interrupted purge
    // can put the staged file back without deleting a newly occupied path.
    pub(super) fn purge_stage(entry: &Entry) -> PathBuf {
        let tag = Path::new(&entry.stored).file_name().unwrap_or_default().to_string_lossy();
        let prefix = tag.split('-').next().unwrap_or_default();
        Path::new(&entry.stored).with_file_name(format!(".purging-{}-{prefix}", entry.id))
    }

    fn finish_purge(&self, id: i64, unlink: bool) -> io::Result<Option<Entry>> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let Some((entry, video_id)) = self.bin_entry(id).map_err(to_io)? else { return Ok(None) };
        let stored = Path::new(&entry.stored);
        let stage = Self::purge_stage(&entry);
        if stage.try_exists()? {
            self.verify_stored(&entry, &stage)?;
            crate::file_move::rename_exclusive(&stage, stored)?;
        }
        let identity = match self.verify_stored(&entry, stored) {
            Ok(_) if !unlink => return Ok(None),
            Ok(identity) => Some(identity),
            Err(e) if e.kind() == io::ErrorKind::NotFound && stored.parent().is_some_and(Path::is_dir) => None,
            Err(e) => return Err(e),
        };
        // SQL failures must leave the recoverable file untouched.
        self.forget_purged(&entry, video_id).map_err(to_io)?;
        if let Some(expected) = identity {
            crate::file_move::rename_exclusive(stored, &stage)?;
            let result = crate::file_identity::file(&stage).and_then(|actual| {
                if actual != expected {
                    return Err(io::Error::other("Recycle bin entry changed during purge"));
                }
                std::fs::remove_file(&stage)
            });
            if let Err(err) = result {
                crate::file_move::rename_exclusive(&stage, stored)?;
                return Err(err);
            }
        }
        if let Err(err) = tx.commit() {
            // The physical deletion succeeded. The durable marker survives rollback.
            eprintln!("Purge {id} needs database cleanup: {err}");
        }
        Ok(Some(entry))
    }

    pub(super) fn recover_purges(&self) {
        let ids: Vec<i64> = self
            .db
            .prepare("SELECT id FROM pending_purge")
            .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_else(|e| {
                eprintln!("Cannot read pending purges: {e}");
                Vec::new()
            });
        for id in ids {
            if let Err(err) = self.finish_purge(id, false) {
                eprintln!("Couldn't reconcile purge {id}: {err}");
            }
        }
    }

    fn forget_purged(&self, entry: &Entry, video_id: Option<i64>) -> rusqlite::Result<()> {
        let tx = &self.db;
        tx.execute("DELETE FROM trash_identity WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM pending_purge WHERE id = ?1", [entry.id])?;
        tx.execute("DELETE FROM trash WHERE id = ?1 AND stored = ?2", params![entry.id, entry.stored])?;
        if let Some(video) = video_id {
            let removed = tx.execute(
                "DELETE FROM videos WHERE id = ?1 AND missing = ?2 AND path = ?3",
                params![video, IN_BIN, entry.stored],
            )?;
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
        let ids: Vec<i64> = self
            .db
            .prepare("SELECT id FROM trash JOIN trash_identity USING(id) WHERE deleted_at < ?1")
            .and_then(|mut q| q.query_map([cutoff], |r| r.get(0))?.collect())
            .unwrap_or_else(|e| {
                eprintln!("Cannot read expired entries: {e}");
                Vec::new()
            });
        self.purge_from_bin(&ids).0
    }
}

/// Empties expired videos in the background, on a connection of its own.
pub fn purge_expired_in_background(days: u32) {
    if let Err(error) = std::thread::Builder::new().name("recycle-bin".into()).spawn(move || {
        // Startup has enough to do first.
        std::thread::sleep(Duration::from_secs(5));
        match Library::open(&Library::db_path()) {
            Ok(lib) => {
                lib.recover_purges();
                lib.purge_expired(days);
            }
            Err(e) => eprintln!("Cannot open recycle bin: {e}"),
        }
    }) {
        eprintln!("Cannot start recycle bin cleanup: {error}");
    }
}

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
            match self.purge_one(id) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(err) => {
                    eprintln!("Couldn't purge recycle bin item {id}: {err}");
                    failed += 1;
                    continue;
                }
            }
            deleted += 1;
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

    // pending_purge is intent only (including pre-upgrade rows). Only a
    // committed staged_purge proves that a verified file entered staging.
    pub(crate) fn purge_one(&self, id: i64) -> io::Result<bool> {
        if self
            .db
            .execute("INSERT OR IGNORE INTO pending_purge SELECT id FROM trash WHERE id=?1", [id])
            .map_err(to_io)?
            == 0
        {
            if self.bin_entry(id).map_err(to_io)?.is_none() {
                return Ok(false);
            }
            self.reconcile_purge(id)?;
            self.db.execute("INSERT INTO pending_purge SELECT id FROM trash WHERE id=?1", [id]).map_err(to_io)?;
        }
        let result = self.stage_purge(id).and_then(|()| self.unlink_staged(id));
        if result.is_err()
            && let Err(err) = self.reconcile_purge(id)
        {
            eprintln!("Recovery deferred for purge {id}: {err}");
        }
        result
    }

    pub(super) fn stage_purge(&self, id: i64) -> io::Result<()> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let (entry, _) = self.bin_entry(id).map_err(to_io)?.ok_or(io::ErrorKind::NotFound)?;
        let stored = Path::new(&entry.stored);
        let expected = self.verify_stored(&entry, stored, true)?;
        let stage = Self::purge_stage(&entry);
        tx.execute("INSERT INTO staged_purge VALUES (?1)", [id]).map_err(to_io)?;
        tx.execute("INSERT OR IGNORE INTO pending_purge VALUES (?1)", [id]).map_err(to_io)?;
        crate::file_move::rename_exclusive(stored, &stage)?;
        let result = crate::file_identity::file(&stage).and_then(|actual| {
            if actual != expected {
                return Err(io::ErrorKind::InvalidData.into());
            }
            tx.commit().map_err(to_io)
        });
        if let Err(err) = result {
            crate::file_move::rename_exclusive(&stage, stored)?;
            return Err(err);
        }
        Ok(())
    }

    fn unlink_staged(&self, id: i64) -> io::Result<bool> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let Some((entry, video_id)) = self.bin_entry(id).map_err(to_io)? else { return Ok(false) };
        let stage = Self::purge_stage(&entry);
        self.verify_stored(&entry, &stage, true)?;
        if tx.execute("DELETE FROM staged_purge WHERE id=?1", [id]).map_err(to_io)? != 1 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // Execute all fallible catalog statements before the irreversible step.
        self.forget_purged(&entry, video_id).map_err(to_io)?;
        std::fs::remove_file(&stage)?;
        if let Err(err) = tx.commit() {
            eprintln!("Purge {id} needs database cleanup: {err}");
        }
        if let Some(thumb) = entry.thumb.as_deref()
            && self.thumb_unused(thumb)
        {
            let _ = std::fs::remove_file(thumb);
        }
        Ok(true)
    }

    fn reconcile_purge(&self, id: i64) -> io::Result<()> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let staged = tx.execute("DELETE FROM staged_purge WHERE id=?1", [id]).map_err(to_io)? == 1;
        tx.execute("DELETE FROM pending_purge WHERE id=?1", [id]).map_err(to_io)?;
        if let Some((entry, video_id)) = self.bin_entry(id).map_err(to_io)? {
            let stored = Path::new(&entry.stored);
            let stage = Self::purge_stage(&entry);
            if stage.try_exists()? {
                self.verify_stored(&entry, &stage, false)?;
                crate::file_move::rename_exclusive(&stage, stored)?;
            } else if staged && !stored.try_exists()? {
                if !stored.parent().is_some_and(Path::is_dir) {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.forget_purged(&entry, video_id).map_err(to_io)?;
            }
        }
        tx.commit().map_err(to_io)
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
            if let Err(err) = self.reconcile_purge(id) {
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

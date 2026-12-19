//! Permanent deletion and reconciliation after an interrupted purge.
use super::*;
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub(crate) enum PurgeOutcome {
    Deleted,
    Missing,
    CleanupPending,
}

impl Library {
    // SQLite transactions do not span all filesystem phases. The OS releases
    // this sidecar lock even when the process exits unexpectedly.
    pub(super) fn purge_lock(&self) -> io::Result<std::fs::File> {
        let path = self.db.path().filter(|p| !p.is_empty()).ok_or(io::ErrorKind::InvalidInput)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(Path::new(path).with_extension("bin.lock"))?;
        for delay in [10, 20, 40, 80, 160] {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(delay)),
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        lock.try_lock().map_err(io::Error::from)?;
        Ok(lock)
    }

    /// Deletes these videos for good, with their library rows. Returns how
    /// many were deleted and how many couldn't be, such as on a disk that's
    /// unplugged. Ones no longer in the bin count as neither.
    #[cfg(test)]
    pub fn purge_from_bin(&self, ids: &[i64]) -> (usize, usize) {
        self.purge_batch(ids, None)
    }

    fn purge_batch(&self, ids: &[i64], cutoff: Option<i64>) -> (usize, usize) {
        let mut deleted = 0;
        let mut failed = 0;
        for &id in ids {
            match self.purge_checked(id, cutoff) {
                Ok(PurgeOutcome::Deleted) => {}
                Ok(PurgeOutcome::CleanupPending) => {
                    failed += 1;
                    continue;
                }
                Ok(PurgeOutcome::Missing) => continue,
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
    pub(crate) fn purge_one(&self, id: i64) -> io::Result<PurgeOutcome> {
        self.purge_checked(id, None)
    }

    fn purge_checked(&self, id: i64, cutoff: Option<i64>) -> io::Result<PurgeOutcome> {
        let _guard = self.purge_lock()?;
        if let Some(limit) = cutoff {
            let Some((entry, _)) = self.bin_entry(id).map_err(to_io)? else { return Ok(PurgeOutcome::Missing) };
            if entry.deleted_at >= limit || RenameLog::open(self)?.pending(&entry.stored)? {
                return Ok(PurgeOutcome::Missing);
            }
        }
        if self
            .db
            .execute("INSERT OR IGNORE INTO pending_purge SELECT id FROM trash WHERE id=?1", [id])
            .map_err(to_io)?
            == 0
        {
            if self.bin_entry(id).map_err(to_io)?.is_none() {
                return Ok(PurgeOutcome::Missing);
            }
            self.reconcile_purge(id)?;
            if self.bin_entry(id).map_err(to_io)?.is_none() {
                return Ok(PurgeOutcome::Deleted);
            }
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
        // Keep the attempt number across rollbacks of the unlink phase. A
        // directory with unknown ownership must never block a subsequent retry.
        tx.execute(
            "INSERT INTO purge_attempts VALUES (?1, 1)
            ON CONFLICT(id) DO UPDATE SET attempt=attempt+1",
            [id],
        )
        .map_err(to_io)?;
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

    fn payload_path(&self, stage: &Path, id: i64) -> io::Result<PathBuf> {
        let attempt: i64 = self
            .db
            .query_row("SELECT attempt FROM purge_attempts WHERE id=?1", [id], |row| row.get(0))
            .optional()
            .map_err(to_io)?
            .unwrap_or(1);
        // Existing v0.1.64 journals used an unnumbered staging directory.
        let extension = if attempt == 1 { "private".to_owned() } else { format!("private-{attempt}") };
        Ok(stage.with_extension(extension).join("payload"))
    }

    fn unlink_staged(&self, id: i64) -> io::Result<PurgeOutcome> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let Some((entry, video_id)) = self.bin_entry(id).map_err(to_io)? else { return Ok(PurgeOutcome::Missing) };
        let stage = Self::purge_stage(&entry);
        let expected = self.verify_stored(&entry, &stage, true)?;
        if tx.execute("DELETE FROM staged_purge WHERE id=?1", [id]).map_err(to_io)? != 1 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // Execute all fallible catalog statements before the irreversible step.
        let payload = self.payload_path(&stage, id)?;
        self.forget_purged(&entry, video_id).map_err(to_io)?;
        unlink_checked(&stage, &expected, &payload)?;
        if let Err(err) = tx.commit() {
            eprintln!("Purge {id} needs database cleanup: {err}");
            if let Err(e) = self.db.execute("INSERT OR IGNORE INTO deleted_purge VALUES (?1)", [id]) {
                eprintln!("Cannot confirm unlink for {id}; retaining catalog data: {e}");
            }
            return Ok(PurgeOutcome::CleanupPending);
        }
        if let Some(thumb) = entry.thumb.as_deref()
            && self.thumb_unused(thumb)
        {
            let _ = std::fs::remove_file(thumb);
        }
        Ok(PurgeOutcome::Deleted)
    }

    pub(super) fn reconcile_purge(&self, id: i64) -> io::Result<()> {
        let tx = self.write_transaction(BUSY_TIMEOUT).map_err(to_io)?;
        let deleted = tx.execute("DELETE FROM deleted_purge WHERE id=?1", [id]).map_err(to_io)? == 1;
        let staged = tx.execute("DELETE FROM staged_purge WHERE id=?1", [id]).map_err(to_io)? == 1;
        tx.execute("DELETE FROM pending_purge WHERE id=?1", [id]).map_err(to_io)?;
        if let Some((entry, video_id)) = self.bin_entry(id).map_err(to_io)? {
            let stored = Path::new(&entry.stored);
            let stage = Self::purge_stage(&entry);
            let private = self.payload_path(&stage, id)?;
            // Old releases left no proof of ownership of the containing
            // directory. Recover only a verified payload and leave the directory alone.
            if staged && !stage.try_exists()? && private.try_exists()? {
                if !private.parent().unwrap().symlink_metadata()?.is_dir() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.verify_stored(&entry, &private, false)?;
                crate::file_move::rename_exclusive(&private, &stage)?;
            }

            if stage.try_exists()? {
                self.verify_stored(&entry, &stage, false)?;
                crate::file_move::rename_exclusive(&stage, stored)?;
                tx.execute("UPDATE trash SET deleted_at=?1 WHERE id=?2", params![now_secs(), id])
                    .map_err(to_io)?;
            } else if staged && !stored.try_exists()? {
                if !deleted {
                    // Absence alone cannot distinguish a crash from an external move.
                    return Err(io::Error::new(io::ErrorKind::NotFound, "Unconfirmed purge; keeping metadata"));
                }
                if !stored.parent().is_some_and(Path::is_dir) {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.forget_purged(&entry, video_id).map_err(to_io)?;
            }
        }
        tx.commit().map_err(to_io)
    }

    pub(crate) fn recover_bin(&self) -> io::Result<bool> {
        let _guard = self.purge_lock()?;
        let renames = self.recover_renames_locked()?;
        Ok(self.recover_purges_locked()? && renames)
    }

    #[cfg(test)]
    pub(super) fn recover_purges(&self) {
        let _ = self.recover_bin();
    }

    fn recover_purges_locked(&self) -> io::Result<bool> {
        let ids: Vec<i64> = self
            .db
            .prepare("SELECT id FROM pending_purge")
            .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
            .map_err(to_io)?;
        let mut complete = true;
        for id in ids {
            if let Err(err) = self.reconcile_purge(id) {
                eprintln!("Couldn't reconcile purge {id}: {err}");
                complete = false;
            }
        }
        Ok(complete)
    }

    fn forget_purged(&self, entry: &Entry, video_id: Option<i64>) -> rusqlite::Result<()> {
        let tx = &self.db;
        tx.execute("DELETE FROM purge_attempts WHERE id = ?1", [entry.id])?;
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
        self.purge_batch(&ids, Some(cutoff)).0
    }
}

#[cfg(unix)]
fn unlink_checked(stage: &Path, expected: &str, payload: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = payload.parent().unwrap();
    std::fs::DirBuilder::new().mode(0o700).create(dir)?;
    let owned = same_file::Handle::from_path(dir)?;
    let result = (|| {
        crate::file_move::rename_exclusive(stage, payload)?;
        let deleted = crate::file_identity::file(payload).and_then(|actual| {
            if actual != expected {
                return Err(io::ErrorKind::InvalidData.into());
            }
            std::fs::remove_file(payload)
        });
        if deleted.is_err() {
            crate::file_move::rename_exclusive(payload, stage)?;
        }
        deleted
    })();
    if same_file::Handle::from_path(dir).is_ok_and(|current| current == owned) {
        let _ = std::fs::remove_dir(dir);
    }
    result
}

#[cfg(windows)]
fn unlink_checked(stage: &Path, expected: &str, _payload: &Path) -> io::Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let file = std::fs::OpenOptions::new()
        .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(stage)?;
    if crate::file_identity::file(stage)? != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the non-delete-shared handle pins the verified file for this call.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_after_catalog_checks_is_not_unlinked() {
        let dir = std::env::temp_dir().join(format!("tp-final-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stage = dir.join("stage");
        std::fs::write(&stage, b"real").unwrap();
        let identity = crate::file_identity::file(&stage).unwrap();
        std::fs::rename(&stage, dir.join("backup")).unwrap();
        std::fs::write(&stage, b"fake").unwrap();
        assert!(unlink_checked(&stage, &identity, &dir.join("private/payload")).is_err());
        assert_eq!(std::fs::read(stage).unwrap(), b"fake");
    }
}

//! Where a copy to another disk grows until it's known to be good. A crash
//! would leave it there for good, hidden and as big as the video, so each
//! folder is written down first and the next start removes what was left.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const PREFIX: &str = ".tinyplayer-move-";
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Holds one small file for each staging folder in use, with its path in it.
fn records_dir() -> PathBuf {
    crate::history::data_dir().join("moving")
}

/// Its file stays locked while the copy is under way, which tells a folder
/// that's in use, maybe by another window, from one that was left behind.
struct Record {
    path: PathBuf,
    file: File,
}

impl Record {
    /// None if the name is taken, or a clean-up got hold of it first.
    fn write(records: &Path, name: &str, staging: &Path) -> io::Result<Option<Self>> {
        // A path that isn't text can't be written down. It's left out then.
        let text = staging.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(records)?;
        let path = records.join(name);
        let mut file = match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(e) => return Err(e),
        };
        match file.try_lock() {
            Ok(()) if path.exists() => {}
            Ok(()) | Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => {
                let _ = fs::remove_file(&path);
                return Err(e);
            }
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(Some(Self { path, file }))
    }

    fn remove(self) {
        let _ = fs::remove_file(&self.path);
        drop(self.file);
    }
}

pub(super) struct Staging {
    path: PathBuf,
    record: Option<Record>,
}

impl Staging {
    pub(super) fn new(dir: &Path) -> io::Result<Self> {
        Self::recorded_in(dir, &records_dir())
    }

    fn recorded_in(dir: &Path, records: &Path) -> io::Result<Self> {
        loop {
            let name = format!("{PREFIX}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = dir.join(&name);
            let record = match Record::write(records, &name[1..], &path) {
                Ok(None) => continue,
                Ok(record) => record,
                // The move matters more than tidying up after a crash.
                Err(err) => {
                    eprintln!("A move that's cut short won't be cleaned up: {err}");
                    None
                }
            };
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&path)
            };
            #[cfg(not(unix))]
            let created = fs::create_dir(&path);
            match created {
                Ok(()) => return Ok(Self { path, record }),
                Err(e) => {
                    // Not ours, whatever is there: nothing may be cleaned up for it.
                    if let Some(record) = record {
                        record.remove();
                    }
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e);
                    }
                }
            }
        }
    }

    pub(super) fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // One that can't go now, on a disk that was pulled out say, stays
        // written down for the next start.
        if gone(fs::remove_dir_all(&self.path)) && let Some(record) = self.record.take() {
            record.remove();
        }
    }
}

fn gone(removed: io::Result<()>) -> bool {
    match removed {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// Removes the unfinished copies of moves that were cut short. The originals
/// are where they were: those only go once their copy has left its folder.
pub fn clear_leftovers() {
    clear_recorded(&records_dir());
}

fn clear_recorded(records: &Path) {
    let Ok(entries) = fs::read_dir(records) else { return };
    for entry in entries.flatten() {
        if let Err(err) = clear_one(&entry.path()) {
            eprintln!("Cannot clear an unfinished move: {err}");
        }
    }
}

fn clear_one(path: &Path) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        // Another window is still copying.
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let mut text = String::new();
    file.rewind()?;
    file.read_to_string(&mut text)?;
    let staging = Path::new(&text);
    let ours = staging.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PREFIX));
    if ours {
        // Its disk isn't connected: it may be next time.
        if !staging.parent().is_some_and(Path::is_dir) {
            return Ok(());
        }
        // Never through a link.
        let is_folder = fs::symlink_metadata(staging).is_ok_and(|m| m.is_dir());
        if is_folder && let Err(e) = fs::remove_dir_all(staging) && e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
    }
    let removed = fs::remove_file(path);
    drop(file);
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn a_crashed_copy_is_removed_at_the_next_start_and_a_running_one_is_not() {
        let dir = TestDir::new("staging");
        let (target, records) = (dir.join("target"), dir.join("records"));
        fs::create_dir(&target).unwrap();
        fs::write(target.join("own.mp4"), b"kept").unwrap();
        let running = Staging::recorded_in(&target, &records).unwrap();
        fs::write(running.join("file"), b"half").unwrap();

        // The lock goes with the process, its folder and record stay.
        let mut crashed = Staging::recorded_in(&target, &records).unwrap();
        fs::write(crashed.join("file"), b"half").unwrap();
        let left = crashed.path.clone();
        drop(crashed.record.take());
        std::mem::forget(crashed);

        clear_recorded(&records);
        assert!(!left.exists());
        assert_eq!(fs::read(running.join("file")).unwrap(), b"half");
        assert_eq!(fs::read(target.join("own.mp4")).unwrap(), b"kept");
        assert_eq!(fs::read_dir(&records).unwrap().count(), 1);

        drop(running);
        assert_eq!(fs::read_dir(&records).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
    }

    #[test]
    fn a_disk_that_is_away_keeps_its_record_and_nothing_else_is_ever_removed() {
        let dir = TestDir::new("staging-away");
        let records = dir.join("records");
        fs::create_dir(&records).unwrap();
        let away = dir.join("away").join(format!("{PREFIX}1-1"));
        fs::write(records.join("away"), away.to_str().unwrap()).unwrap();
        let mine = dir.join("mine");
        fs::create_dir(&mine).unwrap();
        fs::write(records.join("damaged"), mine.to_str().unwrap()).unwrap();
        fs::write(records.join("empty"), b"").unwrap();

        clear_recorded(&records);
        assert!(records.join("away").exists() && !records.join("damaged").exists() && !records.join("empty").exists());
        assert!(mine.exists());

        fs::create_dir_all(&away).unwrap();
        clear_recorded(&records);
        assert!(!away.exists() && !records.join("away").exists());
    }
}

//! Temporary folders for tests.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A folder of a test's own, deleted with everything in it when it goes out of
/// scope, so also when the test fails.
///
/// Declare it before whatever opens files in it: locals drop in reverse order,
/// and Windows can't delete a file that is still open.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(name: &str) -> Self {
        Self::within(&std::env::temp_dir(), name)
    }

    /// In `parent` instead of the system's temporary folder.
    pub fn within(parent: &Path, name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("tinyplayer-test-{}-{n}-{name}", std::process::id()));
        // A killed run may have left one, and its process ID can come round again.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// The same folder with links resolved, as the library stores paths.
    pub fn resolved(mut self) -> Self {
        self.0 = crate::library::display_path(&self.0.canonicalize().unwrap()).into();
        self
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("Left behind {}: {e}", self.0.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_goes_away_even_when_the_test_fails() {
        let dir = TestDir::new("drop");
        let path = dir.to_path_buf();
        std::fs::write(dir.join("a"), b"x").unwrap();
        let failed = std::thread::spawn(move || {
            let _dir = dir;
            panic!("expected");
        });
        assert!(failed.join().is_err());
        assert!(!path.exists());
    }
}

//! What a copy to another disk keeps besides the contents: its dates, its
//! permissions and, on macOS, its Finder tags and comments. A disk that
//! can't hold some of it is no reason to stop a move.

use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::path::Path;

/// Gives the file `to` what `from` has.
pub(super) fn keep_file(from: &Path, to: &Path, meta: &Metadata) {
    keep(from, to, meta, OpenOptions::new().write(true).open(to));
}

/// Gives the folder `to` what `from` has, once everything is in it.
pub(super) fn keep_folder(from: &Path, to: &Path, meta: &Metadata) {
    #[cfg(windows)]
    let opened = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};
        OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(to)
    };
    #[cfg(not(windows))]
    let opened = File::open(to);
    keep(from, to, meta, opened);
}

fn keep(from: &Path, to: &Path, meta: &Metadata, opened: io::Result<File>) {
    #[cfg(target_os = "macos")]
    copy_attributes(from, to);
    // The dates come after everything that could count as a change.
    if let Err(err) = opened.and_then(|file| file.set_times(times(meta))) {
        eprintln!("A moved copy has new dates: {err}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A folder its owner can't write in couldn't be moved into place.
        let mode = meta.permissions().mode() & 0o777 | if meta.is_dir() { 0o700 } else { 0 };
        let _ = std::fs::set_permissions(to, PermissionsExt::from_mode(mode));
    }
    #[cfg(windows)]
    copy_flags(to, meta);
    #[cfg(not(target_os = "macos"))]
    let _ = from;
}

fn times(meta: &Metadata) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    #[cfg(target_os = "macos")]
    if let Ok(created) = meta.created() {
        times = std::os::darwin::fs::FileTimesExt::set_created(times, created);
    }
    #[cfg(windows)]
    if let Ok(created) = meta.created() {
        times = std::os::windows::fs::FileTimesExt::set_created(times, created);
    }
    times
}

/// Extended attributes: tags, comments, where a file was downloaded from. Not
/// the access list or the "locked" flag, which could keep the copy from being
/// moved into place.
#[cfg(target_os = "macos")]
fn copy_attributes(from: &Path, to: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (Ok(from), Ok(to)) = (CString::new(from.as_os_str().as_bytes()), CString::new(to.as_os_str().as_bytes())) else { return };
    // SAFETY: both paths are NUL-terminated and live through the call, which
    // takes a null state.
    let rc = unsafe { libc::copyfile(from.as_ptr(), to.as_ptr(), std::ptr::null_mut(), libc::COPYFILE_XATTR | libc::COPYFILE_NOFOLLOW) };
    if rc != 0 {
        eprintln!("A moved copy lost its tags: {}", io::Error::last_os_error());
    }
}

/// Hidden and system files stay so. Read-only doesn't come along: such a copy
/// couldn't be cleaned up everywhere if the move fails after it.
#[cfg(windows)]
fn copy_flags(to: &Path, meta: &Metadata) {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW};
    use windows::core::PCWSTR;
    let kept = FILE_FLAGS_AND_ATTRIBUTES(meta.file_attributes()) & (FILE_ATTRIBUTE_ARCHIVE | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
    if (kept & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM)).0 == 0 {
        return;
    }
    let Ok(to) = std::path::absolute(to) else { return };
    let wide: Vec<u16> = to.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path is NUL-terminated and lives through the call.
    if let Err(err) = unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), kept) } {
        eprintln!("A moved copy lost its attributes: {err}");
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(super) fn set_attribute(path: &Path, name: &str, value: &[u8]) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (path, name) = (CString::new(path.as_os_str().as_bytes()).unwrap(), CString::new(name).unwrap());
    // SAFETY: the strings are NUL-terminated and `value` is as long as it says.
    let rc = unsafe { libc::setxattr(path.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
    assert_eq!(rc, 0, "{}", io::Error::last_os_error());
}

#[cfg(all(test, target_os = "macos"))]
pub(super) fn attribute(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (path, name) = (CString::new(path.as_os_str().as_bytes()).unwrap(), CString::new(name).unwrap());
    let mut value = vec![0u8; 256];
    // SAFETY: the strings are NUL-terminated and `value` is as long as it says.
    let len = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), value.len(), 0, 0) };
    value.truncate(usize::try_from(len).ok()?);
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn a_copy_keeps_dates_and_permissions() {
        let dir = TestDir::new("metadata");
        let (from, to) = (dir.join("a.mp4"), dir.join("b.mp4"));
        fs::write(&from, b"video").unwrap();
        fs::write(&to, b"video").unwrap();
        let (created, modified) = (UNIX_EPOCH + Duration::from_secs(1_000_000_000), UNIX_EPOCH + Duration::from_secs(1_100_000_000));
        let times = FileTimes::new().set_modified(modified);
        #[cfg(target_os = "macos")]
        let times = std::os::darwin::fs::FileTimesExt::set_created(times, created);
        #[cfg(windows)]
        let times = std::os::windows::fs::FileTimesExt::set_created(times, created);
        OpenOptions::new().write(true).open(&from).unwrap().set_times(times).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&from, std::os::unix::fs::PermissionsExt::from_mode(0o440)).unwrap();

        keep_file(&from, &to, &fs::metadata(&from).unwrap());
        let kept = fs::metadata(&to).unwrap();
        assert_eq!(kept.modified().unwrap(), modified);
        if cfg!(any(target_os = "macos", windows)) {
            assert_eq!(kept.created().unwrap(), created);
        }
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&kept.permissions()) & 0o777, 0o440);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_keeps_finder_tags_and_folders_stay_writable() {
        let dir = TestDir::new("tags");
        let (from, to) = (dir.join("a"), dir.join("b"));
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        set_attribute(&from, "user.test", b"kept");
        fs::set_permissions(&from, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
        keep_folder(&from, &to, &fs::metadata(&from).unwrap());
        assert_eq!(attribute(&to, "user.test").as_deref(), Some(&b"kept"[..]));
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&to).unwrap().permissions()) & 0o777, 0o755);
        fs::set_permissions(&from, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
}

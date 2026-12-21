//! Persistent identity for recycle-bin entries and short-lived move undo guards.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Stands for the file ID on a file system that has no lasting one.
const NO_ID: &str = "none";

/// Windows makes up FAT and exFAT file IDs from where the directory entry
/// sits, so a rename changes them: size and time have to do there.
#[cfg(windows)]
fn stable_ids(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::GetVolumeInformationByHandleW};
    let mut name = [0u16; 32];
    // SAFETY: file owns the handle throughout the call and name is writable.
    let known = unsafe {
        GetVolumeInformationByHandleW(HANDLE(file.as_raw_handle()), None, None, None, None, Some(&mut name))
    };
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    known.is_err() || !String::from_utf16_lossy(&name[..len]).to_ascii_uppercase().contains("FAT")
}

#[cfg(not(windows))]
fn stable_ids(_: &fs::File) -> bool {
    true
}

/// Whether `path` names the file held open as `source`.
pub fn is_open_file(path: &Path, source: &same_file::Handle) -> io::Result<bool> {
    let found = same_file::Handle::from_path(path)?;
    if stable_ids(found.as_file()) {
        return Ok(&found == source);
    }
    let (a, b) = (found.as_file().metadata()?, source.as_file().metadata()?);
    Ok(a.len() == b.len() && a.modified()? == b.modified()?)
}

#[cfg(unix)]
fn platform_id(_: &Path, meta: &fs::Metadata) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn platform_id(path: &Path, _: &fs::Metadata) -> io::Result<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };
    let file = fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(path)?;
    if !stable_ids(&file) {
        return Ok(format!("0:{NO_ID}"));
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle throughout the call and info is writable.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
    Ok(format!("{}:{}:{}", info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

fn identity(path: &Path, meta: &fs::Metadata) -> io::Result<String> {
    if !meta.is_file() && !meta.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let modified = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(|e| format!("-{}", e.duration().as_nanos()), |d| d.as_nanos().to_string());
    Ok(format!("{}:{}:{}:{}", platform_id(path, meta)?, meta.is_dir(), meta.len(), modified))
}

/// Compares a saved identity with one read now. The device number isn't
/// compared: a disk gets another one each time it's connected.
pub fn same(saved: &str, current: &str) -> bool {
    same_except_mtime(saved, current) && saved.rsplit(':').next() == current.rsplit(':').next()
}

pub fn same_except_mtime(saved: &str, current: &str) -> bool {
    // (file ID without the device, kind, size)
    fn parts(s: &str) -> Option<(&str, &str, &str)> {
        let mut fields = s.rsplitn(4, ':').skip(1);
        let (size, kind, id) = (fields.next()?, fields.next()?, fields.next()?);
        Some((id.split_once(':')?.1, kind, size))
    }
    let (Some(a), Some(b)) = (parts(saved), parts(current)) else { return false };
    (a.0 == b.0 || a.0 == NO_ID || b.0 == NO_ID) && a.1 == b.1 && a.2 == b.2
}

pub fn file(path: &Path) -> io::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    identity(path, &meta)
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    File(String, u64),
    // Never resolve the target. A dangling link is also a valid directory entry.
    Link(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot(std::collections::BTreeMap<PathBuf, Node>);

fn check_cancelled(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) { Err(io::ErrorKind::Interrupted.into()) } else { Ok(()) }
}

impl Snapshot {
    pub fn size(&self, relative: &Path) -> Option<u64> {
        match self.0.get(relative)? {
            Node::File(_, size) => Some(*size),
            Node::Link(_) => None,
        }
    }

    pub fn capture(root: &Path, cancel: &AtomicBool) -> io::Result<Self> {
        let mut entries = std::collections::BTreeMap::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            check_cancelled(cancel)?;
            let path = if relative.as_os_str().is_empty() { root.to_owned() } else { root.join(&relative) };
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_symlink() {
                if relative.as_os_str().is_empty() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                entries.insert(relative, Node::Link(fs::read_link(path)?));
                continue;
            }
            if meta.is_dir() {
                for child in fs::read_dir(&path)? {
                    check_cancelled(cancel)?;
                    pending.push(relative.join(child?.file_name()));
                }
            }
            entries.insert(relative, Node::File(identity(&path, &meta)?, meta.len()));
        }
        check_cancelled(cancel)?;
        Ok(Self(entries))
    }

    pub fn verify(&self, path: &Path, cancel: &AtomicBool) -> io::Result<()> {
        if Self::capture(path, cancel)? != *self {
            return Err(io::Error::other("Move destination changed since the original operation"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reconnected_disk_keeps_its_files_identities() {
        assert!(same("16777244:52:false:4:1700", "16777252:52:false:4:1700"));
        assert!(!same("1:52:false:4:1700", "1:53:false:4:1700"), "another file");
        assert!(!same("1:52:false:4:1700", "1:52:false:5:1700"), "another size");
        assert!(!same("1:52:false:4:1700", "1:52:false:4:-1700"), "another time");
        assert!(same_except_mtime("1:52:false:4:1700", "2:52:false:4:1800"));
        // Windows: volume, high and low index.
        assert!(same("9:0:52:false:4:1700", "9:0:52:false:4:1700"));
        assert!(!same("9:0:52:false:4:1700", "9:1:52:false:4:1700"));
        // FAT on Windows has no lasting ID.
        assert!(same("9:0:52:false:4:1700", "0:none:false:4:1700"));
        assert!(!same("0:none:false:4:1700", "0:none:false:4:1800"));
        assert!(!same("id", "id"), "unreadable");
    }
}

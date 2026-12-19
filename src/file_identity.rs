//! Persistent identity for recycle-bin entries and short-lived move undo guards.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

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

pub fn same_except_mtime(saved: &str, current: &str) -> bool {
    matches!((saved.rsplit_once(':'), current.rsplit_once(':')), (Some((a, _)), Some((b, _))) if a == b)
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

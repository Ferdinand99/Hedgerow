//! The few things the backend does with folders and files, in one place: private folders that are
//! not links, files that are written all at once, and emptying a folder.

use std::fs::{self, DirBuilder, File};
use std::io::{self, Read, Write};
use std::path::Path;

use crate::errors::{OpError, OpErrorKind};

/// Whether this is a link of any kind: a symbolic link, or on Windows a junction or any other
/// reparse point.
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Whether `path` is a real folder, and not a link to one.
pub(crate) fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

fn not_writable(path: &Path, why: impl std::fmt::Display) -> OpError {
    OpError::new(
        OpErrorKind::NotWritable,
        format!("{} can not be used: {why}", path.display()),
    )
}

/// Makes the folder (and the ones above it) if it is not there, and checks that it is a plain
/// folder: a link in its place is refused, so nothing the launcher writes can end up somewhere
/// else. On Unix the folder is for its user alone (mode 0700).
pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), OpError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link(&meta) {
                return Err(not_writable(path, "it is a link"));
            }
            if !meta.is_dir() {
                return Err(not_writable(path, "it is not a folder"));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(path).map_err(|e| not_writable(path, e))?;
        }
        Err(e) => return Err(not_writable(path, e)),
    }
    // Checked again after it was made: what is there now is what is used.
    if !is_plain_dir(path) {
        return Err(not_writable(path, "it is not a plain folder"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|e| not_writable(path, e))?;
    }
    Ok(())
}

/// Removes everything in the folder and leaves the folder. A link in it is removed as a link and
/// never followed.
pub(crate) fn clear_dir(path: &Path) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let target = entry.path();
        let meta = fs::symlink_metadata(&target)?;
        if meta.is_dir() && !is_link(&meta) {
            fs::remove_dir_all(&target)?;
        } else if meta.is_dir() {
            // A junction (or a link to a folder on Windows) is a folder to the file system.
            fs::remove_dir(&target).or_else(|_| fs::remove_file(&target))?;
        } else {
            fs::remove_file(&target)?;
        }
    }
    Ok(())
}

/// Writes the file all at once: to a temporary file in the same folder, flushed to the disk, and
/// then renamed over the name. A reader sees the old file or the new one, never half of one, and
/// a power cut leaves one of the two.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::other("the file has no folder"))?;
    let mut temp = tempfile::Builder::new()
        .prefix(".hedgerow-write-")
        .tempfile_in(dir)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Reads a file of at most `max` bytes. A longer file, or one that is not a plain file, is an
/// error.
pub(crate) fn read_limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || is_link(&meta) {
        return Err(io::Error::other("not a plain file"));
    }
    if meta.len() > max {
        return Err(io::Error::other("the file is too large"));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::other("the file is too large"));
    }
    Ok(bytes)
}

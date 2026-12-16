//! Unpacking an app bundle from a `.app.tar.gz`.
//!
//! The archive has been verified against the signature of the app before it gets here
//! ([`crate::verify_artifact`]), so it is what the author published. It is still not trusted
//! with the file system: a mistake in the build, or a key that has fallen into other hands, must
//! not become a write outside the folder it is unpacked into, a program that runs as another
//! user, or a disk that is filled. So every entry is checked before anything is made, and the
//! unpacking is done by this code and not by a library that follows the paths of the archive.
//!
//! What is refused:
//!
//! - **Paths**: absolute paths (also `C:` and backslash forms), `..` anywhere, and everything
//!   that is not below `<app_name>/` (the folder the app is in). Backslashes are refused so that
//!   a name means the same on every system.
//! - **Links**: hard links; symbolic links whose target is absolute or leaves the bundle. A
//!   target may start with `..` (as many as the link is below the bundle) and may not go up
//!   after it has gone down (`a/../..`): that is how a link that is read left to right looks
//!   inside while it, through another link, is not. Links inside a bundle (the
//!   `Versions/Current -> A` of a framework) are kept.
//! - **Writing through a link**: an entry whose parent is a link is refused, so nothing lands
//!   where a link points, and an entry never replaces what is there (a name listed twice is an
//!   error).
//! - **Special files**: devices, pipes, sparse files and anything else that is not a file, a
//!   folder or a link.
//! - **Modes**: setuid, setgid and the sticky bit are removed, and so is write permission for
//!   group and others. The owner always keeps read access to files and full access to folders
//!   (a read-only folder in the archive would stop the unpacking itself).
//! - **Size**: more than [`ExtractLimits::max_entries`] entries, more than
//!   [`ExtractLimits::max_total_bytes`] of file data (the sizes in the headers are added up
//!   before any data is read, and the unpacked stream is cut off a little above that, so a
//!   header that lies, or a stream that never ends, does not help).
//!
//! The unpacking goes into a folder that the caller has just made and nobody else can write to
//! (see `hedgerow-platform`), which is on the same volume as the place the app is installed in,
//! so that the finished bundle can be moved into place with one rename. If anything is wrong,
//! what has been unpacked is removed again.
//!
//! Extended attributes in the archive (quarantine and the like) are not applied: the files get
//! none, so nothing marks them as downloaded, and the signature and notarization of the app are
//! inside the files themselves.
//!
//! Links can only be made on systems that have them for a normal user; on other systems an
//! archive with a link is refused. The launcher only unpacks bundles on macOS.

use std::cell::Cell;
use std::fmt;
use std::fs;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use flate2::read::GzDecoder;

/// How much an archive may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    /// The sum of the sizes of all files in the archive.
    pub max_total_bytes: u64,
    /// The number of entries (files, folders and links).
    pub max_entries: usize,
}

impl Default for ExtractLimits {
    /// 2 GiB and 50 000 entries; a big app is a few hundred megabytes and a few thousand files.
    fn default() -> Self {
        ExtractLimits {
            max_total_bytes: 2 << 30,
            max_entries: 50_000,
        }
    }
}

/// Why an archive was not unpacked. The text in a variant is the name of the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    AbsolutePath(String),
    ParentTraversal(String),
    OutsideBundle(String),
    SymlinkEscape(String),
    HardLinkNotAllowed(String),
    /// A kind of entry or a name that is not accepted (the text says which and why).
    UnsupportedEntry(String),
    TooLarge,
    TooManyEntries,
    /// The archive has no bundle in it.
    NoBundle,
    Io(String),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArchiveError::AbsolutePath(n) => write!(f, "the archive has an absolute path: {n:?}"),
            ArchiveError::ParentTraversal(n) => {
                write!(f, "the archive has a path with \"..\": {n:?}")
            }
            ArchiveError::OutsideBundle(n) => {
                write!(f, "the archive has an entry outside the app: {n:?}")
            }
            ArchiveError::SymlinkEscape(n) => {
                write!(f, "the archive has a link that leads out of the app: {n:?}")
            }
            ArchiveError::HardLinkNotAllowed(n) => {
                write!(f, "the archive has a hard link: {n:?}")
            }
            ArchiveError::UnsupportedEntry(why) => {
                write!(f, "the archive has an entry that is not accepted: {why}")
            }
            ArchiveError::TooLarge => write!(f, "the archive is larger than the limit"),
            ArchiveError::TooManyEntries => {
                write!(f, "the archive has more entries than the limit")
            }
            ArchiveError::NoBundle => write!(f, "the archive does not hold the app"),
            ArchiveError::Io(why) => write!(f, "the archive could not be unpacked: {why}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

fn io_err(e: io::Error) -> ArchiveError {
    ArchiveError::Io(e.to_string())
}

/// Room above the sizes of the files for what is not file data: the headers, the padding to
/// whole blocks and the long names of the entries.
const STREAM_ALLOWANCE_PER_ENTRY: u64 = 4096;
const STREAM_ALLOWANCE_FIXED: u64 = 2 << 20;

/// The unpacked stream, cut off at a limit. When it is cut, `tripped` says so, so that the error
/// can be told apart from a broken archive.
struct LimitedRead<R> {
    inner: R,
    left: u64,
    tripped: Rc<Cell<bool>>,
}

impl<R: Read> Read for LimitedRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            // At the limit: it is fine if the stream ends here, not if there is more.
            let mut probe = [0u8; 1];
            return match self.inner.read(&mut probe)? {
                0 => Ok(0),
                _ => {
                    self.tripped.set(true);
                    Err(io::Error::other("the unpacked archive is too large"))
                }
            };
        }
        let want = usize::try_from(self.left).map_or(buf.len(), |l| l.min(buf.len()));
        let got = self.inner.read(&mut buf[..want])?;
        self.left -= got as u64;
        Ok(got)
    }
}

/// Bounds and measures the expanded contents of an already verified bundle archive without
/// writing it. The estimate includes per-entry allocation and a fixed metadata allowance.
pub fn app_bundle_space<R: Read>(tar_gz: R, limits: ExtractLimits) -> Result<u64, ArchiveError> {
    let tripped = Rc::new(Cell::new(false));
    let stream = LimitedRead {
        inner: GzDecoder::new(BufReader::with_capacity(64 * 1024, tar_gz)),
        left: limits
            .max_total_bytes
            .saturating_add((limits.max_entries as u64).saturating_mul(STREAM_ALLOWANCE_PER_ENTRY))
            .saturating_add(STREAM_ALLOWANCE_FIXED),
        tripped: Rc::clone(&tripped),
    };
    let read_error = |error| {
        if tripped.get() {
            ArchiveError::TooLarge
        } else {
            io_err(error)
        }
    };
    let mut archive = tar::Archive::new(stream);
    let mut bytes = 0u64;
    let mut count = 0u64;
    for entry in archive.entries().map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        count += 1;
        if count > limits.max_entries as u64 {
            return Err(ArchiveError::TooManyEntries);
        }
        bytes = bytes
            .checked_add(entry.size())
            .ok_or(ArchiveError::TooLarge)?;
        if bytes > limits.max_total_bytes {
            return Err(ArchiveError::TooLarge);
        }
    }
    Ok(bytes
        .saturating_add(count.saturating_mul(STREAM_ALLOWANCE_PER_ENTRY))
        .saturating_add(STREAM_ALLOWANCE_FIXED))
}

/// Unpacks the `.tar.gz` in `tar_gz` into `staging` and gives the path of the bundle,
/// `staging/<app_name>`.
///
/// `staging` is a folder (not a link to one) that does not hold `app_name` yet; it is made (for
/// the user alone) if it is not there. It is the
/// caller's folder and stays; what was unpacked into it is removed again on an error. `app_name`
/// is the name of the bundle folder, such as `Nimble Newt.app`: a plain name, and the only top
/// folder the archive may have.
pub fn extract_app_bundle<R: Read>(
    tar_gz: R,
    staging: &Path,
    app_name: &str,
    limits: ExtractLimits,
) -> Result<PathBuf, ArchiveError> {
    if !is_plain_component(app_name) || app_name.contains('\\') {
        return Err(ArchiveError::Io(format!(
            "{app_name:?} is not a plain folder name"
        )));
    }
    match fs::symlink_metadata(staging) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return Err(ArchiveError::Io(
                "the staging folder is not a folder".into(),
            ))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Made here, for the caller that has none: private to the user.
            fs::create_dir_all(staging).map_err(io_err)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(staging, fs::Permissions::from_mode(0o700)).map_err(io_err)?;
            }
        }
        Err(e) => return Err(io_err(e)),
    }
    let root = staging.join(app_name);
    match fs::symlink_metadata(&root) {
        Ok(_) => {
            return Err(ArchiveError::Io(format!(
                "{} exists already",
                root.display()
            )))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_err(e)),
    }

    match unpack(tar_gz, staging, app_name, limits) {
        Ok(()) => Ok(root),
        Err(e) => {
            // `remove_dir_all` does not follow links, and the folders are always the owner's.
            let _ = fs::remove_dir_all(&root);
            Err(e)
        }
    }
}

fn unpack<R: Read>(
    tar_gz: R,
    staging: &Path,
    app_name: &str,
    limits: ExtractLimits,
) -> Result<(), ArchiveError> {
    let tripped = Rc::new(Cell::new(false));
    let budget = limits
        .max_total_bytes
        .saturating_add((limits.max_entries as u64).saturating_mul(STREAM_ALLOWANCE_PER_ENTRY))
        .saturating_add(STREAM_ALLOWANCE_FIXED);
    let stream = LimitedRead {
        inner: GzDecoder::new(BufReader::with_capacity(64 * 1024, tar_gz)),
        left: budget,
        tripped: Rc::clone(&tripped),
    };
    // What a failing read of the stream means: too large when our own limit cut it, otherwise
    // a broken archive.
    let cut_or_broken = |e: ArchiveError| {
        if tripped.get() {
            ArchiveError::TooLarge
        } else {
            e
        }
    };

    let mut archive = tar::Archive::new(stream);
    let mut count: usize = 0;
    let mut total: u64 = 0;
    for entry in archive.entries().map_err(|e| cut_or_broken(io_err(e)))? {
        let mut entry = entry.map_err(|e| cut_or_broken(io_err(e)))?;
        count += 1;
        if count > limits.max_entries {
            return Err(ArchiveError::TooManyEntries);
        }
        let size = entry.size();
        total = total.checked_add(size).ok_or(ArchiveError::TooLarge)?;
        if total > limits.max_total_bytes {
            return Err(ArchiveError::TooLarge);
        }

        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() {
            // Information about the archive, not an entry of it.
            continue;
        }
        let raw_name = entry.path_bytes().into_owned();
        let name = display_name(&raw_name);
        let parts = match entry_parts(&raw_name, &name, app_name)? {
            Some(parts) => parts,
            // "./" and the like: the folder the archive was made in.
            None if kind.is_dir() => continue,
            None => return Err(ArchiveError::OutsideBundle(name)),
        };
        let path = staging.join(parts.join("/"));

        if kind.is_dir() {
            ensure_parents(staging, &parts)?;
            make_dir(&path, entry.header().mode().unwrap_or(0o755))?;
        } else if kind.is_file() {
            if parts.len() == 1 {
                return Err(ArchiveError::UnsupportedEntry(format!(
                    "the bundle {name:?} is a file"
                )));
            }
            ensure_parents(staging, &parts)?;
            let mode = entry.header().mode().unwrap_or(0o644);
            write_file(&path, &mut entry, size, mode, &name).map_err(cut_or_broken)?;
        } else if kind.is_symlink() {
            if parts.len() == 1 {
                return Err(ArchiveError::UnsupportedEntry(format!(
                    "the bundle {name:?} is a link"
                )));
            }
            let link_raw = entry
                .link_name_bytes()
                .map(|b| b.into_owned())
                .unwrap_or_default();
            let target = symlink_target(&link_raw, &name, parts.len() - 2)?;
            ensure_parents(staging, &parts)?;
            make_symlink(&target, &path, &name)?;
        } else if kind.is_hard_link() {
            return Err(ArchiveError::HardLinkNotAllowed(name));
        } else {
            return Err(ArchiveError::UnsupportedEntry(format!(
                "{name:?} is not a file, folder or link"
            )));
        }
    }

    match fs::symlink_metadata(staging.join(app_name)) {
        Ok(m) if m.is_dir() => Ok(()),
        _ => Err(ArchiveError::NoBundle),
    }
}

/// A name for messages: the bytes as text, with anything that is not text replaced and control
/// characters shown escaped.
fn display_name(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).escape_debug().to_string()
}

/// A single path component that is safe to join to a folder.
fn is_plain_component(c: &str) -> bool {
    !c.is_empty() && c != "." && c != ".." && !c.contains('/') && !c.contains('\0')
}

/// The components of the entry name, with the bundle folder as the first. `None` for a name that
/// is only the folder the archive was made in (`./`).
fn entry_parts(
    raw: &[u8],
    name: &str,
    app_name: &str,
) -> Result<Option<Vec<String>>, ArchiveError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| ArchiveError::UnsupportedEntry(format!("{name:?} is not valid UTF-8")))?;
    if text.contains('\0') {
        return Err(ArchiveError::UnsupportedEntry(format!(
            "{name:?} has a NUL in it"
        )));
    }
    if is_absolute(text) {
        return Err(ArchiveError::AbsolutePath(name.to_string()));
    }
    if text.contains('\\') {
        return Err(ArchiveError::UnsupportedEntry(format!(
            "{name:?} has a backslash"
        )));
    }
    let mut parts: Vec<String> = Vec::new();
    for component in text.split('/') {
        match component {
            "" | "." => {}
            ".." => return Err(ArchiveError::ParentTraversal(name.to_string())),
            c => parts.push(c.to_string()),
        }
    }
    match parts.first() {
        None => Ok(None),
        Some(first) if first == app_name => Ok(Some(parts)),
        Some(_) => Err(ArchiveError::OutsideBundle(name.to_string())),
    }
}

/// A path that starts at a root: `/x`, `\x`, or a drive (`C:`).
fn is_absolute(text: &str) -> bool {
    let b = text.as_bytes();
    text.starts_with('/')
        || text.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// The target of a link, if it stays inside the bundle. `depth` is how many folders the link is
/// below the bundle folder (a link directly in the bundle folder has depth 0).
///
/// Only `..` at the start is accepted, at most `depth` of them: the target is then in the
/// bundle however the folders on the way are made. The link that is made is the one of the
/// archive (not a rewritten one), so that the signed content stays what it was.
fn symlink_target(raw: &[u8], name: &str, depth: usize) -> Result<String, ArchiveError> {
    let escape = || ArchiveError::SymlinkEscape(name.to_string());
    let text = std::str::from_utf8(raw).map_err(|_| escape())?;
    if text.is_empty() || text.contains('\0') || text.contains('\\') || is_absolute(text) {
        return Err(escape());
    }
    let mut ups = 0usize;
    let mut went_down = false;
    for component in text.split('/') {
        match component {
            "" | "." => {}
            ".." if went_down => return Err(escape()),
            ".." => ups += 1,
            _ => went_down = true,
        }
    }
    if ups > depth {
        return Err(escape());
    }
    Ok(text.to_string())
}

/// Makes the folders above the last component of `parts`, one at a time, and checks that each
/// one is a real folder and not a link.
fn ensure_parents(staging: &Path, parts: &[String]) -> Result<(), ArchiveError> {
    let mut path = staging.to_path_buf();
    for component in &parts[..parts.len() - 1] {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => {}
            Ok(m) if m.file_type().is_symlink() => {
                return Err(ArchiveError::UnsupportedEntry(format!(
                    "{:?} is below a link",
                    parts.join("/")
                )))
            }
            Ok(_) => {
                return Err(ArchiveError::UnsupportedEntry(format!(
                    "{:?} is below a file",
                    parts.join("/")
                )))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => make_dir(&path, 0o755)?,
            Err(e) => return Err(io_err(e)),
        }
    }
    Ok(())
}

/// The mode of a folder: no setuid and so on, no write for group and others, always the owner's.
#[cfg(unix)]
fn dir_mode(archive_mode: u32) -> u32 {
    (archive_mode & 0o755) | 0o700
}

/// The mode of a file: as above, and the owner can always read it.
#[cfg(unix)]
fn file_mode(archive_mode: u32) -> u32 {
    (archive_mode & 0o755) | 0o400
}

fn make_dir(path: &Path, archive_mode: u32) -> Result<(), ArchiveError> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // Fine if it is a folder that an earlier entry made, not if it is anything else.
            let m = fs::symlink_metadata(path).map_err(io_err)?;
            if !m.is_dir() {
                return Err(ArchiveError::UnsupportedEntry(format!(
                    "{} is listed as a folder and as something else",
                    path.display()
                )));
            }
        }
        Err(e) => return Err(io_err(e)),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(dir_mode(archive_mode)))
            .map_err(io_err)?;
    }
    #[cfg(not(unix))]
    let _ = archive_mode;
    Ok(())
}

fn write_file<R: Read>(
    path: &Path,
    data: &mut R,
    size: u64,
    archive_mode: u32,
    name: &str,
) -> Result<(), ArchiveError> {
    let mut options = fs::OpenOptions::new();
    // `create_new` never opens what is there, and does not follow a link at the end of the path.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Not readable by others while it is being written.
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(ArchiveError::UnsupportedEntry(format!(
                "{name:?} is listed twice"
            )))
        }
        Err(e) => return Err(io_err(e)),
    };
    let copied = io::copy(&mut data.take(size), &mut file).map_err(io_err)?;
    if copied != size {
        return Err(ArchiveError::Io(format!("{name:?} is cut short")));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(file_mode(archive_mode)))
            .map_err(io_err)?;
    }
    #[cfg(not(unix))]
    let _ = archive_mode;
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &str, path: &Path, name: &str) -> Result<(), ArchiveError> {
    match std::os::unix::fs::symlink(target, path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(ArchiveError::UnsupportedEntry(
            format!("{name:?} is listed twice"),
        )),
        Err(e) => Err(io_err(e)),
    }
}

#[cfg(not(unix))]
fn make_symlink(_target: &str, _path: &Path, name: &str) -> Result<(), ArchiveError> {
    Err(ArchiveError::UnsupportedEntry(format!(
        "{name:?} is a link, and links are not supported on this system"
    )))
}

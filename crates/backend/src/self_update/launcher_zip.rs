//! Unpacking the Windows zip of a launcher release.
//!
//! The zip has been verified against the update key before it gets here, so it is what the
//! release made. It is still not trusted with the file system, in the same way as the app
//! archives ([`hedgerow_core::extract_app_bundle`]): nothing is written under a name that comes
//! from the archive. The zip must hold exactly the three files of a release, by these names and
//! no others, each once, and nothing else:
//!
//! - no folders, no links, no `..`, no absolute paths, no backslashes: a name that is not one of
//!   the three is refused whatever it looks like;
//! - no encrypted entries (the zip library refuses to read them);
//! - the sizes in the headers are checked, and so are the bytes that actually come out, so a
//!   header that lies or a stream that does not end does not fill the disk.
//!
//! The files are written with `create_new` into a folder the caller has just made.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use zip::result::ZipError;
use zip::ZipArchive;

use crate::errors::{OpError, OpErrorKind};

/// The files of a launcher zip, and the most each may unpack to. The program is a few tens of
/// megabytes; the texts are a few hundred kilobytes.
pub const LAUNCHER_ZIP_FILES: [(&str, u64); 3] = [
    ("hedgerow.exe", 200 * 1024 * 1024),
    ("LICENSE", 4 * 1024 * 1024),
    ("THIRD-PARTY-NOTICES", 16 * 1024 * 1024),
];

fn refused(why: impl std::fmt::Display) -> OpError {
    OpError::new(
        OpErrorKind::Other,
        format!("the update file is not what a release holds: {why}"),
    )
}

fn zip_error(e: ZipError) -> OpError {
    match e {
        ZipError::Io(e) => OpError::from(e),
        other => refused(other),
    }
}

/// Unpacks the three files into `dest`, which must exist. If anything is wrong, nothing that was
/// written is left behind in `dest`.
pub fn extract_launcher_zip<R: Read + Seek>(reader: &mut R, dest: &Path) -> Result<(), OpError> {
    let mut archive = ZipArchive::new(reader).map_err(zip_error)?;
    if archive.len() != LAUNCHER_ZIP_FILES.len() {
        return Err(refused(format!(
            "it has {} entries, a release has {}",
            archive.len(),
            LAUNCHER_ZIP_FILES.len()
        )));
    }
    let mut written: Vec<&str> = Vec::new();
    let result = (|| {
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(zip_error)?;
            // The name exactly as it is stored: not cleaned up, not interpreted.
            let name = entry.name_raw().to_vec();
            let Some(&(known, limit)) = LAUNCHER_ZIP_FILES
                .iter()
                .find(|(n, _)| n.as_bytes() == name.as_slice())
            else {
                return Err(refused(format!(
                    "{:?} is not one of its files",
                    String::from_utf8_lossy(&name)
                )));
            };
            if entry.encrypted() {
                return Err(refused(format!("{known} is encrypted")));
            }
            if written.contains(&known) {
                return Err(refused(format!("{known} is there twice")));
            }
            if !entry.is_file() || entry.is_symlink() {
                return Err(refused(format!("{known} is not a plain file")));
            }
            if entry.size() > limit {
                return Err(refused(format!("{known} is larger than the limit")));
            }
            // `create_new`: nothing that is there already (a link, say) is written to.
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dest.join(known))
                .map_err(OpError::from)?;
            written.push(known);
            let copied =
                io::copy(&mut (&mut entry).take(limit + 1), &mut out).map_err(OpError::from)?;
            if copied > limit {
                return Err(refused(format!("{known} is larger than the limit")));
            }
            out.flush().map_err(OpError::from)?;
            out.sync_all().map_err(OpError::from)?;
        }
        Ok(())
    })();
    if result.is_err() {
        for name in written {
            let _ = fs::remove_file(dest.join(name));
        }
    }
    result
}

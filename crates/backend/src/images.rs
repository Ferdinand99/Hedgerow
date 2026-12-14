//! Icons and screenshots, kept on the disk.
//!
//! The window gets no network client: the backend fetches the pictures (only from the catalog
//! host, which the network policy enforces) and the window draws them from the file. What is
//! kept must really be a picture: a PNG (an SVG is never taken from the network), recognised by
//! its first bytes and its header, at most 5 MiB.
//! Nothing else is ever written to the cache, and the name of a file is the SHA-256 of the address
//! it came from, so a name can not lead out of the folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use hedgerow_core::Net;
use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};
use url::Url;

use crate::errors::{OpError, OpErrorKind};
use crate::fsutil::{ensure_private_dir, write_atomic};

/// The largest picture that is kept.
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// A picture on the disk is used as it is for this long; after that it is fetched again (and the
/// old one is used if that fails), so a changed icon arrives in the end.
const FRESH_FOR: SignedDuration = SignedDuration::from_hours(24);

/// The longest side of a picture that is kept, in pixels. A picture of a few thousand pixels is
/// already far more than a card shows; a header that promises more is refused before anything
/// decodes it.
pub const MAX_IMAGE_SIDE: u32 = 4096;

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The width and height of a PNG, read from its header (the first chunk, `IHDR`). `None` when the
/// bytes are not a PNG or the header is cut off. Nothing is decoded.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(PNG_MAGIC) || bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

/// Whether these bytes are a picture that may be kept and drawn: a PNG whose header says at
/// least 1 and at most [`MAX_IMAGE_SIDE`] pixels each way. Only PNG is taken from the network,
/// and nothing else is kept: a PNG is decoded by a small decoder with limits, where an SVG is a
/// program for a renderer that can be made to take for ever.
pub fn is_acceptable_png(bytes: &[u8]) -> bool {
    matches!(png_size(bytes), Some((w, h)) if (1..=MAX_IMAGE_SIDE).contains(&w) && (1..=MAX_IMAGE_SIDE).contains(&h))
}

/// The pictures on the disk.
#[derive(Clone)]
pub struct ImageCache {
    dir: PathBuf,
    /// The clock the age of a file is judged by (the one the backend was given).
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl std::fmt::Debug for ImageCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageCache")
            .field("dir", &self.dir)
            .finish()
    }
}

fn hash_name(url: &Url) -> String {
    let digest = Sha256::digest(url.as_str().as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

impl ImageCache {
    /// A cache in `dir` that goes by the clock of the computer.
    pub fn new(dir: impl Into<PathBuf>) -> ImageCache {
        ImageCache {
            dir: dir.into(),
            clock: Arc::new(Timestamp::now),
        }
    }

    /// The same, going by `clock` (the one of the backend, so that a test clock is honoured).
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> ImageCache {
        self.clock = clock;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn cached(&self, url: &Url) -> Option<(PathBuf, SystemTime)> {
        let path = self.dir.join(format!("{}.png", hash_name(url)));
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        Some((path, meta.modified().ok()?))
    }

    /// The picture at `url` as a file on the disk: the copy in the cache if it is recent,
    /// otherwise a fresh download (`net` decides which hosts are allowed). If the server can not
    /// be reached and an older copy exists, the older copy is given.
    pub async fn get(&self, net: &Net, url: &Url) -> Result<PathBuf, OpError> {
        let old = self.cached(url);
        if let Some((path, modified)) = &old {
            // A file from the future of the clock counts as new.
            let fresh = Timestamp::try_from(*modified)
                .map(|made| (self.clock)().duration_since(made) < FRESH_FOR)
                .unwrap_or(false);
            if fresh {
                return Ok(path.clone());
            }
        }
        match self.fetch(net, url).await {
            Ok(path) => Ok(path),
            // A picture that was kept is better than none, unless the address itself is refused.
            Err(e) if e.kind == OpErrorKind::Offline => match old {
                Some((path, _)) => Ok(path),
                None => Err(e),
            },
            Err(e) => Err(e),
        }
    }

    async fn fetch(&self, net: &Net, url: &Url) -> Result<PathBuf, OpError> {
        let bytes = net.get_small(url, MAX_IMAGE_BYTES).await?;
        if !is_acceptable_png(&bytes) {
            return Err(OpError::other(format!(
                "the file is not a PNG picture of at most {MAX_IMAGE_SIDE} x {MAX_IMAGE_SIDE} pixels"
            )));
        }
        ensure_private_dir(&self.dir)?;
        let path = self.dir.join(format!("{}.png", hash_name(url)));
        write_atomic(&path, &bytes)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend(b"\x08\x06\0\0\0rest");
        bytes
    }

    #[test]
    fn a_png_within_the_limits_is_acceptable() {
        assert_eq!(png_size(&png_header(256, 128)), Some((256, 128)));
        assert!(is_acceptable_png(&png_header(1, 1)));
        assert!(is_acceptable_png(&png_header(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE
        )));
    }

    #[test]
    fn a_png_that_is_too_big_or_empty_is_refused_by_its_header() {
        assert!(!is_acceptable_png(&png_header(MAX_IMAGE_SIDE + 1, 10)));
        assert!(!is_acceptable_png(&png_header(10, MAX_IMAGE_SIDE + 1)));
        assert!(!is_acceptable_png(&png_header(65535, 65535)));
        assert!(!is_acceptable_png(&png_header(0, 10)));
        assert!(!is_acceptable_png(&png_header(10, 0)));
    }

    #[test]
    fn other_files_are_not_pictures() {
        for bytes in [
            &b"<svg xmlns=\"x\"></svg>"[..],
            b"<?xml version=\"1.0\"?><svg/>",
            b"<!DOCTYPE html><html><body><svg></svg></body></html>",
            b"GIF89a",
            b"\xff\xd8\xff\xe0",
            b"",
            // The magic number without a header, and with a header that is not the first chunk.
            b"\x89PNG\r\n\x1a\n",
            b"\x89PNG\r\n\x1a\n\0\0\0\rtEXt0000000000000",
        ] {
            assert!(
                !is_acceptable_png(bytes),
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn names_are_hex_and_stay_in_the_folder() {
        let name = hash_name(&Url::parse("https://hedgerow.tools/../../x.png").unwrap());
        assert_eq!(name.len(), 64);
        assert!(name.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

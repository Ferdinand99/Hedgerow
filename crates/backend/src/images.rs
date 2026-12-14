//! Icons and screenshots, kept on the disk.
//!
//! The window gets no network client: the backend fetches the pictures (only from the catalog
//! host, which the network policy enforces) and the window draws them from the file. What is
//! kept must really be a picture: PNG or SVG, recognised by its first bytes, at most 5 MiB.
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

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Png,
    Svg,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Svg => "svg",
        }
    }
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

/// The kind of picture these bytes are, from the bytes themselves and not from what the server
/// calls them.
fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(PNG_MAGIC) {
        return Some(Format::Png);
    }
    is_svg(bytes).then_some(Format::Svg)
}

/// Whether the text is an SVG file: after an optional byte order mark, white space, an XML
/// declaration and comments, the first element is `<svg`. A document type with an internal
/// subset (`<!DOCTYPE svg [ ... ]>`, where entities are declared) is not accepted.
fn is_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    if lower.contains("<!attlist") || lower.contains("<!element") || lower.contains("<!entity") {
        return false;
    }
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = &after[end + 2..];
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = &after[end + 3..];
        } else if let Some(after) = rest.strip_prefix("<!DOCTYPE") {
            // Everything up to the first element is looked at, so a `>` inside a quoted system
            // id does not end the look early and let an internal subset through.
            let Some(end) = after.find("<svg") else {
                return false;
            };
            if after[..end].contains(['[', '<']) {
                return false;
            }
            rest = &after[end..];
        } else {
            break;
        }
    }
    match rest.strip_prefix("<svg") {
        Some(after) => after
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/'),
        None => false,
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
        let name = hash_name(url);
        [Format::Png, Format::Svg].into_iter().find_map(|format| {
            let path = self.dir.join(format!("{name}.{}", format.extension()));
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((path, meta.modified().ok()?))
        })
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
        let format = sniff(&bytes)
            .ok_or_else(|| OpError::other("the file is not a PNG or an SVG picture"))?;
        ensure_private_dir(&self.dir)?;
        let path = self
            .dir
            .join(format!("{}.{}", hash_name(url), format.extension()));
        write_atomic(&path, &bytes)?;
        // An older copy of the other format must not be found first next time.
        let other = match format {
            Format::Png => Format::Svg,
            Format::Svg => Format::Png,
        };
        let _ = fs::remove_file(
            self.dir
                .join(format!("{}.{}", hash_name(url), other.extension())),
        );
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_svg_are_recognised() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some(Format::Png));
        assert_eq!(sniff(b"<svg xmlns=\"x\"></svg>"), Some(Format::Svg));
        assert_eq!(
            sniff(b"\xef\xbb\xbf <?xml version=\"1.0\"?>\n<!-- c -->\n<svg>"),
            Some(Format::Svg)
        );
        assert_eq!(
            sniff(b"<!DOCTYPE svg PUBLIC \"a\" \"b\">\n<svg width=\"1\">"),
            Some(Format::Svg)
        );
    }

    #[test]
    fn other_files_are_not_pictures() {
        for bytes in [
            &b"<!DOCTYPE html><html><body><svg></svg></body></html>"[..],
            b"<html><svg></svg></html>",
            b"<svgx>",
            b"GIF89a",
            b"\xff\xd8\xff\xe0",
            b"",
            b"<?xml version=\"1.0\"?><note/>",
            b"<!DOCTYPE svg [ <!ENTITY a \"b\"> ]><svg>",
            b"<!DOCTYPE svg SYSTEM \"a>\" [<!ATTLIST image href CDATA \"C:/x.png\">]><svg><image/></svg>",
            b"<svg\xff",
        ] {
            assert_eq!(sniff(bytes), None, "{:?}", String::from_utf8_lossy(bytes));
        }
    }

    #[test]
    fn names_are_hex_and_stay_in_the_folder() {
        let name = hash_name(&Url::parse("https://hedgerow.tools/../../x.png").unwrap());
        assert_eq!(name.len(), 64);
        assert!(name.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

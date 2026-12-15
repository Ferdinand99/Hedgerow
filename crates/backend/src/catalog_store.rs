//! The catalog on the disk, and the state that keeps an old catalog from coming back.
//!
//! Three files in the data folder:
//!
//! - `catalog.json` and `catalog.json.sig`: the last catalog that was downloaded and checked. It
//!   lets the program start without a network. It is checked again, signature and all, every time
//!   it is read, so a file that was changed on the disk is not trusted just for being there.
//! - `seen.json`: the highest `seq` seen so far and the keys that have been revoked
//!   ([`SeenState`]). A catalog with a lower `seq` is refused, and a revoked key is never trusted
//!   again, also after a restart.
//!
//! Files are written all at once (a temporary file, flushed, renamed) and only after the catalog
//! has been verified, and `seen.json` before the catalog files: a catalog is never kept without the
//! floor and the revocations that go with it, and a refresh stops if they can not be written. `seen.json` is never silently reset: if it is lost or broken while a
//! catalog is cached, the floor is rebuilt from that catalog (and the revocations it carries), so
//! deleting the file does not make a rollback possible. (With neither file the launcher has
//! nothing to compare with, as on a first start.)

use std::path::{Path, PathBuf};

use hedgerow_catalog::{
    load_verified, CatalogError, Freshness, SeenState, TrustedKeys, VerifiedCatalog,
    CATALOG_SIG_URL, CATALOG_URL, MAX_CATALOG_BYTES,
};
use hedgerow_core::{Net, NetError, MAX_SIGNATURE_BYTES};
use jiff::Timestamp;
use url::Url;

use crate::errors::{OpError, OpErrorKind};
use crate::fsutil::{read_limited, write_atomic};

const CATALOG_FILE: &str = "catalog.json";
const SIGNATURE_FILE: &str = "catalog.json.sig";
const SEEN_FILE: &str = "seen.json";
/// `seen.json` is a few lines; anything larger is not ours.
const MAX_SEEN_BYTES: u64 = 64 * 1024;

/// The catalog on the disk.
#[derive(Clone)]
pub struct CatalogStore {
    dir: PathBuf,
    #[cfg(feature = "test-support")]
    url_map: Option<crate::deps::UrlMap>,
}

impl CatalogStore {
    /// The store that keeps its files in `dir` (the data folder).
    pub fn new(dir: impl Into<PathBuf>) -> CatalogStore {
        CatalogStore {
            dir: dir.into(),
            #[cfg(feature = "test-support")]
            url_map: None,
        }
    }

    /// Fetches the catalog from the addresses that `map` gives. Only for tests.
    #[cfg(feature = "test-support")]
    pub fn with_url_map(mut self, map: crate::deps::UrlMap) -> CatalogStore {
        self.url_map = Some(map);
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn url(&self, url: &str) -> Url {
        let url = Url::parse(url).expect("the address of the catalog is an address");
        #[cfg(feature = "test-support")]
        if let Some(map) = &self.url_map {
            return map(&url);
        }
        url
    }

    fn read_seen(&self) -> Option<SeenState> {
        let bytes = read_limited(&self.dir.join(SEEN_FILE), MAX_SEEN_BYTES).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn write_seen(&self, seen: &SeenState) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(seen).map_err(std::io::Error::other)?;
        write_atomic(&self.dir.join(SEEN_FILE), &bytes)
    }

    /// The catalog of the last run, if there is one and it still checks out: the signature, the
    /// rules of the format and the rollback guard are all checked again, against the keys and the
    /// state of now. `None` for no file, a file that was changed, or one signed with a key that
    /// has been revoked since.
    pub fn load_cached(&self, keys: &TrustedKeys, now: Timestamp) -> Option<VerifiedCatalog> {
        self.load_cached_with_seen(keys, now)
            .map(|(verified, _)| verified)
    }

    /// [`CatalogStore::load_cached`], with the state that was worked out from `seen.json` and
    /// the cached catalog: what the next catalog is judged against, whether or not `seen.json`
    /// could be read or written.
    fn load_cached_with_seen(
        &self,
        keys: &TrustedKeys,
        now: Timestamp,
    ) -> Option<(VerifiedCatalog, SeenState)> {
        let bytes = read_limited(&self.dir.join(CATALOG_FILE), MAX_CATALOG_BYTES as u64).ok()?;
        let sig = read_limited(&self.dir.join(SIGNATURE_FILE), MAX_SIGNATURE_BYTES as u64).ok()?;
        let sig = String::from_utf8(sig).ok()?;
        let stored = self.read_seen();
        let mut seen = stored.clone().unwrap_or_default();
        let verified = load_verified(&bytes, sig.trim(), keys, now, &seen).ok()?;
        seen.observe(&verified);
        if stored.is_none() && verified.freshness() != Freshness::ClockSuspect {
            // `seen.json` is gone or broken: what this catalog says is a floor that was once
            // reached, and it may be an expired catalog that was fresh when it was stored. (A
            // catalog from the future of the clock is left out: it never raised the floor.)
            let seq = verified.catalog().seq;
            seen.highest_seq = Some(seen.highest_seq.map_or(seq, |s| s.max(seq)));
        }
        if stored.as_ref() != Some(&seen) {
            // Not a reason to stop: the catalog itself is good.
            let _ = self.write_seen(&seen);
        }
        Some((verified, seen))
    }

    /// Downloads the catalog and its signature, checks them and, only if they check out, keeps
    /// them as the cache. Every error leaves what was on the disk as it was.
    pub async fn refresh(
        &self,
        net: &Net,
        keys: &TrustedKeys,
        now: Timestamp,
    ) -> Result<VerifiedCatalog, OpError> {
        // What was seen: `seen.json`, or, when it is lost or broken, what the cached catalog
        // proves (see the module documentation). It is never worked out again from a file that
        // could not be read just now.
        let mut seen = match self.load_cached_with_seen(keys, now) {
            Some((_, seen)) => seen,
            None => self.read_seen().unwrap_or_default(),
        };

        let catalog_url = self.url(CATALOG_URL);
        let sig_url = self.url(CATALOG_SIG_URL);
        // The two files are published together, but they are fetched one after the other: a
        // catalog that is replaced in between does not match its signature. Once more then.
        let mut attempt = 0;
        let (bytes, sig, verified) = loop {
            attempt += 1;
            let bytes = net.get_small(&catalog_url, MAX_CATALOG_BYTES).await?;
            // At most 4 KiB: `get_signature` is the one limit for signature files.
            let sig = net
                .get_signature(&sig_url)
                .await
                .map_err(|error| match error {
                    NetError::TooLarge | NetError::InvalidSignatureText => {
                        OpError::new(OpErrorKind::SignatureInvalid, error.to_string())
                    }
                    other => OpError::from(other),
                })?;
            match load_verified(&bytes, &sig, keys, now, &seen) {
                Ok(verified) => break (bytes, sig, verified),
                Err(CatalogError::SignatureMismatch) if attempt < 2 => continue,
                Err(e) => return Err(e.into()),
            }
        };

        seen.observe(&verified);
        crate::fsutil::ensure_private_dir(&self.dir)?;
        // The state first: a catalog is only kept once the floor and the revocations that go with
        // it are on the disk. If they can not be written, the cache is not touched, and the next
        // catalog can not be one that was kept without them.
        self.write_seen(&seen).map_err(|e| {
            OpError::new(
                OpErrorKind::NotWritable,
                format!("seen.json can not be written: {e}"),
            )
        })?;
        let write = |name: &str, content: &[u8]| {
            write_atomic(&self.dir.join(name), content).map_err(|e| {
                let e = OpError::from(e);
                if e.kind == OpErrorKind::Other {
                    OpError::new(OpErrorKind::NotWritable, e.detail)
                } else {
                    e
                }
            })
        };
        write(CATALOG_FILE, &bytes)?;
        write(SIGNATURE_FILE, sig.as_bytes())?;
        Ok(verified)
    }
}

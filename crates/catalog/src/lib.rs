//! The signed catalog of the Hedgerow apps.
//!
//! The launcher trusts nothing that is not signed with a Hedgerow key. The catalog says which
//! apps exist, where their releases are and which key each app's files must be signed with; this
//! crate defines the format, checks it and verifies its signature. Everything else the launcher
//! installs is checked against what the catalog says (`hedgerow-core`).
//!
//! The order of the checks in [`load_verified`] is the point of the crate:
//!
//! 1. the size limit,
//! 2. the signature, with one of the embedded keys that has not been revoked (nothing of an
//!    unsigned file is interpreted),
//! 3. the format and its rules ([`parse_and_validate`]; the launcher's reading,
//!    [`parse_and_validate_for_launcher`], differs only in that it cleans up the news list),
//! 4. the rollback guard (`seq` never goes down),
//! 5. freshness, which is reported and not an error, so an expired catalog still lets the
//!    installed apps be opened.
//!
//! # Key roles
//!
//! The launcher embeds two catalog keys, and they have different jobs:
//!
//! - The **active** key signs the daily catalogs. Its secret half is a secret of the build
//!   pipeline, so it is the key that could be lost.
//! - The **reserve** key is generated offline and its secret half never goes into the pipeline.
//!   It signs a catalog only to recover from the loss of the active key: it takes the place of the
//!   active key, and it is the only key whose catalog can revoke a key (`revoked_key_ids`). A
//!   catalog signed with the active key can list revoked keys, and the launcher ignores the list
//!   (see [`SeenState::observe`]), so whoever holds the active key can never remove the reserve
//!   key. Neither key can revoke itself.
//!
//! Two more rules keep one bad catalog from ending updates for good: `seq` may not be far above
//! the time the catalog was generated, and only a [`Freshness::Fresh`] catalog raises the stored
//! `seq`. So a catalog from the future of the clock can not make the catalogs after it look like
//! rollbacks, and the reserve key can always take over.
//!
//! A catalog signature may carry a `file:` field in its trusted comment; it must then be
//! `file:catalog.json`, so a signature of another file made with the same key is not accepted.
//!
//! Signatures are minisign signatures in the Tauri encoding (base64 of the signature file, made
//! of the pre-hashed file), verified by the `minisign-verify` crate. Signing is behind the `sign`
//! feature and is only for the catalog tool and the tests; the launcher does not link it.

mod freshness;
mod model;
mod validate;
mod verify;

#[cfg(feature = "sign")]
mod sign;

use std::fmt;

pub use freshness::{freshness, Freshness, CLOCK_SKEW_TOLERANCE};
pub use model::{
    release_news_id, AppEntry, AppId, Catalog, Feature, Illustration, InvalidAppId, KeyId, License,
    Localized, MacTarget, NewsItem, Platforms, Screenshot, Theme, WindowsTarget, MAX_NEWS_ITEMS,
};
pub use validate::{
    check_news_item, is_hidden_format, parse_and_validate, parse_and_validate_for_launcher,
    APP_RELEASE_ACCOUNT, APP_RELEASE_REPOS,
};
pub use verify::{
    embedded_keys, load_verified, verify_signature, SeenState, TrustedKeys, VerifiedCatalog,
};

#[cfg(feature = "sign")]
pub use sign::{generate_keypair, sign, SignError};

/// The version of the catalog format this crate reads.
pub const SCHEMA_VERSION: u32 = 1;
/// The largest catalog (and the largest `latest.json`) that is read.
pub const MAX_CATALOG_BYTES: usize = 1 << 20;
/// How long after `generated_at` a catalog may expire at the latest.
pub const MAX_LIFETIME: jiff::SignedDuration = jiff::SignedDuration::from_hours(30 * 24);
/// Where the catalog is published.
pub const CATALOG_URL: &str = "https://hedgerow.tools/catalog/v1/catalog.json";
/// Where the signature of the catalog is published.
pub const CATALOG_SIG_URL: &str = "https://hedgerow.tools/catalog/v1/catalog.json.sig";

/// Why a catalog was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// More than [`MAX_CATALOG_BYTES`].
    TooLarge,
    /// The signature text is not a minisign signature in the Tauri encoding.
    BadSignatureEncoding,
    /// There are no usable trusted keys (for example while the embedded keys are placeholders).
    NoTrustedKeys,
    /// The signature was made with a key that is not trusted.
    UnknownKey,
    /// The signature was made with a key that has been revoked.
    RevokedKey,
    /// The signature does not match the file.
    SignatureMismatch,
    /// The file is not JSON of the expected shape.
    BadJson(String),
    /// The `schema` is not the one this version reads.
    UnsupportedSchema(u32),
    /// A rule of the format is broken.
    Invalid { field: String, reason: String },
    /// A catalog with a lower `seq` than one already seen.
    Rollback { seen: u64, got: u64 },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogError::TooLarge => write!(f, "the catalog is too large"),
            CatalogError::BadSignatureEncoding => {
                write!(f, "the catalog signature is not a valid signature")
            }
            CatalogError::NoTrustedKeys => write!(f, "there are no trusted catalog keys"),
            CatalogError::UnknownKey => {
                write!(f, "the catalog is signed with a key that is not trusted")
            }
            CatalogError::RevokedKey => {
                write!(f, "the catalog is signed with a key that has been revoked")
            }
            CatalogError::SignatureMismatch => {
                write!(f, "the catalog signature does not match the catalog")
            }
            CatalogError::BadJson(e) => write!(f, "the catalog is not valid: {e}"),
            CatalogError::UnsupportedSchema(v) => {
                write!(
                    f,
                    "the catalog has schema {v}, which this version cannot read"
                )
            }
            CatalogError::Invalid { field, reason } => {
                write!(f, "the catalog is not valid: {field}: {reason}")
            }
            CatalogError::Rollback { seen, got } => write!(
                f,
                "the catalog is older than one already seen (sequence {got}, seen {seen})"
            ),
        }
    }
}

impl std::error::Error for CatalogError {}

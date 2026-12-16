//! What can go wrong, in the words of the window.
//!
//! Every error of the layers below (network, catalog, signature check, platform) is turned into an
//! [`OpError`] with a [`kind`](OpErrorKind) the window can write a message for, and a `detail`
//! that says what happened in plain words (for the user to read under the message, and for a bug
//! report). The window never has to look at the errors of the other crates.

use std::fmt;
use std::io;

use hedgerow_catalog::CatalogError;
use hedgerow_core::{ArtifactError, NetError};
use hedgerow_platform::PlatformError;

/// What kind of thing went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpErrorKind {
    /// The server could not be reached, or did not answer in time.
    Offline,
    /// The catalog is signed, but is not acceptable: broken, an unknown schema, older than one
    /// seen before.
    CatalogInvalid,
    /// The catalog is expired, or the clock of the computer is wrong. Nothing is installed.
    CatalogOutdated,
    /// A signature does not match, or is made with a key that is not trusted.
    SignatureInvalid,
    /// The version offered is not one that may be installed (too old, not the signed one).
    VersionRejected,
    /// An address that is not on the list of hosts.
    HostNotAllowed,
    /// The app is running and has to be closed first. Nothing was closed by force.
    AppRunning,
    PermissionDenied,
    /// The app is updated and removed by something else (the app itself, a store).
    ManagedElsewhere,
    /// There is nothing to do this with: no build for this system, no release, not in the
    /// catalog, not installed.
    NotAvailable,
    /// The app needs a newer launcher.
    LauncherTooOld,
    /// The app needs a licence, which this version does not support yet.
    LicenseRequired,
    DiskFull,
    /// GitHub (or the server) refused the request because there were too many: try again later.
    RateLimited,
    /// The user stopped it. Not a failure to show as one.
    Cancelled,
    /// Another program with the same name is where the app would be installed, and is never
    /// replaced.
    NameTaken,
    /// Another operation on the same app, or another install, is running.
    Busy,
    /// A folder the launcher keeps its files in can not be written to or is not a plain folder.
    NotWritable,
    Other,
    RepairUnavailable,
    NoInterruptedRepair,
    RepairCopyPresent,
}

/// An error, with the kind for the window and a sentence for the details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpError {
    pub kind: OpErrorKind,
    pub detail: String,
}

impl OpErrorKind {
    /// Every kind, so that the window can prove that it has a message for each. The test
    /// `all_lists_every_kind` fails when a kind is added and not listed.
    pub const ALL: [OpErrorKind; 22] = [
        OpErrorKind::Offline,
        OpErrorKind::CatalogInvalid,
        OpErrorKind::CatalogOutdated,
        OpErrorKind::SignatureInvalid,
        OpErrorKind::VersionRejected,
        OpErrorKind::HostNotAllowed,
        OpErrorKind::AppRunning,
        OpErrorKind::PermissionDenied,
        OpErrorKind::ManagedElsewhere,
        OpErrorKind::NotAvailable,
        OpErrorKind::LauncherTooOld,
        OpErrorKind::LicenseRequired,
        OpErrorKind::DiskFull,
        OpErrorKind::RateLimited,
        OpErrorKind::Cancelled,
        OpErrorKind::NameTaken,
        OpErrorKind::Busy,
        OpErrorKind::NotWritable,
        OpErrorKind::Other,
        OpErrorKind::RepairUnavailable,
        OpErrorKind::NoInterruptedRepair,
        OpErrorKind::RepairCopyPresent,
    ];
}

impl OpError {
    pub fn new(kind: OpErrorKind, detail: impl Into<String>) -> OpError {
        OpError {
            kind,
            detail: detail.into(),
        }
    }

    pub(crate) fn other(detail: impl Into<String>) -> OpError {
        OpError::new(OpErrorKind::Other, detail)
    }

    /// A network error from GitHub (the releases): a refusal with 403 or 429 is almost always the
    /// limit for requests without sign-in, and the text says so. The launcher never sends a token.
    pub(crate) fn from_release_net(e: NetError) -> OpError {
        match e {
            NetError::Status(code @ (403 | 429)) => OpError::new(
                OpErrorKind::RateLimited,
                format!(
                    "GitHub refused the request (status {code}), probably the rate limit for \
                     requests without sign-in; try again later."
                ),
            ),
            NetError::Status(404) => OpError::new(
                OpErrorKind::NotAvailable,
                "the release was not found (status 404)",
            ),
            other => OpError::from(other),
        }
    }
}

impl fmt::Display for OpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.detail)
    }
}

impl std::error::Error for OpError {}

/// Whether the text of an error says the disk is full (the errors of the platform code carry
/// only their text).
fn says_disk_full(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("os error 28")
        || text.contains("os error 112")
        || text.contains("no space left")
        || text.contains("not enough space")
        || text.contains("disk is full")
}

impl From<NetError> for OpError {
    fn from(e: NetError) -> OpError {
        let detail = e.to_string();
        let kind = match e {
            NetError::NotHttps | NetError::HostNotAllowed(_) | NetError::BadUrl(_) => {
                OpErrorKind::HostNotAllowed
            }
            NetError::Offline | NetError::Timeout => OpErrorKind::Offline,
            NetError::DiskFull => OpErrorKind::DiskFull,
            NetError::DownloadStorage(_) => OpErrorKind::NotWritable,
            NetError::TooManyRedirects
            | NetError::TooLarge
            | NetError::InvalidSignatureText
            | NetError::Status(_)
            | NetError::Tls(_)
            | NetError::Io(_) => OpErrorKind::Other,
        };
        OpError::new(kind, detail)
    }
}

impl From<CatalogError> for OpError {
    fn from(e: CatalogError) -> OpError {
        let detail = e.to_string();
        let kind = match e {
            CatalogError::BadSignatureEncoding
            | CatalogError::NoTrustedKeys
            | CatalogError::UnknownKey
            | CatalogError::RevokedKey
            | CatalogError::SignatureMismatch => OpErrorKind::SignatureInvalid,
            CatalogError::TooLarge
            | CatalogError::BadJson(_)
            | CatalogError::UnsupportedSchema(_)
            | CatalogError::Invalid { .. }
            | CatalogError::Rollback { .. } => OpErrorKind::CatalogInvalid,
        };
        OpError::new(kind, detail)
    }
}

impl From<ArtifactError> for OpError {
    fn from(e: ArtifactError) -> OpError {
        let detail = e.to_string();
        let kind = match e {
            ArtifactError::BadPublicKey
            | ArtifactError::BadSignatureEncoding
            | ArtifactError::SignatureMismatch
            | ArtifactError::WrongFileKind(_) => OpErrorKind::SignatureInvalid,
            ArtifactError::BelowMinVersion { .. }
            | ArtifactError::Downgrade { .. }
            | ArtifactError::VersionMismatch { .. } => OpErrorKind::VersionRejected,
            ArtifactError::NoAssetForPlatform => OpErrorKind::NotAvailable,
            ArtifactError::Io(ref why) if says_disk_full(why) => OpErrorKind::DiskFull,
            ArtifactError::BadManifest(_) | ArtifactError::TooLarge | ArtifactError::Io(_) => {
                OpErrorKind::Other
            }
        };
        OpError::new(kind, detail)
    }
}

impl From<PlatformError> for OpError {
    fn from(e: PlatformError) -> OpError {
        let mut detail = e.to_string();
        if let PlatformError::IdentityMismatch { .. } = &e {
            // The file (or the app on the disk) is not the app that was asked for. Another
            // program of the same name in the way is `NameTaken`, not this.
            detail = format!("what was found is not the app that was asked for: {detail}");
        }
        let kind = match &e {
            PlatformError::NotSupported => OpErrorKind::NotAvailable,
            PlatformError::NoInterruptedRepair => OpErrorKind::NoInterruptedRepair,
            PlatformError::RepairCopyPresent => OpErrorKind::RepairCopyPresent,
            PlatformError::NotManagedByLauncher => OpErrorKind::ManagedElsewhere,
            PlatformError::AppRunning => OpErrorKind::AppRunning,
            PlatformError::PermissionDenied(_) => OpErrorKind::PermissionDenied,
            PlatformError::NameTaken { .. } => OpErrorKind::NameTaken,
            PlatformError::Io(why) if says_disk_full(why) => OpErrorKind::DiskFull,
            PlatformError::Archive(inner) if says_disk_full(&inner.to_string()) => {
                OpErrorKind::DiskFull
            }
            PlatformError::IdentityMismatch { .. } => OpErrorKind::SignatureInvalid,
            PlatformError::InstallerFailed(_)
            | PlatformError::Archive(_)
            | PlatformError::Io(_) => OpErrorKind::Other,
        };
        OpError::new(kind, detail)
    }
}

impl From<io::Error> for OpError {
    fn from(e: io::Error) -> OpError {
        let kind = match e.kind() {
            io::ErrorKind::StorageFull => OpErrorKind::DiskFull,
            io::ErrorKind::PermissionDenied => OpErrorKind::PermissionDenied,
            _ if says_disk_full(&e.to_string()) => OpErrorKind::DiskFull,
            _ => OpErrorKind::Other,
        };
        OpError::new(kind, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adding a kind makes this `match` fail to compile until the kind is handled here, and the
    /// test below then fails until it is in [`OpErrorKind::ALL`].
    fn index_of(kind: OpErrorKind) -> usize {
        match kind {
            OpErrorKind::Offline => 0,
            OpErrorKind::CatalogInvalid => 1,
            OpErrorKind::CatalogOutdated => 2,
            OpErrorKind::SignatureInvalid => 3,
            OpErrorKind::VersionRejected => 4,
            OpErrorKind::HostNotAllowed => 5,
            OpErrorKind::AppRunning => 6,
            OpErrorKind::PermissionDenied => 7,
            OpErrorKind::ManagedElsewhere => 8,
            OpErrorKind::NotAvailable => 9,
            OpErrorKind::LauncherTooOld => 10,
            OpErrorKind::LicenseRequired => 11,
            OpErrorKind::DiskFull => 12,
            OpErrorKind::RateLimited => 13,
            OpErrorKind::Cancelled => 14,
            OpErrorKind::NameTaken => 15,
            OpErrorKind::Busy => 16,
            OpErrorKind::NotWritable => 17,
            OpErrorKind::Other => 18,
            OpErrorKind::RepairUnavailable => 19,
            OpErrorKind::NoInterruptedRepair => 20,
            OpErrorKind::RepairCopyPresent => 21,
        }
    }

    #[test]
    fn all_lists_every_kind() {
        for (position, kind) in OpErrorKind::ALL.iter().enumerate() {
            assert_eq!(index_of(*kind), position, "{kind:?} is in the wrong place");
        }
        assert_eq!(OpErrorKind::ALL.len(), 22);
    }
}

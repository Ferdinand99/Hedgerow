//! The words the launcher uses for what is installed, and the trait that each system fills in.

use std::fmt;
use std::path::PathBuf;

use hedgerow_catalog::AppEntry;
use hedgerow_core::{ArchiveError, VerifiedArtifact};
use semver::Version;

/// How an app is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    NsisUser,
    NsisMachine,
    Msi,
    Msix,
    MacApp,
}

/// Who updates and removes an installed app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Managed {
    /// The launcher installed it (or could have), so the launcher may update and remove it.
    ByLauncher,
    /// The app updates itself (a system-wide or MSI install): the launcher only opens it.
    ByApp,
    /// A store updates it.
    ByStore,
}

/// An app that is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub kind: InstallKind,
    pub managed: Managed,
    /// The installed version, when it can be read.
    pub version: Option<Version>,
    /// Where it is: the bundle on macOS, the install folder on Windows.
    pub location: PathBuf,
}

/// What the launcher needs from a system. Only [`install`](Platform::install) puts anything on
/// the disk, and it takes only a [`VerifiedArtifact`].
pub trait Platform: Send + Sync {
    /// The installed app, if there is one.
    fn detect(&self, app: &AppEntry) -> Result<Option<Installation>, PlatformError>;
    /// Whether the installed app runs now.
    fn is_running(&self, inst: &Installation) -> bool;
    /// Installs the verified file, over `existing` when the app is installed already.
    fn install(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
        existing: Option<&Installation>,
    ) -> Result<Installation, PlatformError>;
    /// Removes the app. What the app keeps for the user (settings, data) is left alone.
    fn uninstall(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError>;
    /// Starts the app.
    fn open(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError>;
}

/// Why something could not be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformError {
    /// This system, or this kind of install, is not supported.
    NotSupported,
    /// The app is installed in a way that something else updates (see [`Managed`]).
    NotManagedByLauncher,
    /// The app is running; it has to be closed first.
    AppRunning,
    PermissionDenied(String),
    /// What was unpacked, or what is installed, is not the app that was asked for: another
    /// bundle id, or another version than the one that was signed.
    IdentityMismatch {
        expected: String,
        found: String,
    },
    /// The installer of the app ended with this exit code.
    InstallerFailed(i32),
    Archive(ArchiveError),
    Io(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlatformError::NotSupported => write!(f, "this is not supported on this system"),
            PlatformError::NotManagedByLauncher => {
                write!(f, "the app is updated by something else than the launcher")
            }
            PlatformError::AppRunning => write!(f, "the app is running"),
            PlatformError::PermissionDenied(what) => write!(f, "no permission: {what}"),
            PlatformError::IdentityMismatch { expected, found } => {
                write!(f, "expected {expected:?}, found {found:?}")
            }
            PlatformError::InstallerFailed(code) => {
                write!(f, "the installer ended with the code {code}")
            }
            PlatformError::Archive(e) => write!(f, "{e}"),
            PlatformError::Io(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for PlatformError {}

impl From<ArchiveError> for PlatformError {
    fn from(e: ArchiveError) -> Self {
        PlatformError::Archive(e)
    }
}

impl From<std::io::Error> for PlatformError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            PlatformError::PermissionDenied(e.to_string())
        } else {
            PlatformError::Io(e.to_string())
        }
    }
}

//! The words the launcher uses for what is installed, and the trait that each system fills in.

use std::fmt;

use hedgerow_catalog::AppEntry;
use hedgerow_core::{ArchiveError, VerifiedArtifact};

// What an installed app is (kind, who looks after it, where it is) is defined in `hedgerow-core`,
// which decides what the window shows for it; the platform code fills it in.
pub use hedgerow_core::{InstallKind, Installation, Managed};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairDisposition {
    OriginalRetained,
    CandidateRetained,
    OriginalRestored,
    Uncertain,
    PlacementConfirmedRecoveryRequired,
    UnfinishedStaging,
    RetiredResidue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairNotice {
    pub disposition: RepairDisposition,
    pub location: Option<std::path::PathBuf>,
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
    /// Installs a verified release only if no installation was detected at admission.
    fn install_new(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
    ) -> Result<Installation, PlatformError> {
        if self.detect(app)?.is_some() {
            return Err(PlatformError::NotManagedByLauncher);
        }
        self.install(app, artifact, None)
    }

    /// Removes the app. What the app keeps for the user (settings, data) is left alone.
    fn uninstall(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError>;
    /// Replaces the same verified release without first removing the installed app.
    fn repair(
        &self,
        _app: &AppEntry,
        _artifact: VerifiedArtifact,
        _existing: &Installation,
    ) -> Result<Installation, PlatformError> {
        Err(PlatformError::NotSupported)
    }
    /// Checks for a previous repair before downloading another copy.
    fn prepare_repair(
        &self,
        _app: &AppEntry,
        _existing: &Installation,
    ) -> Result<(), PlatformError> {
        Ok(())
    }

    /// Recovers status from evidence on disk; paths are never supplied by the caller.
    fn repair_notice(
        &self,
        _app: &AppEntry,
        _installed: Option<&Installation>,
    ) -> Result<Option<RepairNotice>, PlatformError> {
        Ok(None)
    }

    /// Reveals the folder and returns the same verified notice used to select it.
    fn reveal_repair(&self, _app: &AppEntry) -> Result<RepairNotice, PlatformError> {
        Err(PlatformError::NotSupported)
    }

    /// Repairs a Windows app and retains signature evidence while the journal is active.
    fn repair_windows(
        &self,
        _app: &AppEntry,
        _artifact: VerifiedArtifact,
        _signature: &str,
        _existing: &Installation,
    ) -> Result<Installation, PlatformError> {
        Err(PlatformError::NotSupported)
    }

    /// Settles only an already admitted transaction, using on-disk signature evidence.
    fn recover_windows_repair(
        &self,
        _app: &AppEntry,
        _existing: &Installation,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::NotSupported)
    }

    /// Shows a detected installation in the system file browser.
    fn reveal(&self, _app: &AppEntry, _installed: &Installation) -> Result<(), PlatformError> {
        Err(PlatformError::NotSupported)
    }
    /// Starts the app.
    fn open(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError>;
    /// Cleans up after installs that did not finish (the program was closed, or the power went).
    /// `apps` is the `(app name, bundle id)` of every app the launcher manages (see
    /// `macos::sweep_leftovers`). Call it once at the start of the program, while no other
    /// launcher runs. A system that leaves nothing behind has nothing to do.
    fn sweep_leftovers(&self, _apps: &[(&str, &str)]) {}
}

/// Why something could not be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformError {
    /// This system, or this kind of install, is not supported.
    NotSupported,
    /// No local interruption record exists for this installation.
    NoInterruptedRepair,
    RepairCopyPresent,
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
    /// Another program of the same name is where the app would be installed. It is never
    /// replaced. `found` is what it calls itself (its bundle id).
    NameTaken {
        location: std::path::PathBuf,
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
            PlatformError::NoInterruptedRepair => write!(f, "no interrupted repair was found"),
            PlatformError::RepairCopyPresent => {
                write!(f, "a previous repair copy is still present")
            }
            PlatformError::NotManagedByLauncher => {
                write!(f, "the app is updated by something else than the launcher")
            }
            PlatformError::AppRunning => write!(f, "the app is running"),
            PlatformError::PermissionDenied(what) => write!(f, "no permission: {what}"),
            PlatformError::IdentityMismatch { expected, found } => {
                write!(f, "expected {expected:?}, found {found:?}")
            }
            PlatformError::NameTaken { location, found } => write!(
                f,
                "another program of the same name ({found:?}) is at {}",
                location.display()
            ),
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

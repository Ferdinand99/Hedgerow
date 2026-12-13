//! Finding, installing, opening and removing the Hedgerow apps on the system the launcher runs
//! on.
//!
//! [`Platform`] is what the rest of the launcher knows about a system. The one for macOS
//! ([`macos::MacPlatform`]) is here; the logic that does not need a Mac (reading `Info.plist`,
//! choosing the folder, replacing a bundle, installing a verified archive) is in
//! [`macos`] too and is compiled and tested on every system. Windows comes in a later step; until
//! then, and on any other system, [`native`] gives a platform that supports nothing.
//!
//! Nothing here installs a file that has not been verified: [`Platform::install`] takes a
//! [`hedgerow_core::VerifiedArtifact`], and reads it through the handle that was verified.

pub mod macos;
pub mod running;
pub mod types;

pub use types::{InstallKind, Installation, Managed, Platform, PlatformError};

use hedgerow_catalog::AppEntry;
use hedgerow_core::VerifiedArtifact;

/// The platform of the system the program runs on: macOS has one; on any other system nothing is
/// supported yet (every call says [`PlatformError::NotSupported`]).
pub fn native() -> Box<dyn Platform> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacPlatform::system_default())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(NoPlatform)
    }
}

/// A system the launcher can not install on. It finds nothing and installs nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPlatform;

impl Platform for NoPlatform {
    fn detect(&self, _app: &AppEntry) -> Result<Option<Installation>, PlatformError> {
        Err(PlatformError::NotSupported)
    }
    fn is_running(&self, _inst: &Installation) -> bool {
        false
    }
    fn install(
        &self,
        _app: &AppEntry,
        _artifact: VerifiedArtifact,
        _existing: Option<&Installation>,
    ) -> Result<Installation, PlatformError> {
        Err(PlatformError::NotSupported)
    }
    fn uninstall(&self, _app: &AppEntry, _inst: &Installation) -> Result<(), PlatformError> {
        Err(PlatformError::NotSupported)
    }
    fn open(&self, _app: &AppEntry, _inst: &Installation) -> Result<(), PlatformError> {
        Err(PlatformError::NotSupported)
    }
}

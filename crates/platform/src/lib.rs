//! Finding, installing, opening and removing the Hedgerow apps on the system the launcher runs
//! on.
//!
//! [`Platform`] is what the rest of the launcher knows about a system. The one for macOS
//! ([`macos::MacPlatform`]) and the one for Windows ([`windows::WindowsPlatform`]) are here. The
//! logic that does not need the system itself (reading `Info.plist`, choosing the folder,
//! replacing a bundle, installing a verified archive; reading the list of installed programs,
//! deciding who looks after an install, checking what is run) is in [`macos`] and [`windows`] too
//! and is compiled and tested on every system; only the calls that need the system are behind
//! `cfg`. On any other system [`native`] gives a platform that supports nothing.
//!
//! Nothing here installs a file that has not been verified: [`Platform::install`] takes a
//! [`hedgerow_core::VerifiedArtifact`], and reads it through the handle that was verified (the
//! Windows installer is started from the path of the file that was verified, while the handle is
//! held).

pub mod macos;
pub mod running;
mod space;
pub mod types;
pub use space::available_bytes;
pub mod windows;
#[cfg(windows)]
pub mod windows_msix;
#[cfg(windows)]
pub mod windows_registry;
pub mod winrepair;

pub use types::{
    InstallKind, Installation, Managed, Platform, PlatformError, RepairDisposition, RepairNotice,
};

use hedgerow_catalog::AppEntry;
use hedgerow_core::VerifiedArtifact;

/// The platform of the system the program runs on: macOS and Windows have one; on any other
/// system nothing is supported yet (every call says [`PlatformError::NotSupported`]).
pub fn native() -> Box<dyn Platform> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacPlatform::system_default())
    }
    #[cfg(windows)]
    {
        Box::new(windows::WindowsPlatform::system_default())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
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

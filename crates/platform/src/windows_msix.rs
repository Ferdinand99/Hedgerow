//! Store (MSIX) packages of the user.

use ::windows::core::HSTRING;
use ::windows::Management::Deployment::PackageManager;
use ::windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use semver::Version;

use crate::windows::MsixSource;

/// The packages of the user, asked of the system's package manager.
pub struct RealMsix;

impl MsixSource for RealMsix {
    fn installed_version(&self, family: &str) -> Option<Version> {
        // The package manager is a Windows Runtime class, which needs the thread to have joined
        // COM. A thread that has joined in another way (the window's thread) answers "changed
        // mode", and is usable as it is, so the answer is not looked at.
        // SAFETY: no pointer is passed.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let manager = PackageManager::new().ok()?;
        // An empty user id means the current user, who needs no extra right for it.
        let packages = manager
            .FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family))
            .ok()?;
        let mut newest: Option<Version> = None;
        for package in packages {
            let Ok(v) = package.Id().and_then(|id| id.Version()) else {
                continue;
            };
            // The fourth number (the revision) has no place in a version of the launcher.
            let version = Version::new(u64::from(v.Major), u64::from(v.Minor), u64::from(v.Build));
            if newest.as_ref().is_none_or(|n| version > *n) {
                newest = Some(version);
            }
        }
        newest
    }
}

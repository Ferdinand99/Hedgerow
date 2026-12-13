//! What the launcher shows and allows for each app.
//!
//! [`app_view`] is a pure function: it takes what is known about an app (the catalog entry, what
//! is installed, what `latest.json` offers, how fresh the catalog is) and says which status the
//! app has and which of the four actions (install, update, open, uninstall) are allowed. The
//! window shows exactly this, and the backend checks it again before it starts an operation, so a
//! button that is greyed out and an operation that is refused are the same rule.
//!
//! The rules, in this order:
//!
//! 1. No entry for this system (or an unsupported system): [`UnavailableReason::Platform`], and
//!    nothing can be done.
//! 2. The app needs a newer launcher, or a licence that this version does not support: the status
//!    is [`AppStatus::Unavailable`]. An app that is installed can still be opened (and removed, if
//!    the launcher installed it); nothing is installed or updated.
//! 3. An app that is updated by the app itself (a system-wide or MSI install) or by a store can
//!    only be opened.
//! 4. A catalog that is not [`Freshness::Fresh`] (expired, or a clock that is wrong) blocks
//!    install and update. Open, and uninstall of what the launcher installed, keep working.
//! 5. An installed version at or above the offered one is [`AppStatus::Installed`]: the launcher
//!    never goes back to an older release, not even when `latest.json` is an old copy. An
//!    installed version that can not be read is never updated either.

use std::cmp::Ordering;
use std::path::PathBuf;

use hedgerow_catalog::{AppEntry, Freshness, License};
use semver::Version;

use crate::artifact::ArtifactError;
use crate::latest::{Offer, Target};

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

/// Why an app can not be installed or updated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnavailableReason {
    /// There is no build for this system.
    Platform,
    /// The app needs a launcher of at least this version.
    LauncherTooOld { required: Version },
    /// The app needs a licence, which this version of the launcher does not support yet.
    LicenseRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppStatus {
    Unavailable(UnavailableReason),
    NotInstalled,
    /// Installed. `version` is `None` when it could not be read.
    Installed {
        version: Option<Version>,
        managed: Managed,
    },
    UpdateAvailable {
        installed: Version,
        latest: Version,
    },
    /// What the release offers is being fetched. [`app_view`] never gives this: the backend sets
    /// it while the answer is on its way.
    Checking,
    /// The system could not say whether the app is installed. [`app_view`] never gives this
    /// either: the backend sets it, and nothing can be done with the app until it can say.
    DetectionFailed,
}

/// Which buttons are live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Actions {
    pub install: bool,
    pub update: bool,
    pub open: bool,
    pub uninstall: bool,
}

impl Actions {
    /// Nothing can be done.
    pub const NONE: Actions = Actions {
        install: false,
        update: false,
        open: false,
        uninstall: false,
    };
}

/// What the window shows for one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppView {
    pub id: String,
    pub status: AppStatus,
    pub actions: Actions,
    /// The newest version the release offers, when it is known.
    pub latest: Option<Version>,
}

fn newer(a: &Version, b: &Version) -> bool {
    a.cmp_precedence(b) == Ordering::Greater
}

/// The status and the actions of one app.
///
/// `offer` is what `latest.json` said, judged against the installed version
/// ([`crate::check_offer`]), or `None` when it has not been fetched (yet). `target` is the system
/// the program runs on, `None` when that is not supported.
pub fn app_view(
    app: &AppEntry,
    target: Option<Target>,
    inst: Option<&Installation>,
    offer: Option<&Result<Offer, ArtifactError>>,
    freshness: Freshness,
    launcher: &Version,
) -> AppView {
    let id = app.id.to_string();
    let view = |status: AppStatus, actions: Actions, latest: Option<Version>| AppView {
        id: id.clone(),
        status,
        actions,
        latest,
    };

    let has_build = match target {
        Some(Target::WindowsX64) => app.platforms.windows_x86_64.is_some(),
        Some(Target::MacUniversal) => app.platforms.darwin_universal.is_some(),
        None => false,
    };
    if !has_build {
        return view(
            AppStatus::Unavailable(UnavailableReason::Platform),
            Actions::NONE,
            None,
        );
    }

    let installed_version = inst.and_then(|i| i.version.as_ref());
    let managed_by_launcher = inst.is_some_and(|i| i.managed == Managed::ByLauncher);
    let fresh = freshness == Freshness::Fresh;

    // The version that is offered, when it is known and makes sense to show.
    let offered: Option<Version> = match offer {
        Some(Ok(Offer::Available(v))) => Some(v.clone()),
        Some(Ok(Offer::UpToDate)) => installed_version.cloned(),
        Some(Err(ArtifactError::Downgrade { offered, .. })) => Some(offered.clone()),
        _ => None,
    };

    // What may always be done with an app that is on the disk.
    let keep = Actions {
        install: false,
        update: false,
        open: inst.is_some(),
        uninstall: managed_by_launcher,
    };
    if app.min_launcher_version.cmp_precedence(launcher) == Ordering::Greater {
        return view(
            AppStatus::Unavailable(UnavailableReason::LauncherTooOld {
                required: app.min_launcher_version.clone(),
            }),
            keep,
            offered,
        );
    }
    if app.license == License::Required {
        return view(
            AppStatus::Unavailable(UnavailableReason::LicenseRequired),
            keep,
            offered,
        );
    }

    let Some(inst) = inst else {
        // Not installed. An offer that can not be taken (no file for this system, a version
        // below the minimum) means there is nothing to install.
        return match offer {
            Some(Err(ArtifactError::NoAssetForPlatform)) => view(
                AppStatus::Unavailable(UnavailableReason::Platform),
                Actions::NONE,
                None,
            ),
            Some(Err(_)) => view(AppStatus::NotInstalled, Actions::NONE, offered),
            _ => view(
                AppStatus::NotInstalled,
                Actions {
                    install: fresh,
                    ..Actions::NONE
                },
                offered,
            ),
        };
    };

    // Something else looks after it: the launcher only opens it.
    if inst.managed != Managed::ByLauncher {
        return view(
            AppStatus::Installed {
                version: inst.version.clone(),
                managed: inst.managed,
            },
            Actions {
                open: true,
                ..Actions::NONE
            },
            offered,
        );
    }

    // The launcher's own install. Only an offer that is newer than what is installed counts; a
    // `latest.json` that is older than the installed app (it updated itself, or the file is an
    // old copy) leaves the app as it is.
    let update_to = match (offer, installed_version) {
        (Some(Ok(Offer::Available(v))), Some(installed)) if newer(v, installed) => {
            Some((installed.clone(), v.clone()))
        }
        _ => None,
    };
    // An installed version that can not be read can not be compared with the offer, so there is
    // no update: an old copy of `latest.json` would take an app that updated itself back to an
    // older release. (Uninstall and install again.)
    let actions = Actions {
        install: false,
        update: fresh && update_to.is_some(),
        open: true,
        uninstall: true,
    };
    let status = match update_to {
        Some((installed, latest)) => AppStatus::UpdateAvailable { installed, latest },
        None => AppStatus::Installed {
            version: inst.version.clone(),
            managed: inst.managed,
        },
    };
    view(status, actions, offered)
}

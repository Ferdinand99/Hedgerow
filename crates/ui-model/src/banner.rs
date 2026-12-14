//! The strip at the top of the window when the catalog is not as it should be, and the line at
//! the bottom of the side menu that says how the catalog is.

use hedgerow_backend::{CatalogInfo, CatalogSource, OpError};
use hedgerow_catalog::Freshness;

use crate::errors::message_for;
use crate::i18n::{t, tf, Locale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    /// Past its date.
    Outdated,
    /// From the future of the clock of this computer.
    ClockSuspect,
    /// The last saved catalog, because the new one could not be fetched.
    OfflineCache,
    /// There is none at all.
    NoCatalog,
    /// The backend could not start (the folders of the launcher, the lock); nothing is fetched
    /// or installed until it has been started again.
    StartFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerModel {
    pub kind: BannerKind,
    pub text: String,
    /// Whether the banner has a "Try again" button.
    pub retry: bool,
}

/// The banner for the state of the catalog, or `None` when it is as it should be. `None` for
/// `info` means that there is no catalog at all.
pub fn banner_model(info: Option<&CatalogInfo>, locale: Locale) -> Option<BannerModel> {
    let (kind, key) = match info {
        None => (BannerKind::NoCatalog, "banner.no_catalog"),
        Some(info) => match info.freshness {
            Freshness::Expired => (BannerKind::Outdated, "banner.outdated"),
            Freshness::ClockSuspect => (BannerKind::ClockSuspect, "banner.clock"),
            Freshness::Fresh => {
                // A saved catalog is "offline" only once an attempt to fetch a new one failed;
                // while the first attempt is still running it is simply the catalog.
                if info.source == CatalogSource::Cache && info.last_error.is_some() {
                    (BannerKind::OfflineCache, "banner.offline")
                } else {
                    return None;
                }
            }
        },
    };
    Some(BannerModel {
        kind,
        text: t(locale, key).to_string(),
        retry: true,
    })
}

/// The banner for a backend that could not start, with what went wrong. "Try again" starts it
/// again.
pub fn startup_banner(err: &OpError, locale: Locale) -> BannerModel {
    BannerModel {
        kind: BannerKind::StartFailed,
        text: tf(
            locale,
            "banner.start_failed",
            &[("message", &message_for(err, None, locale))],
        ),
        retry: true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarStatus {
    /// A fresh catalog, checked against the keys of the program.
    Verified,
    /// The same, from the saved copy.
    VerifiedOffline,
    /// Something is wrong with the catalog: the shield is a warning.
    Problem,
    /// Nothing is known yet.
    Checking,
}

/// The status line at the bottom of the side menu.
pub fn sidebar_status(
    info: Option<&CatalogInfo>,
    loading: bool,
    locale: Locale,
) -> (SidebarStatus, String) {
    let (status, key) = match info {
        None if loading => (SidebarStatus::Checking, "sidebar.checking"),
        None => (SidebarStatus::Problem, "sidebar.missing"),
        Some(info) => match info.freshness {
            Freshness::Expired | Freshness::ClockSuspect => {
                (SidebarStatus::Problem, "sidebar.outdated")
            }
            Freshness::Fresh
                if info.source == CatalogSource::Cache && info.last_error.is_some() =>
            {
                (SidebarStatus::VerifiedOffline, "sidebar.verified_offline")
            }
            Freshness::Fresh => (SidebarStatus::Verified, "sidebar.verified"),
        },
    };
    (status, t(locale, key).to_string())
}

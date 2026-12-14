//! What the window is told: the state of the launcher as plain values.
//!
//! [`build_state`] makes the whole picture from what the backend knows, with no I/O, so the rules
//! (which freshness, which status, which buttons) are the ones of `hedgerow_core::app_view` and
//! nothing else.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use hedgerow_catalog::{freshness, AppEntry, AppId, Freshness, NewsItem, VerifiedCatalog};
use hedgerow_core::{
    app_view, check_offer, select_asset, ArtifactError, Installation, LatestManifest, Offer, Target,
};
use jiff::Timestamp;
use semver::Version;
use url::Url;

use crate::errors::OpErrorKind;

/// Where the catalog on show came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogSource {
    /// Just downloaded and checked.
    Network,
    /// The copy on the disk, checked again at the start of the program.
    Cache,
}

/// What the window needs to know about the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogInfo {
    pub seq: u64,
    pub generated_at: Timestamp,
    pub expires_at: Timestamp,
    /// Judged by the clock now. [`Freshness::Expired`] and [`Freshness::ClockSuspect`] are told
    /// apart so that the window can name the clock as a possible cause of the second.
    pub freshness: Freshness,
    pub source: CatalogSource,
    /// Why the last attempt to get a new catalog failed, if it did.
    pub last_error: Option<OpErrorKind>,
}

/// One app as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCard {
    pub entry: AppEntry,
    pub install_location: Option<PathBuf>,
    pub view: hedgerow_core::AppView,
    /// The icon, once it is in the cache.
    pub icon: Option<PathBuf>,
}

/// The whole state of the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherState {
    /// `None` while there is no catalog at all (a first start without a network).
    pub catalog: Option<CatalogInfo>,
    pub apps: Vec<AppCard>,
    pub target: Option<Target>,
    pub launcher_version: Version,
    /// The news of the catalog for the carousel, newest first (empty without a catalog).
    pub news: Vec<NewsItem>,
}

/// What `latest.json` says for one app, judged against what is installed. `None` when it has not
/// been fetched.
fn offer_for(
    app: &AppEntry,
    target: Option<Target>,
    manifest: Option<&Result<LatestManifest, ArtifactError>>,
    installed: Option<&Version>,
) -> Option<Result<Offer, ArtifactError>> {
    let manifest = match manifest? {
        Ok(m) => m,
        Err(e) => return Some(Err(e.clone())),
    };
    if let Some(target) = target {
        if let Err(e) = select_asset(manifest, target) {
            return Some(Err(e));
        }
    }
    Some(check_offer(manifest, &app.min_version, installed))
}

/// Everything [`build_state`] reads.
pub(crate) struct Inputs<'a> {
    pub catalog: Option<&'a VerifiedCatalog>,
    pub source: CatalogSource,
    pub last_error: Option<OpErrorKind>,
    pub now: Timestamp,
    pub target: Option<Target>,
    pub launcher_version: &'a Version,
    pub installs: &'a HashMap<AppId, Option<Installation>>,
    /// Apps that the system could not say anything about.
    pub detect_failed: &'a HashSet<AppId>,
    pub manifests: &'a HashMap<AppId, Result<LatestManifest, ArtifactError>>,
    pub icons: &'a HashMap<Url, PathBuf>,
    /// Whether the releases are being asked for what they offer now.
    pub checking: bool,
}

pub(crate) fn build_state(i: &Inputs<'_>) -> LauncherState {
    let Some(verified) = i.catalog else {
        return LauncherState {
            catalog: None,
            apps: Vec::new(),
            target: i.target,
            launcher_version: i.launcher_version.clone(),
            news: Vec::new(),
        };
    };
    let catalog = verified.catalog();
    let fresh = freshness(catalog, i.now);
    let apps = catalog
        .apps
        .iter()
        .map(|app| {
            let inst = i.installs.get(&app.id).and_then(|o| o.as_ref());
            let manifest = i.manifests.get(&app.id);
            // What the releases offer only counts while the catalog is fresh: otherwise nothing
            // can be installed anyway.
            let offer = if fresh == Freshness::Fresh {
                offer_for(
                    app,
                    i.target,
                    manifest,
                    inst.and_then(|x| x.version.as_ref()),
                )
            } else {
                None
            };
            let mut view = app_view(
                app,
                i.target,
                inst,
                offer.as_ref(),
                fresh,
                i.launcher_version,
            );
            if i.detect_failed.contains(&app.id)
                && !matches!(view.status, hedgerow_core::AppStatus::Unavailable(_))
            {
                view.status = hedgerow_core::AppStatus::DetectionFailed;
                view.actions = hedgerow_core::Actions::NONE;
            }
            // Waiting for the answer of the release: shown as such, and not as a final status.
            if i.checking && manifest.is_none() && fresh == Freshness::Fresh {
                use hedgerow_core::AppStatus;
                if matches!(
                    view.status,
                    AppStatus::NotInstalled | AppStatus::Installed { .. }
                ) {
                    view.status = AppStatus::Checking;
                    view.actions.install = false;
                    view.actions.update = false;
                }
            }
            AppCard {
                install_location: inst
                    .filter(|_| !i.detect_failed.contains(&app.id))
                    .map(|x| x.location.clone()),
                entry: app.clone(),
                view,
                icon: i.icons.get(&app.icon_url).cloned(),
            }
        })
        .collect();
    LauncherState {
        catalog: Some(CatalogInfo {
            seq: catalog.seq,
            generated_at: catalog.generated_at,
            expires_at: catalog.expires_at,
            freshness: fresh,
            source: i.source,
            last_error: i.last_error,
        }),
        apps,
        target: i.target,
        launcher_version: i.launcher_version.clone(),
        news: catalog.news.clone(),
    }
}

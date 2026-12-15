//! What the window is told: the state of the launcher as plain values.
//!
//! [`build_state`] makes the whole picture from what the backend knows, with no I/O, so the rules
//! (which freshness, which status, which buttons) are the ones of `hedgerow_core::app_view` and
//! nothing else.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use hedgerow_catalog::{freshness, AppEntry, AppId, Freshness, NewsItem, VerifiedCatalog};
use hedgerow_core::{
    app_view, check_artifact_metadata, check_offer, select_asset, select_asset_entry_for_arch,
    AppStatus, ArtifactError, ArtifactKind, Installation, LatestManifest, Managed, Offer, Target,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UpdateCheckStatus {
    #[default]
    Pending,
    Checking,
    Failed(OpErrorKind),
    Incomplete,
    Complete,
}

/// Evidence from the app update check. Cached offers can still describe an app, but they do
/// not count as answers from this check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateCheck {
    pub status: UpdateCheckStatus,
    /// Increases at admission, even when consecutive checks have the same wall time.
    pub generation: u64,
    /// Installed, launcher-managed apps with a valid response in this check.
    pub checked: HashSet<AppId>,
    /// The most recent successful check in this process.
    pub last_success: Option<Timestamp>,
}

/// The whole state of the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherState {
    /// `None` while there is no catalog at all (a first start without a network).
    pub catalog: Option<CatalogInfo>,
    pub apps: Vec<AppCard>,
    pub update_check: UpdateCheck,
    pub target: Option<Target>,
    pub launcher_version: Version,
    /// The news of the catalog for the carousel, newest first (empty without a catalog).
    pub news: Vec<NewsItem>,
}

pub(crate) fn has_target(app: &AppEntry, target: Option<Target>) -> bool {
    match target {
        Some(Target::WindowsX64) => app.platforms.windows_x86_64.is_some(),
        Some(Target::MacUniversal) => app.platforms.darwin_universal.is_some(),
        None => false,
    }
}

pub(crate) fn installer_kind(target: Target) -> ArtifactKind {
    match target {
        Target::WindowsX64 => ArtifactKind::NsisSetup,
        Target::MacUniversal => ArtifactKind::AppTarGz,
    }
}

fn check_visible_offer(
    app: &AppEntry,
    target: Option<Target>,
    manifest: &LatestManifest,
    installed: Option<&Version>,
) -> Result<Offer, ArtifactError> {
    if manifest.version.cmp_precedence(&app.latest_version).is_lt() {
        return Err(ArtifactError::BelowMinVersion {
            offered: manifest.version.clone(),
            min: app.latest_version.clone(),
        });
    }
    if let Some(target) = target {
        let asset = select_asset(manifest, target)?;
        check_artifact_metadata(&asset.signature, &manifest.version, installer_kind(target))?;
    }
    check_offer(manifest, &app.min_version, installed)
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
    Some(check_visible_offer(app, target, manifest, installed))
}

pub(crate) fn measured_asset(target: Target, key: &str) -> bool {
    match target {
        Target::WindowsX64 => true,
        Target::MacUniversal => key == "darwin-universal",
    }
}

/// The published macOS byte count describes a universal file. Keep the catalog entry intact
/// in the backend and remove that size only from a card without a matching installer.
pub(crate) fn entry_for_display(
    app: &AppEntry,
    target: Option<Target>,
    manifest: Option<&Result<LatestManifest, ArtifactError>>,
    arch: &str,
) -> AppEntry {
    let mut entry = app.clone();
    if target == Some(Target::MacUniversal) {
        let universal_selected = manifest
            .and_then(|result| result.as_ref().ok())
            .and_then(|manifest| {
                select_asset_entry_for_arch(manifest, Target::MacUniversal, arch).ok()
            })
            .is_some_and(|(key, _)| measured_asset(Target::MacUniversal, key));
        if let Some(mac) = entry
            .platforms
            .darwin_universal
            .as_mut()
            .filter(|_| !universal_selected)
        {
            mac.download_bytes = None;
        }
    }
    entry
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
    /// Installations that the platform is still changing or that await a fresh detection.
    pub mutating: &'a HashSet<AppId>,
    pub manifests: &'a HashMap<AppId, Result<LatestManifest, ArtifactError>>,
    pub checked_manifests: &'a HashSet<AppId>,
    pub last_success: Option<Timestamp>,
    pub check_succeeded: bool,
    pub check_generation: u64,
    pub icons: &'a HashMap<Url, PathBuf>,
    /// Whether the releases are being asked for what they offer now.
    pub checking: bool,
}

pub(crate) fn build_state(i: &Inputs<'_>) -> LauncherState {
    let status = if i.checking {
        UpdateCheckStatus::Checking
    } else if let Some(kind) = i.last_error {
        UpdateCheckStatus::Failed(kind)
    } else {
        UpdateCheckStatus::Pending
    };
    let mut update_check = UpdateCheck {
        status,
        generation: i.check_generation,
        last_success: i.last_success,
        ..UpdateCheck::default()
    };
    let Some(verified) = i.catalog else {
        return LauncherState {
            catalog: None,
            apps: Vec::new(),
            update_check,
            target: i.target,
            launcher_version: i.launcher_version.clone(),
            news: Vec::new(),
        };
    };
    let catalog = verified.catalog();
    let fresh = freshness(catalog, i.now);
    let mut incomplete = false;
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
            let detection_missing = i.mutating.contains(&app.id)
                || i.detect_failed.contains(&app.id)
                || !i.installs.contains_key(&app.id);
            if has_target(app, i.target) && detection_missing {
                incomplete = true;
            } else if let Some(inst) = inst.filter(|inst| {
                inst.managed == Managed::ByLauncher
                    && !matches!(view.status, AppStatus::Unavailable(_))
            }) {
                if inst.version.is_some()
                    && i.checked_manifests.contains(&app.id)
                    && matches!(&offer, Some(Ok(_)))
                {
                    update_check.checked.insert(app.id.clone());
                } else {
                    incomplete = true;
                }
            }
            if i.detect_failed.contains(&app.id)
                && !matches!(view.status, AppStatus::Unavailable(_))
            {
                view.status = AppStatus::DetectionFailed;
                view.actions = hedgerow_core::Actions::NONE;
            }
            // Waiting for the answer of the release: shown as such, and not as a final status.
            if i.checking
                && manifest.is_none()
                && fresh == Freshness::Fresh
                && matches!(
                    view.status,
                    AppStatus::NotInstalled | AppStatus::Installed { .. }
                )
            {
                view.status = AppStatus::Checking;
                view.actions.install = false;
                view.actions.update = false;
            }
            AppCard {
                install_location: inst
                    .filter(|_| !i.detect_failed.contains(&app.id))
                    .map(|x| x.location.clone()),
                entry: entry_for_display(app, i.target, manifest, std::env::consts::ARCH),
                view,
                icon: i.icons.get(&app.icon_url).cloned(),
            }
        })
        .collect();
    if status == UpdateCheckStatus::Pending
        && i.source == CatalogSource::Network
        && fresh == Freshness::Fresh
    {
        update_check.status = if incomplete || !i.check_succeeded {
            UpdateCheckStatus::Incomplete
        } else {
            UpdateCheckStatus::Complete
        };
    }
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
        update_check,
        target: i.target,
        launcher_version: i.launcher_version.clone(),
        news: catalog.news.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hedgerow_catalog::Catalog;
    use hedgerow_core::PlatformAsset;

    #[test]
    fn architecture_fallback_does_not_inherit_the_universal_catalog_size() {
        let catalog: Catalog = serde_json::from_str(include_str!(
            "../../catalog/tests/fixtures/catalog-valid.json"
        ))
        .unwrap();
        let mut app = catalog.apps.into_iter().next().unwrap();
        app.platforms
            .darwin_universal
            .as_mut()
            .unwrap()
            .download_bytes = Some(42);
        let asset = PlatformAsset {
            signature: String::new(),
            url: "https://example.com/installer".parse().unwrap(),
        };
        let size = |entry: AppEntry| entry.platforms.darwin_universal.unwrap().download_bytes;
        for arch in ["aarch64", "x86_64"] {
            let mut manifest = LatestManifest {
                version: app.latest_version.clone(),
                notes: String::new(),
                pub_date: None,
                platforms: [(format!("darwin-{arch}"), asset.clone())].into(),
                invalid_signatures: Default::default(),
            };
            assert_eq!(
                size(entry_for_display(
                    &app,
                    Some(Target::MacUniversal),
                    Some(&Ok(manifest.clone())),
                    arch
                )),
                None
            );
            manifest
                .platforms
                .insert("darwin-universal".into(), asset.clone());
            assert_eq!(
                size(entry_for_display(
                    &app,
                    Some(Target::MacUniversal),
                    Some(&Ok(manifest)),
                    arch
                )),
                Some(42)
            );
        }
        assert_eq!(
            size(app),
            Some(42),
            "the signed catalog has not been changed"
        );
    }
}

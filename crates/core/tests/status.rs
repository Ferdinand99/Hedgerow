//! What the launcher shows and allows for an app (`app_view`).

use hedgerow_catalog::{AppEntry, Freshness};
use hedgerow_core::{
    app_view, Actions, AppStatus, AppView, ArtifactError, InstallKind, Installation, Managed,
    Offer, Target, UnavailableReason,
};
use semver::Version;
use serde_json::json;
use std::path::PathBuf;

fn ver(s: &str) -> Version {
    s.parse().unwrap()
}

/// The launcher of these tests.
fn launcher() -> Version {
    ver("1.0.0")
}

const T: Option<Target> = Some(Target::WindowsX64);

fn app_with(license: &str, min_launcher: &str, platforms: serde_json::Value) -> AppEntry {
    serde_json::from_value(json!({
        "id": "nimble-newt",
        "name": "Nimble Newt",
        "summary": { "en": "a", "nb": "b" },
        "description": { "en": "a", "nb": "b" },
        "icon_url": "https://hedgerow.tools/catalog/v1/icons/nimble-newt.png",
        "homepage": "https://hedgerow.tools/nimble-newt/",
        "latest_json_url": "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        "update_pubkey": "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgRTc2MjBGMTg0MkI0RTgxRgpSV1FmNkxSQ0dBOWk1M21sWWVjTzRJelQ1MVRHUHB2V3VjTlNDaDFDQk0wUVRhTG43M1k3R0ZPMwo=",
        "latest_version": "2.0.0",
        "min_version": "0.1.0",
        "min_launcher_version": min_launcher,
        "platforms": platforms,
        "license": license,
    }))
    .unwrap()
}

fn both() -> serde_json::Value {
    json!({
        "windows_x86_64": { "display_name": "Nimble Newt", "exe_name": "nimble-newt.exe" },
        "darwin_universal": { "bundle_id": "net.opland.nimblenewt", "app_name": "Nimble Newt.app" },
    })
}

fn app() -> AppEntry {
    app_with("free", "0.1.0", both())
}

fn installation(kind: InstallKind, managed: Managed, version: Option<&str>) -> Installation {
    Installation {
        kind,
        managed,
        version: version.map(ver),
        location: PathBuf::from("/somewhere"),
    }
}

fn nsis_user(version: &str) -> Installation {
    installation(InstallKind::NsisUser, Managed::ByLauncher, Some(version))
}

fn available(version: &str) -> Result<Offer, ArtifactError> {
    Ok(Offer::Available(ver(version)))
}

fn view(
    app: &AppEntry,
    inst: Option<&Installation>,
    offer: Option<&Result<Offer, ArtifactError>>,
    freshness: Freshness,
) -> AppView {
    app_view(app, T, inst, offer, freshness, &launcher())
}

#[test]
fn unavailable_on_platform_is_greyed() {
    let mac_only = app_with(
        "free",
        "0.1.0",
        json!({ "darwin_universal": { "bundle_id": "net.opland.nimblenewt", "app_name": "Nimble Newt.app" } }),
    );
    let v = app_view(
        &mac_only,
        Some(Target::WindowsX64),
        None,
        None,
        Freshness::Fresh,
        &launcher(),
    );
    assert!(matches!(
        v.status,
        AppStatus::Unavailable(UnavailableReason::Platform)
    ));
    assert_eq!(v.actions, Actions::NONE);
    // A system the launcher does not support has no apps at all.
    let v = app_view(&app(), None, None, None, Freshness::Fresh, &launcher());
    assert!(matches!(
        v.status,
        AppStatus::Unavailable(UnavailableReason::Platform)
    ));
    assert_eq!(v.actions, Actions::NONE);
}

#[test]
fn a_release_without_a_file_for_this_system_is_unavailable() {
    let offer = Err(ArtifactError::NoAssetForPlatform);
    let v = view(&app(), None, Some(&offer), Freshness::Fresh);
    assert!(matches!(
        v.status,
        AppStatus::Unavailable(UnavailableReason::Platform)
    ));
    assert_eq!(v.actions, Actions::NONE);
}

#[test]
fn launcher_too_old_blocks_install() {
    let needs_newer = app_with("free", "2.0.0", both());
    let v = view(&needs_newer, None, None, Freshness::Fresh);
    match v.status {
        AppStatus::Unavailable(UnavailableReason::LauncherTooOld { required }) => {
            assert_eq!(required, ver("2.0.0"))
        }
        other => panic!("{other:?}"),
    }
    assert!(!v.actions.install && !v.actions.update);
    // Exactly the version of the launcher is enough.
    let exact = app_with("free", "1.0.0", both());
    let v = view(&exact, None, None, Freshness::Fresh);
    assert_eq!(v.status, AppStatus::NotInstalled);
}

#[test]
fn license_required_blocks_install() {
    let paid = app_with("required", "0.1.0", both());
    let v = view(&paid, None, None, Freshness::Fresh);
    assert!(matches!(
        v.status,
        AppStatus::Unavailable(UnavailableReason::LicenseRequired)
    ));
    assert_eq!(v.actions, Actions::NONE);
}

#[test]
fn an_installed_app_that_can_not_be_installed_can_still_be_opened_and_removed() {
    let paid = app_with("required", "0.1.0", both());
    let inst = nsis_user("1.0.0");
    let v = view(
        &paid,
        Some(&inst),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert!(matches!(v.status, AppStatus::Unavailable(_)));
    assert_eq!(
        v.actions,
        Actions {
            open: true,
            uninstall: true,
            ..Actions::NONE
        }
    );
}

#[test]
fn msi_install_can_only_be_opened() {
    let msi = installation(InstallKind::Msi, Managed::ByApp, Some("1.0.0"));
    let v = view(
        &app(),
        Some(&msi),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert_eq!(
        v.status,
        AppStatus::Installed {
            version: Some(ver("1.0.0")),
            managed: Managed::ByApp
        }
    );
    assert_eq!(
        v.actions,
        Actions {
            open: true,
            ..Actions::NONE
        }
    );
    // A store package the same.
    let store = installation(InstallKind::Msix, Managed::ByStore, Some("1.0.0"));
    let v = view(
        &app(),
        Some(&store),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert_eq!(
        v.actions,
        Actions {
            open: true,
            ..Actions::NONE
        }
    );
}

#[test]
fn expired_catalog_still_opens_installed_apps() {
    let inst = nsis_user("1.0.0");
    for freshness in [Freshness::Expired, Freshness::ClockSuspect] {
        let v = view(&app(), Some(&inst), Some(&available("2.0.0")), freshness);
        assert!(v.actions.open && v.actions.uninstall, "{freshness:?}");
        assert!(!v.actions.update && !v.actions.install, "{freshness:?}");
        // Not installed: nothing at all can be done.
        let v = view(&app(), None, None, freshness);
        assert_eq!(v.status, AppStatus::NotInstalled);
        assert_eq!(v.actions, Actions::NONE, "{freshness:?}");
    }
}

#[test]
fn status_installed_newer_than_latest_shows_installed() {
    let inst = nsis_user("3.0.0");
    // `latest.json` is an old copy, or the app updated itself: the offer is older than what is
    // installed.
    let downgrade = Err(ArtifactError::Downgrade {
        offered: ver("2.0.0"),
        installed: ver("3.0.0"),
    });
    let v = view(&app(), Some(&inst), Some(&downgrade), Freshness::Fresh);
    assert!(matches!(v.status, AppStatus::Installed { .. }));
    assert!(!v.actions.update);
    assert!(v.actions.open && v.actions.uninstall);
    assert_eq!(v.latest, Some(ver("2.0.0")));
    // The same even if the offer was judged against another installed version.
    let v = view(
        &app(),
        Some(&inst),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert!(matches!(v.status, AppStatus::Installed { .. }));
    assert!(!v.actions.update);
    // Build metadata makes no version newer.
    let inst = nsis_user("2.0.0+build5");
    let v = view(
        &app(),
        Some(&inst),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert!(matches!(v.status, AppStatus::Installed { .. }));
    assert!(!v.actions.update);
}

#[test]
fn update_available_when_offer_is_newer() {
    let inst = nsis_user("1.0.0");
    let v = view(
        &app(),
        Some(&inst),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert_eq!(
        v.status,
        AppStatus::UpdateAvailable {
            installed: ver("1.0.0"),
            latest: ver("2.0.0")
        }
    );
    assert!(v.actions.update && v.actions.open && v.actions.uninstall);
    assert!(!v.actions.install);
    assert_eq!(v.latest, Some(ver("2.0.0")));
}

#[test]
fn up_to_date_app_shows_installed() {
    let inst = nsis_user("2.0.0");
    let v = view(
        &app(),
        Some(&inst),
        Some(&Ok(Offer::UpToDate)),
        Freshness::Fresh,
    );
    assert!(matches!(v.status, AppStatus::Installed { .. }));
    assert!(!v.actions.update);
    assert_eq!(v.latest, Some(ver("2.0.0")));
}

#[test]
fn not_installed_can_be_installed_when_the_catalog_is_fresh() {
    let v = view(&app(), None, None, Freshness::Fresh);
    assert_eq!(v.status, AppStatus::NotInstalled);
    assert_eq!(
        v.actions,
        Actions {
            install: true,
            ..Actions::NONE
        }
    );
    let v = view(&app(), None, Some(&available("2.0.0")), Freshness::Fresh);
    assert!(v.actions.install);
    assert_eq!(v.latest, Some(ver("2.0.0")));
    // An offer below the minimum of the catalog is nothing to install.
    let too_old = Err(ArtifactError::BelowMinVersion {
        offered: ver("0.0.1"),
        min: ver("0.1.0"),
    });
    let v = view(&app(), None, Some(&too_old), Freshness::Fresh);
    assert_eq!(v.status, AppStatus::NotInstalled);
    assert!(!v.actions.install);
}

#[test]
fn an_installed_version_that_can_not_be_read_can_be_reinstalled() {
    let unknown = installation(InstallKind::NsisUser, Managed::ByLauncher, None);
    let v = view(
        &app(),
        Some(&unknown),
        Some(&available("2.0.0")),
        Freshness::Fresh,
    );
    assert_eq!(
        v.status,
        AppStatus::Installed {
            version: None,
            managed: Managed::ByLauncher
        }
    );
    assert!(v.actions.update && v.actions.open && v.actions.uninstall);
    // Not while the catalog is not fresh.
    let v = view(
        &app(),
        Some(&unknown),
        Some(&available("2.0.0")),
        Freshness::Expired,
    );
    assert!(!v.actions.update);
}

#[test]
fn the_id_and_the_latest_version_are_the_apps() {
    let v = view(&app(), None, None, Freshness::Fresh);
    assert_eq!(v.id, "nimble-newt");
    assert_eq!(v.latest, None);
}

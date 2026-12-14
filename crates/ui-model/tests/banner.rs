mod support;

use hedgerow_backend::{CatalogSource, OpErrorKind};
use hedgerow_catalog::Freshness;
use hedgerow_ui_model::{banner_model, sidebar_status, BannerKind, Locale, SidebarStatus};
use support::catalog_info;

#[test]
fn banner_for_clock_suspect_mentions_clock() {
    let clock = catalog_info(Freshness::ClockSuspect, CatalogSource::Network);
    let b = banner_model(Some(&clock), Locale::En).unwrap();
    assert_eq!(b.kind, BannerKind::ClockSuspect);
    assert!(b.text.contains("clock"), "{}", b.text);
    let b = banner_model(Some(&clock), Locale::Nb).unwrap();
    assert!(b.text.contains("klokken"), "{}", b.text);
}

#[test]
fn an_expired_catalog_also_mentions_the_clock() {
    let expired = catalog_info(Freshness::Expired, CatalogSource::Cache);
    let b = banner_model(Some(&expired), Locale::En).unwrap();
    assert_eq!(b.kind, BannerKind::Outdated);
    assert!(b.text.contains("clock"), "{}", b.text);
    assert!(banner_model(Some(&expired), Locale::Nb)
        .unwrap()
        .text
        .contains("klokken"));
}

#[test]
fn fresh_network_catalog_has_no_banner() {
    let fresh = catalog_info(Freshness::Fresh, CatalogSource::Network);
    assert!(banner_model(Some(&fresh), Locale::En).is_none());
}

#[test]
fn a_saved_catalog_is_offline_only_after_a_failed_attempt() {
    let mut cached = catalog_info(Freshness::Fresh, CatalogSource::Cache);
    assert!(banner_model(Some(&cached), Locale::En).is_none());
    cached.last_error = Some(OpErrorKind::Offline);
    let b = banner_model(Some(&cached), Locale::Nb).unwrap();
    assert_eq!(b.kind, BannerKind::OfflineCache);
    assert_eq!(b.text, "Viser sist lagrede katalog (frakoblet).");
    assert!(b.retry);
}

#[test]
fn missing_catalog_offers_retry() {
    let b = banner_model(None, Locale::Nb).unwrap();
    assert_eq!(b.kind, BannerKind::NoCatalog);
    assert!(b.retry);
    assert_eq!(b.text, "Katalogen kunne ikke hentes.");
}

#[test]
fn the_sidebar_line_follows_the_catalog() {
    let fresh = catalog_info(Freshness::Fresh, CatalogSource::Network);
    assert_eq!(
        sidebar_status(Some(&fresh), false, Locale::Nb),
        (SidebarStatus::Verified, "Katalog verifisert".to_string())
    );
    let expired = catalog_info(Freshness::Expired, CatalogSource::Cache);
    assert_eq!(
        sidebar_status(Some(&expired), false, Locale::En).0,
        SidebarStatus::Problem
    );
    assert_eq!(
        sidebar_status(None, true, Locale::En).0,
        SidebarStatus::Checking
    );
    assert_eq!(
        sidebar_status(None, false, Locale::En).0,
        SidebarStatus::Problem
    );
    let mut offline = catalog_info(Freshness::Fresh, CatalogSource::Cache);
    offline.last_error = Some(OpErrorKind::Offline);
    assert_eq!(
        sidebar_status(Some(&offline), false, Locale::En).0,
        SidebarStatus::VerifiedOffline
    );
}

#[test]
fn a_backend_that_could_not_start_says_why_and_offers_to_try_again() {
    use hedgerow_backend::{OpError, OpErrorKind};
    use hedgerow_ui_model::startup_banner;
    let err = OpError::new(OpErrorKind::PermissionDenied, "detail");
    let b = startup_banner(&err, Locale::En);
    assert_eq!(b.kind, BannerKind::StartFailed);
    assert!(b.retry);
    assert!(
        b.text.starts_with("Hedgerow could not start."),
        "{}",
        b.text
    );
    assert!(b.text.contains("not allowed"), "{}", b.text);
    assert!(!b.text.contains("detail"));
    let b = startup_banner(&err, Locale::Nb);
    assert!(
        b.text.starts_with("Hedgerow kunne ikke starte."),
        "{}",
        b.text
    );
}

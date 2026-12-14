mod support;

use std::collections::HashSet;
use std::time::Duration;

use hedgerow_backend::{InstallSelection, OpErrorKind, OpEvent, UpdateCheckStatus};
use hedgerow_catalog::AppId;
use hedgerow_core::{AppStatus, Managed};
use hedgerow_ui_model::{
    filter_apps, library, updates, updates_status, DownloadBarModel, Locale, UpdatesStatus,
};
use jiff::Timestamp;
use support::*;

fn now() -> Timestamp {
    "2026-12-14T12:00:00Z".parse().unwrap()
}

fn world() -> hedgerow_backend::LauncherState {
    state(
        vec![
            installed("nimble-newt", "Nimble Newt", "0.5.0"),
            updatable("patient-partridge", "Patient Partridge"),
            not_installed("vigilant-vole", "Vigilant Vole"),
        ],
        vec![],
    )
}

#[test]
fn the_library_has_what_is_installed() {
    let s = world();
    let names: Vec<&str> = library(&s, &HashSet::new())
        .iter()
        .map(|c| c.entry.name.as_str())
        .collect();
    assert_eq!(names, ["Nimble Newt", "Patient Partridge"]);
}

#[test]
fn an_app_that_is_being_installed_is_in_the_library() {
    let s = world();
    let active: HashSet<AppId> = [AppId::new("vigilant-vole").unwrap()].into();
    assert_eq!(library(&s, &active).len(), 3);
}

#[test]
fn updates_are_the_apps_with_a_newer_version() {
    let s = world();
    let list = updates(&s);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].entry.id.as_str(), "patient-partridge");
}

#[test]
fn no_update_data_is_distinct_from_a_completed_check_with_no_offers() {
    let missing = updates_status(None, false, false, now());
    assert_eq!(missing.status, UpdatesStatus::Pending);
    assert!(missing.apps.is_empty());

    let checked = state(
        vec![installed("nimble-newt", "Nimble Newt", "0.5.0")],
        vec![],
    );
    let current = updates_status(Some(&checked), false, false, now());
    assert_eq!(current.status, UpdatesStatus::UpToDate);
    assert!(current.apps.is_empty());
}

#[test]
fn status_keeps_the_last_success_across_refresh_failures() {
    let mut s = world();
    s.update_check.last_success = Some(now());
    for (check, expected) in [
        (UpdateCheckStatus::Checking, UpdatesStatus::Checking),
        (
            UpdateCheckStatus::Failed(OpErrorKind::Offline),
            UpdatesStatus::Offline,
        ),
        (
            UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid),
            UpdatesStatus::CatalogRejected,
        ),
    ] {
        s.update_check.status = check;
        let model = updates_status(Some(&s), false, false, now());
        assert_eq!(model.status, expected);
        assert!(model.apps.is_empty());
        assert_eq!(model.last_success, Some(now()));
        assert!(model
            .last_success_text(Locale::Nb)
            .unwrap()
            .starts_with("Sist"));
    }
    s.update_check.status = UpdateCheckStatus::Complete;
    let model = updates_status(
        Some(&s),
        false,
        false,
        "2027-01-13T00:00:00Z".parse().unwrap(),
    );
    assert_eq!(model.status, UpdatesStatus::Expired);
    assert!(model.apps.is_empty());
}

#[test]
fn a_partial_check_lists_only_current_offers() {
    let mut s = state(
        vec![
            updatable("nimble-newt", "Nimble Newt"),
            updatable("patient-partridge", "Patient Partridge"),
        ],
        vec![],
    );
    let all = updates_status(Some(&s), false, false, now());
    assert_eq!(all.status, UpdatesStatus::Available);
    assert_eq!(all.apps.len(), 2);

    s.update_check.status = UpdateCheckStatus::Incomplete;
    s.update_check.checked.remove(&s.apps[0].entry.id);
    let partial = updates_status(Some(&s), false, false, now());
    assert_eq!(partial.status, UpdatesStatus::Incomplete);
    assert_eq!(partial.apps.len(), 1);
    assert_eq!(partial.apps[0].entry.id.as_str(), "patient-partridge");
    s.update_check.checked.clear();
    let failed = updates_status(Some(&s), false, false, now());
    assert_eq!(failed.status, UpdatesStatus::Incomplete);
    assert!(failed.apps.is_empty());
}

#[test]
fn no_installations_and_externally_managed_installations_have_separate_status() {
    let mut s = state(vec![not_installed("nimble-newt", "Nimble Newt")], vec![]);
    assert_eq!(
        updates_status(Some(&s), false, false, now()).status,
        UpdatesStatus::NoInstalledApps,
    );
    let card = &mut s.apps[0];
    card.view.status = AppStatus::Installed {
        version: Some(ver("0.5.0")),
        managed: Managed::ByStore,
    };
    card.view.actions.open = true;
    assert_eq!(
        updates_status(Some(&s), false, false, now()).status,
        UpdatesStatus::NoneManaged,
    );
}

#[test]
fn search_matches_name_and_summary_without_regard_to_case() {
    let s = world();
    let all: Vec<_> = s.apps.iter().collect();
    assert_eq!(filter_apps(all.clone(), "NEWT", Locale::En).len(), 1);
    assert_eq!(filter_apps(all.clone(), "  ", Locale::En).len(), 3);
    // The summary is "Kort om <name>" in Norwegian and "The <name> summary" in English.
    assert_eq!(filter_apps(all.clone(), "kort om vig", Locale::Nb).len(), 1);
    assert_eq!(filter_apps(all.clone(), "kort om vig", Locale::En).len(), 0);
    assert_eq!(filter_apps(all, "zzz", Locale::En).len(), 0);
}

#[test]
fn the_download_bar_has_name_version_sizes_and_time_left() {
    let card = updatable("patient-partridge", "Patient Partridge");
    let event = OpEvent::Downloading {
        received: 18 * 1024 * 1024,
        total: Some(29 * 1024 * 1024),
    };
    let release = InstallSelection {
        installed: Some(ver("0.4.0")),
        version: ver("0.5.0"),
        download_bytes: None,
    };
    let bar = DownloadBarModel::new(
        &card.entry.id,
        &card.entry.name,
        Some(&release),
        &event,
        Some(Duration::from_secs(12)),
        Locale::Nb,
    );
    assert_eq!(bar.title, "Patient Partridge 0.5.0");
    assert_eq!(bar.detail, "18 av 29 MB · 12 s igjen");
    assert!(bar.can_cancel);
    assert!((bar.fraction.unwrap() - 18.0 / 29.0).abs() < 0.001);
    let en = DownloadBarModel::new(
        &card.entry.id,
        &card.entry.name,
        None,
        &event,
        None,
        Locale::En,
    );
    assert_eq!(en.title, "Patient Partridge");
    assert_eq!(en.detail, "18 of 29 MB");
}

#[test]
fn only_a_download_can_be_cancelled() {
    let card = updatable("patient-partridge", "Patient Partridge");
    for event in [OpEvent::Verifying, OpEvent::Installing] {
        let bar = DownloadBarModel::new(
            &card.entry.id,
            &card.entry.name,
            None,
            &event,
            None,
            Locale::En,
        );
        assert!(!bar.can_cancel);
        assert_eq!(bar.fraction, None);
    }
}

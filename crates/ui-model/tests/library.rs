mod support;

use std::collections::HashSet;
use std::time::Duration;

use hedgerow_backend::OpEvent;
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{filter_apps, library, updates, DownloadBarModel, Locale};
use support::*;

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
    let bar = DownloadBarModel::new(&card, &event, Some(Duration::from_secs(12)), Locale::Nb);
    assert_eq!(bar.title, "Patient Partridge 0.6.0");
    assert_eq!(bar.detail, "18 av 29 MB · 12 s igjen");
    assert!(bar.can_cancel);
    assert!((bar.fraction.unwrap() - 18.0 / 29.0).abs() < 0.001);
    let en = DownloadBarModel::new(&card, &event, None, Locale::En);
    assert_eq!(en.detail, "18 of 29 MB");
}

#[test]
fn only_a_download_can_be_cancelled() {
    let card = updatable("patient-partridge", "Patient Partridge");
    for event in [OpEvent::Verifying, OpEvent::Installing] {
        let bar = DownloadBarModel::new(&card, &event, None, Locale::En);
        assert!(!bar.can_cancel);
        assert_eq!(bar.fraction, None);
    }
}

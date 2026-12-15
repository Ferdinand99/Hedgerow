mod support;

use std::collections::HashSet;

use hedgerow_backend::InstallSelection;
use hedgerow_catalog::{release_news_id, AppId, Freshness};
use hedgerow_core::{Managed, Offer, Target};
use hedgerow_ui_model::{
    active_update_row, update_row, updates_status, Locale, UpdateSummary, UpdatesStatus,
};
use support::*;

const MIB: u64 = 1024 * 1024;

fn sized_app(id: &str, windows: Option<u64>, mac: Option<u64>) -> hedgerow_backend::AppCard {
    let mut card = updatable(id, id);
    card.entry.latest_version = ver("0.6.0");
    card.entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = windows;
    card.entry
        .platforms
        .darwin_universal
        .as_mut()
        .unwrap()
        .download_bytes = mac;
    card
}

#[test]
fn shows_sizes_only_for_the_offered_version_and_target() {
    let mut card = sized_app("a", Some(9 * MIB), Some(17 * MIB));
    let row = update_row(&card, WIN, &[], Locale::En).unwrap();
    let versions = row.versions.unwrap();
    assert_eq!(versions.label, "0.5.0 → 0.6.0");
    assert_eq!(versions.description, "Installed 0.5.0, update to 0.6.0");
    assert_eq!(row.download_size.as_deref(), Some("9.0 MB"));
    let mac = update_row(&card, Some(Target::MacUniversal), &[], Locale::Nb).unwrap();
    assert_eq!(mac.download_size.as_deref(), Some("17 MB"));
    assert_eq!(
        mac.versions.unwrap().description,
        "Installert 0.5.0, oppdater til 0.6.0"
    );

    card.entry.latest_version = ver("0.6.0+different");
    assert_eq!(
        update_row(&card, WIN, &[], Locale::Nb)
            .unwrap()
            .download_size
            .as_deref(),
        Some("Ukjent"),
    );
    card.entry.latest_version = ver("0.6.0");
    card.entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = None;
    assert_eq!(
        update_row(&card, WIN, &[], Locale::En)
            .unwrap()
            .download_size
            .as_deref(),
        Some("Unknown"),
    );
}

#[test]
fn active_updates_show_only_the_selected_installers_release_details() {
    let id = AppId::new("nimble-newt").unwrap();
    let new = news_item(
        "nimble-newt-0-7-0",
        "New offer",
        Some(id.as_str()),
        "2026-12-12T10:00:00Z",
    );
    let old = news_item(
        "nimble-newt-0-6-0",
        "Selected offer",
        Some(id.as_str()),
        "2026-12-11T10:00:00Z",
    );
    let pending = active_update_row(&id, None, &[new.clone(), old.clone()], Locale::En);
    assert!(pending.versions.is_none());
    assert!(pending.download_size.is_none());
    assert!(pending.whats_new.is_none());

    let selection = InstallSelection {
        installed: Some(ver("0.5.0")),
        version: ver("0.6.0"),
        download_bytes: Some(9 * MIB),
    };
    let row = active_update_row(&id, Some(&selection), &[new.clone(), old], Locale::En);
    assert_eq!(row.versions.unwrap().label, "0.5.0 → 0.6.0");
    assert_eq!(row.download_size.as_deref(), Some("9.0 MB"));
    assert_eq!(row.whats_new.unwrap().title, "Selected offer news");
    assert!(active_update_row(&id, Some(&selection), &[new], Locale::En)
        .whats_new
        .is_none());
}

#[test]
fn a_selected_installer_with_unknown_size_matches_the_detail_size_label() {
    let card = sized_app("nimble-newt", Some(9 * MIB), None);
    let selection = InstallSelection {
        installed: Some(ver("0.5.0")),
        version: ver("0.6.0"),
        download_bytes: None,
    };
    for (locale, unknown) in [(Locale::En, "Unknown"), (Locale::Nb, "Ukjent")] {
        let row = active_update_row(&card.entry.id, Some(&selection), &[], locale);
        assert_eq!(row.download_size.as_deref(), Some(unknown));

        let mut detail = hedgerow_ui_model::detail_model(&card, WIN, locale, false, None);
        let size_label = hedgerow_ui_model::t(locale, "detail.download_size");
        detail.show_active_install(None, &[], locale);
        assert!(detail
            .info_rows
            .iter()
            .all(|(label, _)| label != size_label));
        detail.show_active_install(Some(&selection), &[], locale);
        assert!(detail
            .info_rows
            .iter()
            .any(|(label, size)| label == size_label && size == unknown));
    }
}

#[test]
fn shows_only_news_identified_as_the_app_and_its_exact_release() {
    let mut card = sized_app("nimble-newt", Some(MIB), None);
    let correct = release_news_id(card.entry.id.as_str(), &ver("0.6.0"));
    let older = release_news_id(card.entry.id.as_str(), &ver("0.5.0"));
    let matching_news = news_item(
        &correct,
        "Matching",
        Some("nimble-newt"),
        "2026-12-10T10:00:00Z",
    );
    let other_news = [
        news_item(
            &older,
            "Old release",
            Some("nimble-newt"),
            "2026-12-12T10:00:00Z",
        ),
        news_item(&correct, "Other app", Some("other"), "2026-12-11T10:00:00Z"),
        news_item(
            "manual-note",
            "Version unknown",
            Some("nimble-newt"),
            "2026-12-13T10:00:00Z",
        ),
    ];
    assert!(update_row(&card, WIN, &other_news, Locale::En)
        .unwrap()
        .whats_new
        .is_none());
    let news = [other_news[0].clone(), matching_news];
    assert_eq!(
        update_row(&card, WIN, &news, Locale::Nb)
            .unwrap()
            .whats_new
            .unwrap()
            .title,
        "Matching nytt",
    );
    if let hedgerow_core::AppStatus::UpdateAvailable { latest, .. } = &mut card.view.status {
        *latest = ver("0.6.0-rc.1");
    }
    assert!(update_row(&card, WIN, &news, Locale::En)
        .unwrap()
        .whats_new
        .is_none());
}

#[test]
fn sums_only_ready_rows_and_only_when_every_size_is_known_and_fits() {
    let now = "2026-12-14T12:00:00Z".parse().unwrap();
    let mut s = state(
        vec![
            sized_app("a", Some(9 * MIB), Some(12 * MIB)),
            sized_app("b", Some(15 * MIB), None),
            card_with(
                entry("external", "External", true, true),
                WIN,
                Some(installation(Some("0.5.0"), Managed::ByStore)),
                Some(Ok(Offer::Available(ver("0.6.0")))),
                Freshness::Fresh,
            ),
        ],
        vec![],
    );
    let empty = HashSet::new();
    let a_busy = [AppId::new("a").unwrap()].into();
    let both_busy = [AppId::new("a").unwrap(), AppId::new("b").unwrap()].into();
    let overview = updates_status(Some(&s), false, false, now);
    assert_eq!(overview.status, UpdatesStatus::Available);
    assert_eq!(overview.managed_elsewhere[0].entry.id.as_str(), "external");
    let two = overview.summary(&empty, WIN);
    assert_eq!(
        two,
        UpdateSummary {
            count: 2,
            total_bytes: Some(24 * MIB)
        }
    );
    assert_eq!(two.text(Locale::En), "2 updates ready · 24 MB");
    let one = overview.summary(&a_busy, WIN);
    assert_eq!(one.text(Locale::Nb), "1 oppdatering klar · 15 MB");
    assert_eq!(overview.apps.len(), 2);
    assert_eq!(
        overview.summary(&both_busy, WIN),
        UpdateSummary {
            count: 0,
            total_bytes: None
        }
    );
    assert_eq!(
        overview
            .summary(&empty, Some(Target::MacUniversal))
            .text(Locale::Nb),
        "2 oppdateringer klare",
    );

    s.apps[0]
        .entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = Some(u64::MAX);
    let overflow = updates_status(Some(&s), false, false, now).summary(&empty, WIN);
    assert_eq!(
        overflow,
        UpdateSummary {
            count: 2,
            total_bytes: None
        }
    );

    let checking = updates_status(Some(&s), true, false, now);
    assert_eq!(checking.status, UpdatesStatus::Checking);
    assert_eq!(
        checking.summary(&empty, WIN),
        UpdateSummary {
            count: 0,
            total_bytes: None
        }
    );
    assert_eq!(checking.managed_elsewhere.len(), 1);
}

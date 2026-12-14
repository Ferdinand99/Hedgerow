mod support;

use hedgerow_backend::OpEvent;
use hedgerow_catalog::Freshness;
use hedgerow_core::{ArtifactError, Managed, Offer, Target};
use hedgerow_ui_model::{
    card_model, card_model_for, detail_model, Activity, Chip, Locale, MenuAction, PrimaryAction,
};
use support::*;

#[test]
fn unavailable_app_is_greyed_with_reason() {
    let mac_only = card_with(
        entry("mac-only", "Mac Only", false, true),
        WIN,
        None,
        None,
        Freshness::Fresh,
    );
    let m = card_model(&mac_only, WIN, Locale::En, None);
    assert!(m.greyed);
    assert_eq!(m.note.as_deref(), Some("Not available for Windows"));
    assert!(m.primary.is_none());
    assert_eq!(m.chip, Chip::Unavailable);

    let win_only = card_with(
        entry("win-only", "Win Only", true, false),
        Some(Target::MacUniversal),
        None,
        None,
        Freshness::Fresh,
    );
    let m = card_model(&win_only, Some(Target::MacUniversal), Locale::Nb, None);
    assert_eq!(m.note.as_deref(), Some("Ikke tilgjengelig for macOS"));
}

#[test]
fn an_app_that_needs_a_newer_launcher_says_so() {
    let mut e = entry("new", "New", true, true);
    e.min_launcher_version = ver("9.0.0");
    let card = card_with(e, WIN, None, None, Freshness::Fresh);
    let m = card_model(&card, WIN, Locale::En, None);
    assert_eq!(m.note.as_deref(), Some("Requires a newer Hedgerow"));
    assert!(m.greyed);
}

#[test]
fn a_licence_that_is_required_is_not_available_yet() {
    let mut e = entry("paid", "Paid", true, true);
    e.license = hedgerow_catalog::License::Required;
    let card = card_with(e, WIN, None, None, Freshness::Fresh);
    let m = card_model(&card, WIN, Locale::En, None);
    assert_eq!(m.note.as_deref(), Some("Not available yet"));
    assert!(m.primary.is_none());
}

#[test]
fn update_available_shows_update() {
    let m = card_model(
        &updatable("nimble-newt", "Nimble Newt"),
        WIN,
        Locale::En,
        None,
    );
    let primary = m.primary.unwrap();
    assert_eq!(primary.label, "Update");
    assert_eq!(primary.action, PrimaryAction::Update);
    assert!(primary.enabled);
    assert_eq!(m.chip, Chip::UpdateAvailable);
    assert_eq!(m.chip_label, "Update available · 0.6.0");
    // The old version can still be opened from the menu.
    assert!(m.menu.iter().any(|i| i.action == MenuAction::Open));
}

#[test]
fn norwegian_labels() {
    let m = card_model(
        &not_installed("nimble-newt", "Nimble Newt"),
        WIN,
        Locale::Nb,
        None,
    );
    assert_eq!(m.primary.unwrap().label, "Installer");
    let m = card_model(
        &installed("nimble-newt", "Nimble Newt", "0.5.0"),
        WIN,
        Locale::Nb,
        None,
    );
    assert_eq!(m.primary.unwrap().label, "Åpne");
    assert_eq!(m.chip_label, "Oppdatert · 0.5.0");
    assert_eq!(m.summary, "Kort om Nimble Newt");
}

#[test]
fn an_installed_app_opens_and_the_menu_has_the_rest() {
    let m = card_model(
        &installed("nimble-newt", "Nimble Newt", "0.5.0"),
        WIN,
        Locale::En,
        None,
    );
    assert_eq!(m.primary.as_ref().unwrap().action, PrimaryAction::Open);
    assert_eq!(m.chip, Chip::Installed);
    assert_eq!(m.chip_label, "Up to date · 0.5.0");
    let actions: Vec<MenuAction> = m.menu.iter().map(|i| i.action).collect();
    assert_eq!(
        actions,
        [
            MenuAction::Details,
            MenuAction::Website,
            MenuAction::Uninstall
        ]
    );
    assert!(m.menu.last().unwrap().danger);
}

#[test]
fn download_progress_has_fraction_and_percent() {
    let nn = installed("nimble-newt", "Nimble Newt", "0.5.0");
    let p = card_model(
        &nn,
        WIN,
        Locale::En,
        Some(&OpEvent::Downloading {
            received: 50,
            total: Some(100),
        }),
    )
    .progress
    .unwrap();
    assert_eq!(p.fraction, Some(0.5));
    assert!(p.label.contains("50 %"), "{}", p.label);
    let p = card_model(
        &nn,
        WIN,
        Locale::Nb,
        Some(&OpEvent::Downloading {
            received: 62,
            total: Some(100),
        }),
    )
    .progress
    .unwrap();
    assert_eq!(p.label, "Laster ned · 62 %");
}

#[test]
fn a_download_of_unknown_size_is_indeterminate() {
    let nn = not_installed("nimble-newt", "Nimble Newt");
    let p = card_model(
        &nn,
        WIN,
        Locale::En,
        Some(&OpEvent::Downloading {
            received: 500,
            total: None,
        }),
    )
    .progress
    .unwrap();
    assert_eq!(p.fraction, None);
    assert_eq!(p.label, "Downloading…");
}

#[test]
fn verifying_progress_is_indeterminate() {
    let nn = not_installed("nimble-newt", "Nimble Newt");
    let p = card_model(&nn, WIN, Locale::En, Some(&OpEvent::Verifying))
        .progress
        .unwrap();
    assert_eq!(p.fraction, None);
    let p = card_model(&nn, WIN, Locale::En, Some(&OpEvent::Installing))
        .progress
        .unwrap();
    assert_eq!(p.fraction, None);
    assert_eq!(p.label, "Installing…");
}

#[test]
fn a_running_install_disables_install_and_update_but_not_open() {
    let busy = OpEvent::Verifying;
    let fresh = card_model(&not_installed("a", "A"), WIN, Locale::En, Some(&busy));
    assert!(!fresh.primary.unwrap().enabled);
    let update = card_model(&updatable("b", "B"), WIN, Locale::En, Some(&busy));
    assert!(!update.primary.unwrap().enabled);
    // Not while uninstalling.
    let m = card_model_for(
        &installed("c", "C", "1.0.0"),
        WIN,
        Locale::En,
        Some(Activity::Uninstalling),
    );
    assert!(!m.primary.as_ref().unwrap().enabled);
    assert_eq!(m.progress.unwrap().label, "Uninstalling…");
    assert!(m.menu.iter().all(|i| i.action != MenuAction::Uninstall));
}

#[test]
fn expired_catalog_disables_install_but_not_open() {
    let not_here = card_with(
        entry("a", "A", true, true),
        WIN,
        None,
        None,
        Freshness::Expired,
    );
    let install = card_model(&not_here, WIN, Locale::En, None)
        .primary
        .unwrap();
    assert_eq!(install.action, PrimaryAction::Install);
    assert!(!install.enabled);

    let here = card_with(
        entry("b", "B", true, true),
        WIN,
        Some(installation(Some("0.5.0"), Managed::ByLauncher)),
        None,
        Freshness::ClockSuspect,
    );
    let open = card_model(&here, WIN, Locale::En, None).primary.unwrap();
    assert_eq!(open.action, PrimaryAction::Open);
    assert!(open.enabled);
}

#[test]
fn an_update_that_the_catalog_blocks_leaves_the_app_to_be_opened() {
    // Offered 0.6.0 over 0.5.0, but the catalog is expired: no update, open stays.
    let card = card_with(
        entry("a", "A", true, true),
        WIN,
        Some(installation(Some("0.5.0"), Managed::ByLauncher)),
        Some(Ok(Offer::Available(ver("0.6.0")))),
        Freshness::Expired,
    );
    let m = card_model(&card, WIN, Locale::En, None);
    assert_eq!(m.primary.unwrap().action, PrimaryAction::Open);
}

#[test]
fn an_app_that_updates_itself_is_only_opened() {
    let msi = card_with(
        entry("a", "A", true, true),
        WIN,
        Some(installation(Some("0.5.0"), Managed::ByApp)),
        Some(Ok(Offer::Available(ver("0.6.0")))),
        Freshness::Fresh,
    );
    let m = card_model(&msi, WIN, Locale::En, None);
    assert_eq!(m.chip, Chip::ManagedByApp);
    assert_eq!(m.chip_label, "Installed 0.5.0 · updates itself");
    assert_eq!(m.primary.unwrap().action, PrimaryAction::Open);
    assert!(m.menu.iter().all(|i| i.action != MenuAction::Uninstall));

    let store = card_with(
        entry("b", "B", true, true),
        WIN,
        Some(installation(None, Managed::ByStore)),
        None,
        Freshness::Fresh,
    );
    let m = card_model(&store, WIN, Locale::Nb, None);
    assert_eq!(m.chip, Chip::ManagedByStore);
    assert_eq!(m.chip_label, "Installert · Microsoft Store");
}

#[test]
fn an_app_that_the_system_could_not_look_up_has_no_actions_and_says_why() {
    let mut card = not_installed("a", "A");
    card.view.status = hedgerow_core::AppStatus::DetectionFailed;
    card.view.actions = hedgerow_core::Actions::NONE;
    let m = card_model(&card, WIN, Locale::En, None);
    assert_eq!(m.chip, Chip::DetectionFailed);
    assert!(m.primary.is_none());
    assert_eq!(
        m.note.as_deref(),
        Some("Hedgerow could not check whether this app is installed.")
    );
}

#[test]
fn an_app_that_is_being_checked_shows_a_disabled_install() {
    let mut card = not_installed("a", "A");
    card.view.status = hedgerow_core::AppStatus::Checking;
    card.view.actions.install = false;
    let m = card_model(&card, WIN, Locale::En, None);
    assert_eq!(m.chip, Chip::Checking);
    let p = m.primary.unwrap();
    assert!(!p.enabled);
}

#[test]
fn a_release_that_can_not_be_taken_says_so() {
    let card = card_with(
        entry("a", "A", true, true),
        WIN,
        None,
        Some(Err(ArtifactError::BadManifest("x".into()))),
        Freshness::Fresh,
    );
    let m = card_model(&card, WIN, Locale::En, None);
    assert!(!m.primary.unwrap().enabled);
    assert_eq!(m.note.as_deref(), Some("Can't be installed right now"));
}

#[test]
fn detail_picks_dark_screenshots_in_dark_mode() {
    let nn = installed("nimble-newt", "Nimble Newt", "0.5.0");
    let d = detail_model(&nn, WIN, Locale::En, true, None);
    assert_eq!(d.screenshots.len(), 1);
    assert!(d.screenshots.iter().all(|(u, _)| u.path().contains("dark")));
    assert_eq!(d.screenshots[0].1, "Dark window");
    let d = detail_model(&nn, WIN, Locale::Nb, false, None);
    assert!(d
        .screenshots
        .iter()
        .all(|(u, _)| u.path().contains("light")));
    assert_eq!(d.screenshots[0].1, "Lyst vindu");
}

#[test]
fn detail_falls_back_to_the_other_theme_when_there_is_no_picture_for_this_one() {
    let mut card = installed("a", "A", "1.0.0");
    card.entry
        .screenshots
        .retain(|s| s.theme == hedgerow_catalog::Theme::Light);
    let d = detail_model(&card, WIN, Locale::En, true, None);
    assert_eq!(d.screenshots.len(), 1);
}

#[test]
fn detail_says_who_updates_the_app_and_which_version() {
    let own = detail_model(&installed("a", "A", "1.0.0"), WIN, Locale::En, false, None);
    assert_eq!(own.installed.as_deref(), Some("1.0.0"));
    assert!(own.can_uninstall);
    assert!(own
        .info_rows
        .contains(&("Version".to_string(), "1.0.0 (latest)".to_string())));
    assert!(own.info_rows.contains(&(
        "Updated by".to_string(),
        "Hedgerow and the app itself".to_string()
    )));

    let msi = card_with(
        entry("b", "B", true, true),
        WIN,
        Some(installation(Some("0.5.0"), Managed::ByApp)),
        None,
        Freshness::Fresh,
    );
    let d = detail_model(&msi, WIN, Locale::Nb, false, None);
    assert!(d
        .info_rows
        .contains(&("Oppdateres".to_string(), "Av appen selv".to_string())));
    assert!(!d.can_uninstall);

    let store = card_with(
        entry("c", "C", true, true),
        WIN,
        Some(installation(Some("0.5.0"), Managed::ByStore)),
        None,
        Freshness::Fresh,
    );
    let d = detail_model(&store, WIN, Locale::Nb, false, None);
    assert!(d
        .info_rows
        .contains(&("Oppdateres".to_string(), "Av Microsoft Store".to_string())));
}

#[test]
fn detail_of_an_update_shows_both_versions() {
    let d = detail_model(&updatable("a", "A"), WIN, Locale::En, false, None);
    assert_eq!(d.installed.as_deref(), Some("0.5.0"));
    assert_eq!(d.latest.as_deref(), Some("0.6.0"));
    assert!(d
        .info_rows
        .contains(&("Version".to_string(), "0.5.0 (0.6.0 available)".to_string())));
}

#[test]
fn detail_badges_name_the_systems_and_the_licence() {
    let d = detail_model(&installed("a", "A", "1.0.0"), WIN, Locale::En, false, None);
    assert_eq!(
        d.badges,
        ["Up to date · 1.0.0", "macOS and Windows", "Free"]
    );
    let win_only = card_with(
        entry("w", "W", true, false),
        WIN,
        None,
        Some(Ok(Offer::Available(ver("1.0.0")))),
        Freshness::Fresh,
    );
    let d = detail_model(&win_only, WIN, Locale::En, false, None);
    assert_eq!(d.badges, ["Windows", "Free"]);
}

#[test]
fn detail_has_the_description_in_the_language() {
    let d = detail_model(&installed("a", "A", "1.0.0"), WIN, Locale::Nb, false, None);
    assert_eq!(d.description, "Beskrivelse av A");
}

#[test]
fn whats_new_is_the_newest_news_item_of_this_app() {
    use hedgerow_ui_model::detail_model_for;
    let app = updatable("patient-partridge", "Patient Partridge");
    let news = vec![
        news_item(
            "old",
            "Patient Partridge",
            Some("patient-partridge"),
            "2026-12-01T00:00:00Z",
        ),
        news_item(
            "new",
            "Patient Partridge",
            Some("patient-partridge"),
            "2026-12-12T00:00:00Z",
        ),
        news_item(
            "other",
            "Nimble Newt",
            Some("nimble-newt"),
            "2026-12-13T00:00:00Z",
        ),
        news_item("family", "Vigilant Vole", None, "2026-12-13T00:00:00Z"),
    ];
    let d = detail_model_for(&app, WIN, Locale::Nb, false, None, &news);
    let w = d.whats_new.unwrap();
    assert_eq!(w.title, "Patient Partridge nytt");
    assert_eq!(w.text, "Norsk tekst");
    assert_eq!(w.date, "2026-12-12");
    let d = detail_model_for(&app, WIN, Locale::En, false, None, &news);
    // The date is the news item's own; no version is put next to it.
    assert_eq!(d.whats_new.unwrap().date, "2026-12-12");
}

#[test]
fn whats_new_is_left_out_when_the_app_has_no_news() {
    use hedgerow_ui_model::detail_model_for;
    let news = vec![news_item(
        "other",
        "Nimble Newt",
        Some("nimble-newt"),
        "2026-12-13T00:00:00Z",
    )];
    let d = detail_model_for(
        &updatable("patient-partridge", "P"),
        WIN,
        Locale::En,
        false,
        None,
        &news,
    );
    assert!(d.whats_new.is_none());
    assert!(
        detail_model(&updatable("a", "A"), WIN, Locale::En, false, None)
            .whats_new
            .is_none()
    );
}

#[test]
fn an_app_that_the_launcher_installs_is_updated_by_hedgerow_and_the_app_itself() {
    let d = detail_model(&installed("a", "A", "1.0.0"), WIN, Locale::En, false, None);
    assert!(d.info_rows.contains(&(
        "Updated by".to_string(),
        "Hedgerow and the app itself".to_string()
    )));
    let d = detail_model(&installed("a", "A", "1.0.0"), WIN, Locale::Nb, false, None);
    assert!(d.info_rows.contains(&(
        "Oppdateres".to_string(),
        "Hedgerow og appen selv".to_string()
    )));
}

#[test]
fn a_store_is_the_app_store_on_a_mac_and_the_microsoft_store_on_windows() {
    let store = |target| {
        card_with(
            entry("b", "B", true, true),
            Some(target),
            Some(installation(Some("0.5.0"), Managed::ByStore)),
            None,
            Freshness::Fresh,
        )
    };
    let mac = store(Target::MacUniversal);
    let m = card_model(&mac, Some(Target::MacUniversal), Locale::En, None);
    assert_eq!(m.chip_label, "Installed 0.5.0 · App Store");
    let d = detail_model(&mac, Some(Target::MacUniversal), Locale::En, false, None);
    assert!(d
        .info_rows
        .contains(&("Updated by".to_string(), "App Store".to_string())));
    let win = store(Target::WindowsX64);
    let m = card_model(&win, WIN, Locale::En, None);
    assert_eq!(m.chip_label, "Installed 0.5.0 · Microsoft Store");
    let d = detail_model(&win, WIN, Locale::En, false, None);
    assert!(d
        .info_rows
        .contains(&("Updated by".to_string(), "Microsoft Store".to_string())));
}

#[test]
fn details_distinguish_download_bytes_from_the_install_location() {
    let mut card = not_installed("a", "A");
    let d = detail_model(&card, WIN, Locale::En, false, None);
    assert!(!d.info_rows.iter().any(|(key, _)| key == "Installed in"));
    assert!(d
        .info_rows
        .contains(&("Download size".into(), "Unknown".into())));
    card.entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = Some(0);
    card.entry.license_id = Some("  ".into());
    let d = detail_model(&card, WIN, Locale::En, false, None);
    assert!(d
        .info_rows
        .contains(&("Download size".into(), "0 B".into())));
    assert_eq!(d.badges.last().unwrap(), "Free");

    let mut card = updatable("a", "A");
    card.entry.license_id = Some("GPL-3.0-only".into());
    card.install_location = Some("C:/Apps/Blå".into());
    card.entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = Some(1572864);
    let old = detail_model(&card, WIN, Locale::En, false, None);
    assert!(old
        .info_rows
        .contains(&("Download size".into(), "Unknown".into())));
    card.entry.latest_version = ver("0.6.0");
    let d = detail_model(&card, WIN, Locale::Nb, false, None);
    assert!(d.badges.contains(&"Gratis · GPL-3.0-only".into()));
    assert!(d
        .info_rows
        .contains(&("Installert i".into(), "C:/Apps/Blå".into())));
    assert!(d
        .info_rows
        .contains(&("Nedlastingsstørrelse".into(), "1,5 MB".into())));
    let progress = OpEvent::Downloading {
        received: 10,
        total: Some(4096),
    };
    let d = detail_model(&card, WIN, Locale::En, false, Some(&progress));
    assert!(d
        .info_rows
        .contains(&("Download size".into(), "4 KB".into())));
}

#[test]
fn details_use_only_the_target_size_and_hide_empty_paths_and_invalid_ids() {
    let mut msix = installation(Some("1.0.0"), Managed::ByStore);
    msix.kind = hedgerow_core::InstallKind::Msix;
    msix.location.clear();
    let mut card = card_with(
        entry("a", "A", true, true),
        WIN,
        Some(msix),
        Some(Ok(Offer::UpToDate)),
        Freshness::Fresh,
    );
    card.entry.license_id = Some("bad\nid".into());
    card.entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = Some(2048);
    card.entry
        .platforms
        .darwin_universal
        .as_mut()
        .unwrap()
        .download_bytes = Some(8192);
    for (target, size) in [
        (WIN, "2 KB"),
        (Some(Target::MacUniversal), "8 KB"),
        (None, "Unknown"),
    ] {
        let detail = detail_model(&card, target, Locale::En, false, None);
        assert!(detail
            .info_rows
            .contains(&("Download size".into(), size.into())));
        assert!(!detail
            .info_rows
            .iter()
            .any(|(label, _)| label == "Installed in"));
        assert_eq!(detail.badges.last().unwrap(), "Free");
    }
}

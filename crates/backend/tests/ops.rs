//! Install, update, uninstall and open, driven through the commands and events of the backend,
//! against a local HTTPS server and a platform that records what it is asked to do.

mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use hedgerow_backend::{
    is_homepage_url, CatalogSource, Command, Event, LauncherState, OpErrorKind, OpEvent,
    UpdateCheckStatus,
};
use hedgerow_catalog::Freshness;
use hedgerow_core::{AppStatus, InstallKind, Installation, Managed, Target, UnavailableReason};
use hedgerow_platform::PlatformError;
use support::tls_server::Reply;
use support::*;
use url::Url;

const NN: &str = "nimble-newt";
const PP: &str = "patient-partridge";
const NEWT_LATEST: &str =
    "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json";
const NEWT_ICON: &str = "/hedgerow.tools/catalog/v1/icons/nimble-newt.png";

async fn refresh_apps(w: &World) -> LauncherState {
    w.send(Command::Refresh);
    wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Checking
    })
    .await;
    wait_state(&w.handle, |s| {
        s.update_check.status != UpdateCheckStatus::Checking
    })
    .await
}

fn progress_of(events: &[Event]) -> Vec<OpEvent> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Progress { ev, .. } => Some(*ev),
            _ => None,
        })
        .collect()
}

fn publish_sized_catalog(routes: &Routes, seq: u64, version: &str, bytes: u64) {
    let mut value = catalog(seq);
    value["apps"][0]["latest_version"] = version.into();
    value["apps"][0]["platforms"]["windows_x86_64"]["download_bytes"] = bytes.into();
    let catalog = bytes_of(&value);
    let signature = sign_catalog(&catalog, primary());
    routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json",
        Reply::Ok(catalog),
    );
    routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json.sig",
        Reply::Ok(signature.into_bytes()),
    );
}

#[tokio::test]
async fn a_rejected_catalog_remains_visible_through_a_503_during_a_single_update() {
    use hedgerow_backend::AppUpdate;

    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let w = World::start_with_routes(
        Options {
            installed: Some(nsis_user("1.2.2")),
            ..Options::default()
        },
        |routes| {
            routes.set(
                "/dl/nimble-newt/setup.exe",
                Reply::Held {
                    started: started.clone(),
                    release: release.clone(),
                    bytes: payload(),
                },
            );
        },
    )
    .await;
    wait_state(&w.handle, |s| s.update_check.checked.contains(&id(NN))).await;
    w.send(Command::Update(AppUpdate {
        id: id(NN),
        version: ver("1.2.3"),
    }));
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    w.routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json.sig",
        Reply::Ok(b"bad signature".to_vec()),
    );
    let rejected = refresh_apps(&w).await;
    assert_eq!(
        rejected.update_check.status,
        UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid)
    );
    w.routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json",
        Reply::Status(503),
    );
    let failed = refresh_apps(&w).await;
    assert_eq!(failed.update_check.status, rejected.update_check.status);
    assert_eq!(
        failed.catalog.unwrap().last_error,
        Some(OpErrorKind::SignatureInvalid)
    );
    assert!(failed.update_check.checked.is_empty());

    publish_sized_catalog(&w.routes, 1001, "1.2.3", 200_000);
    let verified = refresh_apps(&w).await;
    assert_eq!(verified.update_check.status, UpdateCheckStatus::Complete);
    assert!(verified.update_check.checked.contains(&id(NN)));
    release.notify_one();
    let done = w.until_end(NN).await;
    assert!(matches!(done.last(), Some(Event::Done { .. })));
}

#[tokio::test]
async fn a_single_install_keeps_its_selection_when_refresh_offers_a_newer_release() {
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let w = World::start_with_routes(
        Options {
            installed: Some(nsis_user("1.2.2")),
            ..Options::default()
        },
        |routes| {
            publish_sized_catalog(routes, 1000, "1.2.3", 200_000);
            routes.set(
                "/dl/nimble-newt/setup.exe",
                Reply::Held {
                    started: started.clone(),
                    release: release.clone(),
                    bytes: payload(),
                },
            );
        },
    )
    .await;
    wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    w.send(Command::Install(id(NN)));
    let started_install = collect_until(&w.handle, |event| {
        matches!(event, Event::InstallSelected { .. })
    })
    .await;
    assert!(started_install
        .iter()
        .any(|event| matches!(event, Event::InstallSlot(Some(app)) if *app == id(NN))));
    assert!(
        matches!(started_install.last(), Some(Event::InstallSelected { id: app, release })
        if *app == id(NN)
            && release.installed == Some(ver("1.2.2"))
            && release.version == ver("1.2.3")
            && release.download_bytes == Some(200_000))
    );
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    publish_sized_catalog(&w.routes, 1001, "1.2.4", 300_000);
    publish_release(&w.routes, w.server.port, NN, "1.2.4", app_key());
    let refreshed = refresh_apps(&w).await;
    assert_eq!(refreshed.apps[0].view.latest, Some(ver("1.2.4")));
    assert!(w.fake.installed_versions().is_empty());
    release.notify_one();
    let done = w.until_end(NN).await;
    assert!(matches!(done.last(), Some(Event::Done { .. })));
    assert!(done
        .iter()
        .any(|event| matches!(event, Event::InstallSlot(None))));
    assert!(done
        .iter()
        .all(|event| !matches!(event, Event::InstallSelected { .. })));
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
}

#[tokio::test]
async fn older_or_unusable_installer_offers_do_not_complete_the_check() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    let first = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    assert!(first.apps[0].view.actions.update);

    // An old manifest first matches what is installed, then appears newer than the installation.
    // Neither answer can overrule the newer version already named by the signed catalog.
    publish_release(&w.routes, w.server.port, NN, "1.2.2", app_key());
    for installed in ["1.2.2", "1.2.1"] {
        w.fake.set_installation(Some(nsis_user(installed)));
        w.set_clock("2026-12-14T01:00:00Z");
        let stale = refresh_apps(&w).await;
        assert_eq!(stale.update_check.status, UpdateCheckStatus::Incomplete);
        assert_eq!(
            stale.update_check.last_success,
            first.update_check.last_success
        );
        assert!(stale.update_check.checked.is_empty());
        assert!(stale.apps[0].view.latest.is_none());
        assert!(!stale.apps[0].view.actions.update);
    }

    let wrong_kind = sign_app_file(b"fixture", app_key(), "Nimble Newt.app.tar.gz", "1.2.4");
    for signature in [String::from("!"), wrong_kind] {
        let manifest = serde_json::json!({
            "version": "1.2.4",
            "platforms": {
                "windows-x86_64": {
                    "signature": signature,
                    "url": format!("https://localhost:{}/dl/{NN}/setup.exe", w.server.port),
                },
            },
        });
        w.routes.set(NEWT_LATEST, Reply::Ok(bytes_of(&manifest)));
        let defective = refresh_apps(&w).await;
        assert_eq!(defective.update_check.status, UpdateCheckStatus::Incomplete);
        assert_eq!(
            defective.update_check.last_success,
            first.update_check.last_success
        );
        assert!(defective.update_check.checked.is_empty());
        assert!(defective.apps[0].view.latest.is_none());
        assert!(!defective.apps[0].view.actions.update);
    }

    for version in ["1.2.3", "1.2.4"] {
        publish_release(&w.routes, w.server.port, NN, version, app_key());
        w.set_clock("2026-12-14T02:00:00Z");
        let fresh = refresh_apps(&w).await;
        assert_eq!(fresh.update_check.status, UpdateCheckStatus::Complete);
        assert_eq!(
            fresh.update_check.last_success,
            Some("2026-12-14T02:00:00Z".parse().unwrap())
        );
        assert!(fresh.update_check.checked.contains(&id(NN)));
        assert_eq!(fresh.apps[0].view.latest, Some(ver(version)));
        assert!(fresh.apps[0].view.actions.update);
    }
    assert_eq!(w.download_hits(), 0);
}

#[tokio::test]
async fn refresh_requires_exactly_one_signature_version_matching_the_manifest() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    let first = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    assert!(first.apps[0].view.actions.update);
    w.set_clock("2026-12-14T01:00:00Z");

    for (offered, fields, installed) in [
        ("1.2.3", "", "1.2.2"),
        ("1.2.3", "\tversion:invalid", "1.2.2"),
        ("1.2.3", "\tversion:1.2.3\tversion:1.2.3", "1.2.2"),
        ("1.2.3", "\tversion:1.2.2", "1.2.3"),
        ("1.2.3+manifest", "\tversion:1.2.3+other", "1.2.2"),
    ] {
        w.fake.set_installation(Some(nsis_user(installed)));
        let comment = format!("timestamp:1\tfile:{}{fields}", setup_name(offered));
        let signature = sign_app_comment(&payload(), app_key(), &comment);
        let manifest = serde_json::json!({
            "version": offered,
            "platforms": {
                "windows-x86_64": {
                    "signature": signature,
                    "url": format!("https://localhost:{}/dl/{NN}/setup.exe", w.server.port),
                },
            },
        });
        w.routes.set(NEWT_LATEST, Reply::Ok(bytes_of(&manifest)));
        let incomplete = refresh_apps(&w).await;
        assert_eq!(
            incomplete.update_check.status,
            UpdateCheckStatus::Incomplete,
            "{fields}"
        );
        assert_eq!(
            incomplete.update_check.last_success,
            first.update_check.last_success
        );
        assert!(!incomplete.update_check.checked.contains(&id(NN)));
        assert!(!incomplete.apps[0].view.actions.update);
        assert!(incomplete.apps[0].view.latest.is_none());
    }

    publish_release(&w.routes, w.server.port, NN, "1.2.3+manifest", app_key());
    let recovered = refresh_apps(&w).await;
    assert_eq!(recovered.update_check.status, UpdateCheckStatus::Complete);
    assert_eq!(
        recovered.update_check.last_success,
        Some("2026-12-14T01:00:00Z".parse().unwrap())
    );
    assert!(recovered.update_check.checked.contains(&id(NN)));
    assert_eq!(recovered.apps[0].view.latest, Some(ver("1.2.3+manifest")));
    assert!(recovered.apps[0].view.actions.update);
    assert_eq!(w.download_hits(), 0);
}

#[tokio::test]
async fn a_late_scan_cannot_overwrite_an_install_or_resurrect_a_removed_app() {
    assert_scan_loses_to_operation(Command::Install(id(NN)), false, false).await;
    assert_scan_loses_to_operation(Command::Uninstall(id(NN)), false, false).await;
    assert_scan_loses_to_operation(Command::Install(id(NN)), true, false).await;
    assert_scan_loses_to_operation(Command::Install(id(NN)), false, true).await;
}

#[tokio::test]
async fn a_late_repair_notice_cannot_publish_after_uninstall_or_replace_a_newer_notice() {
    for uninstall in [true, false] {
        let w = World::start(Options {
            installed: Some(nsis_user("1.2.2")),
            ..Options::default()
        })
        .await;
        w.ready().await;
        let first = AtomicBool::new(true);
        let captured = Arc::new(tokio::sync::Notify::new());
        let finished = Arc::new(tokio::sync::Notify::new());
        let (release, held) = mpsc::channel();
        let held = Mutex::new(held);
        *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
            let captured = Arc::clone(&captured);
            let finished = Arc::clone(&finished);
            move |_, found| {
                if first.swap(false, Ordering::SeqCst) {
                    captured.notify_one();
                    held.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(15))
                        .unwrap();
                    finished.notify_one();
                    // The old check cannot observe a notice produced by the newer check.
                    return Ok(if uninstall { found } else { None });
                }
                Ok(found)
            }
        }));

        w.send(Command::CheckRepairNotice(id(NN)));
        wait_for_signal(&captured).await;
        let notice = hedgerow_backend::RepairNotice {
            disposition: hedgerow_backend::RepairDisposition::RetiredResidue,
            location: None,
        };
        *w.fake.0.repair_notice.lock().unwrap() = Some(notice.clone());
        let events = if uninstall {
            w.send(Command::Uninstall(id(NN)));
            let mut operation = w.until_end(NN).await;
            assert_eq!(
                terminal_state(&operation).apps[0].view.status,
                AppStatus::NotInstalled
            );
            if !operation
                .iter()
                .any(|event| matches!(event, Event::RepairNotice { .. }))
            {
                operation.extend(
                    collect_until(&w.handle, |event| {
                        matches!(event, Event::RepairNotice { .. })
                    })
                    .await,
                );
            }
            operation
        } else {
            w.fake.0.repair_pending.store(true, Ordering::SeqCst);
            w.send(Command::RecoverWindowsRepair(id(NN)));
            let events = w.until_end(NN).await;
            assert!(matches!(events.last(), Some(Event::Done { .. })));
            assert_eq!(*w.fake.0.repairs_recovered.lock().unwrap(), [ver("1.2.2")]);
            events
        };
        let expected = (!uninstall).then_some(notice);
        assert!(events.iter().any(|event| {
            matches!(event, Event::RepairNotice { result: Ok(notice), .. } if notice == &expected)
        }));

        release.send(()).unwrap();
        wait_for_signal(&finished).await;
        // No delayed notice may appear while the backend is otherwise idle. The gate
        // below times out only when there is no older publication.
        assert!(tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if matches!(
                    w.handle.events.recv().await.unwrap(),
                    Event::RepairNotice { .. }
                ) {
                    return;
                }
            }
        })
        .await
        .is_err());

        w.fake.0.fail_detect.store(true, Ordering::SeqCst);
        w.send(Command::CheckRepairNotice(id(NN)));
        let events = collect_until(&w.handle, |event| {
            matches!(event, Event::RepairNotice { .. })
        })
        .await;
        assert!(matches!(
            events.last(),
            Some(Event::RepairNotice { result: Err(_), .. })
        ));
    }
}

#[tokio::test]
async fn a_refresh_rechecks_visible_mac_recovery_guidance_even_at_the_same_version() {
    use hedgerow_backend::{RepairDisposition, RepairNotice};

    let w = World::start(Options {
        target: Some(Target::MacUniversal),
        installed: Some(Installation {
            kind: InstallKind::MacApp,
            ..nsis_user("1.2.2")
        }),
        ..Options::default()
    })
    .await;
    wait_state(&w.handle, |state| {
        state.update_check.status != UpdateCheckStatus::Checking
            && state
                .catalog
                .as_ref()
                .is_some_and(|c| c.source == CatalogSource::Network)
    })
    .await;
    let replaced = Arc::new(AtomicBool::new(false));
    let location = Some("/Applications/.hedgerow-repair-fixture".into());
    *w.fake.0.repair_notice_hook.lock().unwrap() = Some(Arc::new({
        let replaced = Arc::clone(&replaced);
        let location = location.clone();
        move |_| {
            Ok(Some(RepairNotice {
                disposition: if replaced.load(Ordering::SeqCst) {
                    RepairDisposition::Uncertain
                } else {
                    RepairDisposition::OriginalRetained
                },
                location: location.clone(),
            }))
        }
    }));
    w.send(Command::CheckRepairNotice(id(NN)));
    let first = collect_until(&w.handle, |event| {
        matches!(event, Event::RepairNotice { .. })
    })
    .await;
    assert!(
        matches!(first.last(), Some(Event::RepairNotice { result: Ok(Some(notice)), .. })
        if notice.disposition == RepairDisposition::OriginalRetained)
    );

    // The ordinary lookup still shows the earlier confirmation. Finder is the
    // authoritative revalidation and sees the replaced live bundle.
    let uncertain = RepairNotice {
        disposition: RepairDisposition::Uncertain,
        location,
    };
    *w.fake.0.reveal_notice.lock().unwrap() = Some(uncertain.clone());
    w.send(Command::RevealRepairNotice(id(NN)));
    let revealed = collect_until(&w.handle, |event| {
        matches!(event, Event::RepairNotice { .. })
    })
    .await;
    assert!(
        matches!(revealed.last(), Some(Event::RepairNotice { result: Ok(Some(notice)), .. }) if notice == &uncertain)
    );

    // Restore displayed advice to the old confirmation, then simulate another
    // external replacement at the same version and location before refreshing.
    w.send(Command::CheckRepairNotice(id(NN)));
    let restored = collect_until(&w.handle, |event| {
        matches!(event, Event::RepairNotice { .. })
    })
    .await;
    assert!(
        matches!(restored.last(), Some(Event::RepairNotice { result: Ok(Some(notice)), .. })
        if notice.disposition == RepairDisposition::OriginalRetained)
    );
    replaced.store(true, Ordering::SeqCst);
    w.send(Command::Refresh);
    let refreshed = collect_until(&w.handle, |event| {
        matches!(event, Event::RepairNotice { .. })
    })
    .await;
    assert!(refreshed
        .iter()
        .any(|event| matches!(event, Event::RepairNoticeCleared(app) if app == &id(NN))));
    assert!(
        matches!(refreshed.last(), Some(Event::RepairNotice { result: Ok(Some(notice)), .. }) if notice == &uncertain)
    );
}

#[tokio::test]
async fn a_scan_supersedes_a_held_windows_repair_notice_after_disappearance_or_detection_failure() {
    use hedgerow_backend::{RepairDisposition, RepairNotice};

    for inconclusive in [false, true] {
        let w = World::start(Options {
            installed: Some(nsis_user("1.2.2")),
            ..Options::default()
        })
        .await;
        wait_state(&w.handle, |state| {
            state.update_check.status == UpdateCheckStatus::Complete
        })
        .await;
        let first = AtomicBool::new(true);
        let entered = Arc::new(tokio::sync::Notify::new());
        let finished = Arc::new(tokio::sync::Notify::new());
        let (release, held) = mpsc::channel();
        let held = Mutex::new(held);
        *w.fake.0.repair_notice_hook.lock().unwrap() = Some(Arc::new({
            let entered = Arc::clone(&entered);
            let finished = Arc::clone(&finished);
            move |installed| {
                if first.swap(false, Ordering::SeqCst) {
                    assert!(installed.is_some());
                    entered.notify_one();
                    held.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(15))
                        .unwrap();
                    finished.notify_one();
                    return Ok(Some(RepairNotice {
                        disposition: RepairDisposition::PlacementConfirmedRecoveryRequired,
                        location: None,
                    }));
                }
                assert!(installed.is_none());
                Ok(None)
            }
        }));
        w.send(Command::CheckRepairNotice(id(NN)));
        wait_for_signal(&entered).await;
        if inconclusive {
            w.fake.0.fail_detect.store(true, Ordering::SeqCst);
        } else {
            w.fake.set_installation(None);
        }
        w.send(Command::Refresh);
        let refreshed = collect_until(&w.handle, |event| {
            matches!(event, Event::RepairNotice { .. })
        })
        .await;
        assert!(
            refreshed
                .iter()
                .filter(|event| matches!(event, Event::RepairNoticeCleared(app) if app == &id(NN)))
                .count()
                >= 2
        );
        assert!(
            matches!(
                refreshed.last(),
                Some(Event::RepairNotice { result: Err(_), .. })
            ) && inconclusive
                || matches!(
                    refreshed.last(),
                    Some(Event::RepairNotice {
                        result: Ok(None),
                        ..
                    })
                ) && !inconclusive
        );
        release.send(()).unwrap();
        wait_for_signal(&finished).await;
        assert!(tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if matches!(
                    w.handle.events.recv().await.unwrap(),
                    Event::RepairNotice { .. }
                ) {
                    return;
                }
            }
        })
        .await
        .is_err());
    }
}

#[tokio::test]
async fn open_invalidates_visible_and_pending_notices_when_it_supersedes_a_scan() {
    assert_action_invalidates_notice(Command::Open(id(NN)), true).await;
}

#[tokio::test]
async fn open_quick_open_and_reveal_invalidate_notices_after_a_same_version_replacement() {
    for command in [
        Command::Open(id(NN)),
        Command::QuickOpen {
            id: id(NN),
            request: 17,
        },
        Command::Reveal(id(NN)),
    ] {
        assert_action_invalidates_notice(command, false).await;
    }
}

async fn assert_action_invalidates_notice(command: Command, removed: bool) {
    use hedgerow_backend::{RepairDisposition, RepairNotice};

    for pending in [false, true] {
        let w = World::start(Options {
            target: Some(Target::MacUniversal),
            installed: Some(Installation {
                kind: InstallKind::MacApp,
                ..nsis_user("1.2.2")
            }),
            ..Options::default()
        })
        .await;
        // This fixture needs a Mac offer after external removal. The default
        // fixture publishes only Windows assets.
        w.routes.set(
            NEWT_LATEST,
            Reply::Ok(target_manifest(&w, Target::MacUniversal)),
        );
        wait_state(&w.handle, |state| {
            state.update_check.status != UpdateCheckStatus::Checking
                && state
                    .catalog
                    .as_ref()
                    .is_some_and(|catalog| catalog.source == CatalogSource::Network)
        })
        .await;

        let notice_calls = Arc::new(AtomicUsize::new(0));
        let notice_read = Arc::new(tokio::sync::Notify::new());
        let notice_finished = Arc::new(tokio::sync::Notify::new());
        let (release_notice, held_notice) = mpsc::channel();
        let held_notice = Mutex::new(held_notice);
        *w.fake.0.repair_notice_hook.lock().unwrap() = Some(Arc::new({
            let notice_calls = Arc::clone(&notice_calls);
            let notice_read = Arc::clone(&notice_read);
            let notice_finished = Arc::clone(&notice_finished);
            move |_| {
                let first = notice_calls.fetch_add(1, Ordering::SeqCst) == 0;
                if first && pending {
                    notice_read.notify_one();
                    held_notice
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(15))
                        .unwrap();
                    notice_finished.notify_one();
                }
                Ok(Some(RepairNotice {
                    disposition: if first {
                        RepairDisposition::OriginalRetained
                    } else {
                        RepairDisposition::Uncertain
                    },
                    location: Some("/Applications/.hedgerow-repair-fixture".into()),
                }))
            }
        }));
        w.send(Command::CheckRepairNotice(id(NN)));
        if pending {
            wait_for_signal(&notice_read).await;
        } else {
            let events = collect_until(&w.handle, |event| {
                matches!(event, Event::RepairNotice { .. })
            })
            .await;
            assert!(
                matches!(events.last(), Some(Event::RepairNotice { result: Ok(Some(notice)), .. })
                if notice.disposition == RepairDisposition::OriginalRetained)
            );
        }

        let scan_read = Arc::new(tokio::sync::Notify::new());
        let first_detection = AtomicBool::new(true);
        let (release_scan, held_scan) = mpsc::channel();
        let held_scan = Mutex::new(held_scan);
        *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
            let scan_read = Arc::clone(&scan_read);
            move |_, found| {
                if first_detection.swap(false, Ordering::SeqCst) {
                    assert!(found.is_some());
                    scan_read.notify_one();
                    held_scan
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(15))
                        .unwrap();
                }
                Ok(found)
            }
        }));
        w.send(Command::Refresh);
        wait_for_signal(&scan_read).await;
        if removed {
            w.fake.set_installation(None);
        }
        // With the same metadata the fixture still changes the next notice to
        // Uncertain, as when a different bundle occupies the same directory.
        w.send(command.clone());
        let mut events = collect_until(&w.handle, |event| {
            matches!(
                (&command, event),
                (_, Event::AppActionRejected { .. })
                    | (Command::Open(_), Event::AppOpened(_))
                    | (
                        Command::QuickOpen { .. },
                        Event::QuickOpenFinished { request: 17, .. }
                    )
            )
        })
        .await;
        assert!(match (&command, events.last()) {
            (Command::Open(_), Some(Event::AppActionRejected { id: app, err })) if removed => {
                app == &id(NN) && err.kind == OpErrorKind::NotAvailable
            }
            (Command::Open(_), Some(Event::AppOpened(app))) if !removed => app == &id(NN),
            (Command::QuickOpen { .. }, Some(Event::QuickOpenFinished { result: Ok(()), .. })) =>
                true,
            // The fake has no native file manager. The authoritative detection
            // still runs before the platform Reveal is refused.
            (Command::Reveal(_), Some(Event::AppActionRejected { id: app, .. })) => app == &id(NN),
            _ => false,
        });
        if !events
            .iter()
            .any(|event| matches!(event, Event::RepairNotice { .. }))
        {
            events.extend(
                collect_until(&w.handle, |event| {
                    matches!(event, Event::RepairNotice { .. })
                })
                .await,
            );
        }
        assert!(events.iter().any(|event| matches!(
            event,
            Event::RepairNotice { result: Ok(Some(notice)), .. }
            if notice.disposition == RepairDisposition::Uncertain
        )));
        assert!(events
            .iter()
            .any(|event| matches!(event, Event::RepairNoticeCleared(app) if app == &id(NN))));
        release_scan.send(()).unwrap();
        let refreshed = wait_state(&w.handle, |state| {
            state.update_check.status != UpdateCheckStatus::Checking
        })
        .await;
        if removed {
            assert_eq!(refreshed.apps[0].view.status, AppStatus::NotInstalled);
        } else {
            assert!(matches!(&refreshed.apps[0].view.status,
                AppStatus::UpdateAvailable { installed, latest }
                    if installed == &ver("1.2.2") && latest == &ver("1.2.3")
            ));
        }
        if pending {
            release_notice.send(()).unwrap();
            wait_for_signal(&notice_finished).await;
        }
        assert_no_extra_repair_notice(&w).await;
        assert_eq!(notice_calls.load(Ordering::SeqCst), 2);
    }
}

async fn assert_no_extra_repair_notice(w: &World) {
    // Negative assertion only. All scheduled operations and positive observations above
    // are synchronized by notifications or terminal events.
    assert!(tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if matches!(
                w.handle.events.recv().await.unwrap(),
                Event::RepairNotice { .. }
            ) {
                return;
            }
        }
    })
    .await
    .is_err());
}

#[tokio::test]
async fn scans_during_a_download_recheck_once_after_success_cancellation_or_failure() {
    for outcome in [None, Some(OpErrorKind::Cancelled), Some(OpErrorKind::Other)] {
        let w = World::start(Options {
            installed: Some(nsis_user("1.2.2")),
            ..Options::default()
        })
        .await;
        wait_state(&w.handle, |state| {
            state.update_check.status == UpdateCheckStatus::Complete
        })
        .await;
        let calls = Arc::new(AtomicUsize::new(0));
        *w.fake.0.repair_notice_hook.lock().unwrap() = Some(Arc::new({
            let calls = Arc::clone(&calls);
            move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        }));
        w.send(Command::CheckRepairNotice(id(NN)));
        let initial = collect_until(&w.handle, |event| {
            matches!(event, Event::RepairNotice { .. })
        })
        .await;
        assert!(matches!(
            initial.last(),
            Some(Event::RepairNotice {
                result: Ok(None),
                ..
            })
        ));

        let (started, release) = hold_app_download(&w, NN);
        if outcome == Some(OpErrorKind::Other) {
            w.fake.0.fail_install.store(true, Ordering::SeqCst);
        }
        w.send(Command::Install(id(NN)));
        wait_for_signal(&started).await;
        for _ in 0..2 {
            w.send(Command::Refresh);
            let refresh = collect_until(&w.handle, |event| {
                matches!(event, Event::State(state) if state.update_check.status == UpdateCheckStatus::Checking)
            }).await;
            let finished = collect_until(&w.handle, |event| {
                matches!(event, Event::State(state) if state.update_check.status != UpdateCheckStatus::Checking)
            }).await;
            assert!(refresh
                .iter()
                .chain(&finished)
                .all(|event| !matches!(event, Event::RepairNotice { .. })));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        w.send(Command::CheckRepairNotice(id(NN)));
        let explicit = collect_until(&w.handle, |event| {
            matches!(
                event,
                Event::AppActionRejected { .. } | Event::RepairNotice { .. }
            )
        })
        .await;
        assert!(
            matches!(explicit.last(), Some(Event::AppActionRejected { err, .. })
            if err.kind == OpErrorKind::Busy)
        );

        let mut events = if outcome == Some(OpErrorKind::Cancelled) {
            w.send(Command::Cancel(id(NN)));
            let events = w.until_end(NN).await;
            release.notify_one();
            events
        } else {
            release.notify_one();
            w.until_end(NN).await
        };
        match outcome {
            Some(expected) => assert!(
                matches!(events.last(), Some(Event::Failed { err, .. }) if err.kind == expected)
            ),
            None => assert!(matches!(events.last(), Some(Event::Done { .. }))),
        }
        if !events
            .iter()
            .any(|event| matches!(event, Event::RepairNotice { .. }))
        {
            events.extend(
                collect_until(&w.handle, |event| {
                    matches!(event, Event::RepairNotice { .. })
                })
                .await,
            );
        }
        let results: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::RepairNotice { result, .. } => Some(result),
                _ => None,
            })
            .collect();
        assert!(matches!(results.as_slice(), [Ok(None)]));
        assert_no_extra_repair_notice(&w).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn first_details_during_a_writer_discover_recovery_once_after_cancellation() {
    use hedgerow_backend::{RepairDisposition, RepairNotice};

    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    wait_state(&w.handle, |state| {
        state.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let notice = RepairNotice {
        disposition: RepairDisposition::RetiredResidue,
        location: Some("/fixture/settled".into()),
    };
    *w.fake.0.repair_notice_hook.lock().unwrap() = Some(Arc::new({
        let calls = Arc::clone(&calls);
        let notice = notice.clone();
        move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some(notice.clone()))
        }
    }));
    let (started, release) = hold_app_download(&w, NN);
    w.send(Command::Install(id(NN)));
    wait_for_signal(&started).await;
    w.send(Command::ObserveRepairNotice(id(NN)));
    // A second navigation before release still schedules one read-only observation.
    w.send(Command::ObserveRepairNotice(id(NN)));
    let mut acknowledgements = 0;
    while acknowledgements < 2 {
        match next_event(&w.handle).await {
            Event::RepairNoticeCleared(app) if app == id(NN) => acknowledgements += 1,
            Event::RepairNotice { .. } | Event::AppActionRejected { .. } => {
                panic!("automatic rediscovery must wait for the writer")
            }
            _ => {}
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    w.send(Command::Cancel(id(NN)));
    let mut events = w.until_end(NN).await;
    release.notify_one();
    assert!(
        matches!(events.last(), Some(Event::Failed { err, .. }) if err.kind == OpErrorKind::Cancelled)
    );
    if !events
        .iter()
        .any(|event| matches!(event, Event::RepairNotice { .. }))
    {
        events.extend(
            collect_until(&w.handle, |event| {
                matches!(event, Event::RepairNotice { .. })
            })
            .await,
        );
    }
    assert!(events.iter().any(|event| matches!(
        event, Event::RepairNotice { result: Ok(Some(actual)), .. } if actual == &notice
    )));
    assert_no_extra_repair_notice(&w).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

fn hold_app_download(w: &World, app: &str) -> (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    w.routes.set(
        &format!("/dl/{app}/setup.exe"),
        Reply::Held {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
            bytes: payload(),
        },
    );
    (started, release)
}

#[tokio::test]
async fn finder_refusals_preserve_verified_status_and_never_defer_the_launch() {
    use hedgerow_backend::{AppUpdate, RepairDisposition, RepairNotice};

    for queue in [true, false] {
        let w = World::start(Options {
            installed: Some(nsis_user("1.2.2")),
            partridge: Some(nsis_user("1.2.2")),
            ..Options::default()
        })
        .await;
        wait_state(&w.handle, |state| {
            state.update_check.status == UpdateCheckStatus::Complete
        })
        .await;
        let notice = RepairNotice {
            disposition: RepairDisposition::OriginalRetained,
            location: Some("/fixture/recovery".into()),
        };
        *w.fake.0.repair_notice.lock().unwrap() = Some(notice.clone());
        *w.fake.0.reveal_notice.lock().unwrap() = Some(notice.clone());
        w.send(Command::ObserveRepairNotice(id(NN)));
        let events = collect_until(&w.handle, |event| {
            matches!(event, Event::RepairNotice { .. })
        })
        .await;
        assert!(
            matches!(events.last(), Some(Event::RepairNotice { result: Ok(Some(actual)), .. }) if actual == &notice)
        );

        if queue {
            let (started, release) = hold_app_download(&w, PP);
            w.send(Command::StartUpdates(vec![AppUpdate {
                id: id(PP),
                version: ver("1.2.3"),
            }]));
            wait_for_signal(&started).await;
            assert_finder_refused_without_touching_notice(&w).await;
            release.notify_one();
            collect_until(&w.handle, |event| {
                matches!(
                    event, Event::UpdateQueue(queue) if !queue.active && !queue.items.is_empty()
                )
            })
            .await;
            assert_no_extra_repair_notice(&w).await;
        } else {
            let started = Arc::new(tokio::sync::Notify::new());
            let (release, held) = mpsc::channel();
            let held = Mutex::new(Some(held));
            *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
                let started = Arc::clone(&started);
                move |_, found| {
                    let receiver = held.lock().unwrap().take();
                    if let Some(receiver) = receiver {
                        started.notify_one();
                        receiver.recv_timeout(Duration::from_secs(15)).unwrap();
                    }
                    Ok(found)
                }
            }));
            w.send(Command::Open(id(NN)));
            wait_for_signal(&started).await;
            assert_finder_refused_without_touching_notice(&w).await;
            release.send(()).unwrap();
            collect_until(&w.handle, |event| {
                matches!(
                    event, Event::RepairNotice { result: Ok(Some(actual)), .. } if actual == &notice
                )
            })
            .await;
            assert_no_extra_repair_notice(&w).await;
        }
        assert_eq!(w.fake.0.reveal_calls.load(Ordering::SeqCst), 0);
    }
}

async fn assert_finder_refused_without_touching_notice(w: &World) {
    w.send(Command::RevealRepairNotice(id(NN)));
    let events = collect_until(&w.handle, |event| {
        matches!(
            event,
            Event::AppActionRejected { .. } | Event::RepairNotice { .. }
        )
    })
    .await;
    assert!(events.iter().all(|event| !matches!(
        event,
        Event::RepairNoticeCleared(_) | Event::RepairNotice { .. }
    )));
    assert!(
        matches!(events.last(), Some(Event::AppActionRejected { id: app, err })
        if app == &id(NN) && err.kind == OpErrorKind::Busy)
    );
}

async fn assert_scan_loses_to_operation(command: Command, late_failure: bool, post_failure: bool) {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    let first = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    let first_call = AtomicBool::new(true);
    let captured = Arc::new(tokio::sync::Notify::new());
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
        let captured = Arc::clone(&captured);
        move |_, found| {
            let first = first_call.swap(false, Ordering::SeqCst);
            if first {
                captured.notify_one();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap();
            }
            if (first && late_failure)
                || (post_failure
                    && found.as_ref().and_then(|i| i.version.as_ref()) == Some(&ver("1.2.3")))
            {
                return Err(PlatformError::Io("test detection error".into()));
            }
            Ok(found)
        }
    }));

    w.set_clock("2026-12-14T03:00:00Z");
    w.send(Command::Refresh);
    tokio::time::timeout(Duration::from_secs(5), captured.notified())
        .await
        .unwrap();
    let installing = matches!(command, Command::Install(_));
    w.send(command);
    let operation = w.until_end(NN).await;
    if post_failure {
        assert!(matches!(operation.last(), Some(Event::Failed { .. })));
    } else {
        assert!(matches!(operation.last(), Some(Event::Done { .. })));
    }
    release.send(()).unwrap();
    let settled = wait_state(&w.handle, |s| {
        s.update_check.status != UpdateCheckStatus::Checking
    })
    .await;
    let app = &settled.apps[0];
    assert!(!app.view.actions.update);
    if post_failure {
        assert_eq!(app.view.status, AppStatus::DetectionFailed);
        assert_eq!(settled.update_check.status, UpdateCheckStatus::Incomplete);
        assert_eq!(
            settled.update_check.last_success,
            first.update_check.last_success
        );
        assert!(settled.update_check.checked.is_empty());
    } else {
        assert_eq!(settled.update_check.status, UpdateCheckStatus::Complete);
        assert_eq!(
            settled.update_check.last_success,
            Some("2026-12-14T03:00:00Z".parse().unwrap())
        );
        assert_eq!(settled.update_check.checked.contains(&id(NN)), installing);
        if installing {
            assert!(
                matches!(&app.view.status, AppStatus::Installed { version: Some(version), .. } if *version == ver("1.2.3"))
            );
        } else {
            assert_eq!(app.view.status, AppStatus::NotInstalled);
        }
    }
}

#[derive(Clone, Copy)]
enum LateMutation {
    Install,
    Uninstall,
    WrongInstalledVersion,
    ReleaseWithBuildMetadata,
}

#[tokio::test]
async fn an_install_publishes_its_result_after_the_deadline() {
    assert_late_mutation(LateMutation::Install).await;
}

#[tokio::test]
async fn an_uninstall_publishes_its_result_after_the_deadline() {
    assert_late_mutation(LateMutation::Uninstall).await;
}

#[tokio::test]
async fn a_late_install_reports_a_version_mismatch_and_keeps_the_actual_version() {
    assert_late_mutation(LateMutation::WrongInstalledVersion).await;
}

#[tokio::test]
async fn an_install_confirms_version_precedence_without_build_metadata() {
    let w = World::start(Options {
        latest: "1.2.3+build7",
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    *w.fake.0.installed_version_override.lock().unwrap() = Some(ver("1.2.3"));
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(matches!(events.last(), Some(Event::Done { .. })));
    assert_eq!(w.fake.installed_versions(), vec![ver("1.2.3+build7")]);
    assert_eq!(w.fake.current().unwrap().version, Some(ver("1.2.3")));
}

#[tokio::test]
async fn an_install_cannot_confirm_an_unreadable_installed_version() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new(|_, mut found| {
        if let Some(installed) = found
            .as_mut()
            .filter(|inst| inst.version == Some(ver("1.2.3")))
        {
            installed.version = None;
        }
        Ok(found)
    }));
    w.send(Command::Install(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::Other).await;
    assert!(err.detail.contains("version 1.2.3 could not be confirmed"));
}

#[tokio::test]
async fn a_late_install_confirms_version_precedence_without_build_metadata() {
    assert_late_mutation(LateMutation::ReleaseWithBuildMetadata).await;
}

fn hold_mutation(w: &World) -> (Arc<tokio::sync::Notify>, mpsc::Sender<()>) {
    let started = Arc::new(tokio::sync::Notify::new());
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    *w.fake.0.mutation_hook.lock().unwrap() = Some(Arc::new({
        let started = Arc::clone(&started);
        move || {
            started.notify_one();
            released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(15))
                .unwrap();
        }
    }));
    (started, release)
}

async fn assert_late_mutation(mutation: LateMutation) {
    let w = World::start(Options {
        latest: if matches!(mutation, LateMutation::ReleaseWithBuildMetadata) {
            "1.2.3+build7"
        } else {
            "1.2.3"
        },
        installed: Some(nsis_user("1.2.2")),
        mutation_timeout: Some(Duration::from_millis(50)),
        ..Options::default()
    })
    .await;
    let first = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    assert!(first.apps[0].view.actions.update);
    *w.fake.0.installed_version_override.lock().unwrap() = match mutation {
        LateMutation::WrongInstalledVersion => Some(ver("1.2.0")),
        LateMutation::ReleaseWithBuildMetadata => Some(ver("1.2.3")),
        _ => None,
    };
    let (started, release) = hold_mutation(&w);

    w.set_clock("2026-12-14T01:00:00Z");
    let installing = !matches!(mutation, LateMutation::Uninstall);
    w.send(if installing {
        Command::Install(id(NN))
    } else {
        Command::Uninstall(id(NN))
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let uncertain = wait_state(&w.handle, |s| {
        s.apps[0].view.status == AppStatus::DetectionFailed
    })
    .await;
    assert_eq!(uncertain.update_check.status, UpdateCheckStatus::Incomplete);
    assert_eq!(
        uncertain.update_check.last_success,
        first.update_check.last_success
    );
    assert_eq!(uncertain.apps[0].view.actions, hedgerow_core::Actions::NONE);

    // The old installation is still visible to the platform. Refresh cannot certify it or
    // restore the update button while the installer or uninstaller is still running.
    assert_eq!(
        w.fake.current().and_then(|inst| inst.version),
        Some(ver("1.2.2"))
    );
    let overlapping = refresh_apps(&w).await;
    assert_eq!(
        overlapping.update_check.status,
        UpdateCheckStatus::Incomplete
    );
    assert_eq!(
        overlapping.update_check.last_success,
        first.update_check.last_success
    );
    assert!(!overlapping.update_check.checked.contains(&id(NN)));
    assert_eq!(overlapping.apps[0].view.status, AppStatus::DetectionFailed);

    w.send(Command::Uninstall(id(NN)));
    w.expect_error(NN, OpErrorKind::Busy).await;
    if installing {
        w.send(Command::Install(id(PP)));
        w.expect_error(PP, OpErrorKind::Busy).await;
    }

    release.send(()).unwrap();
    let events = w.until_end(NN).await;
    let actual = events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::State(state) => Some(state),
            _ => None,
        })
        .expect("the actual state is published before the terminal event");
    assert_eq!(
        actual.update_check.last_success,
        first.update_check.last_success
    );
    match mutation {
        LateMutation::Install | LateMutation::ReleaseWithBuildMetadata => {
            assert!(matches!(events.last(), Some(Event::Done { .. })));
            assert_eq!(
                actual.apps[0].view.status,
                AppStatus::Installed {
                    version: Some(ver("1.2.3")),
                    managed: Managed::ByLauncher
                },
            );
            assert!(!actual.apps[0].view.actions.update);
        }
        LateMutation::Uninstall => {
            assert!(matches!(events.last(), Some(Event::Done { .. })));
            assert_eq!(actual.apps[0].view.status, AppStatus::NotInstalled);
            assert!(actual.apps[0].install_location.is_none());
        }
        LateMutation::WrongInstalledVersion => {
            assert!(matches!(events.last(), Some(Event::Failed { err, .. })
                if err.detail.contains("1.2.0") && err.detail.contains("1.2.3")));
            assert_eq!(
                actual.apps[0].view.status,
                AppStatus::UpdateAvailable {
                    installed: ver("1.2.0"),
                    latest: ver("1.2.3")
                },
            );
        }
    }

    // The next explicit check can succeed again, but was not needed to publish the result above.
    w.set_clock("2026-12-14T02:00:00Z");
    let recovered = refresh_apps(&w).await;
    assert_eq!(recovered.update_check.status, UpdateCheckStatus::Complete);
    assert_eq!(recovered.apps[0].view.status, actual.apps[0].view.status);
    assert_eq!(
        recovered.update_check.last_success,
        Some("2026-12-14T02:00:00Z".parse().unwrap())
    );
}

const REPLACEMENT: &str = "net.example.replacement";
const THIRD_TARGET: &str = "net.example.third";

fn target_name(app: &hedgerow_catalog::AppEntry, target: Target) -> &str {
    match target {
        Target::WindowsX64 => &app.platforms.windows_x86_64.as_ref().unwrap().exe_name,
        Target::MacUniversal => &app.platforms.darwin_universal.as_ref().unwrap().bundle_id,
    }
}

struct SignedTargetCatalog {
    bytes: Vec<u8>,
    signature: Vec<u8>,
}

impl SignedTargetCatalog {
    // Signing opens the encrypted fixture key. Prepare all responses before holding
    // a worker so that only the ordering of refreshes matters inside a barrier.
    fn new(seq: u64, target: Target, name: &str) -> Self {
        let mut catalog = catalog(seq);
        let platform = &mut catalog["apps"][0]["platforms"];
        match target {
            Target::WindowsX64 => {
                platform["windows_x86_64"]["exe_name"] = format!("{name}.exe").into()
            }
            Target::MacUniversal => platform["darwin_universal"]["bundle_id"] = name.into(),
        }
        let bytes = bytes_of(&catalog);
        let signature = sign_catalog(&bytes, primary()).into_bytes();
        Self { bytes, signature }
    }

    fn publish(self, w: &World) {
        w.routes.set(
            "/hedgerow.tools/catalog/v1/catalog.json",
            Reply::Ok(self.bytes),
        );
        w.routes.set(
            "/hedgerow.tools/catalog/v1/catalog.json.sig",
            Reply::Ok(self.signature),
        );
    }
}

fn target_manifest(w: &World, target: Target) -> Vec<u8> {
    let (key, file_name) = match target {
        Target::WindowsX64 => ("windows-x86_64", setup_name("1.2.3")),
        Target::MacUniversal => ("darwin-universal", "Nimble Newt.app.tar.gz".into()),
    };
    // The fake platform reads the signed fixture bytes. It does not unpack a macOS bundle.
    let file = payload();
    let signature = sign_app_file(&file, app_key(), &file_name, "1.2.3");
    w.routes.set("/dl/nimble-newt/setup.exe", Reply::Ok(file));
    let mut manifest = serde_json::json!({"version": "1.2.3", "platforms": {}});
    manifest["platforms"][key] = serde_json::json!({
        "signature": signature,
        "url": format!("https://localhost:{}/dl/{NN}/setup.exe", w.server.port),
    });
    bytes_of(&manifest)
}

fn hold_manifest(
    w: &World,
    bytes: Vec<u8>,
) -> (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    w.routes.set(
        NEWT_LATEST,
        Reply::Held {
            started: started.clone(),
            release: release.clone(),
            bytes,
        },
    );
    (started, release)
}

async fn wait_for_signal(started: &tokio::sync::Notify) {
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
}

#[tokio::test]
async fn each_manual_refresh_is_acknowledged_even_when_it_joins_an_active_check() {
    let w = target_world(Target::WindowsX64).await;
    let manifest = target_manifest(&w, Target::WindowsX64);
    let (requested, release) = hold_manifest(&w, manifest.clone());
    w.send(Command::Refresh);
    wait_for_signal(&requested).await;
    w.send(Command::Refresh);

    let mut admitted = Vec::new();
    for _ in 0..2 {
        let events = collect_until(&w.handle, |event| matches!(event, Event::RefreshHandled)).await;
        let checking = events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::State(state) => Some(&state.update_check),
                _ => None,
            })
            .unwrap();
        assert_eq!(checking.status, UpdateCheckStatus::Checking);
        admitted.push(checking.generation);
    }
    assert_eq!(admitted[0], admitted[1]);

    w.routes.set(NEWT_LATEST, Reply::Ok(manifest));
    release.notify_one();
    let complete = wait_state(&w.handle, |state| {
        state.update_check.generation == admitted[0]
            && state.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    let next = refresh_apps(&w).await;
    assert_eq!(next.update_check.generation, admitted[0] + 1);
    assert_eq!(next.update_check.status, UpdateCheckStatus::Complete);
    assert_eq!(
        next.update_check.last_success,
        complete.update_check.last_success
    );
}

async fn target_world(target: Target) -> World {
    let w = World::start(Options {
        installed: Some(Installation {
            kind: match target {
                Target::WindowsX64 => InstallKind::NsisUser,
                Target::MacUniversal => InstallKind::MacApp,
            },
            ..nsis_user("1.2.2")
        }),
        target: Some(target),
        mutation_timeout: Some(Duration::from_millis(50)),
        ..Options::default()
    })
    .await;
    wait_state(&w.handle, |s| {
        s.catalog
            .as_ref()
            .is_some_and(|catalog| catalog.source == CatalogSource::Network)
            && s.update_check.status != UpdateCheckStatus::Checking
    })
    .await;
    if target == Target::MacUniversal {
        w.routes
            .set(NEWT_LATEST, Reply::Ok(target_manifest(&w, target)));
        let state = refresh_apps(&w).await;
        assert_eq!(state.update_check.status, UpdateCheckStatus::Complete);
    }
    w
}

async fn start_held_mutation(w: &World, installing: bool) -> mpsc::Sender<()> {
    let (started, release) = hold_mutation(w);
    w.send(if installing {
        Command::Install(id(NN))
    } else {
        Command::Uninstall(id(NN))
    });
    wait_for_signal(&started).await;
    wait_state(&w.handle, |s| {
        s.apps[0].view.status == AppStatus::DetectionFailed
    })
    .await;
    release
}

fn terminal_state(events: &[Event]) -> &LauncherState {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::State(state) => Some(state),
            _ => None,
        })
        .expect("state published before the terminal event")
}

#[tokio::test]
async fn late_install_does_not_certify_a_replacement_target() {
    assert_late_mutation_looks_up_replacement(Target::WindowsX64, true).await;
    assert_late_mutation_looks_up_replacement(Target::MacUniversal, true).await;
}

#[tokio::test]
async fn late_uninstall_does_not_clear_a_replacement_target() {
    assert_late_mutation_looks_up_replacement(Target::WindowsX64, false).await;
    assert_late_mutation_looks_up_replacement(Target::MacUniversal, false).await;
}

async fn assert_late_mutation_looks_up_replacement(target: Target, installing: bool) {
    let w = target_world(target).await;
    let replacement_name = match target {
        Target::WindowsX64 => format!("{REPLACEMENT}.exe"),
        Target::MacUniversal => REPLACEMENT.into(),
    };
    let replacement = (!installing).then(|| Installation {
        location: "/apps/replacement".into(),
        ..w.fake.current().unwrap()
    });
    *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
        let replacement = replacement.clone();
        move |app, original| {
            if target_name(app, target) == replacement_name {
                Ok(replacement.clone())
            } else {
                Ok(original)
            }
        }
    }));
    let rotated = SignedTargetCatalog::new(1001, target, REPLACEMENT);
    let manifest = installing.then(|| target_manifest(&w, target));
    let release = start_held_mutation(&w, installing).await;
    rotated.publish(&w);
    let delayed_manifest = if let Some(manifest) = manifest {
        let (requested, release) = hold_manifest(&w, manifest);
        w.send(Command::Refresh);
        wait_for_signal(&requested).await;
        Some(release)
    } else {
        let refreshed = refresh_apps(&w).await;
        assert_eq!(refreshed.catalog.as_ref().unwrap().seq, 1001);
        assert_eq!(refreshed.update_check.status, UpdateCheckStatus::Incomplete);
        None
    };

    release.send(()).unwrap();
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Failed { err, .. }) if err.kind == OpErrorKind::CatalogInvalid)
    );
    let state = terminal_state(&events);
    assert_eq!(state.catalog.as_ref().unwrap().seq, 1001);
    assert_eq!(
        state.apps[0].install_location,
        replacement.map(|inst| inst.location)
    );
    if let Some(release) = delayed_manifest {
        assert_eq!(w.fake.current().unwrap().version, Some(ver("1.2.3")));
        assert_eq!(state.apps[0].view.status, AppStatus::NotInstalled);
        release.notify_one();
        let finished = wait_state(&w.handle, |s| {
            s.update_check.status != UpdateCheckStatus::Checking
        })
        .await;
        assert_eq!(finished.update_check.status, UpdateCheckStatus::Complete);
        assert!(!finished.update_check.checked.contains(&id(NN)));
        assert_eq!(finished.apps[0].view.status, AppStatus::NotInstalled);
    } else {
        assert!(w.fake.current().is_none());
        assert!(state.apps[0].view.actions.update);
    }
}

#[tokio::test]
async fn changes_to_the_other_platform_do_not_invalidate_a_late_app_operation() {
    for (target, other) in [
        (Target::WindowsX64, Target::MacUniversal),
        (Target::MacUniversal, Target::WindowsX64),
    ] {
        for installing in [true, false] {
            let w = target_world(target).await;
            let rotated = SignedTargetCatalog::new(1001, other, REPLACEMENT);
            let release = start_held_mutation(&w, installing).await;
            w.set_clock("2026-12-14T01:00:00Z");
            rotated.publish(&w);
            let overlapping = refresh_apps(&w).await;
            assert_eq!(
                overlapping.update_check.status,
                UpdateCheckStatus::Incomplete
            );
            assert_ne!(
                overlapping.update_check.last_success,
                Some("2026-12-14T01:00:00Z".parse().unwrap())
            );
            release.send(()).unwrap();
            let events = w.until_end(NN).await;
            assert!(matches!(events.last(), Some(Event::Done { .. })));
            let state = terminal_state(&events);
            assert_eq!(
                state.update_check.last_success,
                overlapping.update_check.last_success
            );
            assert_eq!(state.apps[0].install_location.is_some(), installing);
            w.set_clock("2026-12-14T02:00:00Z");
            let verified = refresh_apps(&w).await;
            assert_eq!(verified.update_check.status, UpdateCheckStatus::Complete);
            assert_eq!(
                verified.update_check.last_success,
                Some("2026-12-14T02:00:00Z".parse().unwrap())
            );
        }
    }
}

#[tokio::test]
async fn an_old_replacement_observation_cannot_certify_a_target_that_returns() {
    let target = Target::MacUniversal;
    let w = target_world(target).await;
    let initial = refresh_apps(&w).await.update_check.last_success;
    let present = Arc::new(AtomicBool::new(true));
    let hold_next = Arc::new(AtomicBool::new(false));
    let captured = Arc::new(tokio::sync::Notify::new());
    let (release_detection, released) = mpsc::channel();
    let released = Mutex::new(released);
    *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
        let (present, hold_next, captured) = (present.clone(), hold_next.clone(), captured.clone());
        move |app, original| match target_name(app, target) {
            REPLACEMENT => {
                let detected = present.load(Ordering::SeqCst).then(|| Installation {
                    kind: InstallKind::MacApp,
                    location: "/apps/replacement".into(),
                    ..nsis_user("1.2.3")
                });
                if hold_next.swap(false, Ordering::SeqCst) {
                    captured.notify_one();
                    released
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(15))
                        .unwrap();
                }
                Ok(detected)
            }
            THIRD_TARGET => Ok(None),
            _ => Ok(original),
        }
    }));
    let replacement = SignedTargetCatalog::new(1001, target, REPLACEMENT);
    let third = SignedTargetCatalog::new(1002, target, THIRD_TARGET);
    let returning = SignedTargetCatalog::new(1003, target, REPLACEMENT);
    let manifest = target_manifest(&w, target);
    let release_worker = start_held_mutation(&w, false).await;
    w.set_clock("2026-12-14T01:00:00Z");
    replacement.publish(&w);
    assert_eq!(refresh_apps(&w).await.update_check.last_success, initial);
    hold_next.store(true, Ordering::SeqCst);
    release_worker.send(()).unwrap();
    wait_for_signal(&captured).await;

    present.store(false, Ordering::SeqCst);
    w.set_clock("2026-12-14T02:00:00Z");
    third.publish(&w);
    assert_eq!(refresh_apps(&w).await.update_check.last_success, initial);
    w.set_clock("2026-12-14T03:00:00Z");
    returning.publish(&w);
    let (requested, release_manifest) = hold_manifest(&w, manifest.clone());
    w.send(Command::Refresh);
    wait_for_signal(&requested).await;

    release_detection.send(()).unwrap();
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Failed { err, .. }) if err.kind == OpErrorKind::CatalogInvalid)
    );
    let state = terminal_state(&events);
    assert_eq!(state.apps[0].view.status, AppStatus::DetectionFailed);
    assert!(state.apps[0].install_location.is_none());
    release_manifest.notify_one();
    let failed_check = wait_state(&w.handle, |s| {
        s.update_check.status != UpdateCheckStatus::Checking
    })
    .await;
    assert_eq!(
        failed_check.update_check.status,
        UpdateCheckStatus::Incomplete
    );
    assert_eq!(failed_check.update_check.last_success, initial);
    assert!(!failed_check.update_check.checked.contains(&id(NN)));
    assert!(failed_check.apps[0].install_location.is_none());

    w.routes.set(NEWT_LATEST, Reply::Ok(manifest));
    w.set_clock("2026-12-14T04:00:00Z");
    let verified = refresh_apps(&w).await;
    assert_eq!(verified.apps[0].view.status, AppStatus::NotInstalled);
    assert_eq!(
        verified.update_check.last_success,
        Some("2026-12-14T04:00:00Z".parse().unwrap())
    );
}

#[tokio::test]
async fn a_returning_target_rejects_a_pending_single_detection() {
    assert_returning_target_rejects_pending_detection(false).await;
}

#[tokio::test]
async fn a_returning_target_rechecks_a_pending_original_mutation_detection() {
    assert_returning_target_rejects_pending_detection(true).await;
}

async fn assert_returning_target_rejects_pending_detection(mutation: bool) {
    let target = Target::WindowsX64;
    let w = target_world(target).await;
    let initial = refresh_apps(&w).await.update_check.last_success;
    let replacement = SignedTargetCatalog::new(1001, target, REPLACEMENT);
    let returning = SignedTargetCatalog::new(1002, target, "nimble-newt");
    let manifest = target_manifest(&w, target);
    let release_worker = mutation.then(|| hold_mutation(&w));
    if let Some((started, _)) = &release_worker {
        w.send(Command::Install(id(NN)));
        wait_for_signal(started).await;
    }
    let hold_next = AtomicBool::new(true);
    let captured = Arc::new(tokio::sync::Notify::new());
    let (release_detection, released) = mpsc::channel();
    let released = Mutex::new(released);
    *w.fake.0.detect_hook.lock().unwrap() = Some(Arc::new({
        let captured = Arc::clone(&captured);
        move |_, detected| {
            if hold_next.swap(false, Ordering::SeqCst) {
                assert!(detected.is_some());
                captured.notify_one();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap();
            }
            Ok(detected)
        }
    }));
    if let Some((_, release)) = release_worker {
        release.send(()).unwrap();
    } else {
        w.send(Command::Open(id(NN)));
    }
    wait_for_signal(&captured).await;

    w.fake.set_installation(None);
    replacement.publish(&w);
    refresh_apps(&w).await;
    w.set_clock("2026-12-14T03:00:00Z");
    returning.publish(&w);
    let (requested, release_manifest) = hold_manifest(&w, manifest);
    w.send(Command::Refresh);
    wait_for_signal(&requested).await;
    release_detection.send(()).unwrap();
    let events = w.until_end(NN).await;
    let failed = match (mutation, events.last()) {
        (true, Some(Event::Failed { err, .. }))
        | (false, Some(Event::AppActionRejected { err, .. })) => err,
        _ => panic!("unexpected terminal event: {:?}", events.last()),
    };
    assert_eq!(failed.kind, OpErrorKind::CatalogInvalid);
    let state = terminal_state(&events);
    assert!(state.apps[0].install_location.is_none());
    assert_eq!(state.apps[0].view.status, AppStatus::NotInstalled);
    if mutation {
        assert_eq!(state.update_check.last_success, initial);
    }
    assert_eq!(w.fake.opens(), 0);
    release_manifest.notify_one();
    let verified = wait_state(&w.handle, |s| {
        s.update_check.status != UpdateCheckStatus::Checking
    })
    .await;
    assert_eq!(verified.apps[0].view.status, AppStatus::NotInstalled);
    assert!(!verified.update_check.checked.contains(&id(NN)));
    assert_eq!(
        verified.update_check.last_success,
        Some("2026-12-14T03:00:00Z".parse().unwrap())
    );
}

#[tokio::test]
async fn repeated_checks_finish_while_a_single_image_request_is_held() {
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let w = World::start_with_routes(Options::default(), |routes| {
        routes.set(
            NEWT_ICON,
            Reply::Held {
                started: Arc::clone(&started),
                release: Arc::clone(&release),
                bytes: PNG.to_vec(),
            },
        );
    })
    .await;
    wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    for _ in 0..3 {
        let checked = refresh_apps(&w).await;
        assert_eq!(checked.update_check.status, UpdateCheckStatus::Complete);
        assert!(checked.apps[0].icon.is_none());
    }
    let requests = || {
        w.server
            .requests()
            .iter()
            .filter(|r| r.path == NEWT_ICON)
            .count()
    };
    assert_eq!(requests(), 1);
    release.notify_one();
    wait_state(&w.handle, |s| s.apps[0].icon.is_some()).await;
    assert_eq!(requests(), 1);
}

#[tokio::test]
async fn failed_app_and_catalog_checks_do_not_advance_the_last_success() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.3")),
        ..Options::default()
    })
    .await;
    let initial = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Pending
    })
    .await;
    assert!(initial.catalog.is_none());
    assert!(initial.update_check.last_success.is_none());
    let checked = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    assert_eq!(checked.update_check.last_success, Some(now()));
    assert!(checked.update_check.checked.contains(&id(NN)));

    w.set_clock("2026-12-14T01:00:00Z");
    w.routes.set(
        "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        Reply::Status(503),
    );
    w.send(Command::Refresh);
    let partial = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Incomplete
    })
    .await;
    assert_eq!(
        partial.update_check.last_success,
        checked.update_check.last_success
    );
    assert!(partial.update_check.checked.is_empty());

    w.routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json.sig",
        Reply::Ok(b"bad signature".to_vec()),
    );
    w.send(Command::Refresh);
    let rejected = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid)
    })
    .await;
    assert_eq!(
        rejected.update_check.last_success,
        checked.update_check.last_success
    );
    assert!(
        rejected.catalog.is_some(),
        "the previous verified catalog stays cached"
    );

    publish(&w.routes, w.server.port, &Options::default());
    w.set_clock("2026-12-14T02:00:00Z");
    w.send(Command::Refresh);
    let recovered = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    assert_eq!(
        recovered.update_check.last_success,
        Some("2026-12-14T02:00:00Z".parse().unwrap())
    );
}

#[tokio::test]
async fn install_runs_platform_only_with_verified_artifact() {
    let w = World::start(Options::default()).await;
    let state = w.ready().await;
    assert_eq!(state.apps[0].view.status, AppStatus::NotInstalled);
    assert!(state.apps[0].view.actions.install);
    assert!(state.apps[0].install_location.is_none());

    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
    // The file carries the name the signature gives (with its space), not the name of the URL.
    assert_eq!(w.fake.installed_names(), [setup_name("1.2.3")]);
    // The state that goes with `Done` came first and shows the app as installed.
    let state = events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::State(s) => Some(s.clone()),
            _ => None,
        })
        .expect("a state before Done");
    assert_eq!(
        state.apps[0].install_location.as_deref(),
        Some(std::path::Path::new("/apps/nimble-newt"))
    );
    assert!(matches!(
        state.apps[0].view.status,
        AppStatus::Installed { .. }
    ));
    assert_eq!(w.download_hits(), 1);
}

#[tokio::test]
async fn progress_events_arrive_in_order() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    let progress = progress_of(&events);
    let verifying = progress
        .iter()
        .position(|p| *p == OpEvent::Verifying)
        .expect("Verifying");
    let installing = progress
        .iter()
        .position(|p| *p == OpEvent::Installing)
        .expect("Installing");
    assert!(verifying < installing);
    assert!(progress[..verifying]
        .iter()
        .all(|p| matches!(p, OpEvent::Downloading { .. })));
    assert!(matches!(
        progress[0],
        OpEvent::Downloading { received: 0, .. }
    ));
    // The last piece is always reported, so the window ends at the full size.
    assert_eq!(
        progress[verifying - 1],
        OpEvent::Downloading {
            received: payload().len() as u64,
            total: Some(payload().len() as u64)
        }
    );
    assert_eq!(progress.len() - 1, installing);
    assert!(matches!(events.last(), Some(Event::Done { .. })));
}

#[tokio::test]
async fn bad_artifact_signature_never_reaches_platform() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    // The file is signed with a key that is not the key of the app.
    publish_release(&w.routes, w.server.port, NN, "1.2.3", stranger());
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::SignatureInvalid).await;
    assert!(w.fake.installed_versions().is_empty());
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
}

#[tokio::test]
async fn a_signature_for_another_version_is_rejected_before_the_platform() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    // latest.json says 1.2.3, the signature (correctly made with the key of the app) is of 1.2.2.
    let file = payload();
    let sig = sign_app_file(&file, app_key(), &setup_name("1.2.3"), "1.2.2");
    let latest = serde_json::json!({
        "version": "1.2.3",
        "platforms": { "windows-x86_64": {
            "signature": sig,
            "url": format!("https://localhost:{}/dl/{NN}/setup.exe", w.server.port),
        }},
    });
    w.routes.set(
        "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        Reply::Ok(bytes_of(&latest)),
    );
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::VersionRejected).await;
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn install_refused_while_app_runs() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.0.0")),
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    assert!(matches!(
        state.apps[0].view.status,
        AppStatus::UpdateAvailable { .. }
    ));
    w.fake.set_running(true);
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::AppRunning).await;
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());
    // The same for removing it.
    w.send(Command::Uninstall(id(NN)));
    w.expect_error(NN, OpErrorKind::AppRunning).await;
    assert_eq!(w.fake.uninstalls(), 0);
    // Nothing was closed: closed by the user, the update goes through.
    w.fake.set_running(false);
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
}

#[tokio::test]
async fn install_refused_on_outdated_catalog() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    // The catalog expires while the program runs.
    w.set_clock("2027-02-01T00:00:00Z");
    w.send(Command::Install(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::CatalogOutdated).await;
    assert!(err.detail.contains("date and time"), "{err}");
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn install_refused_when_the_clock_is_behind_the_catalog() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.set_clock("2026-06-01T00:00:00Z");
    w.send(Command::Install(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::CatalogOutdated).await;
    assert!(err.detail.contains("clock"), "{err}");
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn a_rejected_open_does_not_end_a_held_uninstall() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    let (started, release) = hold_mutation(&w);
    w.send(Command::Uninstall(id(NN)));
    wait_for_signal(&started).await;
    w.send(Command::Open(id(NN)));
    let rejected = collect_until(&w.handle, |event| {
        matches!(
            event,
            Event::AppActionRejected { .. } | Event::Failed { .. } | Event::Done { .. }
        )
    })
    .await;
    assert!(
        matches!(rejected.last(), Some(Event::AppActionRejected { id: app, err })
        if *app == id(NN) && err.kind == OpErrorKind::Busy)
    );
    release.send(()).unwrap();
    let terminal = w.until_end(NN).await;
    assert!(matches!(terminal.last(), Some(Event::Done { id: app }) if *app == id(NN)));
}

#[tokio::test]
async fn second_install_same_app_is_busy() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    // A download that goes on for ten seconds.
    w.routes.set(&format!("/dl/{NN}/setup.exe"), Reply::Drip);
    w.send(Command::Install(id(NN)));
    collect_until(&w.handle, |e| {
        matches!(
            e,
            Event::Progress {
                ev: OpEvent::Downloading { .. },
                ..
            }
        )
    })
    .await;
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::Busy).await;
    // Neither an uninstall nor an open gets in between.
    w.send(Command::Uninstall(id(NN)));
    w.expect_error(NN, OpErrorKind::Busy).await;
    // And one install at a time, whatever the app.
    w.send(Command::Install(id(PP)));
    w.expect_error(PP, OpErrorKind::Busy).await;
    // The first one is still the one that runs: stop it.
    w.send(Command::Cancel(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::Cancelled).await;
    assert!(err.detail.contains("cancelled"), "{err}");
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn cancelled_download_leaves_no_file_and_frees_the_app() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.routes.set(&format!("/dl/{NN}/setup.exe"), Reply::Drip);
    w.send(Command::Install(id(NN)));
    collect_until(&w.handle, |e| {
        matches!(
            e,
            Event::Progress {
                ev: OpEvent::Downloading { .. },
                ..
            }
        )
    })
    .await;
    w.send(Command::Cancel(id(NN)));
    w.expect_error(NN, OpErrorKind::Cancelled).await;
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
    // The slot is free: a new try works.
    publish_release(&w.routes, w.server.port, NN, "1.2.3", app_key());
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
}

#[tokio::test]
async fn failed_install_releases_busy_lock() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    publish_release(&w.routes, w.server.port, NN, "1.2.3", stranger());
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::SignatureInvalid).await;
    // The same app, and any other: nothing is held.
    publish_release(&w.routes, w.server.port, NN, "1.2.3", app_key());
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
}

#[tokio::test]
async fn a_failing_installer_releases_the_lock_and_removes_the_download() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.fake
        .0
        .fail_install
        .store(true, std::sync::atomic::Ordering::SeqCst);
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::Other).await;
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
    w.fake
        .0
        .fail_install
        .store(false, std::sync::atomic::Ordering::SeqCst);
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
}

#[tokio::test]
async fn download_file_is_removed_after_install() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(matches!(events.last(), Some(Event::Done { .. })));
    // The folder is there (the backend made it) and nothing is in it.
    assert!(std::fs::read_dir(w.downloads()).unwrap().next().is_none());
}

#[tokio::test]
async fn a_download_that_is_cut_off_leaves_nothing_and_can_be_tried_again() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.routes.set(
        &format!("/dl/{NN}/setup.exe"),
        Reply::Cut {
            declared: 200_000,
            sent: vec![7; 1000],
        },
    );
    w.send(Command::Install(id(NN)));
    w.error_of(NN).await;
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
    assert!(w.fake.installed_versions().is_empty());
    publish_release(&w.routes, w.server.port, NN, "1.2.3", app_key());
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
}

#[tokio::test]
async fn uninstall_of_msi_is_refused() {
    let w = World::start(Options {
        installed: Some(msi("1.0.0")),
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    // Shown as installed, and only to be opened.
    assert_eq!(
        state.apps[0].view.status,
        AppStatus::Installed {
            version: Some(ver("1.0.0")),
            managed: Managed::ByApp
        }
    );
    assert!(state.apps[0].view.actions.open && !state.apps[0].view.actions.uninstall);
    w.send(Command::Uninstall(id(NN)));
    w.expect_error(NN, OpErrorKind::ManagedElsewhere).await;
    assert_eq!(w.fake.uninstalls(), 0);
    // Nor is it installed over.
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::ManagedElsewhere).await;
    assert_eq!(w.download_hits(), 0);
}

#[tokio::test]
async fn uninstall_removes_the_app_and_reports_it() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.0.0")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    w.send(Command::Uninstall(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
    assert_eq!(w.fake.uninstalls(), 1);
    let state = events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::State(s) => Some(s.clone()),
            _ => None,
        })
        .expect("a state before Done");
    assert!(state.apps[0].install_location.is_none());
    assert_eq!(state.apps[0].view.status, AppStatus::NotInstalled);
    assert!(state.apps[0].view.actions.install);
}

#[tokio::test]
async fn an_uninstaller_that_leaves_the_app_is_an_error() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.0.0")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    w.fake
        .0
        .keep_after_uninstall
        .store(true, std::sync::atomic::Ordering::SeqCst);
    w.send(Command::Uninstall(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::Other).await;
    assert!(err.detail.contains("still on the disk"), "{err}");
}

#[tokio::test]
async fn uninstall_still_works_when_the_catalog_has_expired() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.0.0")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    w.set_clock("2027-02-01T00:00:00Z");
    w.send(Command::Uninstall(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::Done { .. })),
        "{events:?}"
    );
    assert_eq!(w.fake.uninstalls(), 1);
}

#[tokio::test]
async fn open_starts_the_app_and_needs_it_installed() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.send(Command::Open(id(NN)));
    w.expect_error(NN, OpErrorKind::NotAvailable).await;
    w.fake.set_installation(Some(nsis_user("1.0.0")));
    w.send(Command::Open(id(NN)));
    for _ in 0..200 {
        if w.fake.opens() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(w.fake.opens(), 1);
}

#[tokio::test]
async fn an_installed_version_newer_than_latest_is_left_alone() {
    let w = World::start(Options {
        installed: Some(nsis_user("3.0.0")),
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    assert!(matches!(
        state.apps[0].view.status,
        AppStatus::Installed { .. }
    ));
    assert!(!state.apps[0].view.actions.update);
    // A command that arrives anyway is refused, not obeyed.
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::VersionRejected).await;
    assert!(w.fake.installed_versions().is_empty());
    assert_eq!(w.download_hits(), 0);
}

#[tokio::test]
async fn an_app_that_needs_a_newer_launcher_is_not_installed() {
    let w = World::start(Options {
        min_launcher: "2.0.0",
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    assert!(matches!(
        state.apps[0].view.status,
        AppStatus::Unavailable(UnavailableReason::LauncherTooOld { .. })
    ));
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::LauncherTooOld).await;
    assert_eq!(w.download_hits(), 0);
}

#[tokio::test]
async fn an_app_for_another_system_is_not_installed() {
    // A Mac-only target, on a catalog whose apps have both.
    let w = World::start(Options {
        target: Some(hedgerow_core::Target::MacUniversal),
        ..Options::default()
    })
    .await;
    // `latest.json` of the tests only has a Windows file.
    let state = w.ready().await;
    assert!(matches!(
        state.apps[0].view.status,
        AppStatus::Unavailable(UnavailableReason::Platform)
    ));
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::NotAvailable).await;
}

#[tokio::test]
async fn a_refusal_by_github_is_explained() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.routes.set(
        "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        Reply::Status(403),
    );
    w.send(Command::Install(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::RateLimited).await;
    assert!(err.detail.contains("rate limit"), "{err}");
    assert!(err.detail.contains("try again later"), "{err}");
    w.routes.set(
        "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        Reply::Status(429),
    );
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::RateLimited).await;
}

#[tokio::test]
async fn an_unknown_app_is_not_available() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.send(Command::Install(id("no-such-app")));
    w.expect_error("no-such-app", OpErrorKind::NotAvailable)
        .await;
}

#[tokio::test]
async fn leftovers_in_downloads_are_removed_at_start_and_the_platform_sweeps_once() {
    let w = World::start(Options {
        before_start: Some(Box::new(|data| {
            let downloads = data.join("downloads");
            std::fs::create_dir_all(downloads.join("nimble-newt-0.9.0")).unwrap();
            std::fs::write(downloads.join("nimble-newt-0.9.0/old-setup.exe"), b"x").unwrap();
            std::fs::write(downloads.join("x.partial"), b"x").unwrap();
            // A catalog from the last run, so that the apps are known to the sweep.
            let bytes = bytes_of(&catalog(900));
            std::fs::write(data.join("catalog.json"), &bytes).unwrap();
            std::fs::write(
                data.join("catalog.json.sig"),
                sign_catalog(&bytes, primary()),
            )
            .unwrap();
        })),
        ..Options::default()
    })
    .await;
    w.ready().await;
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
    // Once, with the bundle names and ids of the catalog (a Mac sweeps with them), after the
    // catalog from the disk was known: the network catalog did not make it a second time.
    let sweeps = w.fake.sweeps();
    assert_eq!(sweeps.len(), 1, "{sweeps:?}");
    assert_eq!(
        sweeps[0],
        [
            (
                "Nimble Newt.app".to_string(),
                "net.opland.nimblenewt".to_string()
            ),
            (
                "Nimble Newt.app".to_string(),
                "net.opland.patientpartridge".to_string()
            ),
        ]
    );
}

#[tokio::test]
async fn catalog_from_the_future_is_clock_suspect() {
    let w = World::start(Options {
        clock: "2026-10-01T00:00:00Z",
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    let info = state.catalog.expect("the catalog is shown");
    assert_eq!(info.freshness, Freshness::ClockSuspect);
    // Installed apps can still be opened; nothing can be installed.
    assert!(!state.apps[0].view.actions.install);
    assert_eq!(info.source, CatalogSource::Network);
}

#[tokio::test]
async fn an_expired_catalog_is_told_apart_from_a_clock_that_is_wrong() {
    let w = World::start(Options {
        clock: "2027-03-01T00:00:00Z",
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    assert_eq!(state.catalog.unwrap().freshness, Freshness::Expired);
}

#[test]
fn only_pages_on_hedgerow_tools_are_opened() {
    let ok = |s: &str| is_homepage_url(&Url::parse(s).unwrap());
    assert!(ok("https://hedgerow.tools/nimble-newt/"));
    assert!(ok("https://hedgerow.tools/"));
    assert!(!ok("http://hedgerow.tools/x"));
    assert!(!ok("https://hedgerow.tools.example.org/x"));
    assert!(!ok("https://example.org/hedgerow.tools"));
    assert!(!ok("https://user@hedgerow.tools/x"));
    assert!(!ok("https://hedgerow.tools:8443/x"));
    // Characters that a program that is given the address could read as something else.
    assert!(!ok("https://hedgerow.tools/a,b"));
    assert!(!ok("https://hedgerow.tools/it's"));
    assert!(!ok("https://hedgerow.tools/a;b"));
    assert!(!ok("https://hedgerow.tools/a|b"));
    assert!(ok("https://hedgerow.tools/a-b_c.d/e?f=g&h=i#j"));
    assert!(!ok("file:///C:/Windows/System32/calc.exe"));
    assert!(!ok("javascript:alert(1)"));
}

#[tokio::test]
async fn dropping_the_commands_stops_the_backend() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    let World { handle, .. } = w;
    let events = handle.events.clone();
    drop(handle);
    // The channel closes once the backend has seen that nobody is listening for it.
    let closed = tokio::time::timeout(Duration::from_secs(30), async {
        while events.recv().await.is_ok() {}
    })
    .await;
    assert!(closed.is_ok(), "the backend did not stop");
}

#[tokio::test]
async fn a_downloads_folder_that_is_a_link_is_never_used() {
    let target = tempfile::tempdir().unwrap();
    std::fs::write(target.path().join("keep.txt"), b"mine").unwrap();
    let w = World::start(Options {
        before_start: Some(Box::new({
            let target = target.path().to_path_buf();
            move |data| make_dir_link(&data.join("downloads"), &target)
        })),
        ..Options::default()
    })
    .await;
    // The backend says so, and does not touch what the link points to.
    let failure = collect_until(&w.handle, |e| matches!(e, Event::Failed { id: None, .. })).await;
    let Some(Event::Failed { err, .. }) = failure.last() else {
        unreachable!()
    };
    assert_eq!(err.kind, OpErrorKind::NotWritable, "{err}");
    // And it stays so until the program is started again: nothing is installed, and the cache
    // is neither read nor written.
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::NotWritable).await;
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());
    assert_eq!(names(target.path()), ["keep.txt"]);
    assert!(!w.data().join("catalog.json").exists());
    assert!(!w.data().join("seen.json").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_data_folder_that_becomes_a_link_while_the_program_runs_is_not_installed_into() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    let moved = w.dir.path().join("moved");
    std::fs::rename(w.data(), &moved).unwrap();
    make_dir_link(&w.data(), &moved);
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::NotWritable).await;
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn the_catalog_expiring_during_the_install_stops_it() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.0.0")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    // The second look at the process list is the one right before the installer: the catalog
    // expires between the download and that.
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clock = w.clock.clone();
    *w.fake.0.running_hook.lock().unwrap() = Some(std::sync::Arc::new(move || {
        if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            *clock.lock().unwrap() = "2027-02-01T00:00:00Z".parse().unwrap();
        }
    }));
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::CatalogOutdated).await;
    assert_eq!(w.download_hits(), 1);
    assert!(w.fake.installed_versions().is_empty());
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
}

#[tokio::test]
async fn a_catalog_that_changed_the_key_during_the_install_stops_it() {
    install_with_refresh(
        |app| app["update_pubkey"] = stranger().public.clone().into(),
        false,
    )
    .await;
}

#[tokio::test]
async fn install_refresh_ignores_windows_download_size() {
    install_with_refresh(
        |app| app["platforms"]["windows_x86_64"]["download_bytes"] = 12345.into(),
        true,
    )
    .await;
}

#[tokio::test]
async fn install_refresh_ignores_other_platform_download_size() {
    install_with_refresh(
        |app| app["platforms"]["darwin_universal"]["download_bytes"] = 67890.into(),
        true,
    )
    .await;
}

#[tokio::test]
async fn install_refresh_rejects_changed_executable() {
    install_with_refresh(
        |app| app["platforms"]["windows_x86_64"]["exe_name"] = "other.exe".into(),
        false,
    )
    .await;
}

#[tokio::test]
async fn install_refresh_rejects_changed_bundle_id() {
    install_with_refresh(
        |app| app["platforms"]["darwin_universal"]["bundle_id"] = "net.example.other".into(),
        false,
    )
    .await;
}

// Replace the signed catalog between download and installation.
async fn install_with_refresh(change: impl FnOnce(&mut serde_json::Value), allowed: bool) {
    let w = World::start(Options {
        installed: Some(nsis_user("1.0.0")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    let mut rotated = catalog(1001);
    change(&mut rotated["apps"][0]);
    let bytes = bytes_of(&rotated);
    let signature = sign_catalog(&bytes, primary()).into_bytes();
    let (routes, commands, data) = (w.routes.clone(), w.handle.commands.clone(), w.data());
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    *w.fake.0.running_hook.lock().unwrap() = Some(std::sync::Arc::new(move || {
        if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) != 1 {
            return;
        }
        routes.set(
            "/hedgerow.tools/catalog/v1/catalog.json",
            Reply::Ok(bytes.clone()),
        );
        routes.set(
            "/hedgerow.tools/catalog/v1/catalog.json.sig",
            Reply::Ok(signature.clone()),
        );
        // A refresh that is already running ignores the command: ask until it is taken.
        for _ in 0..100 {
            let _ = commands.try_send(Command::Refresh);
            std::thread::sleep(Duration::from_millis(200));
            let cached = std::fs::read(data.join("catalog.json")).unwrap_or_default();
            if cached == bytes {
                std::thread::sleep(Duration::from_millis(300));
                return;
            }
        }
    }));
    w.send(Command::Install(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        events.iter().any(|event| matches!(event, Event::State(s)
        if s.catalog.as_ref().is_some_and(|c| c.seq == 1001))),
        "the new catalog must be active before the operation ends"
    );
    if allowed {
        assert!(
            matches!(events.last(), Some(Event::Done { .. })),
            "{events:?}"
        );
        assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
    } else {
        assert!(
            matches!(events.last(), Some(Event::Failed {err, ..}) if err.kind == OpErrorKind::CatalogInvalid),
            "{events:?}"
        );
        assert!(w.fake.installed_versions().is_empty());
    }
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
}

#[tokio::test]
async fn an_installed_version_that_can_not_be_read_is_not_updated() {
    let w = World::start(Options {
        installed: Some(nsis_user_unknown()),
        ..Options::default()
    })
    .await;
    let state = w.ready().await;
    assert!(matches!(
        state.apps[0].view.status,
        AppStatus::Installed { version: None, .. }
    ));
    assert!(!state.apps[0].view.actions.update);
    assert!(state.apps[0].view.actions.open && state.apps[0].view.actions.uninstall);
    w.send(Command::Install(id(NN)));
    w.expect_error(NN, OpErrorKind::VersionRejected).await;
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn another_program_of_the_same_name_is_told_apart() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    w.fake
        .0
        .name_taken
        .store(true, std::sync::atomic::Ordering::SeqCst);
    w.send(Command::Install(id(NN)));
    let err = w.expect_error(NN, OpErrorKind::NameTaken).await;
    assert!(err.detail.contains("same name"), "{err}");
    assert_eq!(names(&w.downloads()), Vec::<String>::new());
}

#[tokio::test]
async fn an_app_the_system_can_not_look_up_is_not_shown_as_not_installed() {
    let w = World::start(Options {
        fail_detect: true,
        ..Options::default()
    })
    .await;
    let state = wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Incomplete
    })
    .await;
    assert!(state.update_check.last_success.is_none());
    assert_eq!(state.apps[0].view.status, AppStatus::DetectionFailed);
    assert!(state.apps[0].install_location.is_none());
    assert_eq!(state.apps[0].view.actions, hedgerow_core::Actions::NONE);
    w.send(Command::Install(id(NN)));
    w.error_of(NN).await;
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn the_news_of_the_catalog_is_in_the_state() {
    let w = World::start(Options::default()).await;
    let state = w.ready().await;
    assert_eq!(state.news.len(), 1);
    assert_eq!(state.news[0].id, "family-news");
}

#[tokio::test]
async fn only_links_that_the_catalog_names_are_opened() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    // An address on hedgerow.tools that the catalog does not name is refused as well.
    w.send(Command::OpenLink(
        Url::parse("https://hedgerow.tools/somewhere-else/").unwrap(),
    ));
    let events = collect_until(&w.handle, |e| matches!(e, Event::LinkFailed { .. })).await;
    match events.last() {
        Some(Event::LinkFailed { id: None, err }) => {
            assert_eq!(err.kind, OpErrorKind::HostNotAllowed, "{err}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_refused_homepage_has_its_own_failure_event() {
    let w = World::start(Options::default()).await;
    w.ready().await;
    let missing = id("missing-app");
    w.send(Command::OpenHomepage(missing.clone()));
    let events = collect_until(&w.handle, |e| {
        matches!(e, Event::LinkFailed { .. } | Event::Failed { .. })
    })
    .await;
    assert!(
        matches!(events.last(), Some(Event::LinkFailed { id: Some(app), err })
        if app == &missing && err.kind == OpErrorKind::NotAvailable)
    );
}

// The update check publishes Complete before the artwork worker begins. The two
// screenshots are the last network batch in this fixture, after icons and news.
async fn wait_for_repair_fixture_network_to_settle(w: &World) {
    wait_state(&w.handle, |state| {
        state.update_check.status == UpdateCheckStatus::Complete
    })
    .await;
    let mut screenshots = std::collections::HashSet::new();
    while screenshots.len() < 2 {
        if let Event::ImageReady { url, .. } = next_event(&w.handle).await {
            if matches!(
                url.path(),
                "/catalog/v1/screenshots/nimble-newt.png"
                    | "/catalog/v1/screenshots/patient-partridge.png"
            ) {
                screenshots.insert(url);
            }
        }
    }
}

#[tokio::test]
async fn recovery_command_uses_the_installed_release_even_when_the_catalog_is_expired() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.2")),
        latest: "1.2.3",
        ..Options::default()
    })
    .await;
    wait_for_repair_fixture_network_to_settle(&w).await;
    w.fake
        .0
        .repair_pending
        .store(true, std::sync::atomic::Ordering::SeqCst);
    w.set_clock("2027-02-01T00:00:00Z");
    let requests_before = w.server.requests().len();
    w.send(Command::RecoverWindowsRepair(id(NN)));
    let events = w.until_end(NN).await;
    assert_eq!(w.server.requests().len(), requests_before);
    assert!(
        matches!(events.last(), Some(Event::Done { id: app }) if *app == id(NN)),
        "{events:?}"
    );
    assert_eq!(*w.fake.0.repairs_recovered.lock().unwrap(), [ver("1.2.2")]);
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn a_blocking_repair_stage_is_reported_before_release_requests() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.3")),
        ..Options::default()
    })
    .await;
    wait_for_repair_fixture_network_to_settle(&w).await;
    w.fake.0.repair_stage_blocked.store(true, Ordering::SeqCst);
    let before = w.server.requests().len();
    w.send(Command::Repair(hedgerow_backend::AppUpdate {
        id: id(NN),
        version: ver("1.2.3"),
    }));
    w.expect_error(NN, OpErrorKind::RepairCopyPresent).await;
    assert_eq!(w.server.requests().len(), before);
}

#[tokio::test]
async fn an_expired_catalog_after_windows_repair_preflight_stops_before_network() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.3")),
        ..Options::default()
    })
    .await;
    wait_for_repair_fixture_network_to_settle(&w).await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let (release, held) = mpsc::channel();
    let held = Mutex::new(held);
    *w.fake.0.repair_preflight_hook.lock().unwrap() = Some(Arc::new({
        let entered = Arc::clone(&entered);
        move || {
            entered.notify_one();
            held.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(15))
                .unwrap();
        }
    }));
    let before = w.server.requests().len();
    w.send(Command::Repair(hedgerow_backend::AppUpdate {
        id: id(NN),
        version: ver("1.2.3"),
    }));
    wait_for_signal(&entered).await;
    w.set_clock("2027-02-01T00:00:00Z");
    release.send(()).unwrap();
    w.expect_error(NN, OpErrorKind::CatalogOutdated).await;
    assert_eq!(w.server.requests().len(), before);
}

#[tokio::test]
async fn a_same_version_signature_naming_another_repair_asset_is_refused_before_download() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.3")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    let path = "/github.com/Ferdinand99/Nimble-Newt/releases/download/v1.2.3/hedgerow-repair-windows-x64-v1.hrp";
    let fixture = b"synthetic signed repair";
    let signature = sign_app_file(fixture, app_key(), "wrong.hrp", "1.2.3");
    w.routes
        .set(&format!("{path}.sig"), Reply::Ok(signature.into_bytes()));
    w.routes.set(path, Reply::Ok(fixture.to_vec()));
    w.send(Command::Repair(hedgerow_backend::AppUpdate {
        id: id(NN),
        version: ver("1.2.3"),
    }));
    w.expect_error(NN, OpErrorKind::SignatureInvalid).await;
    assert!(w
        .server
        .requests()
        .iter()
        .all(|request| request.path != path));
}

#[tokio::test]
async fn checking_recovery_on_a_healthy_install_reports_no_interruption() {
    let w = World::start(Options {
        installed: Some(nsis_user("1.2.3")),
        ..Options::default()
    })
    .await;
    w.ready().await;
    w.send(Command::RecoverWindowsRepair(id(NN)));
    let events = w.until_end(NN).await;
    assert!(
        matches!(events.last(), Some(Event::RepairRecoveryAbsent(app)) if *app == id(NN)),
        "{events:?}"
    );
    assert!(w.fake.0.repairs_recovered.lock().unwrap().is_empty());
    assert_eq!(w.fake.current().unwrap().version, Some(ver("1.2.3")));
}

mod support;

use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use hedgerow_backend::{
    acquire_instance_lock, spawn_backend, AppDeps, AppUpdate, Command, Event, OpErrorKind,
    QueueItemStatus as Status, SelfUpdateDeps, SelfUpdateState, UpdateCheckStatus, UpdateQueue,
};
use hedgerow_core::{AppStatus, Target};
use hedgerow_platform::PlatformError;
use support::tls_server::Reply;
use support::*;
use tokio::sync::Notify;

const NEWT: &str = "nimble-newt";
const PARTRIDGE: &str = "patient-partridge";
const NEWT_LATEST: &str =
    "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json";
const PARTRIDGE_LATEST: &str =
    "/github.com/Ferdinand99/Patient-Partridge/releases/latest/download/latest.json";

fn options() -> Options {
    let mut other = nsis_user("1.2.2");
    other.location = PathBuf::from("/apps/patient-partridge");
    Options {
        installed: Some(nsis_user("1.2.2")),
        partridge: Some(other),
        ..Options::default()
    }
}

fn updates() -> Command {
    Command::StartUpdates(
        [NEWT, PARTRIDGE]
            .into_iter()
            .map(|app| AppUpdate {
                id: id(app),
                version: ver("1.2.3"),
            })
            .collect(),
    )
}

async fn checked(w: &World) {
    wait_state(&w.handle, |s| {
        s.update_check.status == UpdateCheckStatus::Complete && s.update_check.checked.len() == 2
    })
    .await;
}

async fn queue_event(w: &World, accept: impl Fn(&UpdateQueue) -> bool) -> UpdateQueue {
    loop {
        if let Event::UpdateQueue(queue) = next_event(&w.handle).await {
            if accept(&queue) {
                return queue;
            }
        }
    }
}

fn statuses(queue: &UpdateQueue) -> Vec<Status> {
    queue.items.iter().map(|row| row.status).collect()
}

fn hold_first(w: &World) -> (Arc<Notify>, mpsc::Sender<()>, Arc<Mutex<Vec<String>>>) {
    let (release, released) = mpsc::channel();
    let released = Mutex::new(Some(released));
    let started = Arc::new(Notify::new());
    let order = Arc::new(Mutex::new(Vec::new()));
    *w.fake.0.install_hook.lock().unwrap() = Some(Arc::new({
        let started = Arc::clone(&started);
        let order = Arc::clone(&order);
        move |app, _| {
            order.lock().unwrap().push(app.to_string());
            if app.as_str() == NEWT {
                if let Some(released) = released.lock().unwrap().take() {
                    started.notify_one();
                    released.recv_timeout(Duration::from_secs(15)).unwrap();
                }
            }
            Ok(())
        }
    }));
    (started, release, order)
}

async fn wait_started(started: &Notify) {
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
}

#[tokio::test]
async fn queue_holds_exclusive_admission_through_a_timed_out_worker() {
    let w = World::start(Options {
        mutation_timeout: Some(Duration::from_millis(50)),
        ..options()
    })
    .await;
    checked(&w).await;
    let (started, release, order) = hold_first(&w);
    w.send(updates());
    wait_started(&started).await;
    let unsettled = wait_state(&w.handle, |s| {
        s.apps[0].view.status == AppStatus::DetectionFailed
    })
    .await;
    assert!(!unsettled.update_check.checked.contains(&id(NEWT)));

    w.send(updates());
    loop {
        if let Event::UpdateQueueRejected(kind) = next_event(&w.handle).await {
            assert_eq!(kind, OpErrorKind::Busy);
            break;
        }
    }
    w.send(Command::Install(id(PARTRIDGE)));
    w.expect_error(PARTRIDGE, OpErrorKind::Busy).await;
    w.send(Command::Uninstall(id(NEWT)));
    w.expect_error(NEWT, OpErrorKind::Busy).await;
    for command in [Command::Relaunch, Command::InstallSelfUpdate] {
        w.send(command);
        loop {
            if let Event::SelfUpdateRejected { kind, .. } = next_event(&w.handle).await {
                assert_eq!(kind, OpErrorKind::Busy);
                break;
            }
        }
    }
    assert_eq!(&*order.lock().unwrap(), &[NEWT]);
    assert_eq!(w.download_hits(), 1);

    release.send(()).unwrap();
    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&done), [Status::Updated, Status::Updated]);
    assert_eq!(&*order.lock().unwrap(), &[NEWT, PARTRIDGE]);
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3"), ver("1.2.3")]);
}

#[tokio::test]
async fn stopping_keeps_the_current_update_and_retry_takes_only_the_waiting_app() {
    let w = World::start(options()).await;
    checked(&w).await;
    let (started, release, order) = hold_first(&w);
    w.send(updates());
    wait_started(&started).await;
    w.send(Command::StopUpdates);
    let stopping = queue_event(&w, |q| q.stopping).await;
    assert_eq!(statuses(&stopping), [Status::Running, Status::Stopped]);
    release.send(()).unwrap();
    let stopped = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&stopped), [Status::Updated, Status::Stopped]);
    assert_eq!(&*order.lock().unwrap(), &[NEWT]);

    w.send(Command::RetryUpdates);
    let recovered = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&recovered), [Status::Updated, Status::Updated]);
    assert_eq!(&*order.lock().unwrap(), &[NEWT, PARTRIDGE]);
}

#[tokio::test]
async fn retry_excludes_an_app_resolved_by_an_individual_update() {
    let w = World::start(options()).await;
    checked(&w).await;
    let newt_location = PathBuf::from("/apps/nimble-newt");
    let partridge_location = PathBuf::from("/apps/patient-partridge");
    w.fake.set_running_at(newt_location.clone(), true);
    w.fake.set_running_at(partridge_location.clone(), true);
    w.send(updates());
    let failed = queue_event(&w, |q| !q.active).await;
    assert_eq!(
        statuses(&failed),
        [Status::Failed(OpErrorKind::AppRunning); 2]
    );

    w.fake.set_running_at(newt_location, false);
    w.send(Command::Update(failed.items[0].update.clone()));
    let events = w.until_end(NEWT).await;
    assert!(matches!(events.last(), Some(Event::Done { .. })));
    let repaired = events
        .iter()
        .find_map(|event| match event {
            Event::UpdateQueue(queue) => Some(queue),
            _ => None,
        })
        .expect("the individual update resolves its queue result before Done");
    assert_eq!(
        statuses(repaired),
        [
            Status::AlreadyCurrent,
            Status::Failed(OpErrorKind::AppRunning)
        ]
    );
    assert_eq!(repaired.items[0].update, failed.items[0].update);
    assert_eq!(repaired.items[1], failed.items[1]);
    let newt_checks = requests_for(&w, NEWT_LATEST);
    assert_eq!(w.download_hits(), 1);

    w.fake.set_running_at(partridge_location, false);
    w.send(Command::RetryUpdates);
    let started = queue_event(&w, |q| q.active).await;
    assert_eq!(
        statuses(&started),
        [Status::AlreadyCurrent, Status::Waiting]
    );
    let retried = queue_event(&w, |q| !q.active).await;
    assert_eq!(
        statuses(&retried),
        [Status::AlreadyCurrent, Status::Updated]
    );
    assert_eq!(retried.items[1].update, failed.items[1].update);
    assert_eq!(requests_for(&w, NEWT_LATEST), newt_checks);
    assert_eq!(requests_for(&w, "/dl/nimble-newt/setup.exe"), 1);
    assert_eq!(requests_for(&w, "/dl/patient-partridge/setup.exe"), 1);
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3"), ver("1.2.3")]);

    w.send(Command::RetryUpdates);
    expect_queue_rejection(&w, OpErrorKind::NotAvailable).await;
}

async fn fail_queue_before_individual_recheck(w: &World) -> UpdateQueue {
    checked(w).await;
    w.fake.set_running(true);
    w.send(Command::StartUpdates(vec![
        AppUpdate {
            id: id(NEWT),
            version: ver("1.2.4"),
        },
        AppUpdate {
            id: id(PARTRIDGE),
            version: ver("1.2.3"),
        },
    ]));
    let failed = queue_event(w, |queue| !queue.active).await;
    assert_eq!(
        statuses(&failed),
        [Status::Failed(OpErrorKind::AppRunning); 2]
    );
    w.fake.set_running(false);
    failed
}

#[tokio::test]
async fn an_individual_recheck_before_download_resolves_a_failed_queue_item() {
    assert_individual_recheck_resolves_queue(false).await;
}

#[tokio::test]
async fn an_individual_recheck_after_verification_resolves_a_failed_queue_item() {
    assert_individual_recheck_resolves_queue(true).await;
}

async fn assert_individual_recheck_resolves_queue(during_download: bool) {
    let downloading = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let w = World::start_with_routes(options(), |routes| {
        if during_download {
            routes.set(
                "/dl/nimble-newt/setup.exe",
                Reply::Held {
                    started: Arc::clone(&downloading),
                    release: Arc::clone(&release),
                    bytes: payload(),
                },
            );
        }
    })
    .await;
    let failed = fail_queue_before_individual_recheck(&w).await;
    let manifest_hits = requests_for(&w, NEWT_LATEST);
    let approved = AppUpdate {
        id: id(NEWT),
        version: ver("1.2.3"),
    };

    if !during_download {
        w.fake.set_installation(Some(nsis_user("1.2.4")));
    }
    w.send(Command::Update(approved));
    if during_download {
        wait_started(&downloading).await;
        w.fake.set_installation(Some(nsis_user("1.2.4")));
        release.notify_one();
    }

    let events = w.until_end(NEWT).await;
    assert!(matches!(events.last(), Some(Event::Done { .. })));
    let queue = events
        .iter()
        .find_map(|event| match event {
            Event::UpdateQueue(queue) => Some(queue),
            _ => None,
        })
        .expect("a confirmed current version resolves the row before Done");
    assert_eq!(
        statuses(queue),
        [
            Status::AlreadyCurrent,
            Status::Failed(OpErrorKind::AppRunning)
        ]
    );
    assert_eq!(queue.items[0].update, failed.items[0].update);
    assert_eq!(queue.items[1], failed.items[1]);
    assert_eq!(
        events.iter().any(|event| matches!(
            event,
            Event::Progress {
                ev: hedgerow_backend::OpEvent::Verifying,
                ..
            }
        )),
        during_download
    );
    assert!(events.iter().all(|event| !matches!(
        event,
        Event::Progress {
            ev: hedgerow_backend::OpEvent::Installing,
            ..
        }
    )));
    assert_eq!(
        requests_for(&w, NEWT_LATEST),
        manifest_hits + usize::from(during_download)
    );
    assert_eq!(w.download_hits(), usize::from(during_download));
    assert_eq!(w.fake.current().unwrap().version, Some(ver("1.2.4")));
    assert!(w.fake.installed_versions().is_empty());

    w.send(Command::RetryUpdates);
    let started = queue_event(&w, |queue| queue.active).await;
    assert_eq!(
        statuses(&started),
        [Status::AlreadyCurrent, Status::Waiting]
    );
    let retried = queue_event(&w, |queue| !queue.active).await;
    assert_eq!(
        statuses(&retried),
        [Status::AlreadyCurrent, Status::Updated]
    );
    assert_eq!(retried.items[1].update, failed.items[1].update);
    assert_eq!(
        requests_for(&w, NEWT_LATEST),
        manifest_hits + usize::from(during_download)
    );
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);

    w.send(Command::RetryUpdates);
    expect_queue_rejection(&w, OpErrorKind::NotAvailable).await;
}

#[tokio::test]
async fn a_lower_or_unknown_installed_version_does_not_resolve_the_queue_item() {
    let w = World::start(options()).await;
    let failed = fail_queue_before_individual_recheck(&w).await;
    let approved = AppUpdate {
        id: id(NEWT),
        version: ver("1.2.3"),
    };

    w.fake.set_installation(Some(nsis_user("1.2.3")));
    w.send(Command::Update(approved.clone()));
    let lower = w.until_end(NEWT).await;
    assert!(matches!(lower.last(), Some(Event::Done { .. })));
    assert!(lower.iter().all(|ev| !matches!(ev, Event::UpdateQueue(_))));

    w.fake.set_installation(Some(nsis_user_unknown()));
    w.send(Command::Update(approved));
    let unknown = w.until_end(NEWT).await;
    assert!(
        matches!(unknown.last(), Some(Event::Failed { err, .. }) if err.kind == OpErrorKind::Other)
    );
    assert!(unknown
        .iter()
        .all(|ev| !matches!(ev, Event::UpdateQueue(_))));
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());

    w.send(Command::RetryUpdates);
    let retried = queue_event(&w, |queue| queue.active).await;
    assert_eq!(statuses(&retried), [Status::Waiting; 2]);
    assert_eq!(retried.items[0].update, failed.items[0].update);
    assert_eq!(retried.items[1].update, failed.items[1].update);
    queue_event(&w, |queue| !queue.active).await;
}

#[tokio::test]
async fn reopening_the_same_data_folder_does_not_resume_a_stopped_queue() {
    let w = World::start(options()).await;
    checked(&w).await;
    let (started, release, _) = hold_first(&w);
    w.send(updates());
    wait_started(&started).await;
    w.send(Command::StopUpdates);
    queue_event(&w, |q| q.stopping).await;
    release.send(()).unwrap();
    let stopped = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&stopped), [Status::Updated, Status::Stopped]);

    w.handle.commands.close();
    tokio::time::timeout(Duration::from_secs(5), async {
        while w.handle.events.recv().await.is_ok() {}
    })
    .await
    .unwrap();
    let data_dir = w.data();
    let instance_lock = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match acquire_instance_lock(&data_dir) {
                Ok(lock) => break lock,
                Err(err) if err.kind == OpErrorKind::Busy => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(err) => panic!("{err}"),
            }
        }
    })
    .await
    .unwrap();
    let handle = spawn_backend(AppDeps {
        net_catalog: net_for(&w.server, 0),
        net_releases: net_for(&w.server, 5),
        keys: keys(),
        platform: Box::new(w.fake.clone()),
        data_dir,
        clock: Box::new(now),
        launcher_version: ver("1.0.0"),
        target: Some(Target::WindowsX64),
        instance_lock,
        self_update: SelfUpdateDeps::disabled(),
        url_map: Some(url_map(w.server.port)),
        mutation_timeout: None,
        before_install_admission: None,
    });
    let events = collect_until(&handle, |event| {
        matches!(event, Event::State(s) if s.update_check.status == UpdateCheckStatus::Complete)
    })
    .await;
    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::UpdateQueue(_))));
    assert!(matches!(events.last(), Some(Event::State(s)) if s.apps[1].view.actions.update));
    handle.commands.try_send(Command::Relaunch).unwrap();
    let reply = collect_until(&handle, |event| matches!(event, Event::SelfUpdate(_))).await;
    assert!(matches!(
        reply.last(),
        Some(Event::SelfUpdate(SelfUpdateState::Failed(
            OpErrorKind::NotAvailable
        )))
    ));
    assert!(reply
        .iter()
        .all(|event| !matches!(event, Event::UpdateQueue(_))));
    assert_eq!(w.download_hits(), 1);
}

#[tokio::test]
async fn the_second_app_is_rechecked_against_the_frozen_offer() {
    for already_current in [false, true] {
        let w = World::start(options()).await;
        checked(&w).await;
        let (started, release, order) = hold_first(&w);
        w.send(updates());
        wait_started(&started).await;
        if already_current {
            w.fake
                .set_app_installation(&id(PARTRIDGE), Some(nsis_user("1.2.3")));
        } else {
            publish_release(&w.routes, w.server.port, PARTRIDGE, "1.2.4", app_key());
        }
        release.send(()).unwrap();
        let events = collect_until(
            &w.handle,
            |event| matches!(event, Event::UpdateQueue(q) if !q.active),
        )
        .await;
        let Some(Event::UpdateQueue(done)) = events.last() else {
            unreachable!()
        };
        if !already_current {
            let state = events
                .iter()
                .rev()
                .find_map(|event| match event {
                    Event::State(state) => Some(state),
                    _ => None,
                })
                .unwrap();
            assert!(!state.apps[1].view.actions.update);
            assert!(!state.update_check.checked.contains(&id(PARTRIDGE)));
        }
        let expected = if already_current {
            Status::AlreadyCurrent
        } else {
            Status::OfferChanged
        };
        assert_eq!(statuses(done), [Status::Updated, expected]);
        assert!(!done.items[1].status.can_retry());
        assert_eq!(&*order.lock().unwrap(), &[NEWT]);
        assert_eq!(w.download_hits(), 1);
    }
}

#[tokio::test]
async fn a_single_update_will_not_install_a_version_the_user_did_not_approve() {
    let w = World::start(options()).await;
    checked(&w).await;
    publish_release(&w.routes, w.server.port, PARTRIDGE, "1.2.4", app_key());
    w.send(Command::Update(AppUpdate {
        id: id(PARTRIDGE),
        version: ver("1.2.3"),
    }));
    let events = collect_until(
        &w.handle,
        |ev| matches!(ev, Event::AppOfferChanged(app) if *app == id(PARTRIDGE)),
    )
    .await;
    let Some(Event::State(state)) = events
        .iter()
        .rev()
        .find(|event| matches!(event, Event::State(_)))
    else {
        panic!("the stale offer must be cleared before reporting the change");
    };
    assert!(!state.apps[1].view.actions.update);
    assert!(!state.update_check.checked.contains(&id(PARTRIDGE)));
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());

    refresh(&w).await;
    w.send(Command::Update(AppUpdate {
        id: id(PARTRIDGE),
        version: ver("1.2.4"),
    }));
    let events = w.until_end(PARTRIDGE).await;
    assert!(matches!(events.last(), Some(Event::Done { .. })));
    assert_eq!(w.fake.installed_versions(), [ver("1.2.4")]);
}

#[tokio::test]
async fn a_late_refresh_reply_cannot_restore_an_offer_but_the_next_check_can() {
    let w = World::start(options()).await;
    checked(&w).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    w.routes.set(
        NEWT_LATEST,
        Reply::Held {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
            bytes: newt_manifest(w.server.port, "1.2.3"),
        },
    );
    w.send(Command::Refresh);
    wait_started(&started).await;

    // The refresh has the formerly approved answer in flight, while the operation is
    // given an older manifest. Neither response should make the old button actionable.
    w.routes.set(
        NEWT_LATEST,
        Reply::Ok(newt_manifest(w.server.port, "1.2.2")),
    );
    let approved = AppUpdate {
        id: id(NEWT),
        version: ver("1.2.3"),
    };
    w.send(Command::Update(approved.clone()));
    let ended = collect_until(
        &w.handle,
        |ev| matches!(ev, Event::AppOfferChanged(app) if *app == approved.id),
    )
    .await;
    assert!(matches!(ended.last(), Some(Event::AppOfferChanged(_))));
    release.notify_one();
    let late = wait_state(&w.handle, |s| {
        s.update_check.status != UpdateCheckStatus::Checking
    })
    .await;
    assert!(!late.apps[0].view.actions.update);
    assert!(!late.update_check.checked.contains(&approved.id));
    assert_eq!(w.download_hits(), 0);

    // The same exact version is valid again in a new check. It takes a new selection
    // to download it, even when more than one check sees it.
    publish_release(&w.routes, w.server.port, NEWT, "1.2.3", app_key());
    publish_catalog(&w.routes, 1001);
    for _ in 0..2 {
        let checked = refresh(&w).await;
        assert!(checked.update_check.checked.contains(&approved.id));
        assert!(checked.apps[0].view.actions.update);
        assert_eq!(
            checked.apps[0].view.latest.as_ref(),
            Some(&approved.version)
        );
        assert_eq!(w.download_hits(), 0);
        assert!(w.fake.installed_versions().is_empty());
    }
    w.send(Command::Update(approved));
    let events = w.until_end(NEWT).await;
    assert!(matches!(events.last(), Some(Event::Done { .. })));
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
}

#[tokio::test]
async fn an_app_that_updates_itself_during_the_download_is_not_reinstalled() {
    let downloading = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let w = World::start_with_routes(options(), |routes| {
        routes.set(
            "/dl/nimble-newt/setup.exe",
            Reply::Held {
                started: downloading.clone(),
                release: release.clone(),
                bytes: payload(),
            },
        );
    })
    .await;
    checked(&w).await;
    w.send(updates());
    wait_started(&downloading).await;
    w.fake.set_installation(Some(nsis_user("1.2.4")));
    release.notify_one();
    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&done), [Status::AlreadyCurrent, Status::Updated]);
    assert_eq!(
        w.fake.current().and_then(|inst| inst.version),
        Some(ver("1.2.4"))
    );
    assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);
}

#[tokio::test]
async fn local_network_and_running_app_errors_leave_only_the_failed_item_to_retry() {
    for (network, failing) in [
        (false, NEWT),
        (false, PARTRIDGE),
        (true, NEWT),
        (true, PARTRIDGE),
    ] {
        let w = World::start(options()).await;
        checked(&w).await;
        let location = PathBuf::from(format!("/apps/{failing}"));
        if network {
            let url = if failing == NEWT {
                NEWT_LATEST
            } else {
                PARTRIDGE_LATEST
            };
            w.routes.set(url, Reply::Status(503));
        } else {
            w.fake.set_running_at(location.clone(), true);
        }
        w.send(updates());
        let done = queue_event(&w, |q| !q.active).await;
        let reason = if network {
            OpErrorKind::Other
        } else {
            OpErrorKind::AppRunning
        };
        for row in done.items {
            let expected = if row.update.id.as_str() == failing {
                Status::Failed(reason)
            } else {
                Status::Updated
            };
            assert_eq!(row.status, expected);
        }
        assert_eq!(w.fake.installed_versions(), [ver("1.2.3")]);

        if network {
            publish_release(&w.routes, w.server.port, failing, "1.2.3", app_key());
        } else {
            w.fake.set_running_at(location, false);
        }
        w.send(Command::RetryUpdates);
        let recovered = queue_event(&w, |q| !q.active).await;
        assert_eq!(statuses(&recovered), [Status::Updated, Status::Updated]);
        assert_eq!(w.fake.installed_versions(), [ver("1.2.3"), ver("1.2.3")]);
    }
}

#[tokio::test]
async fn expiration_during_an_install_stops_the_next_app() {
    let w = World::start(options()).await;
    checked(&w).await;
    let (started, release, order) = hold_first(&w);
    w.send(updates());
    wait_started(&started).await;
    w.set_clock("2027-02-01T00:00:00Z");
    release.send(()).unwrap();
    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(
        statuses(&done),
        [
            Status::Updated,
            Status::Failed(OpErrorKind::CatalogOutdated)
        ]
    );
    assert_eq!(&*order.lock().unwrap(), &[NEWT]);
    assert_eq!(w.download_hits(), 1);
}

const CATALOG: &str = "/hedgerow.tools/catalog/v1/catalog.json";
const CATALOG_SIGNATURE: &str = "/hedgerow.tools/catalog/v1/catalog.json.sig";

fn publish_catalog(routes: &Routes, seq: u64) {
    let bytes = bytes_of(&catalog(seq));
    let signature = sign_catalog(&bytes, primary()).into_bytes();
    routes.set(CATALOG, Reply::Ok(bytes));
    routes.set(CATALOG_SIGNATURE, Reply::Ok(signature));
}

fn requests_for(w: &World, path: &str) -> usize {
    w.server
        .requests()
        .iter()
        .filter(|req| req.path == path)
        .count()
}

async fn refresh(w: &World) -> hedgerow_backend::LauncherState {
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

async fn expect_queue_rejection(w: &World, expected: OpErrorKind) {
    loop {
        if let Event::UpdateQueueRejected(kind) = next_event(&w.handle).await {
            assert_eq!(kind, expected);
            return;
        }
    }
}

#[tokio::test]
async fn a_catalog_rejection_survives_a_later_503_until_verified_and_retried() {
    assert_catalog_rejection_with_503(b"bad signature".to_vec()).await;
}

#[tokio::test]
async fn invalid_utf8_and_oversized_catalog_signatures_survive_a_later_503() {
    assert_catalog_rejection_with_503(vec![0xff]).await;
    assert_catalog_rejection_with_503(vec![b'a'; 4097]).await;
}

async fn assert_catalog_rejection_with_503(signature: Vec<u8>) {
    let w = World::start(options()).await;
    checked(&w).await;
    let (started, release, order) = hold_first(&w);
    let manifest_hits = requests_for(&w, PARTRIDGE_LATEST);
    w.send(updates());
    wait_started(&started).await;
    w.routes.set(CATALOG_SIGNATURE, Reply::Ok(signature));
    let rejected = refresh(&w).await;
    assert_eq!(
        rejected.update_check.status,
        UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid)
    );
    w.routes.set(CATALOG, Reply::Status(503));
    let failed_again = refresh(&w).await;
    assert_eq!(
        failed_again.update_check.status,
        rejected.update_check.status
    );
    assert_eq!(
        failed_again.catalog.unwrap().last_error,
        Some(OpErrorKind::SignatureInvalid)
    );
    release.send(()).unwrap();

    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&done), [Status::Updated, Status::Stopped]);
    w.send(Command::RetryUpdates);
    expect_queue_rejection(&w, OpErrorKind::SignatureInvalid).await;
    w.send(updates());
    expect_queue_rejection(&w, OpErrorKind::SignatureInvalid).await;
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), manifest_hits);
    assert_eq!(requests_for(&w, "/dl/patient-partridge/setup.exe"), 0);
    assert_eq!(&*order.lock().unwrap(), &[NEWT]);

    publish_catalog(&w.routes, 1001);
    let verified = refresh(&w).await;
    assert_eq!(verified.update_check.status, UpdateCheckStatus::Complete);
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), manifest_hits + 1);
    assert_eq!(requests_for(&w, "/dl/patient-partridge/setup.exe"), 0);
    w.send(Command::RetryUpdates);
    let recovered = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&recovered), [Status::Updated, Status::Updated]);
    assert_eq!(&*order.lock().unwrap(), &[NEWT, PARTRIDGE]);
}

fn newt_manifest(port: u16, version: &str) -> Vec<u8> {
    let signature = sign_app_file(&payload(), app_key(), &setup_name(version), version);
    bytes_of(&serde_json::json!({
        "version": version,
        "platforms": {
            "windows-x86_64": {
                "signature": signature,
                "url": format!("https://localhost:{port}/dl/{NEWT}/setup.exe"),
            }
        }
    }))
}

#[tokio::test]
async fn a_catalog_stop_during_a_held_manifest_prevents_the_download() {
    let w = World::start(options()).await;
    checked(&w).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    w.routes.set(
        NEWT_LATEST,
        Reply::Held {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
            bytes: newt_manifest(w.server.port, "1.2.3"),
        },
    );
    let other_manifest_hits = requests_for(&w, PARTRIDGE_LATEST);
    w.send(updates());
    wait_started(&started).await;
    w.routes
        .set(CATALOG_SIGNATURE, Reply::Ok(b"bad signature".to_vec()));
    let rejected = refresh(&w).await;
    assert_eq!(
        rejected.update_check.status,
        UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid)
    );
    release.notify_one();
    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(
        statuses(&done),
        [
            Status::Failed(OpErrorKind::SignatureInvalid),
            Status::Stopped
        ]
    );
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), other_manifest_hits);
    assert_eq!(w.download_hits(), 0);
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn a_catalog_stop_at_the_platform_boundary_prevents_installer_admission() {
    let started = Arc::new(Notify::new());
    let (release, released) = mpsc::channel();
    let released = Mutex::new(Some(released));
    let w = World::start(Options {
        before_install_admission: Some(Arc::new({
            let started = Arc::clone(&started);
            move || {
                if let Some(released) = released.lock().unwrap().take() {
                    started.notify_one();
                    released.recv_timeout(Duration::from_secs(15)).unwrap();
                }
            }
        })),
        ..options()
    })
    .await;
    checked(&w).await;
    let other_manifest_hits = requests_for(&w, PARTRIDGE_LATEST);
    w.send(updates());
    wait_started(&started).await;
    assert_eq!(w.download_hits(), 1);
    w.routes
        .set(CATALOG_SIGNATURE, Reply::Ok(b"bad signature".to_vec()));
    let rejected = refresh(&w).await;
    assert_eq!(
        rejected.update_check.status,
        UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid)
    );
    release.send(()).unwrap();
    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(
        statuses(&done),
        [
            Status::Failed(OpErrorKind::SignatureInvalid),
            Status::Stopped
        ]
    );
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), other_manifest_hits);
    assert_eq!(w.download_hits(), 1);
    assert!(w.fake.installed_versions().is_empty());
}

#[tokio::test]
async fn repairing_the_catalog_does_not_resume_the_active_queue() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let w = World::start_with_routes(options(), |routes| {
        routes.set(
            "/dl/nimble-newt/setup.exe",
            Reply::Held {
                started: started.clone(),
                release: release.clone(),
                bytes: payload(),
            },
        );
    })
    .await;
    checked(&w).await;
    let manifest_hits = requests_for(&w, PARTRIDGE_LATEST);
    w.send(updates());
    wait_started(&started).await;
    w.routes
        .set(CATALOG_SIGNATURE, Reply::Ok(b"bad signature".to_vec()));
    refresh(&w).await;
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), manifest_hits);

    publish_catalog(&w.routes, 1001);
    refresh(&w).await;
    let recovered_check_hits = requests_for(&w, PARTRIDGE_LATEST);
    release.notify_one();
    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(
        statuses(&done),
        [
            Status::Failed(OpErrorKind::SignatureInvalid),
            Status::Stopped
        ]
    );
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), recovered_check_hits);
    assert_eq!(requests_for(&w, "/dl/patient-partridge/setup.exe"), 0);
    assert!(w.fake.installed_versions().is_empty());

    w.send(Command::RetryUpdates);
    wait_started(&started).await;
    release.notify_one();
    let retried = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&retried), [Status::Updated, Status::Updated]);
}

#[tokio::test]
async fn a_catalog_write_failure_stops_waiting_apps() {
    let w = World::start(options()).await;
    checked(&w).await;
    let (started, release, order) = hold_first(&w);
    let manifest_hits = requests_for(&w, PARTRIDGE_LATEST);
    w.send(updates());
    wait_started(&started).await;
    let seen = w.data().join("seen.json");
    std::fs::remove_file(&seen).unwrap();
    std::fs::create_dir(&seen).unwrap();
    publish_catalog(&w.routes, 1001);
    refresh(&w).await;
    release.send(()).unwrap();

    let done = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&done), [Status::Updated, Status::Stopped]);
    w.send(Command::RetryUpdates);
    expect_queue_rejection(&w, OpErrorKind::NotWritable).await;
    assert_eq!(requests_for(&w, PARTRIDGE_LATEST), manifest_hits);
    assert_eq!(requests_for(&w, "/dl/patient-partridge/setup.exe"), 0);
    assert_eq!(&*order.lock().unwrap(), &[NEWT]);

    std::fs::remove_dir(seen).unwrap();
    refresh(&w).await;
    w.send(Command::RetryUpdates);
    let retried = queue_event(&w, |q| !q.active).await;
    assert_eq!(statuses(&retried), [Status::Updated, Status::Updated]);
}

#[tokio::test]
async fn signature_catalog_and_space_failures_stop_before_the_next_app() {
    for kind in [
        OpErrorKind::SignatureInvalid,
        OpErrorKind::CatalogOutdated,
        OpErrorKind::DiskFull,
    ] {
        let w = World::start(options()).await;
        checked(&w).await;
        match kind {
            OpErrorKind::SignatureInvalid => {
                publish_release(&w.routes, w.server.port, NEWT, "1.2.3", stranger());
            }
            OpErrorKind::CatalogOutdated => w.set_clock("2027-02-01T00:00:00Z"),
            OpErrorKind::DiskFull => {
                *w.fake.0.install_hook.lock().unwrap() = Some(Arc::new(|_, _| {
                    Err(PlatformError::Io("no space left on device".into()))
                }));
            }
            _ => unreachable!(),
        }
        w.send(updates());
        let stopped = queue_event(&w, |q| !q.active).await;
        assert_eq!(statuses(&stopped), [Status::Failed(kind), Status::Stopped]);
        assert!(w.fake.installed_versions().is_empty());
    }
}

#[tokio::test]
async fn missing_empty_oversized_and_malformed_signatures_stop_and_allow_explicit_retry() {
    for signature in [
        None,
        Some(String::new()),
        Some("a".repeat(4097)),
        Some("!".into()),
    ] {
        let w = World::start(options()).await;
        checked(&w).await;
        let manifest_hits = requests_for(&w, PARTRIDGE_LATEST);
        let mut asset = serde_json::json!({
            "url": format!("https://localhost:{}/dl/{NEWT}/setup.exe", w.server.port)
        });
        if let Some(signature) = signature {
            asset["signature"] = signature.into();
        }
        let manifest = serde_json::json!({
            "version": "1.2.3",
            "platforms": { "windows-x86_64": asset },
        });
        w.routes.set(NEWT_LATEST, Reply::Ok(bytes_of(&manifest)));
        w.send(updates());
        let done = queue_event(&w, |q| !q.active).await;
        assert_eq!(
            statuses(&done),
            [
                Status::Failed(OpErrorKind::SignatureInvalid),
                Status::Stopped
            ]
        );
        assert_eq!(requests_for(&w, PARTRIDGE_LATEST), manifest_hits);
        assert_eq!(w.download_hits(), 0);
        assert!(w.fake.installed_versions().is_empty());

        publish_release(&w.routes, w.server.port, NEWT, "1.2.3", app_key());
        w.send(Command::RetryUpdates);
        let recovered = queue_event(&w, |q| !q.active).await;
        assert_eq!(statuses(&recovered), [Status::Updated, Status::Updated]);
    }
}

#[tokio::test]
async fn a_pending_relaunch_excludes_a_new_app_queue() {
    let mut opts = options();
    opts.self_update = Some(SelfUpdateDeps {
        key: Some(app_key().public.clone()),
        exe: None,
        schedule: None,
    });
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let w = World::start_with_routes(opts, |routes| {
        routes.set(
            "/github.com/Ferdinand99/Hedgerow/releases/latest/download/latest.json",
            Reply::Held {
                started: started.clone(),
                release: release.clone(),
                bytes: b"{}".to_vec(),
            },
        );
    })
    .await;
    checked(&w).await;
    w.send(Command::CheckSelfUpdate { manual: true });
    wait_started(&started).await;
    w.send(Command::Relaunch);
    w.send(updates());
    loop {
        if let Event::UpdateQueueRejected(kind) = next_event(&w.handle).await {
            assert_eq!(kind, OpErrorKind::Busy);
            break;
        }
    }
    assert!(w.fake.installed_versions().is_empty());
    release.notify_one();
}

#[tokio::test]
async fn a_batch_install_does_not_replace_an_app_installed_while_waiting() {
    let w = World::start(Options::default()).await;
    let state = wait_state(&w.handle, |state| {
        state.catalog.is_some() && state.apps.len() >= 2
    })
    .await;
    let approved = [NEWT, PARTRIDGE]
        .into_iter()
        .map(|id| {
            let card = state
                .apps
                .iter()
                .find(|app| app.entry.id.as_str() == id)
                .unwrap();
            hedgerow_backend::InstallApproval::from_entry(&card.entry, state.target.unwrap())
                .unwrap()
        })
        .collect();
    let (started, release, order) = hold_first(&w);
    w.send(Command::StartInstalls(approved));
    wait_started(&started).await;
    let mut independent = nsis_user("1.2.4");
    independent.location = PathBuf::from("/apps/patient-partridge");
    w.fake
        .set_app_installation(&id(PARTRIDGE), Some(independent));
    release.send(()).unwrap();

    let complete = queue_event(&w, |queue| queue.new_installs && !queue.active).await;
    assert_eq!(statuses(&complete), [Status::Updated, Status::OfferChanged]);
    assert_eq!(&*order.lock().unwrap(), &[NEWT]);
}

#[tokio::test]
async fn an_identity_failure_stops_the_batch_before_a_second_platform_call() {
    let w = World::start(Options::default()).await;
    let state = wait_state(&w.handle, |state| {
        state.catalog.is_some() && state.apps.len() >= 2
    })
    .await;
    let approved = [NEWT, PARTRIDGE]
        .into_iter()
        .map(|id| {
            let card = state
                .apps
                .iter()
                .find(|app| app.entry.id.as_str() == id)
                .unwrap();
            hedgerow_backend::InstallApproval::from_entry(&card.entry, state.target.unwrap())
                .unwrap()
        })
        .collect();
    let reached = Arc::new(Mutex::new(Vec::new()));
    *w.fake.0.install_hook.lock().unwrap() = Some(Arc::new({
        let reached = Arc::clone(&reached);
        move |id, _| {
            reached.lock().unwrap().push(id.clone());
            Err(PlatformError::IdentityMismatch {
                expected: "fixture target".into(),
                found: "other".into(),
            })
        }
    }));
    w.send(Command::StartInstalls(approved));
    let complete = queue_event(&w, |queue| queue.new_installs && !queue.active).await;
    assert_eq!(
        statuses(&complete),
        [
            Status::Failed(OpErrorKind::SignatureInvalid),
            Status::Stopped
        ]
    );
    assert_eq!(&*reached.lock().unwrap(), &[id(NEWT)]);
}

#[tokio::test]
async fn a_batch_rechecks_known_size_and_target_after_approval() {
    let w = World::start(Options::default()).await;
    let state = wait_state(&w.handle, |state| {
        state.catalog.is_some() && state.apps.len() >= 2
    })
    .await;
    let target = state.target.unwrap();
    let first = state
        .apps
        .iter()
        .find(|app| app.entry.id.as_str() == NEWT)
        .unwrap();
    for change in 0..3 {
        let mut displayed = first.entry.clone();
        let expected = hedgerow_backend::InstallApproval::from_entry(&displayed, target).unwrap();
        let windows = displayed.platforms.windows_x86_64.as_mut().unwrap();
        match change {
            0 => windows.download_bytes = Some(windows.download_bytes.unwrap_or_default() + 1),
            1 => windows.exe_name = "different.exe".into(),
            _ => {
                displayed.name = "Harmless display change".into();
                assert_eq!(
                    hedgerow_backend::InstallApproval::from_entry(&displayed, target),
                    Some(expected)
                );
                continue;
            }
        }
        let changed = hedgerow_backend::InstallApproval::from_entry(&displayed, target).unwrap();
        w.send(Command::StartInstalls(vec![changed]));
        let complete = queue_event(&w, |queue| queue.new_installs && !queue.active).await;
        assert_eq!(statuses(&complete), [Status::OfferChanged]);
        assert!(w.fake.installed_versions().is_empty());
    }
}

#[tokio::test]
async fn a_shorter_download_than_its_signed_length_stops_the_batch() {
    let w = World::start_with_routes(Options::default(), |routes| {
        let mut signed = catalog(1001);
        signed["apps"][0]["platforms"]["windows_x86_64"]["download_bytes"] =
            serde_json::json!(payload().len() + 1);
        let bytes = bytes_of(&signed);
        routes.set(
            CATALOG_SIGNATURE,
            Reply::Ok(sign_catalog(&bytes, primary()).into_bytes()),
        );
        routes.set(CATALOG, Reply::Ok(bytes));
    })
    .await;
    let state = w.ready().await;
    let approved = [NEWT, PARTRIDGE]
        .into_iter()
        .map(|id| {
            let card = state
                .apps
                .iter()
                .find(|app| app.entry.id.as_str() == id)
                .unwrap();
            hedgerow_backend::InstallApproval::from_entry(&card.entry, state.target.unwrap())
                .unwrap()
        })
        .collect();
    w.send(Command::StartInstalls(approved));
    let queue = queue_event(&w, |queue| queue.new_installs && !queue.active).await;
    assert_eq!(
        statuses(&queue),
        [
            Status::Failed(OpErrorKind::SignatureInvalid),
            Status::Stopped
        ]
    );
    assert!(w.fake.installed_versions().is_empty());
    assert_eq!(w.download_hits(), 1);
}

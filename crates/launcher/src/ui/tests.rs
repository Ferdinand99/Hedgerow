//! Tests of the views with gpui's test platform: a fake backend that collects the commands, and
//! events pushed into the model as the real backend would send them.

use std::path::PathBuf;

use async_channel::{Receiver, Sender};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use hedgerow_backend::{
    AppCard, AppUpdate, CatalogInfo, CatalogSource, Command, Event, InstallSelection,
    LauncherState, OpError, OpErrorKind, OpEvent, QueueItem, QueueItemStatus, SelfUpdateState,
    UpdateCheckStatus, UpdateQueue,
};
use hedgerow_catalog::{AppEntry, AppId, Freshness, NewsItem};
use hedgerow_core::{app_view, InstallKind, Installation, Managed, Offer, Target};
use hedgerow_ui_model::{BannerKind, Locale, SelfAction, SelfTone};
use semver::Version;
use serde_json::json;

use super::root::{Page, RootView, ViewMode};
use crate::actions;
use crate::model::{LauncherModel, Sheet};

fn id(text: &str) -> AppId {
    AppId::new(text).unwrap()
}

fn ver(text: &str) -> Version {
    text.parse().unwrap()
}

fn entry(id: &str, name: &str) -> AppEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "summary": {"en": format!("{name} summary"), "nb": format!("{name} kort")},
        "description": {"en": format!("{name} description"), "nb": format!("{name} beskrivelse")},
        "icon_url": format!("https://hedgerow.tools/catalog/v1/icons/{id}.png"),
        "screenshots": [
            {"url": format!("https://hedgerow.tools/catalog/v1/shots/{id}.png"),
             "alt": {"en": "Window", "nb": "Vindu"}, "theme": "light"}
        ],
        "homepage": format!("https://hedgerow.tools/{id}/"),
        "latest_json_url": "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        "update_pubkey": "key",
        "latest_version": "1.0.0",
        "min_version": "0.1.0",
        "min_launcher_version": "0.1.0",
        "platforms": {
            "windows_x86_64": {"display_name": name, "exe_name": "x.exe"},
            "darwin_universal": {"bundle_id": "net.example.x", "app_name": "X.app"}
        },
        "license": "free"
    }))
    .unwrap()
}

fn card(id: &str, name: &str, installed: Option<&str>, latest: &str) -> AppCard {
    let entry = entry(id, name);
    let inst = installed.map(|v| Installation {
        kind: InstallKind::NsisUser,
        managed: Managed::ByLauncher,
        version: Some(ver(v)),
        location: PathBuf::from("C:/Apps"),
    });
    let offer = Some(Ok(Offer::Available(ver(latest))));
    let view = app_view(
        &entry,
        Some(Target::WindowsX64),
        inst.as_ref(),
        offer.as_ref(),
        Freshness::Fresh,
        &ver("1.0.0"),
    );
    AppCard {
        entry,
        view,
        icon: None,
        install_location: inst.map(|x| x.location),
    }
}

fn news(id: &str, app: &str, link: Option<&str>) -> NewsItem {
    let mut item = json!({
        "id": id,
        "app_name": app,
        "title": {"en": format!("{app} news"), "nb": format!("{app} nytt")},
        "text": {"en": "Text", "nb": "Tekst"},
        "published_at": "2026-12-12T00:00:00Z",
    });
    if let Some(link) = link {
        item["link"] = json!(link);
    }
    serde_json::from_value(item).unwrap()
}

fn catalog_info(freshness: Freshness, source: CatalogSource) -> CatalogInfo {
    CatalogInfo {
        seq: 3,
        generated_at: "2026-12-13T00:00:00Z".parse().unwrap(),
        expires_at: "2027-01-12T00:00:00Z".parse().unwrap(),
        freshness,
        source,
        last_error: None,
    }
}

fn fixture_now() -> jiff::Timestamp {
    "2026-12-14T12:00:00Z".parse().unwrap()
}

/// A state with Nimble Newt not installed, Patient Partridge installed with an update, and a
/// few news items.
fn state() -> LauncherState {
    LauncherState {
        catalog: Some(catalog_info(Freshness::Fresh, CatalogSource::Network)),
        apps: vec![
            card("nimble-newt", "Nimble Newt", None, "0.5.0"),
            card(
                "patient-partridge",
                "Patient Partridge",
                Some("0.3.0"),
                "0.4.0",
            ),
        ],
        target: Some(Target::WindowsX64),
        update_check: hedgerow_backend::UpdateCheck {
            generation: 1,
            status: hedgerow_backend::UpdateCheckStatus::Complete,
            checked: [id("patient-partridge")].into(),
            last_success: None,
        },
        launcher_version: ver("1.0.0"),
        news: vec![
            news("a", "Patient Partridge", None),
            news("b", "Vigilant Vole", Some("https://hedgerow.tools/vv/")),
            news("c", "Faithful Ferret", None),
        ],
    }
}

struct Harness {
    model: Entity<LauncherModel>,
    root: Entity<RootView>,
    commands: Receiver<Command>,
    events: Sender<Event>,
    cx: &'static mut VisualTestContext,
}

impl Harness {
    fn new(cx: &mut TestAppContext, locale: Locale) -> Harness {
        cx.update(actions::bind_keys);
        let (command_tx, commands) = async_channel::unbounded();
        let (events, event_rx) = async_channel::unbounded();
        let model = cx.new(|_| LauncherModel::new(locale).with_clock(fixture_now));
        cx.update(|cx| LauncherModel::pump(&model, event_rx, cx));
        let (root, vcx) = {
            let model = model.clone();
            cx.add_window_view(move |window, cx| {
                RootView::new(locale, model, command_tx, window, cx)
            })
        };
        // The test context lives as long as the test.
        let vcx: &'static mut VisualTestContext = unsafe { std::mem::transmute(vcx) };
        Harness {
            model,
            root,
            commands,
            events,
            cx: vcx,
        }
    }

    fn push(&mut self, event: Event) {
        self.events.try_send(event).unwrap();
        self.cx.run_until_parked();
    }

    /// The commands that were sent since the last call.
    fn sent(&mut self) -> Vec<Command> {
        let mut sent = Vec::new();
        while let Ok(command) = self.commands.try_recv() {
            sent.push(command);
        }
        sent
    }

    fn root<R>(&mut self, f: impl FnOnce(&mut RootView, &mut gpui::Context<RootView>) -> R) -> R {
        let root = self.root.clone();
        self.cx.update(|_, cx| root.update(cx, f))
    }

    fn draw(&mut self) {
        self.cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

#[gpui::test]
fn check_now_refreshes_the_apps_and_waits_for_the_running_check(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    h.root(|v, cx| v.go(Page::Updates, cx));
    h.draw();
    assert!(h.cx.debug_bounds("card-patient-partridge").is_some());
    assert!(h
        .cx
        .debug_bounds("nav-update-dot-patient-partridge")
        .is_some());
    assert!(h.cx.debug_bounds("nav-update-count-1").is_some());
    let button = h.cx.debug_bounds("updates-check").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::Refresh]);

    let mut checking = state();
    checking.update_check.status = hedgerow_backend::UpdateCheckStatus::Checking;
    h.push(Event::State(checking));
    h.push(Event::RefreshHandled);
    h.draw();
    assert!(h.cx.debug_bounds("card-patient-partridge").is_none());
    assert!(h
        .cx
        .debug_bounds("nav-update-dot-patient-partridge")
        .is_none());
    assert!(h.cx.debug_bounds("nav-update-count-1").is_none());
    let button = h.cx.debug_bounds("updates-check").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert!(h.sent().is_empty());

    h.push(Event::State(state()));
    h.draw();
    assert!(h.cx.debug_bounds("card-patient-partridge").is_some());
    assert!(h
        .cx
        .debug_bounds("nav-update-dot-patient-partridge")
        .is_some());
    assert!(h.cx.debug_bounds("nav-update-count-1").is_some());
    let button = h.cx.debug_bounds("updates-check").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::Refresh]);
}

#[gpui::test]
fn update_overview_counts_enabled_buttons_and_separates_external_apps(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.cx.simulate_resize(gpui::size(
        gpui::px(crate::WINDOW_MIN_SIZE.0),
        gpui::px(crate::WINDOW_MIN_SIZE.1),
    ));
    let mut s = state();
    let newt = id("nimble-newt");
    s.apps[0] = card("nimble-newt", "Nimble Newt", Some("0.5.0"), "0.5.1");
    s.update_check.checked.insert(newt.clone());
    let mut release = news("nimble-newt-0-5-1", "Nimble Newt", None);
    release.app_id = Some(newt.clone());
    s.news.push(release);

    let mut external = card("wise-wren", "Wise Wren", Some("1.2.0"), "1.2.0");
    external.view.status = hedgerow_core::AppStatus::Installed {
        version: Some(ver("1.2.0")),
        managed: Managed::ByStore,
    };
    external.view.actions = hedgerow_core::Actions {
        open: true,
        ..hedgerow_core::Actions::NONE
    };
    s.apps.push(external);
    h.push(Event::State(s));
    h.root(|v, cx| v.go(Page::Updates, cx));
    h.draw();
    assert!(h.cx.debug_bounds("nav-update-count-2").is_some());
    assert!(h.cx.debug_bounds("update-news-nimble-newt").is_some());
    assert!(h.cx.debug_bounds("update-news-patient-partridge").is_none());
    assert!(h.cx.debug_bounds("card-wise-wren").is_some());
    assert!(h.cx.debug_bounds("nav-update-dot-wise-wren").is_none());

    h.push(Event::InstallSlot(Some(newt.clone())));
    h.draw();
    assert!(h.cx.debug_bounds("nav-update-count-2").is_none());
    let waiting = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(waiting.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert!(h.sent().is_empty());
    h.push(Event::InstallSlot(None));
    h.draw();

    let primary = h.cx.debug_bounds("primary-nimble-newt").unwrap();
    assert!(primary.right() <= gpui::px(crate::WINDOW_MIN_SIZE.0));
    h.cx.simulate_click(primary.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: newt.clone(),
            version: ver("0.5.1")
        })]
    );
    h.push(Event::InstallSlot(Some(newt.clone())));

    h.draw();
    assert!(h.cx.debug_bounds("nav-update-count-1").is_none());
    assert!(h.cx.debug_bounds("nav-update-dot-nimble-newt").is_none());
    assert!(h
        .cx
        .debug_bounds("nav-update-dot-patient-partridge")
        .is_none());
    assert!(h.cx.debug_bounds("card-nimble-newt").is_some());
    assert!(h.cx.debug_bounds("card-patient-partridge").is_some());
    let busy = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(busy.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert!(h.sent().is_empty());

    h.push(Event::InstallSlot(None));
    h.push(Event::Failed {
        id: Some(newt),
        err: OpError::new(OpErrorKind::Offline, "test"),
    });
    h.model.update(h.cx, |model, cx| {
        model.uninstalling.insert(id("wise-wren"));
        cx.notify();
    });
    h.draw();
    assert!(h.cx.debug_bounds("nav-update-count-2").is_some());
    let ready = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(ready.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: id("patient-partridge"),
            version: ver("0.4.0")
        })]
    );
}

#[gpui::test]
fn an_invalidated_offer_removes_the_update_badge_and_requires_a_new_selection(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    let pp = id("patient-partridge");
    let initial = state();
    h.push(Event::State(initial.clone()));
    h.root(|view, cx| view.go(Page::Updates, cx));
    h.draw();
    let button = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: pp.clone(),
            version: ver("0.4.0")
        })]
    );

    let mut invalidated = initial.clone();
    invalidated.apps[1] = card(
        "patient-partridge",
        "Patient Partridge",
        Some("0.3.0"),
        "0.3.0",
    );
    invalidated.apps[1].view.latest = None;
    invalidated.update_check.checked.remove(&pp);
    invalidated.update_check.status = hedgerow_backend::UpdateCheckStatus::Incomplete;
    h.push(Event::State(invalidated));
    h.push(Event::AppOfferChanged(pp.clone()));
    h.draw();
    assert!(h.cx.debug_bounds("nav-update-count-1").is_none());
    assert!(h
        .cx
        .debug_bounds("nav-update-dot-patient-partridge")
        .is_none());
    assert!(h.cx.debug_bounds("primary-patient-partridge").is_none());

    let mut refreshed = initial;
    refreshed.apps[1] = card(
        "patient-partridge",
        "Patient Partridge",
        Some("0.3.0"),
        "0.4.1",
    );
    h.push(Event::State(refreshed));
    h.draw();
    let new_button = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(new_button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: pp,
            version: ver("0.4.1")
        })]
    );
}

#[gpui::test]
fn an_active_download_keeps_its_selected_release_across_refresh(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let pp = id("patient-partridge");
    let mut initial = state();
    let mut old_news = news("patient-partridge-0-4-0", "Patient Partridge", None);
    old_news.app_id = Some(pp.clone());
    initial.news.push(old_news);
    h.push(Event::State(initial.clone()));
    h.root(|v, cx| v.go(Page::Updates, cx));
    h.draw();
    assert!(h.cx.debug_bounds("update-news-patient-partridge").is_some());
    let button = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: pp.clone(),
            version: ver("0.4.0")
        })]
    );
    h.draw();
    assert!(h.cx.debug_bounds("update-news-patient-partridge").is_none());
    assert!(h.cx.debug_bounds("update-versions-0.3.0 → 0.4.0").is_none());
    assert!(h
        .cx
        .debug_bounds("download-title-Patient Partridge")
        .is_some());

    h.push(Event::InstallSelected {
        id: pp.clone(),
        release: InstallSelection {
            installed: Some(ver("0.3.0")),
            version: ver("0.4.0"),
            download_bytes: Some(9 * 1024 * 1024),
        },
    });
    h.push(Event::Progress {
        id: pp.clone(),
        ev: OpEvent::Downloading {
            received: 1024,
            total: Some(9 * 1024 * 1024),
        },
    });
    let mut refreshed = initial;
    refreshed.apps[1] = card(
        "patient-partridge",
        "Patient Partridge",
        Some("0.3.0"),
        "0.5.0",
    );
    refreshed.apps[1].entry.latest_version = ver("0.5.0");
    refreshed.apps[1]
        .entry
        .platforms
        .windows_x86_64
        .as_mut()
        .unwrap()
        .download_bytes = Some(15 * 1024 * 1024);
    let mut new_news = news("patient-partridge-0-5-0", "Patient Partridge", None);
    new_news.app_id = Some(pp);
    refreshed.news = vec![new_news];
    h.push(Event::State(refreshed));
    h.draw();
    assert!(h.cx.debug_bounds("update-versions-0.3.0 → 0.4.0").is_some());
    assert!(h.cx.debug_bounds("update-versions-0.3.0 → 0.5.0").is_none());
    assert!(h.cx.debug_bounds("update-size-9.0 MB").is_some());
    assert!(h.cx.debug_bounds("update-size-15 MB").is_none());
    assert!(h.cx.debug_bounds("update-news-patient-partridge").is_none());
    assert!(h
        .cx
        .debug_bounds("download-title-Patient Partridge 0.4.0")
        .is_some());
}

fn show_overview_transfer(h: &mut Harness, size: Option<u64>) -> AppId {
    let app = id("patient-partridge");
    h.push(Event::State(state()));
    h.root(|view, cx| view.go(Page::Updates, cx));
    h.push(Event::InstallSlot(Some(app.clone())));
    h.push(Event::InstallSelected {
        id: app.clone(),
        release: InstallSelection {
            installed: Some(ver("0.3.0")),
            version: ver("0.4.0"),
            download_bytes: size,
        },
    });
    h.push(Event::Progress {
        id: app.clone(),
        ev: OpEvent::Downloading {
            received: 1024,
            total: Some(4 * 1024),
        },
    });
    app
}

fn open_partridge_menu(h: &mut Harness) {
    h.draw();
    let more = h.cx.debug_bounds("more-patient-partridge").unwrap();
    h.cx.simulate_click(more.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    h.draw();
    h.cx.run_until_parked();
}

fn activate_focused_button(h: &mut Harness) {
    h.cx.simulate_keystrokes("enter");
    h.cx.update(|window, cx| {
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    });
    h.cx.run_until_parked();
}

#[gpui::test]
fn the_overflow_menu_skips_blocked_actions_during_an_individual_update(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    let app = show_overview_transfer(&mut h, Some(4096));
    open_partridge_menu(&mut h);
    assert!(h.cx.debug_bounds("menu-patient-partridge-Open").is_none());
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Uninstall")
        .is_none());
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Details")
        .is_some());
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Website")
        .is_some());
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1));
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(2)); // Check for updates.
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    h.cx.simulate_keystrokes("shift-tab shift-tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1)); // Website.
    activate_focused_button(&mut h);
    assert_eq!(h.sent(), [Command::OpenHomepage(app.clone())]);

    // Keep the actual menu open as the operation ends. A new offer keeps the app in
    // the overview and the restored items are reachable without reopening the menu.
    open_partridge_menu(&mut h);
    let mut settled = state();
    settled.apps[1] = card(
        "patient-partridge",
        "Patient Partridge",
        Some("0.4.0"),
        "0.5.0",
    );
    h.push(Event::State(settled));
    h.push(Event::InstallSlot(None));
    h.push(Event::Done { id: app.clone() });
    h.draw();
    h.cx.run_until_parked();
    assert!(h.cx.debug_bounds("menu-patient-partridge-Open").is_some());
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Uninstall")
        .is_some());
    assert_eq!(focused_overlay_button(&mut h), Some(1)); // Details moved down.
    h.cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused_overlay_button(&mut h), Some(0)); // Open requires explicit navigation.
    activate_focused_button(&mut h);
    assert_eq!(h.sent(), [Command::Open(app.clone())]);

    open_partridge_menu(&mut h);
    h.cx.simulate_keystrokes("tab tab tab");
    assert_eq!(focused_overlay_button(&mut h), Some(3)); // Uninstall remains explicit.
    activate_focused_button(&mut h);
    h.model.read_with(h.cx, |m, _| {
        assert!(matches!(&m.sheet, Some(Sheet::ConfirmUninstall { id, .. }) if id == &app));
    });
    assert!(h.sent().is_empty());
}

#[gpui::test]
fn entering_a_focused_menu_action_after_a_transfer_preserves_the_action(cx: &mut TestAppContext) {
    for succeeded in [false, true] {
        for website in [false, true] {
            let mut h = Harness::new(cx, Locale::Nb);
            let app = show_overview_transfer(&mut h, None);
            open_partridge_menu(&mut h);
            if website {
                h.cx.simulate_keystrokes("tab");
            }
            let focus_before = usize::from(website);
            assert_eq!(focused_overlay_button(&mut h), Some(focus_before));

            let mut settled = state();
            if succeeded {
                settled.apps[1] = card(
                    "patient-partridge",
                    "Patient Partridge",
                    Some("0.4.0"),
                    "0.5.0",
                );
            }
            h.push(Event::InstallSlot(None));
            h.push(Event::State(settled));
            h.push(if succeeded {
                Event::Done { id: app.clone() }
            } else {
                Event::Failed {
                    id: Some(app.clone()),
                    err: OpError::new(OpErrorKind::Offline, "test transfer failure"),
                }
            });
            h.draw();
            h.cx.run_until_parked();
            assert_eq!(focused_overlay_button(&mut h), Some(focus_before + 1));
            activate_focused_button(&mut h);
            if website {
                assert_eq!(h.sent(), [Command::OpenHomepage(app)]);
            } else {
                assert_eq!(h.root(|view, _| view.page.clone()), Page::App(app));
                assert!(h.sent().is_empty());
            }
        }
    }
}

fn show_running_app_dialog(h: &mut Harness, app: &AppId) {
    h.push(Event::Failed {
        id: Some(app.clone()),
        err: OpError::new(OpErrorKind::AppRunning, "the app is open"),
    });
    h.draw();
    h.cx.run_until_parked();
    h.model.read_with(h.cx, |m, _| {
        assert!(matches!(&m.sheet, Some(Sheet::CloseApp { id, .. }) if id == app));
    });
    assert!(h.cx.debug_bounds("modal-sheet").is_some());
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Website")
        .is_none());
    assert_eq!(focused_overlay_button(h), Some(0));
}

#[gpui::test]
fn the_running_app_dialog_preserves_the_menu_action_after_escape(cx: &mut TestAppContext) {
    for website in [false, true] {
        let mut h = Harness::new(cx, Locale::Nb);
        let app = show_overview_transfer(&mut h, None);
        open_partridge_menu(&mut h);
        if website {
            h.cx.simulate_keystrokes("tab");
        }
        let focus_before = usize::from(website);
        assert_eq!(focused_overlay_button(&mut h), Some(focus_before));

        h.push(Event::InstallSlot(None));
        h.push(Event::State(state()));
        show_running_app_dialog(&mut h, &app);
        // Navigation in the sheet must not change the remembered menu selection.
        h.cx.simulate_keystrokes("tab");
        assert_eq!(focused_overlay_button(&mut h), Some(1));
        h.cx.simulate_keystrokes("escape");
        h.draw();
        h.cx.run_until_parked();
        assert!(h.cx.debug_bounds("modal-sheet").is_none());
        assert!(h.sent().is_empty());
        // Open has returned ahead of Details and Website.
        assert_eq!(focused_overlay_button(&mut h), Some(focus_before + 1));
        activate_focused_button(&mut h);
        if website {
            assert_eq!(h.sent(), [Command::OpenHomepage(app)]);
        } else {
            assert_eq!(h.root(|view, _| view.page.clone()), Page::App(app));
            assert!(h.sent().is_empty());
        }
    }
}

#[gpui::test]
fn a_menu_action_removed_during_the_running_app_dialog_closes_the_menu(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let app = id("patient-partridge");
    h.push(Event::State(state()));
    h.root(|view, cx| view.go(Page::Updates, cx));
    open_partridge_menu(&mut h);
    assert!(h.cx.debug_bounds("menu-patient-partridge-Open").is_some());
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    let restore = h.root(|view, _| view.overlay.as_ref().unwrap().restore.clone());

    show_running_app_dialog(&mut h, &app);
    let mut changed = state();
    changed.apps[1].view.actions.open = false;
    h.push(Event::State(changed));
    h.draw();
    assert!(h.cx.debug_bounds("modal-sheet").is_some());
    h.cx.simulate_keystrokes("escape");
    h.draw();
    h.cx.run_until_parked();
    h.root(|view, _| assert!(view.menu.is_none() && view.overlay.is_none()));
    if let Some(restore) = restore {
        assert!(h.cx.update(|window, _| restore.is_focused(window)));
    }
    activate_focused_button(&mut h);
    assert!(h.sent().is_empty());
    assert_eq!(h.root(|view, _| view.page.clone()), Page::Updates);
}

#[gpui::test]
fn same_size_menu_keeps_focus_on_a_surviving_action_at_its_new_position(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let app = id("patient-partridge");
    let mut installed = state();
    installed.apps[1] = card(
        "patient-partridge",
        "Patient Partridge",
        Some("0.3.0"),
        "0.3.0",
    );
    installed.apps[1].view.actions.uninstall = false;
    h.push(Event::State(installed));
    h.root(|view, cx| view.go(Page::AllApps, cx));
    open_partridge_menu(&mut h);
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Uninstall")
        .is_none());
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1)); // Website follows Details.

    let mut offered = state();
    offered.apps[1].view.actions.uninstall = false;
    h.push(Event::State(offered));
    h.draw();
    h.cx.run_until_parked();
    assert!(h.cx.debug_bounds("menu-patient-partridge-Open").is_some());
    assert!(h
        .cx
        .debug_bounds("menu-patient-partridge-Uninstall")
        .is_none());
    assert_eq!(
        h.root(|view, _| view.overlay.as_ref().unwrap().handles.len()),
        5
    );
    assert_eq!(focused_overlay_button(&mut h), Some(2)); // Website now follows Open and Details.
    activate_focused_button(&mut h);
    assert_eq!(h.sent(), [Command::OpenHomepage(app)]);
}

#[gpui::test]
fn removing_the_focused_menu_action_returns_focus_without_activating_another(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    let app = id("patient-partridge");
    h.push(Event::State(state()));
    h.root(|view, cx| view.go(Page::Updates, cx));
    open_partridge_menu(&mut h);
    assert_eq!(focused_overlay_button(&mut h), Some(0)); // Open.
    let restore = h.root(|view, _| view.overlay.as_ref().unwrap().restore.clone());

    h.push(Event::InstallSelected {
        id: app,
        release: InstallSelection {
            installed: Some(ver("0.3.0")),
            version: ver("0.4.0"),
            download_bytes: None,
        },
    });
    h.draw();
    h.cx.run_until_parked();
    h.root(|view, _| assert!(view.menu.is_none() && view.overlay.is_none()));
    if let Some(restore) = restore {
        assert!(h.cx.update(|window, _| restore.is_focused(window)));
    }
    activate_focused_button(&mut h);
    assert!(h.sent().is_empty());
    assert!(h.root(|view, _| matches!(view.page, Page::Updates)));
}

#[gpui::test]
fn focused_quit_and_window_close_wait_for_active_installation_and_queue(cx: &mut TestAppContext) {
    cx.update(crate::background::bind_quit);
    let mut h = Harness::new(cx, Locale::En);
    let app = show_overview_transfer(&mut h, None);
    h.cx.update(|window, cx| {
        window.on_window_should_close(cx, crate::background::should_close);
        assert!(!crate::background::status_menu_ready(cx));
        let focus = h.root.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    h.draw();
    h.cx.run_until_parked();
    assert!(h
        .cx
        .update(|window, cx| h.root.read(cx).focus.is_focused(window)));

    h.cx.dispatch_action(actions::Quit);
    h.cx.run_until_parked();
    assert_eq!(h.root(|view, _| view.quit_requests), 0);
    assert!(!h.cx.simulate_close());

    h.push(Event::UpdateQueue(UpdateQueue {
        active: true,
        ..UpdateQueue::default()
    }));
    h.push(Event::InstallSlot(None));
    h.push(Event::Done { id: app });
    h.cx.dispatch_action(actions::Quit);
    h.cx.run_until_parked();
    assert_eq!(h.root(|view, _| view.quit_requests), 0);
    assert!(!h.cx.simulate_close());

    // Application menu dispatch can also arrive with no active window.
    h.cx.deactivate_window();
    h.cx.update(|_, cx| {
        cx.defer(|cx| {
            assert!(cx.active_window().is_none());
            cx.dispatch_action(&actions::Quit);
        });
    });
    h.cx.run_until_parked();
    assert_eq!(h.root(|view, _| view.quit_requests), 0);

    h.push(Event::UpdateQueue(UpdateQueue::default()));
    assert!(h.cx.simulate_close());
    h.cx.dispatch_action(actions::Quit);
    h.cx.run_until_parked();
    assert_eq!(h.root(|view, _| view.quit_requests), 1);
    assert!(h.sent().is_empty());
}

#[gpui::test]
fn user_quit_waits_for_the_launcher_update_but_relaunch_exits(cx: &mut TestAppContext) {
    cx.update(crate::background::bind_quit);
    let mut h = Harness::new(cx, Locale::En);
    h.cx.update(|window, cx| window.on_window_should_close(cx, crate::background::should_close));
    h.push(self_update(SelfUpdateState::Installing));
    h.draw();
    h.cx.dispatch_action(actions::Quit);
    h.cx.run_until_parked();
    assert_eq!(h.root(|view, _| view.quit_requests), 0);
    assert!(!h.cx.simulate_close());

    h.root(|view, cx| {
        view.model
            .update(cx, |model, _| model.restart_requested = true)
    });
    h.push(self_update(SelfUpdateState::Ready));
    h.cx.dispatch_action(actions::Quit);
    h.cx.run_until_parked();
    assert_eq!(h.root(|view, _| view.quit_requests), 0);
    assert!(!h.cx.simulate_close());

    h.push(self_update(SelfUpdateState::Relaunching));
    assert_eq!(h.root(|view, _| view.quit_requests), 1);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_deferred_quit_veto_keeps_the_tray_live_and_allows_quit_or_handoff(cx: &mut TestAppContext) {
    use crate::background;

    cx.update(background::bind_quit);
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    h.cx.update(|window, cx| {
        let launcher = window.window_handle().downcast::<RootView>().unwrap();
        background::fake_status_menu(launcher, profile.path().to_owned(), true, cx);
        assert!(!background::should_close(window, cx));
    });
    h.cx.run_until_parked();
    let tick = |h: &mut Harness| {
        h.cx.update(|_, cx| cx.defer(background::observe_background_after_probe));
        h.cx.run_until_parked();
    };

    h.cx.update(|_, cx| background::queue_test_quit(cx));
    tick(&mut h);
    assert_eq!(h.root(|root, _| root.quit_requests), 1);
    // The test platform has not terminated. A busy update arrives before the deferred decision.
    h.push(self_update(SelfUpdateState::Checking));
    h.model.read_with(
        h.cx,
        |model, _| assert!(!model.permits_native_termination()),
    );
    let marker = background::publish_test_request(profile.path());
    tick(&mut h);
    assert!(marker.confirmed());
    h.cx.update(|_, cx| assert!(!background::is_hidden(cx)));

    h.push(self_update(SelfUpdateState::Idle));
    h.model
        .read_with(h.cx, |model, _| assert!(model.permits_native_termination()));
    h.cx.dispatch_action(actions::Quit);
    assert_eq!(h.root(|root, _| root.quit_requests), 2);

    h.push(self_update(SelfUpdateState::Checking));
    h.model.read_with(
        h.cx,
        |model, _| assert!(!model.permits_native_termination()),
    );
    h.push(self_update(SelfUpdateState::Relaunching));
    h.push(self_update(SelfUpdateState::Relaunching));
    h.model
        .read_with(h.cx, |model, _| assert!(model.permits_native_termination()));
    assert_eq!(h.root(|root, _| root.quit_requests), 3);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_failed_background_hide_keeps_the_working_window_and_explains_why(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    let app = show_overview_transfer(&mut h, None);
    let profile = tempfile::tempdir().unwrap();
    h.cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<RootView>().unwrap();
        crate::background::fake_status_menu(handle, profile.path().to_owned(), true, cx);
        crate::background::fail_next_visibility_change(cx);
        window.on_window_should_close(cx, crate::background::should_close);
    });

    assert!(!h.cx.simulate_close());
    h.cx.run_until_parked();
    h.cx.update(|_, cx| assert!(!crate::background::is_hidden(cx)));
    h.model.read_with(h.cx, |model, _| {
        assert!(model.apps_busy());
        assert!(model
            .toasts
            .iter()
            .any(|toast| toast.text == hedgerow_ui_model::t(Locale::Nb, "background.hide_busy")));
    });
    assert_eq!(h.root(|root, _| root.quit_requests), 0);
    assert!(h.sent().is_empty());

    h.push(Event::InstallSlot(None));
    h.push(Event::Done { id: app });
    h.root(|root, cx| root.request_quit(cx));
    assert_eq!(h.root(|root, _| root.quit_requests), 1);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn background_close_and_reopen_keep_the_same_live_queue(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let app = show_overview_transfer(&mut h, None);
    let transfer = OpEvent::Downloading {
        received: 1024,
        total: Some(4096),
    };
    let queue = UpdateQueue {
        active: true,
        items: vec![QueueItem {
            update: AppUpdate {
                id: app.clone(),
                version: ver("0.4.0"),
            },
            status: QueueItemStatus::Running,
        }],
        ..UpdateQueue::default()
    };
    h.push(Event::UpdateQueue(queue.clone()));
    let directory = tempfile::tempdir().unwrap();
    let handle = h.cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<RootView>().unwrap();
        crate::background::fake_status_menu(handle, directory.path().to_owned(), false, cx);
        assert!(!crate::background::should_close(window, cx));
        crate::background::fake_status_menu(handle, directory.path().to_owned(), true, cx);
        assert!(!crate::background::should_close(window, cx));
        handle
    });
    h.cx.run_until_parked();
    h.cx.update(|_, cx| assert!(crate::background::is_hidden(cx)));
    h.cx.update(|_, cx| {
        crate::background::lose_status_icon(cx);
        cx.defer(crate::background::observe_background_after_probe);
    });
    h.cx.run_until_parked();
    h.cx.update(|window, cx| {
        assert!(!crate::background::is_hidden(cx));
        assert_eq!(window.window_handle(), gpui::AnyWindowHandle::from(handle));
    });
    h.model.read_with(h.cx, |model, _| {
        assert_eq!(model.update_queue, queue);
        assert_eq!(model.progress.get(&app), Some(&transfer));
        assert!(model
            .toasts
            .iter()
            .any(|toast| toast.text == hedgerow_ui_model::t(Locale::En, "background.unavailable")));
    });
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn reopen_request_waits_for_visibility_and_activation_with_a_lost_icon(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    show_overview_transfer(&mut h, None);
    let profile = tempfile::tempdir().unwrap();
    let handle = h.cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<RootView>().unwrap();
        crate::background::fake_status_menu(handle, profile.path().to_owned(), true, cx);
        assert!(!crate::background::should_close(window, cx));
        gpui::AnyWindowHandle::from(handle)
    });
    h.cx.run_until_parked();
    h.cx.deactivate_window();
    let request = crate::background::publish_test_request(profile.path());
    // The window is temporarily borrowed here. A poll must leave the request in place.
    h.cx.update(|_, cx| crate::background::observe_background_after_probe(cx));
    assert!(request.pending());
    h.cx.update(|_, cx| {
        crate::background::lose_status_icon(cx);
        crate::background::fail_next_visibility_change(cx);
        cx.defer(crate::background::observe_background_after_probe);
    });
    h.cx.run_until_parked();
    assert!(request.pending());
    h.cx.update(|_, cx| {
        assert!(crate::background::is_hidden(cx));
        assert_ne!(cx.active_window(), Some(handle));
        cx.defer(crate::background::observe_background_after_probe);
    });
    h.cx.run_until_parked();
    assert!(request.confirmed());
    h.cx.update(|_, cx| {
        assert!(!crate::background::is_hidden(cx));
        assert_eq!(cx.active_window(), Some(handle));
        assert_eq!(crate::background::status(cx), Some((true, false)));
    });
    h.model.read_with(h.cx, |model, _| {
        assert!(model.apps_busy());
        assert!(model
            .toasts
            .iter()
            .any(|toast| toast.text == hedgerow_ui_model::t(Locale::En, "background.unavailable")));
    });
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_transient_reopen_acknowledgement_failure_does_not_steal_focus_again(cx: &mut TestAppContext) {
    assert_acknowledgement_failure(cx, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn an_exhausted_reopen_acknowledgement_does_not_block_a_new_request(cx: &mut TestAppContext) {
    assert_acknowledgement_failure(cx, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_acknowledgement_failure(cx: &mut TestAppContext, permanent: bool) {
    use crate::background;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let launcher = h.cx.update(|window, cx| {
        let launcher = window.window_handle().downcast::<RootView>().unwrap();
        background::fake_status_menu(launcher, profile.path().to_owned(), true, cx);
        background::fail_acknowledgements(if permanent { usize::MAX } else { 1 }, cx);
        gpui::AnyWindowHandle::from(launcher)
    });
    let poll = |h: &mut Harness| {
        h.cx.update(|_, cx| cx.defer(background::observe_background_after_probe));
        h.cx.run_until_parked();
    };

    let first = background::publish_test_request(profile.path());
    poll(&mut h);
    assert!(first.pending());
    h.cx.update(|_, cx| {
        assert_eq!(background::reopen_counts(cx), (1, 1, 1));
        assert_eq!(cx.active_window(), Some(launcher));
    });

    let (_, other) = cx.add_window_view(|_, _| gpui::EmptyView);
    let other_window = other.update(|window, _| {
        window.activate_window();
        window.window_handle()
    });
    for _ in 0..5 {
        poll(&mut h);
    }
    let acknowledgements = if permanent { 3 } else { 2 };
    assert_eq!(first.confirmed(), !permanent);
    h.cx.update(|_, cx| {
        assert_eq!(background::reopen_counts(cx), (1, 1, acknowledgements));
        assert_eq!(cx.active_window(), Some(other_window));
        background::fail_acknowledgements(0, cx);
    });

    let next = background::publish_test_request(profile.path());
    poll(&mut h);
    assert!(next.confirmed());
    h.cx.update(|_, cx| {
        assert_eq!(background::reopen_counts(cx), (2, 2, acknowledgements + 1));
        assert_eq!(cx.active_window(), Some(launcher));
    });
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn status_menu_retries_the_same_destination_and_restores_focus(cx: &mut TestAppContext) {
    use crate::background;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    h.push(Event::State(state()));
    h.cx.update(|window, cx| {
        let launcher = window.window_handle().downcast::<RootView>().unwrap();
        background::fake_status_menu(launcher, profile.path().to_owned(), true, cx);
    });
    for destination in [None, Some(Page::Settings), Some(Page::Updates)] {
        h.root(|root, cx| root.go(Page::AllApps, cx));
        h.draw();
        h.cx.dispatch_action(actions::FocusSearch);
        h.draw();
        h.cx.update(|window, cx| assert!(!background::should_close(window, cx)));
        h.cx.run_until_parked();
        h.cx.deactivate_window();
        let (shows, activations, _) = h.cx.update(|_, cx| {
            background::fail_visibility_changes(1, cx);
            background::queue_test_open(destination.clone(), cx);
            cx.defer(background::observe_background_after_probe);
            background::reopen_counts(cx)
        });
        h.cx.run_until_parked();
        assert!(h.root(|root, _| root.page == Page::AllApps));
        h.cx.update(|_, cx| {
            assert!(background::is_hidden(cx));
            assert_eq!(background::reopen_counts(cx), (shows + 1, activations, 0));
            cx.defer(background::observe_background_after_probe);
        });
        h.cx.run_until_parked();
        h.draw();
        let plain = destination.is_none();
        assert!(h.root(|root, _| root.page == destination.unwrap_or(Page::AllApps)));
        h.cx.update(|window, cx| {
            let root = h.root.read(cx);
            let focus = if plain {
                &root.search_focus
            } else {
                &root.focus
            };
            assert!(focus.is_focused(window));
            assert!(!background::is_hidden(cx));
            assert_eq!(
                background::reopen_counts(cx),
                (shows + 2, activations + 1, 0)
            );
            cx.defer(background::observe_background_after_probe);
        });
        h.cx.run_until_parked();
        h.cx.update(|_, cx| {
            assert_eq!(
                background::reopen_counts(cx),
                (shows + 2, activations + 1, 0)
            )
        });
    }
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_permanent_menu_show_failure_warns_once_and_allows_a_new_choice(cx: &mut TestAppContext) {
    use crate::background;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    h.cx.update(|window, cx| {
        let launcher = window.window_handle().downcast::<RootView>().unwrap();
        background::fake_status_menu(launcher, profile.path().to_owned(), true, cx);
        assert!(!background::should_close(window, cx));
    });
    h.cx.run_until_parked();
    let poll = |h: &mut Harness| {
        h.cx.update(|_, cx| cx.defer(background::observe_background_after_probe));
        h.cx.run_until_parked();
    };
    h.cx.update(|_, cx| {
        background::fail_visibility_changes(2, cx);
        background::queue_test_open(Some(Page::Settings), cx);
    });
    poll(&mut h);
    assert!(!cx.has_pending_prompt());
    poll(&mut h);
    for _ in 0..3 {
        poll(&mut h);
    }
    assert_eq!(
        cx.pending_prompt().unwrap().0,
        hedgerow_ui_model::t(Locale::En, "background.show_failed"),
    );
    h.cx.update(|_, cx| {
        assert!(background::is_hidden(cx));
        assert_eq!(background::reopen_counts(cx), (2, 0, 0));
    });
    assert!(h.root(|root, _| root.page == Page::Home));
    cx.simulate_prompt_answer(hedgerow_ui_model::t(Locale::En, "common.close"));
    h.cx.run_until_parked();
    assert!(!cx.has_pending_prompt());

    h.cx.update(|_, cx| background::queue_test_open(Some(Page::Updates), cx));
    poll(&mut h);
    h.draw();
    assert!(h.root(|root, _| root.page == Page::Updates));
    h.cx.update(|window, cx| {
        assert!(!background::is_hidden(cx));
        assert!(h.root.read(cx).focus.is_focused(window));
        assert_eq!(background::reopen_counts(cx), (3, 1, 0));
    });
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn status_menu_open_preserves_search_and_updates_restores_keyboard_navigation(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    h.push(Event::State(state()));
    h.root(|root, cx| root.go(Page::AllApps, cx));
    h.draw();
    h.cx.dispatch_action(actions::FocusSearch);
    h.draw();
    h.cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<RootView>().unwrap();
        crate::background::fake_status_menu(handle, profile.path().to_owned(), true, cx);
        assert!(!crate::background::should_close(window, cx));
    });
    h.cx.run_until_parked();
    h.cx.update(|_, cx| cx.defer(crate::background::reopen));
    h.cx.run_until_parked();
    assert!(h
        .cx
        .update(|window, cx| h.root.read(cx).search_focus.is_focused(window)));

    h.cx.update(|_, cx| cx.defer(crate::background::open_updates));
    h.cx.run_until_parked();
    h.draw();
    assert!(h.root(|root, _| matches!(root.page, Page::Updates)));
    assert!(h
        .cx
        .update(|window, cx| h.root.read(cx).focus.is_focused(window)));
    h.cx.simulate_keystrokes("tab");
    assert!(h.cx.update(|window, cx| {
        let focus = &h.root.read(cx).focus;
        focus.contains_focused(window, cx) && !focus.is_focused(window)
    }));
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn status_menu_navigation_keeps_an_open_dialog_focused_until_escape(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    h.push(Event::State(state()));
    h.root(|root, cx| {
        root.go(Page::AllApps, cx);
        root.on_uninstall_requested(&id("patient-partridge"), cx);
    });
    h.draw();
    h.cx.run_until_parked();
    let focused = focused_overlay_button(&mut h);
    assert!(focused.is_some());
    h.cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<RootView>().unwrap();
        crate::background::fake_status_menu(handle, profile.path().to_owned(), true, cx);
        cx.defer(crate::background::open_updates);
    });
    h.cx.run_until_parked();
    h.draw();
    assert_eq!(focused_overlay_button(&mut h), focused);
    h.cx.simulate_keystrokes("escape");
    h.draw();
    h.cx.run_until_parked();
    assert!(h
        .cx
        .update(|window, cx| h.root.read(cx).focus.is_focused(window)));
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
fn poll_notification_adapter(h: &mut Harness) {
    h.cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<RootView>().unwrap();
        cx.defer(move |cx| crate::notifications::poll(handle, cx));
    });
    h.cx.run_until_parked();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn checked_notification_offer() -> LauncherState {
    let mut checked = state();
    checked.apps[1].entry.latest_version = ver("0.4.0");
    checked.update_check.last_success = Some(fixture_now());
    checked
}

#[cfg(not(any(windows, target_os = "macos")))]
fn acknowledge_refresh(h: &mut Harness, complete: &LauncherState) {
    let mut checking = complete.clone();
    checking.update_check.status = UpdateCheckStatus::Checking;
    h.push(Event::State(checking));
    h.push(Event::RefreshHandled);
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_stale_state_during_refresh(cx: &mut TestAppContext, failure_first: bool) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    let tag = "patient-partridge@0.4.0";
    let mut checked = checked_notification_offer();
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    let stale = fake.hold();
    h.root(|root, cx| root.send(Command::Refresh, cx));
    assert!(!stale.can_submit()); // Never claimed by the native adapter.

    let old_failure = |h: &mut Harness| {
        fake.result_for(&stale, false);
        h.push(Event::Failed {
            id: None,
            err: OpError::new(OpErrorKind::SignatureInvalid, "old check"),
        });
        poll_notification_adapter(h);
        fake.assert_no_post();
    };
    if failure_first {
        old_failure(&mut h);
    }
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    if !failure_first {
        old_failure(&mut h);
    }
    assert!(h.model.read_with(h.cx, |model, _| model.is_refreshing()));
    assert!(Fake::saved(profile.path()).is_empty());

    checked.update_check.generation += 1;
    acknowledge_refresh(&mut h, &checked);
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    let mut rejected = checked.clone();
    rejected.update_check.status = UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid);
    h.push(Event::State(rejected));
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    assert!(!h.model.read_with(h.cx, |model, _| model.is_refreshing()));

    h.root(|root, cx| root.send(Command::Refresh, cx));
    checked.update_check.generation += 1;
    acknowledge_refresh(&mut h, &checked);
    h.push(Event::State(checked));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    assert!(Fake::saved(profile.path()).is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn stale_refresh_state_after_old_notification_failure_cannot_rearm_it(cx: &mut TestAppContext) {
    assert_stale_state_during_refresh(cx, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn stale_refresh_state_before_old_notification_failure_cannot_rearm_it(cx: &mut TestAppContext) {
    assert_stale_state_during_refresh(cx, false);
}

#[gpui::test]
fn refresh_with_a_closed_command_channel_does_not_leave_checking_active(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.commands.close();
    h.root(|root, cx| root.send(Command::Refresh, cx));
    assert!(!h.model.read_with(h.cx, |model, _| model.is_refreshing()));
}

#[gpui::test]
fn an_automatic_check_that_finishes_before_manual_admission_cannot_clear_it(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|root, cx| root.send(Command::Refresh, cx));

    let mut automatic = state();
    automatic.update_check.generation += 1;
    automatic.update_check.status = UpdateCheckStatus::Checking;
    h.push(Event::State(automatic.clone()));
    automatic.update_check.status = UpdateCheckStatus::Complete;
    h.push(Event::State(automatic));
    assert!(h.model.read_with(h.cx, |model, _| model.is_refreshing()));

    let mut manual = state();
    manual.update_check.generation += 2;
    manual.update_check.status = UpdateCheckStatus::Checking;
    h.push(Event::State(manual.clone()));
    h.push(Event::RefreshHandled);
    assert!(h.model.read_with(h.cx, |model, _| model.is_refreshing()));
    manual.update_check.status = UpdateCheckStatus::Incomplete;
    h.push(Event::State(manual));
    assert!(!h.model.read_with(h.cx, |model, _| model.is_refreshing()));
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_local_notification_failure_waits_for_the_next_check(
    cx: &mut TestAppContext,
    fail_id: bool,
) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    if fail_id {
        h.cx.update(|_, cx| Fake::fail_id(true, cx));
    } else {
        fake.disconnect();
    }
    let mut checked = checked_notification_offer();
    h.push(Event::State(checked.clone()));
    for _ in 0..4 {
        poll_notification_adapter(&mut h);
    }
    assert_eq!(h.cx.update(|_, cx| Fake::attempts(cx)), 1);
    fake.assert_no_post();
    assert!(Fake::saved(profile.path()).is_empty());

    if fail_id {
        h.cx.update(|_, cx| Fake::fail_id(false, cx));
    } else {
        h.cx.update(|_, cx| fake.reconnect(cx));
    }
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    assert_eq!(h.cx.update(|_, cx| Fake::attempts(cx)), 1);
    fake.assert_no_post();

    h.root(|root, cx| root.send(Command::Refresh, cx));
    checked.update_check.generation += 1; // The clock deliberately has the same timestamp.
    acknowledge_refresh(&mut h, &checked);
    h.push(Event::State(checked));
    poll_notification_adapter(&mut h);
    assert_eq!(h.cx.update(|_, cx| Fake::attempts(cx)), 2);
    fake.take_post("patient-partridge@0.4.0");
    assert!(Fake::saved(profile.path()).is_empty());
    fake.result(true);
    poll_notification_adapter(&mut h);
    assert_eq!(
        Fake::saved(profile.path()),
        ["patient-partridge@0.4.0".into()].into()
    );
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn notification_channel_closure_limits_attempts_to_once_per_check(cx: &mut TestAppContext) {
    assert_local_notification_failure_waits_for_the_next_check(cx, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn notification_id_failure_limits_attempts_to_once_per_check(cx: &mut TestAppContext) {
    assert_local_notification_failure_waits_for_the_next_check(cx, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn pending_notifications_are_cancelled_when_the_verified_offer_stops_qualifying(
    cx: &mut TestAppContext,
) {
    use crate::notifications::{self, tests::Fake};
    let mut h = Harness::new(cx, Locale::En);
    let tag = "patient-partridge@0.4.0";
    enum Change {
        Expire,
        Replace,
        Reject,
        Install,
        Disable,
    }
    for change in [
        Change::Expire,
        Change::Replace,
        Change::Reject,
        Change::Install,
        Change::Disable,
    ] {
        let profile = tempfile::tempdir().unwrap();
        let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
        let mut checked = checked_notification_offer();
        h.push(Event::State(checked.clone()));
        poll_notification_adapter(&mut h);
        fake.take_post(tag);
        assert!(fake.can_submit());
        match change {
            Change::Expire => {
                checked.catalog.as_mut().unwrap().expires_at =
                    "2026-12-13T13:00:00Z".parse().unwrap();
                h.push(Event::State(checked));
            }
            Change::Replace => {
                let mut newer = card(
                    "patient-partridge",
                    "Patient Partridge",
                    Some("0.3.0"),
                    "0.5.0",
                );
                newer.entry.latest_version = ver("0.5.0");
                checked.apps[1] = newer;
                checked.update_check.checked.clear();
                h.push(Event::State(checked));
            }
            Change::Reject => {
                checked.update_check.status =
                    UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid);
                h.push(Event::State(checked));
            }
            Change::Install => {
                checked.apps[1] = card(
                    "patient-partridge",
                    "Patient Partridge",
                    Some("0.4.0"),
                    "0.4.0",
                );
                h.push(Event::State(checked));
            }
            Change::Disable => h.cx.update(|_, cx| notifications::set_enabled(false, cx)),
        }
        assert!(!fake.can_submit());
        // A platform completion can race cancellation. It cannot make a stale offer durable.
        fake.result(true);
        poll_notification_adapter(&mut h);
        assert!(Fake::saved(profile.path()).is_empty());
        fake.assert_no_post();
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn an_active_app_does_not_suppress_another_eligible_notification(cx: &mut TestAppContext) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut checked = checked_notification_offer();
    checked.apps[0] = card("nimble-newt", "Nimble Newt", Some("0.3.0"), "0.4.0");
    checked.apps[0].entry.latest_version = ver("0.4.0");
    checked.update_check.checked.insert(id("nimble-newt"));
    h.push(Event::State(checked));
    h.push(Event::InstallSlot(Some(id("patient-partridge"))));
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    poll_notification_adapter(&mut h);
    fake.take_post("nimble-newt@0.4.0");
    fake.assert_no_post();
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn orderly_shutdown_saves_a_late_acceptance_even_without_another_poll(cx: &mut TestAppContext) {
    assert_notification_shutdown(cx, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn orderly_shutdown_removes_an_acceptance_after_a_queued_late_failure(cx: &mut TestAppContext) {
    assert_notification_shutdown(cx, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_notification_shutdown(cx: &mut TestAppContext, late_failure: bool) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    let tag = "patient-partridge@0.4.0";
    let mut checked = checked_notification_offer();
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    fake.begin_submit();

    // The native submission reply is still pending past the old five-second limit.
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    checked.update_check.last_success = Some("2026-12-14T12:01:00Z".parse().unwrap());
    h.push(Event::State(checked));
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    assert!(Fake::saved(profile.path()).is_empty());
    fake.result(true);
    if late_failure {
        poll_notification_adapter(&mut h);
        assert_eq!(Fake::saved(profile.path()), [tag.to_owned()].into());
        fake.result(false);
    }

    cx.quit(); // GPUI's real shutdown observers run here, without the desktop poll.
    if late_failure {
        assert!(Fake::saved(profile.path()).is_empty());
    } else {
        assert_eq!(Fake::saved(profile.path()), [tag.to_owned()].into());
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_notification_refresh_order(cx: &mut TestAppContext, accept_first: bool, shutdown: bool) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    h.root(|root, cx| {
        root.send(
            Command::SetCatalogInterval(hedgerow_backend::CatalogInterval::Off),
            cx,
        )
    });
    let mut checked = checked_notification_offer();
    let tag = "patient-partridge@0.4.0";
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    fake.begin_submit();

    if accept_first {
        fake.result(true); // OS acceptance is queued but the launcher has not polled it.
    }
    h.root(|root, cx| root.send(Command::Refresh, cx));
    if !accept_first {
        fake.result(true);
    }

    if shutdown {
        cx.quit();
    } else {
        poll_notification_adapter(&mut h);
        if accept_first {
            assert!(fake.dismissals().is_empty());
        } else {
            assert_eq!(fake.dismissals(), [fake.identifier()]);
        }
        checked.update_check.last_success = Some("2026-12-14T12:02:00Z".parse().unwrap());
        acknowledge_refresh(&mut h, &checked);
        h.push(Event::State(checked));
        poll_notification_adapter(&mut h);
        if accept_first {
            assert!(fake.dismissals().is_empty());
        } else {
            fake.take_post(tag);
        }
    }
    assert_eq!(
        Fake::saved(profile.path()),
        if accept_first {
            [tag.to_owned()].into()
        } else {
            Default::default()
        }
    );
    if !shutdown {
        assert_eq!(
            h.sent(),
            [
                Command::SetCatalogInterval(hedgerow_backend::CatalogInterval::Off),
                Command::Refresh,
            ]
        );
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_queued_notification_acceptance_survives_the_next_refresh(cx: &mut TestAppContext) {
    assert_notification_refresh_order(cx, true, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn refresh_cancellation_precedes_a_late_acceptance(cx: &mut TestAppContext) {
    assert_notification_refresh_order(cx, false, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn shutdown_persists_an_acceptance_that_preceded_refresh(cx: &mut TestAppContext) {
    assert_notification_refresh_order(cx, true, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn shutdown_ignores_an_acceptance_that_followed_refresh_cancellation(cx: &mut TestAppContext) {
    assert_notification_refresh_order(cx, false, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_late_notification_reply_isolated(cx: &mut TestAppContext, accepted_late: bool) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    h.root(|root, cx| {
        root.send(
            Command::SetCatalogInterval(hedgerow_backend::CatalogInterval::Off),
            cx,
        )
    });
    let mut checked = checked_notification_offer();
    let tag = "patient-partridge@0.4.0";
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    fake.begin_submit();
    let old = fake.hold();
    h.root(|root, cx| root.send(Command::Refresh, cx));
    checked.update_check.last_success = Some("2026-12-14T12:02:00Z".parse().unwrap());
    acknowledge_refresh(&mut h, &checked);
    h.push(Event::State(checked));
    poll_notification_adapter(&mut h);
    fake.take_post(tag); // The older request is still waiting for an OS reply.
    let newer = fake.identifier();
    assert_ne!(newer, old.identifier());
    assert_eq!(fake.dismissals(), [old.identifier()]);
    fake.result(true);
    fake.result_for(&old, accepted_late);
    poll_notification_adapter(&mut h);
    assert_eq!(fake.dismissals(), [old.identifier()]);
    poll_notification_adapter(&mut h);
    assert!(fake.dismissals().is_empty());
    assert_eq!(Fake::saved(profile.path()), [tag.to_owned()].into());
    assert_eq!(
        h.sent(),
        [
            Command::SetCatalogInterval(hedgerow_backend::CatalogInterval::Off),
            Command::Refresh,
        ]
    );
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_late_notification_acceptance_dismisses_only_the_superseded_ticket(cx: &mut TestAppContext) {
    assert_late_notification_reply_isolated(cx, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_late_notification_failure_cannot_remove_the_replacement(cx: &mut TestAppContext) {
    assert_late_notification_reply_isolated(cx, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
fn assert_requested_queue_apps_are_ineligible(cx: &mut TestAppContext, retry: bool) {
    use crate::notifications::tests::Fake;
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|_, cx| Fake::setup(profile.path(), true, cx));
    let mut checked = checked_notification_offer();
    checked.apps[0] = card("nimble-newt", "Nimble Newt", Some("0.3.0"), "0.4.0");
    checked.apps[0].entry.latest_version = ver("0.4.0");
    checked.update_check.checked.insert(id("nimble-newt"));
    h.push(Event::State(checked));
    let update = |app| AppUpdate {
        id: id(app),
        version: ver("0.4.0"),
    };
    if retry {
        h.push(Event::UpdateQueue(UpdateQueue {
            items: vec![
                QueueItem {
                    update: update("patient-partridge"),
                    status: QueueItemStatus::Stopped,
                },
                QueueItem {
                    update: update("nimble-newt"),
                    status: QueueItemStatus::Updated,
                },
            ],
            ..UpdateQueue::default()
        }));
    }
    poll_notification_adapter(&mut h);
    fake.take_post("nimble-newt@0.4.0");
    let peer = fake.hold();
    let selected = "patient-partridge@0.4.0";
    fake.take_post(selected);
    let prior = fake.hold();

    let command = if retry {
        Command::RetryUpdates
    } else {
        Command::StartUpdates(vec![update("patient-partridge")])
    };
    h.root(|root, cx| root.send(command.clone(), cx));
    assert_eq!(h.sent(), std::slice::from_ref(&command));
    assert!(!prior.can_submit());
    assert!(peer.can_submit());
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    // No request was submitted, so a rejection releases the same checked offer.
    h.push(Event::UpdateQueueRejected(OpErrorKind::Busy));
    poll_notification_adapter(&mut h);
    fake.take_post(selected);
    assert_eq!(fake.dismissals(), [prior.identifier()]);
    assert!(peer.can_submit());
    poll_notification_adapter(&mut h);
    assert!(fake.dismissals().is_empty());

    let replacement = fake.hold();
    h.root(|root, cx| root.send(command.clone(), cx));
    assert_eq!(h.sent(), [command]);
    assert!(!replacement.can_submit());
    h.push(Event::UpdateQueue(UpdateQueue {
        active: true,
        items: vec![QueueItem {
            update: update("patient-partridge"),
            status: QueueItemStatus::Waiting,
        }],
        ..UpdateQueue::default()
    }));
    assert!(!replacement.can_submit());
    assert!(peer.can_submit());
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn starting_a_queue_holds_only_the_selected_notification_offers(cx: &mut TestAppContext) {
    assert_requested_queue_apps_are_ineligible(cx, false);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn retrying_a_queue_holds_only_retryable_notification_offers(cx: &mut TestAppContext) {
    assert_requested_queue_apps_are_ineligible(cx, true);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn notification_acceptance_retries_after_refusal_and_only_opens_updates(cx: &mut TestAppContext) {
    use crate::notifications::{self, tests::Fake};
    use gpui::SystemNotificationResponse;

    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let mut fake = h.cx.update(|window, cx| {
        let window = window.window_handle().downcast::<RootView>().unwrap();
        crate::background::fake_status_menu(window, profile.path().to_owned(), true, cx);
        Fake::setup(profile.path(), false, cx)
    });
    let mut checked = checked_notification_offer();
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.assert_no_post();

    h.cx.update(|_, cx| notifications::set_enabled(true, cx));
    let mut incomplete = checked.clone();
    incomplete.update_check.status = UpdateCheckStatus::Incomplete;
    h.push(Event::State(incomplete));
    poll_notification_adapter(&mut h);
    let mut expired = checked.clone();
    expired.catalog.as_mut().unwrap().expires_at = "2026-12-13T13:00:00Z".parse().unwrap();
    h.push(Event::State(expired));
    poll_notification_adapter(&mut h);
    let mut unsigned = checked.clone();
    unsigned.apps[1].entry.latest_version = ver("0.3.5");
    unsigned.update_check.last_success = Some("2026-12-14T11:59:00Z".parse().unwrap());
    h.push(Event::State(unsigned));
    poll_notification_adapter(&mut h);
    fake.assert_no_post();

    let tag = "patient-partridge@0.4.0";
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    assert!(Fake::saved(profile.path()).is_empty());
    fake.result(false);
    poll_notification_adapter(&mut h);
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    assert!(Fake::saved(profile.path()).is_empty());

    checked.update_check.last_success = Some("2026-12-14T12:01:00Z".parse().unwrap());
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    fake.result(true);
    poll_notification_adapter(&mut h);
    assert_eq!(Fake::saved(profile.path()), [tag.to_owned()].into());

    // Windows can report a failure asynchronously, even after Show accepted the request.
    fake.result(false);
    poll_notification_adapter(&mut h);
    fake.assert_no_post();
    assert!(Fake::saved(profile.path()).is_empty());
    checked.update_check.last_success = Some("2026-12-14T12:02:00Z".parse().unwrap());
    h.push(Event::State(checked.clone()));
    poll_notification_adapter(&mut h);
    fake.take_post(tag);
    fake.result(true);
    poll_notification_adapter(&mut h);
    checked.update_check.last_success = Some("2026-12-14T12:03:00Z".parse().unwrap());
    h.push(Event::State(checked));
    poll_notification_adapter(&mut h);
    fake.assert_no_post();

    let known = fake.identifier();
    let click = |key: &str| SystemNotificationResponse {
        tag: key.to_owned().into(),
        action_id: None,
    };
    cx.simulate_system_notification_response(click("unknown@0.4.0"));
    h.cx.run_until_parked();
    assert!(h.root(|root, _| matches!(root.page, Page::Home)));
    h.cx.update(|_, cx| notifications::set_enabled(false, cx));
    cx.simulate_system_notification_response(click(&known));
    h.cx.run_until_parked();
    assert!(h.root(|root, _| matches!(root.page, Page::Home)));
    h.cx.update(|_, cx| notifications::set_enabled(true, cx));
    cx.simulate_system_notification_response(click(&known));
    h.cx.run_until_parked();
    assert!(h.root(|root, _| matches!(root.page, Page::Updates)));
    assert!(h.sent().is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn unreadable_local_stores_stay_untouched_and_show_separate_settings_rows(cx: &mut TestAppContext) {
    use crate::local_storage::{self, Problem, Store};
    let mut h = Harness::new(cx, Locale::Nb);
    let profile = tempfile::tempdir().unwrap();
    let path = profile.path();
    std::fs::write(path.join("launcher-preferences.json"), "invalid json").unwrap();
    std::fs::write(path.join("favorite-apps.json"), vec![b' '; 16 * 1024 + 1]).unwrap();
    std::fs::create_dir(path.join("update-history.json")).unwrap();
    std::fs::write(path.join("accepted-notifications.json"), "[] broken").unwrap();
    h.cx.update(|_, cx| {
        crate::preferences::setup(path, Locale::Nb, cx);
        crate::favorites::setup(path, cx);
        crate::history::setup(path, cx);
        crate::notifications::tests::Fake::setup(path, true, cx);
        assert_eq!(
            local_storage::problems(cx).collect::<Vec<_>>(),
            [
                (Store::Preferences, Problem::Read),
                (Store::Favorites, Problem::Read),
                (Store::History, Problem::Read),
                (Store::Notifications, Problem::Read),
            ]
        );
    });
    h.root(|root, cx| root.go(Page::Settings, cx));
    h.draw();
    for selector in [
        "storage-preferences.title",
        "storage-favorites.title",
        "storage-history.title",
        "storage-notifications.title",
    ] {
        assert!(h.cx.debug_bounds(selector).is_some());
    }
    assert_eq!(
        std::fs::read(path.join("launcher-preferences.json")).unwrap(),
        b"invalid json"
    );
    assert_eq!(
        std::fs::metadata(path.join("favorite-apps.json"))
            .unwrap()
            .len(),
        16 * 1024 + 1
    );
    assert!(path.join("update-history.json").is_dir());
    assert_eq!(
        std::fs::read(path.join("accepted-notifications.json")).unwrap(),
        b"[] broken"
    );
}

#[gpui::test]
fn unwritable_history_is_reported_without_keeping_the_update_busy(cx: &mut TestAppContext) {
    use crate::local_storage::{self, Problem, Store};
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let entry = profile.path().join("update-history.json");
    let app = id("patient-partridge");
    h.cx.update(|_, cx| crate::history::setup(profile.path(), cx));
    std::fs::create_dir(&entry).unwrap();
    h.push(Event::State(state()));
    h.root(|root, cx| root.on_primary(&app, cx));
    h.push(Event::Done { id: app });
    h.model
        .read_with(h.cx, |model, _| assert!(!model.apps_busy()));
    h.cx.update(|_, cx| {
        assert_eq!(
            local_storage::problems(cx).collect::<Vec<_>>(),
            [(Store::History, Problem::Write)]
        );
        assert!(crate::history::entries(cx).unwrap().is_empty());
    });
    h.root(|root, cx| root.go(Page::Settings, cx));
    h.draw();
    assert!(h.cx.debug_bounds("storage-history.title").is_some());
    assert!(entry.is_dir());
}

#[gpui::test]
fn update_failure_history_writes_versions_without_raw_error_details(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let app = id("patient-partridge");
    h.cx.update(|_, cx| crate::history::setup(profile.path(), cx));
    h.push(Event::State(state()));
    let outcome = || Event::Failed {
        id: Some(app.clone()),
        err: OpError::new(OpErrorKind::PermissionDenied, "fixture-private-detail"),
    };
    h.root(|root, cx| root.on_primary(&app, cx));
    assert_eq!(
        h.sent(),
        [Command::Update(AppUpdate {
            id: app.clone(),
            version: ver("0.4.0")
        })]
    );
    h.push(outcome());
    h.push(outcome());
    let file = profile.path().join("update-history.json");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(!saved.contains("fixture-private-detail"));
    let row = crate::history::Entry {
        app: app.clone(),
        from: Some("0.3.0".into()),
        to: "0.4.0".into(),
        outcome: crate::history::Outcome::Failed,
        reason: Some(crate::history::FailureReason::Permission),
        at: fixture_now().to_string(),
    };
    assert_eq!(
        serde_json::from_str::<Vec<crate::history::Entry>>(&saved).unwrap(),
        std::slice::from_ref(&row)
    );

    h.root(|root, cx| root.on_primary(&app, cx));
    h.push(outcome());
    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        serde_json::from_str::<Vec<crate::history::Entry>>(&saved).unwrap(),
        [row.clone(), row]
    );
    h.cx.update(|_, cx| {
        crate::history::setup(other.path(), cx);
        assert!(crate::history::entries(cx).unwrap().is_empty());
    });
    assert!(!other.path().join("update-history.json").exists());
}

#[gpui::test]
fn queued_history_retains_a_typed_failure_and_distinct_retry_results(cx: &mut TestAppContext) {
    use crate::history::{Entry, FailureReason, Outcome};
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    h.cx.update(|_, cx| crate::history::setup(profile.path(), cx));
    h.push(Event::State(state()));
    let app = id("patient-partridge");
    let queue = |first, second| {
        Event::UpdateQueue(UpdateQueue {
            items: vec![
                QueueItem {
                    update: AppUpdate {
                        id: app.clone(),
                        version: ver("0.4.0"),
                    },
                    status: first,
                },
                QueueItem {
                    update: AppUpdate {
                        id: id("nimble-newt"),
                        version: ver("0.5.0"),
                    },
                    status: second,
                },
            ],
            ..UpdateQueue::default()
        })
    };
    use QueueItemStatus as Status;
    h.push(queue(Status::Running, Status::Waiting));
    h.push(queue(
        Status::Failed(OpErrorKind::DiskFull),
        Status::Stopped,
    ));
    h.push(queue(
        Status::Failed(OpErrorKind::DiskFull),
        Status::Stopped,
    ));
    h.push(queue(Status::Running, Status::Waiting));
    h.push(queue(Status::Updated, Status::Running));
    h.push(queue(Status::Updated, Status::OfferChanged));
    let raw = std::fs::read(profile.path().join("update-history.json")).unwrap();
    let entries: Vec<Entry> = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|row| (row.outcome, row.reason))
            .collect::<Vec<_>>(),
        [
            (Outcome::Changed, None),
            (Outcome::Updated, None),
            (Outcome::Stopped, None),
            (Outcome::Failed, Some(FailureReason::DiskSpace)),
        ]
    );
    for locale in [Locale::En, Locale::Nb] {
        assert_ne!(
            hedgerow_ui_model::t(locale, FailureReason::DiskSpace.label()),
            FailureReason::DiskSpace.label()
        );
    }
}

#[gpui::test]
fn an_uninstall_blocks_favorites_and_quit_until_its_terminal_event(cx: &mut TestAppContext) {
    cx.update(crate::background::bind_quit);
    let mut h = Harness::new(cx, Locale::En);
    let dir = tempfile::tempdir().unwrap();
    let app = id("patient-partridge");
    h.push(Event::State(state()));
    h.cx.update(|_, cx| {
        crate::favorites::setup(dir.path(), cx);
        crate::favorites::toggle(&app, cx).unwrap();
    });
    h.root(|root, cx| root.on_uninstall_confirmed(&app, cx));
    assert_eq!(h.sent(), [Command::Uninstall(app.clone())]);
    h.draw();
    let button = h.cx.debug_bounds("favorite-patient-partridge").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.root(|root, cx| {
        let links = crate::favorites::links(root.model.read(cx), cx);
        assert!(!links[0].can_open); // The system menu receives the same link state.
        root.open_favorite(&app, cx);
        root.send(Command::Open(app.clone()), cx);
    });
    assert!(h.sent().is_empty());
    h.push(Event::AppActionRejected {
        id: app.clone(),
        err: OpError::new(OpErrorKind::Busy, "competing open"),
    });
    h.cx.dispatch_action(actions::Quit);
    assert_eq!(h.root(|root, _| root.quit_requests), 0);
    assert!(h.model.read_with(h.cx, |model, _| model.apps_busy()));

    // A real failure still releases the uninstall. The installed app can be opened again.
    h.push(Event::Failed {
        id: Some(app.clone()),
        err: OpError::new(OpErrorKind::AppRunning, "uninstall ended"),
    });
    h.root(|root, cx| root.open_favorite(&app, cx));
    assert_eq!(h.sent(), [Command::Open(app)]);
    h.cx.dispatch_action(actions::Quit);
    assert_eq!(h.root(|root, _| root.quit_requests), 1);
}

#[gpui::test]
fn a_favorite_missing_from_the_catalog_can_be_removed_from_the_library(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let missing = id("nimble-newt");
    let installed = id("patient-partridge");
    h.cx.update(|_, cx| {
        crate::favorites::setup(profile.path(), cx);
        crate::favorites::toggle(&missing, cx).unwrap();
        crate::favorites::toggle(&installed, cx).unwrap();
    });
    h.push(Event::State(state()));
    h.draw();
    assert!(h.cx.debug_bounds("favorite-remove-nimble-newt").is_none());
    let mut refreshed = state();
    refreshed.apps.retain(|card| card.entry.id != missing);
    h.push(Event::State(refreshed.clone()));
    h.push(Event::State(refreshed));
    h.draw();
    let remove = h.cx.debug_bounds("favorite-remove-nimble-newt").unwrap();
    let unavailable = h.cx.debug_bounds("favorite-nimble-newt").unwrap();
    h.cx.simulate_click(unavailable.center(), gpui::Modifiers::default());
    h.root(|root, cx| root.open_favorite(&missing, cx));
    assert!(h.sent().is_empty());
    h.cx.simulate_click(remove.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    h.draw();
    assert!(h.cx.debug_bounds("favorite-remove-nimble-newt").is_none());
    assert!(h.cx.debug_bounds("favorite-patient-partridge").is_some());
    h.cx.update(|_, cx| {
        crate::favorites::setup(profile.path(), cx);
        assert_eq!(crate::favorites::contains(&missing, cx), Some(false));
        assert_eq!(crate::favorites::contains(&installed, cx), Some(true));
    });
    assert!(h.sent().is_empty());
}

#[gpui::test]
fn library_favorites_open_installed_apps_without_offering_install(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let profile = tempfile::tempdir().unwrap();
    let installed = id("patient-partridge");
    let unavailable = id("nimble-newt");
    h.push(Event::State(state()));
    h.cx.update(|_, cx| {
        crate::favorites::setup(profile.path(), cx);
        crate::favorites::toggle(&installed, cx).unwrap();
        crate::favorites::toggle(&unavailable, cx).unwrap();
    });
    h.draw();
    for selector in ["favorite-nimble-newt", "favorite-patient-partridge"] {
        let button = h.cx.debug_bounds(selector).unwrap();
        h.cx.simulate_click(button.center(), gpui::Modifiers::default());
        h.cx.run_until_parked();
    }
    assert_eq!(h.sent(), [Command::Open(installed)]);
}

#[gpui::test]
fn active_updates_show_check_status_on_the_page_and_in_the_sidebar(cx: &mut TestAppContext) {
    use hedgerow_ui_model::UpdatesStatus;
    let mut h = Harness::new(cx, Locale::En);
    show_overview_transfer(&mut h, None);
    for (check, expected) in [
        (
            UpdateCheckStatus::Failed(OpErrorKind::Offline),
            UpdatesStatus::Offline,
        ),
        (
            UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid),
            UpdatesStatus::CatalogRejected,
        ),
        (UpdateCheckStatus::Checking, UpdatesStatus::Checking),
        // The failed retry preserves the rejected state provided by the backend.
        (
            UpdateCheckStatus::Failed(OpErrorKind::SignatureInvalid),
            UpdatesStatus::CatalogRejected,
        ),
        (UpdateCheckStatus::Incomplete, UpdatesStatus::Incomplete),
    ] {
        let mut current = state();
        current.update_check.status = check;
        h.push(Event::State(current));
        h.draw();
        h.model
            .read_with(h.cx, |m, _| assert_eq!(m.app_updates().status, expected));
        assert!(h.cx.debug_bounds("updates-status").is_some());
        assert!(h.cx.debug_bounds("nav-updates-status").is_some());
        assert!(h.cx.debug_bounds("updates-summary").is_none());
        assert!(h.cx.debug_bounds("update-versions-0.3.0 → 0.4.0").is_some());
        assert!(h
            .cx
            .debug_bounds("download-title-Patient Partridge 0.4.0")
            .is_some());
    }
    h.push(Event::State(state()));
    h.draw();
    assert!(h.cx.debug_bounds("updates-status").is_none());
    assert!(h.cx.debug_bounds("nav-updates-status").is_none());
    assert!(h.cx.debug_bounds("update-versions-0.3.0 → 0.4.0").is_some());
}

#[gpui::test]
fn an_active_update_has_one_row_even_if_its_management_changes(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let app = show_overview_transfer(&mut h, None);
    for managed in [Managed::ByLauncher, Managed::ByStore, Managed::ByApp] {
        let mut current = state();
        current.apps[1].view.status = hedgerow_core::AppStatus::Installed {
            version: Some(ver("0.3.0")),
            managed,
        };
        current.apps[1].view.actions = hedgerow_core::Actions {
            open: true,
            ..hedgerow_core::Actions::NONE
        };
        h.push(Event::State(current));
        h.draw();
        assert!(h.cx.debug_bounds("updates-managed-elsewhere").is_none());
        assert!(h.cx.debug_bounds("card-patient-partridge").is_some());
        assert!(h.cx.debug_bounds("primary-patient-partridge").is_none());
        assert!(h.cx.debug_bounds("update-versions-0.3.0 → 0.4.0").is_some());
    }

    h.push(Event::InstallSlot(None));
    h.push(Event::Done { id: app.clone() });
    h.draw();
    assert!(h.cx.debug_bounds("updates-managed-elsewhere").is_some());
    let open = h.cx.debug_bounds("primary-patient-partridge").unwrap();
    h.cx.simulate_click(open.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::Open(app)]);
}

#[gpui::test]
fn a_website_failure_keeps_the_selected_release_and_progress_until_completion(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    let app = show_overview_transfer(&mut h, Some(8 * 1024 * 1024));
    h.root(|view, cx| view.on_open_website(&app, cx));
    assert_eq!(h.sent(), [Command::OpenHomepage(app.clone())]);
    h.push(Event::LinkFailed {
        id: Some(app.clone()),
        err: OpError::new(OpErrorKind::NotAvailable, "browser unavailable"),
    });
    h.model.read_with(h.cx, |m, _| {
        assert_eq!(m.install_release(&app).unwrap().version, ver("0.4.0"));
        assert_eq!(
            m.active_download(),
            Some((
                &app,
                &OpEvent::Downloading {
                    received: 1024,
                    total: Some(4096)
                }
            ))
        );
        assert_eq!(m.toasts.len(), 1);
        assert_eq!(
            m.toasts[0].text,
            "Could not open the website for Patient Partridge."
        );
    });
    h.draw();
    assert!(h
        .cx
        .debug_bounds("download-title-Patient Partridge 0.4.0")
        .is_some());
    assert!(h.cx.debug_bounds("update-size-8.0 MB").is_some());

    h.push(Event::InstallSlot(None));
    h.push(Event::Done { id: app.clone() });
    h.model.read_with(h.cx, |m, _| {
        assert!(m.install_release(&app).is_none());
        assert!(m.active_download().is_none());
    });
    h.draw();
    assert!(h
        .cx
        .debug_bounds("download-title-Patient Partridge 0.4.0")
        .is_none());
}

#[gpui::test]
fn active_rows_call_the_selected_catalog_size_unknown_even_with_a_live_total(
    cx: &mut TestAppContext,
) {
    for (locale, selector) in [
        (Locale::En, "update-size-Unknown"),
        (Locale::Nb, "update-size-Ukjent"),
    ] {
        let mut h = Harness::new(cx, locale);
        show_overview_transfer(&mut h, None);
        h.draw();
        assert!(h.cx.debug_bounds(selector).is_some());
        assert!(h.cx.debug_bounds("updates-summary").is_none());
        assert!(h
            .cx
            .debug_bounds("download-title-Patient Partridge 0.4.0")
            .is_some());
    }
}

#[gpui::test]
fn the_partial_overview_distinguishes_valid_failed_and_external_apps(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    let mut s = state();
    s.apps[0] = card("nimble-newt", "Nimble Newt", Some("0.5.0"), "0.5.1");
    s.update_check.status = hedgerow_backend::UpdateCheckStatus::Incomplete;
    let mut external = card("wise-wren", "Wise Wren", Some("1.2.0"), "1.2.0");
    external.view.status = hedgerow_core::AppStatus::Installed {
        version: Some(ver("1.2.0")),
        managed: Managed::ByApp,
    };
    external.view.actions = hedgerow_core::Actions {
        open: true,
        ..hedgerow_core::Actions::NONE
    };
    s.apps.push(external);
    h.push(Event::State(s));
    h.root(|v, cx| v.go(Page::Updates, cx));
    h.draw();
    assert!(h.cx.debug_bounds("updates-incomplete").is_some());
    assert!(h.cx.debug_bounds("nav-update-count-1").is_some());
    assert!(h.cx.debug_bounds("card-patient-partridge").is_some());
    assert!(h.cx.debug_bounds("card-nimble-newt").is_none());
    assert!(h.cx.debug_bounds("card-wise-wren").is_some());
    assert!(h.cx.debug_bounds("nav-update-dot-wise-wren").is_none());
}

#[gpui::test]
fn the_dark_update_overview_can_update_an_app_from_the_keyboard(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|view, cx| {
        view.theme = crate::theme::Theme::new(crate::theme::Mode::Dark);
        view.go(Page::Updates, cx);
    });
    h.draw();
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        window.activate_window();
        let focus = root.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    // Three main pages, one installed app, Settings, Check now, and then Update.
    h.cx.simulate_keystrokes("tab tab tab tab tab tab tab");
    h.draw();
    h.cx.simulate_keystrokes("enter");
    h.cx.update(|window, cx| {
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    });
    h.cx.run_until_parked();
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: id("patient-partridge"),
            version: ver("0.4.0")
        })]
    );
}

#[gpui::test]
fn the_queue_is_keyboard_started_with_the_displayed_versions_and_offers_stop_and_retry(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::Nb);
    let mut s = state();
    s.apps[0] = card("nimble-newt", "Nimble Newt", Some("0.5.0"), "0.5.1");
    s.update_check.checked.insert(id("nimble-newt"));
    h.push(Event::State(s));
    h.root(|v, cx| v.go(Page::Updates, cx));
    h.draw();
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        window.activate_window();
        let focus = root.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    // Three pages, two installed apps, Settings, Check now and then Update all.
    h.cx.simulate_keystrokes("tab tab tab tab tab tab tab tab");
    h.draw();
    h.cx.simulate_keystrokes("enter");
    h.cx.update(|window, cx| {
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    });
    h.cx.run_until_parked();
    let approved = vec![
        AppUpdate {
            id: id("nimble-newt"),
            version: ver("0.5.1"),
        },
        AppUpdate {
            id: id("patient-partridge"),
            version: ver("0.4.0"),
        },
    ];
    assert_eq!(h.sent(), [Command::StartUpdates(approved.clone())]);
    h.root(|v, cx| v.send(Command::StartUpdates(approved.clone()), cx));
    assert!(h.sent().is_empty());

    let mut queue = UpdateQueue {
        items: approved
            .into_iter()
            .map(|update| QueueItem {
                update,
                status: QueueItemStatus::Waiting,
            })
            .collect(),
        active: true,
        stopping: false,
        new_installs: false,
    };
    queue.items[0].status = QueueItemStatus::Running;
    h.push(Event::UpdateQueue(queue.clone()));
    h.push(Event::Progress {
        id: id("nimble-newt"),
        ev: OpEvent::Installing,
    });
    h.push(Event::SelfUpdate(SelfUpdateState::Ready));
    h.root(|v, cx| v.on_self_restart(cx));
    assert!(h.sent().is_empty());
    h.draw();
    assert!(h.cx.debug_bounds("update-queue-nimble-newt").is_some());
    assert!(h.cx.debug_bounds("nav-update-count-2").is_none());
    let stop = h.cx.debug_bounds("queue-stop").unwrap();
    h.cx.simulate_click(stop.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::StopUpdates]);

    queue.active = false;
    queue.items[0].status = QueueItemStatus::Updated;
    queue.items[1].status = QueueItemStatus::Stopped;
    h.push(Event::UpdateQueue(queue));
    assert!(h.sent().is_empty(), "the queue never requests a restart");
    h.draw();
    let retry = h.cx.debug_bounds("queue-retry").unwrap();
    h.cx.simulate_click(retry.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::RetryUpdates]);
}

#[gpui::test]
fn primary_button_sends_install(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_primary(&id("nimble-newt"), cx));
    assert_eq!(h.sent(), [Command::Install(id("nimble-newt"))]);
    // The card shows at once that something has begun.
    h.model.read_with(h.cx, |m, _| {
        assert!(m.progress.contains_key(&id("nimble-newt")))
    });
}

#[gpui::test]
fn the_button_of_an_update_installs_and_the_button_of_an_installed_app_opens(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    let mut s = state();
    s.apps.push(card(
        "vigilant-vole",
        "Vigilant Vole",
        Some("1.0.0"),
        "1.0.0",
    ));
    h.push(Event::State(s));
    h.root(|v, cx| v.on_primary(&id("patient-partridge"), cx));
    h.root(|v, cx| v.on_primary(&id("vigilant-vole"), cx));
    assert_eq!(
        h.sent(),
        [
            Command::Update(hedgerow_backend::AppUpdate {
                id: id("patient-partridge"),
                version: ver("0.4.0")
            }),
            Command::Open(id("vigilant-vole"))
        ]
    );
}

#[gpui::test]
fn progress_events_update_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(Event::Progress {
        id: id("nimble-newt"),
        ev: OpEvent::Downloading {
            received: 50,
            total: Some(100),
        },
    });
    h.model.read_with(h.cx, |m, _| {
        assert_eq!(m.progress_fraction("nimble-newt"), Some(0.5));
        assert_eq!(m.active_download().unwrap().0, &id("nimble-newt"));
    });
    h.draw();
}

#[gpui::test]
fn done_clears_the_progress(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(Event::Progress {
        id: id("nimble-newt"),
        ev: OpEvent::Installing,
    });
    h.push(Event::Done {
        id: id("nimble-newt"),
    });
    h.model
        .read_with(h.cx, |m, _| assert!(m.progress.is_empty()));
}

#[gpui::test]
fn running_app_shows_close_sheet(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_primary(&id("patient-partridge"), cx));
    h.sent();
    h.push(Event::Failed {
        id: Some(id("patient-partridge")),
        err: OpError::new(OpErrorKind::AppRunning, "running"),
    });
    h.model.read_with(h.cx, |m, _| {
        assert!(
            matches!(&m.sheet, Some(Sheet::CloseApp { name, .. }) if name == "Patient Partridge")
        );
        // No message besides the sheet, and the card is no longer busy.
        assert!(m.toasts.is_empty());
        assert!(m.progress.is_empty());
    });
    h.draw();
    // "Try again" sends what was asked before.
    let retry = h.model.read_with(h.cx, |m, _| match &m.sheet {
        Some(Sheet::CloseApp { retry, .. }) => retry.clone(),
        _ => None,
    });
    assert_eq!(
        retry,
        Some(Command::Update(hedgerow_backend::AppUpdate {
            id: id("patient-partridge"),
            version: ver("0.4.0")
        }))
    );
    h.root(|v, cx| v.on_retry_after_close(retry.clone(), cx));
    assert_eq!(
        h.sent(),
        [Command::Update(hedgerow_backend::AppUpdate {
            id: id("patient-partridge"),
            version: ver("0.4.0")
        })]
    );
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
}

#[gpui::test]
fn uninstall_needs_confirmation(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_uninstall_requested(&id("patient-partridge"), cx));
    // The first click only asks.
    assert_eq!(h.sent(), []);
    h.model.read_with(h.cx, |m, _| {
        assert!(matches!(&m.sheet, Some(Sheet::ConfirmUninstall { id: i, .. }) if i == &id("patient-partridge")))
    });
    h.draw();
    h.root(|v, cx| v.on_uninstall_confirmed(&id("patient-partridge"), cx));
    assert_eq!(h.sent(), [Command::Uninstall(id("patient-partridge"))]);
    h.model.read_with(h.cx, |m, _| {
        assert!(m.sheet.is_none());
        assert!(m.uninstalling.contains(&id("patient-partridge")));
    });
    // The state that comes after the uninstall ends the wait.
    h.push(Event::Done {
        id: id("patient-partridge"),
    });
    h.model
        .read_with(h.cx, |m, _| assert!(m.uninstalling.is_empty()));
}

#[gpui::test]
fn escape_closes_sheet(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_uninstall_requested(&id("patient-partridge"), cx));
    h.draw();
    h.cx.simulate_keystrokes("escape");
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
    assert_eq!(h.sent(), []);
}

#[gpui::test]
fn escape_closes_the_menu_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| {
        v.menu = Some(super::root::OpenMenu::new(
            id("patient-partridge"),
            gpui::point(gpui::px(300.0), gpui::px(300.0)),
        ));
        cx.notify();
    });
    h.draw();
    h.cx.simulate_keystrokes("escape");
    h.root(|v, _| assert!(v.menu.is_none()));
}

#[gpui::test]
fn failure_shows_toast_and_clears_progress(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_primary(&id("nimble-newt"), cx));
    h.push(Event::Failed {
        id: Some(id("nimble-newt")),
        err: OpError::new(OpErrorKind::SignatureInvalid, "bad"),
    });
    h.model.read_with(h.cx, |m, _| {
        assert!(m.toasts.last().unwrap().text.contains("signature"));
        assert!(m.toasts.last().unwrap().text.contains("Nimble Newt"));
        assert!(m.progress.is_empty());
    });
    h.draw();
}

#[gpui::test]
fn a_cancelled_download_says_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_primary(&id("nimble-newt"), cx));
    h.push(Event::Failed {
        id: Some(id("nimble-newt")),
        err: OpError::new(OpErrorKind::Cancelled, "stopped"),
    });
    h.model.read_with(h.cx, |m, _| {
        assert!(m.toasts.is_empty());
        assert!(m.progress.is_empty());
    });
}

#[gpui::test]
fn the_cancel_button_sends_cancel(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_cancel_download(&id("nimble-newt"), cx));
    assert_eq!(h.sent(), [Command::Cancel(id("nimble-newt"))]);
}

#[gpui::test]
fn outdated_banner_renders(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let mut s = state();
    s.catalog = Some(catalog_info(Freshness::Expired, CatalogSource::Cache));
    h.push(Event::State(s));
    let banner = h.root(|v, cx| v.banner(cx));
    let banner = banner.unwrap();
    assert_eq!(banner.kind, BannerKind::Outdated);
    assert!(banner.text.contains("clock"));
    h.draw();
}

#[gpui::test]
fn there_is_no_banner_before_the_backend_has_spoken_and_none_for_a_fresh_catalog(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    assert!(h.root(|v, cx| v.banner(cx)).is_none());
    h.draw();
    h.push(Event::State(state()));
    assert!(h.root(|v, cx| v.banner(cx)).is_none());
}

#[gpui::test]
fn the_retry_button_asks_for_the_catalog_again(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let mut s = state();
    s.catalog = None;
    s.apps.clear();
    s.news.clear();
    h.push(Event::State(s));
    assert_eq!(
        h.root(|v, cx| v.banner(cx)).unwrap().kind,
        BannerKind::NoCatalog
    );
    h.root(|v, cx| v.on_retry(cx));
    assert_eq!(h.sent(), [Command::Refresh]);
    h.draw();
}

#[gpui::test]
fn every_page_draws(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.draw();
    h.push(Event::State(state()));
    h.push(Event::Progress {
        id: id("nimble-newt"),
        ev: OpEvent::Downloading {
            received: 3,
            total: Some(10),
        },
    });
    for page in [
        Page::Home,
        Page::AllApps,
        Page::Updates,
        Page::Settings,
        Page::App(id("patient-partridge")),
        Page::App(id("not-in-the-catalog")),
    ] {
        h.root(|v, cx| v.go(page, cx));
        h.draw();
    }
    h.root(|v, cx| {
        v.view_mode = ViewMode::List;
        v.go(Page::Home, cx);
    });
    h.draw();
    h.root(|v, cx| v.go(Page::Home, cx));
}

#[gpui::test]
fn the_menu_of_a_card_opens_and_is_drawn(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| {
        v.menu = Some(super::root::OpenMenu::new(
            id("patient-partridge"),
            gpui::point(gpui::px(500.0), gpui::px(400.0)),
        ));
        cx.notify();
    });
    h.draw();
}

#[gpui::test]
fn the_carousel_goes_on_by_itself_until_the_user_steps(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    assert_eq!(h.root(|v, _| v.carousel.index), 0);
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(8));
    h.cx.run_until_parked();
    assert_eq!(h.root(|v, _| v.carousel.index), 1);
    h.root(|v, cx| v.on_carousel_step(1, cx));
    assert_eq!(h.root(|v, _| v.carousel.index), 2);
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(20));
    h.cx.run_until_parked();
    // Stays where the user put it, and wraps round with the buttons.
    assert_eq!(h.root(|v, _| v.carousel.index), 2);
    h.root(|v, cx| v.on_carousel_step(1, cx));
    assert_eq!(h.root(|v, _| v.carousel.index), 0);
    h.root(|v, cx| v.on_carousel_step(-1, cx));
    assert_eq!(h.root(|v, _| v.carousel.index), 2);
    h.draw();
}

#[gpui::test]
fn the_carousel_stands_still_when_the_system_asks_for_less_movement(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.cx.update(|_, cx| cx.set_reduce_motion(true));
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(30));
    h.cx.run_until_parked();
    assert_eq!(h.root(|v, _| v.carousel.index), 0);
}

#[gpui::test]
fn a_news_item_with_a_link_sends_open_link(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    let url = url::Url::parse("https://hedgerow.tools/vv/").unwrap();
    h.root(|v, cx| v.send(Command::OpenLink(url.clone()), cx));
    assert_eq!(h.sent(), [Command::OpenLink(url)]);
}

#[gpui::test]
fn the_banner_shows_a_welcome_when_there_is_no_news(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    let mut s = state();
    s.news.clear();
    h.push(Event::State(s));
    h.draw();
    assert_eq!(h.root(|v, cx| v.slide_count(cx)), 0);
}

#[gpui::test]
fn typing_filters_the_apps(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.go(Page::AllApps, cx));
    h.draw();
    h.cx.dispatch_action(actions::FocusSearch);
    h.draw();
    h.cx.simulate_keystrokes("n e w t");
    assert_eq!(h.root(|v, cx| v.visible_apps(cx)), [id("nimble-newt")]);
    h.cx.simulate_keystrokes("left shift-left backspace");
    assert_eq!(h.root(|v, _| v.query.text().to_owned()), "net");
    let (cut, paste) = if cfg!(target_os = "macos") {
        ("cmd-a cmd-x", "cmd-v")
    } else {
        ("ctrl-a ctrl-x", "ctrl-v")
    };
    h.cx.simulate_keystrokes(cut);
    assert!(h.root(|v, _| v.query.text().is_empty()));
    h.cx.simulate_keystrokes(paste);
    assert_eq!(h.root(|v, _| v.query.text().to_owned()), "net");
    h.cx.simulate_keystrokes("escape");
    assert_eq!(h.root(|v, cx| v.visible_apps(cx).len()), 2);
}

#[gpui::test]
fn search_composition_uses_platform_offsets(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    h.cx.dispatch_action(actions::FocusSearch);
    h.draw();
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.update(cx, |v, cx| {
            v.replace_text_in_range(None, "🦔", window, cx);
            v.replace_and_mark_text_in_range(None, "に", Some(0..1), window, cx);
            assert_eq!(v.marked_text_range(window, cx), Some(2..3));
            assert_eq!(
                v.selected_text_range(false, window, cx).unwrap().range,
                2..3
            );
            v.replace_text_in_range(None, "日本", window, cx);
            assert_eq!(v.query.text(), "🦔日本");
            assert_eq!(v.marked_text_range(window, cx), None);
        })
    });
    h.draw();
    h.cx.simulate_keystrokes("home delete");
    assert_eq!(h.root(|v, _| v.query.text().to_owned()), "日本");
}

#[gpui::test]
fn cancelling_preedit_restores_filtered_apps_and_reversed_selection(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let mut h = Harness::new(cx, Locale::En);
    let mut apps = state();
    apps.apps[0].entry.name = "🦔newt".into();
    h.cx.update(|window, _| window.activate_window());
    h.cx.run_until_parked();
    h.push(Event::State(apps));
    h.root(|v, cx| v.go(Page::AllApps, cx));
    h.draw();
    h.cx.dispatch_action(actions::FocusSearch);
    h.draw();
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.update(cx, |v, cx| {
            v.replace_text_in_range(None, "🦔newt", window, cx);
        })
    });
    h.cx.simulate_keystrokes("left shift-left");
    for escape in [true, false] {
        h.cx.update(|window, cx| {
            root.update(cx, |v, cx| {
                v.replace_and_mark_text_in_range(None, "に", None, window, cx);
                v.replace_and_mark_text_in_range(None, "日本", None, window, cx);
                assert!(v.visible_apps(cx).is_empty());
                if !escape {
                    v.replace_and_mark_text_in_range(None, "", None, window, cx);
                }
            })
        });
        if escape {
            h.cx.simulate_keystrokes("escape");
        }
        h.cx.update(|window, cx| {
            root.update(cx, |v, cx| {
                assert_eq!(v.query.text(), "🦔newt");
                let selection = v.selected_text_range(false, window, cx).unwrap();
                assert_eq!(selection.range, 4..5);
                assert!(selection.reversed);
                assert_eq!(v.visible_apps(cx), [id("nimble-newt")]);
            })
        });
    }
    h.cx.update(|window, cx| {
        root.update(cx, |v, cx| {
            v.replace_and_mark_text_in_range(None, "日", None, window, cx);
            window.focus(&v.focus, cx);
        })
    });
    // GPUI compares the old and new focus paths when drawing the next frame.
    h.draw();
    h.cx.run_until_parked();
    h.root(|v, _| {
        assert_eq!(v.query.text(), "🦔ne日t");
        assert!(v.query.marked().is_none());
    });
}

#[gpui::test]
fn platform_selection_inside_a_grapheme_does_not_split_it(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.cx.dispatch_action(actions::FocusSearch);
    h.draw();
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.update(cx, |v, cx| {
            v.replace_text_in_range(None, "e\u{301}x", window, cx);
            v.set_selected_text_range(1..1, window, cx);
            assert_eq!(
                v.selected_text_range(false, window, cx).unwrap().range,
                2..2
            );
            assert_eq!(
                v.text_for_range(1..2, &mut None, window, cx).as_deref(),
                Some("\u{301}")
            );
        })
    });
    h.cx.simulate_keystrokes("backspace");
    assert_eq!(h.root(|v, _| v.query.text().to_owned()), "x");
}

#[gpui::test]
fn multi_click_keeps_its_unit_until_dragged_past_it(cx: &mut TestAppContext) {
    use gpui::{point, px, Bounds, EntityInputHandler, MouseButton, MouseDownEvent};
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.cx.dispatch_action(actions::FocusSearch);
    h.draw();
    h.cx.simulate_keystrokes("a space n e w t space b");
    h.draw();
    let root = h.root.clone();
    let [start, middle, end] = h.cx.update(|window, cx| {
        root.update(cx, |v, cx| {
            [0, 4, 8].map(|i| {
                v.bounds_for_range(i..i, Bounds::default(), window, cx)
                    .unwrap()
                    .center()
            })
        })
    });
    for (click_count, target, expected) in [
        (2, middle, "newt"),
        (3, middle, "a newt b"),
        (2, start, "a newt"),
        (2, end, "newt b"),
        (1, end, "wt b"),
    ] {
        h.cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: middle,
            click_count,
            ..Default::default()
        });
        let target = target + point(px(0.), px(1.));
        h.cx.simulate_mouse_move(target, MouseButton::Left, Default::default());
        h.cx.simulate_mouse_up(target, MouseButton::Left, Default::default());
        h.root(|v, _| {
            assert_eq!(&v.query.text()[v.query.selection()], expected);
            assert!(v.search_drag_origin.is_none());
        });
    }
}

#[gpui::test]
fn removing_the_app_closes_its_detail_menu_and_frees_search(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    let app = id("patient-partridge");
    h.root(|v, cx| v.on_open_detail(&app, cx));
    h.draw();
    let trigger = h.root(|v, _| v.detail_menu_focus.clone());
    h.cx.update(|window, cx| window.focus(&trigger, cx));
    h.root(|v, cx| {
        v.menu = Some(super::root::OpenMenu::new(
            app.clone(),
            gpui::point(gpui::px(500.), gpui::px(400.)),
        ));
        cx.notify();
    });
    h.draw();
    h.cx.run_until_parked();
    h.push(Event::State(state()));
    h.draw();
    assert_eq!(focused_overlay_button(&mut h), Some(0));

    let mut changed = state();
    changed.apps.retain(|card| card.entry.id != app);
    h.push(Event::State(changed));
    h.draw();
    h.cx.run_until_parked();
    h.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    });
    h.draw();
    let search = h.root(|v, _| v.search_focus.clone());
    assert!(h.cx.update(|window, _| search.is_focused(window)));

    h.push(Event::State(state()));
    h.draw();
    h.cx.run_until_parked();
    h.root(|v, _| assert!(v.menu.is_none() && v.overlay.is_none()));
    assert!(h.cx.update(|window, _| search.is_focused(window)));
}

#[gpui::test]
fn search_shortcut_respects_menus_and_sheets(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    for sheet in [false, true] {
        let page = Page::App(id("patient-partridge"));
        h.root(|v, cx| {
            v.go(page.clone(), cx);
            if sheet {
                v.on_uninstall_requested(&id("patient-partridge"), cx);
            } else {
                v.menu = Some(super::root::OpenMenu::new(
                    id("patient-partridge"),
                    gpui::point(gpui::px(500.), gpui::px(400.)),
                ));
            }
        });
        h.draw();
        h.cx.run_until_parked();
        assert_eq!(focused_overlay_button(&mut h), Some(0));
        h.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        });
        h.cx.simulate_keystrokes("n tab shift-tab");
        assert_eq!(focused_overlay_button(&mut h), Some(0));
        h.cx.simulate_keystrokes("escape");
        h.draw();
        h.cx.run_until_parked();
        h.root(|v, _| {
            assert!(v.overlay.is_none());
            assert!(v.query.text().is_empty());
            assert_eq!(v.page, page);
        });
        let root = h.root.clone();
        assert!(h
            .cx
            .update(|window, cx| root.read(cx).focus.contains_focused(window, cx)));
    }
}

#[gpui::test]
fn a_detection_that_failed_is_drawn(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let mut s = state();
    s.apps[0].view.status = hedgerow_core::AppStatus::DetectionFailed;
    s.apps[0].view.actions = hedgerow_core::Actions::NONE;
    h.push(Event::State(s));
    h.root(|v, cx| v.go(Page::AllApps, cx));
    h.draw();
    h.root(|v, cx| v.go(Page::App(id("nimble-newt")), cx));
    h.draw();
}

#[gpui::test]
fn the_news_banner_without_pictures_draws_in_both_languages(cx: &mut TestAppContext) {
    for locale in [Locale::En, Locale::Nb] {
        let mut h = Harness::new(cx, locale);
        h.push(Event::State(state()));
        h.draw();
    }
}

fn focused_overlay_button(h: &mut Harness) -> Option<usize> {
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.read(cx).overlay.as_ref().and_then(|o| {
            o.handles
                .iter()
                .position(|handle| handle.is_focused(window))
        })
    })
}

#[gpui::test]
fn a_sheet_takes_the_keyboard_and_tab_goes_round_its_buttons(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_uninstall_requested(&id("patient-partridge"), cx));
    h.draw();
    h.cx.run_until_parked();
    // The safe button, Cancel, has the focus.
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1));
    // Round again, and backwards, without ever leaving the sheet.
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    h.cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1));
    // Escape closes it and gives the keyboard back.
    h.cx.simulate_keystrokes("escape");
    h.draw();
    h.cx.run_until_parked();
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
    assert!(h.root(|v, _| v.overlay.is_none()));
    let root_has_focus = {
        let root = h.root.clone();
        h.cx.update(|window, cx| root.read(cx).focus.contains_focused(window, cx))
    };
    assert!(root_has_focus);
}

#[gpui::test]
fn a_menu_takes_the_keyboard_on_its_first_entry(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| {
        v.menu = Some(super::root::OpenMenu::new(
            id("patient-partridge"),
            gpui::point(gpui::px(500.0), gpui::px(400.0)),
        ));
        cx.notify();
    });
    h.draw();
    h.cx.run_until_parked();
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    let count = h.root(|v, _| v.overlay.as_ref().map_or(0, |o| o.handles.len()));
    assert!(count >= 2);
    h.cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused_overlay_button(&mut h), Some(count - 1));
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn startup_retry_attaches_the_existing_window_using_the_saved_background_preference(
    cx: &mut TestAppContext,
) {
    fn restart() -> Result<hedgerow_backend::BackendHandle, OpError> {
        let (commands, _command_rx) = async_channel::unbounded();
        let (_event_tx, events) = async_channel::unbounded();
        Ok(hedgerow_backend::BackendHandle { commands, events })
    }

    let mut h = Harness::new(cx, Locale::En);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    std::fs::create_dir(first.path().join("background-mode")).unwrap();
    h.model.update(h.cx, |model, _| {
        model.startup_error = Some(OpError::new(OpErrorKind::PermissionDenied, "test"));
    });
    let window = h.cx.update(|window, cx| {
        assert!(crate::background::status(cx).is_none());
        window.window_handle().downcast::<RootView>().unwrap()
    });
    h.root(|root, cx| {
        root.set_restart(restart, Some((first.path().to_owned(), window)));
        root.on_retry(cx);
    });
    h.cx.run_until_parked();
    h.cx.update(|_, cx| {
        assert_eq!(crate::background::status(cx), Some((true, false)));
        assert!(crate::preferences::current(cx).is_some());
        // A subsequent attempt to initialize and attach must leave the live service intact.
        crate::background::setup(second.path().to_owned(), Locale::Nb, cx);
        crate::background::attach(window, true, cx);
        assert_eq!(crate::background::status(cx), Some((true, false)));
        assert!(!crate::background::is_hidden(cx));
    });
    h.model
        .read_with(h.cx, |model, _| assert!(model.startup_error.is_none()));

    let request = crate::background::publish_test_request(first.path());
    h.cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    h.cx.run_until_parked();
    assert!(request.confirmed());
}

#[gpui::test]
fn a_backend_that_could_not_start_shows_a_banner_that_stays_and_try_again_starts_it(
    cx: &mut TestAppContext,
) {
    use std::sync::Mutex;
    static STARTED: Mutex<Option<Receiver<Command>>> = Mutex::new(None);
    fn restart() -> Result<hedgerow_backend::BackendHandle, OpError> {
        let (commands, command_rx) = async_channel::unbounded();
        let (_event_tx, events) = async_channel::unbounded();
        *STARTED.lock().unwrap() = Some(command_rx);
        Ok(hedgerow_backend::BackendHandle { commands, events })
    }

    let mut h = Harness::new(cx, Locale::En);
    h.model.update(h.cx, |m, _| {
        m.startup_error = Some(OpError::new(OpErrorKind::PermissionDenied, "x"))
    });
    h.root(|v, _| v.set_restart(restart, None));
    let banner = h.root(|v, cx| v.banner(cx)).unwrap();
    assert_eq!(banner.kind, BannerKind::StartFailed);
    assert!(banner.text.contains("could not start"));
    assert!(banner.retry);
    // No state will come, and still the banner stays; every page draws.
    for page in [Page::Home, Page::AllApps, Page::Settings] {
        h.root(|v, cx| v.go(page, cx));
        h.draw();
    }
    h.root(|v, cx| v.on_retry(cx));
    h.model
        .read_with(h.cx, |m, _| assert!(m.startup_error.is_none()));
    // Commands now go to the backend that was started.
    h.root(|v, cx| v.send(Command::Refresh, cx));
    let received = STARTED.lock().unwrap().take().unwrap().try_recv();
    assert_eq!(received, Ok(Command::Refresh));
}

#[gpui::test]
fn a_restart_that_fails_keeps_the_banner(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.model.update(h.cx, |m, _| {
        m.startup_error = Some(OpError::new(OpErrorKind::PermissionDenied, "x"))
    });
    h.root(|v, _| {
        v.set_restart(
            || Err(OpError::new(OpErrorKind::NotWritable, "still")),
            None,
        )
    });
    h.root(|v, cx| v.on_retry(cx));
    let banner = h.root(|v, cx| v.banner(cx)).unwrap();
    assert!(banner.text.starts_with("Hedgerow kunne ikke starte."));
    assert!(
        banner.text.contains("skrive til sin egen mappe"),
        "{}",
        banner.text
    );
}

#[gpui::test]
fn a_catalog_that_fails_its_signature_is_not_reported_as_an_app(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(Event::Failed {
        id: None,
        err: OpError::new(OpErrorKind::SignatureInvalid, "bad"),
    });
    h.model.read_with(h.cx, |m, _| {
        let text = &m.toasts.last().unwrap().text;
        assert!(text.contains("catalog"), "{text}");
        assert!(!text.to_lowercase().contains("the app"), "{text}");
    });
}

#[gpui::test]
fn the_carousel_waits_while_the_pointer_or_the_keyboard_is_in_it_and_on_other_pages(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    let tick = |h: &mut Harness| {
        h.cx.executor()
            .advance_clock(std::time::Duration::from_secs(8));
        h.cx.run_until_parked();
        h.root(|v, _| v.carousel.index)
    };
    h.root(|v, _| v.carousel.hover = true);
    assert_eq!(tick(&mut h), 0);
    h.root(|v, _| v.carousel.hover = false);
    h.root(|v, _| v.carousel.focus_within = true);
    assert_eq!(tick(&mut h), 0);
    h.root(|v, _| v.carousel.focus_within = false);
    h.root(|v, cx| v.go(Page::Settings, cx));
    assert_eq!(tick(&mut h), 0);
    h.root(|v, cx| v.go(Page::Home, cx));
    assert_eq!(tick(&mut h), 1);
}

#[gpui::test]
fn the_page_of_an_app_goes_back_to_where_it_was_opened_from(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.go(Page::Updates, cx));
    h.root(|v, cx| v.on_open_detail(&id("patient-partridge"), cx));
    assert_eq!(h.root(|v, _| v.back_to.clone()), Page::Updates);
    // Going from one app to another keeps the first place.
    h.root(|v, cx| v.on_open_detail(&id("nimble-newt"), cx));
    assert_eq!(h.root(|v, _| v.back_to.clone()), Page::Updates);
    h.draw();
    h.root(|v, cx| v.go(Page::Home, cx));
    h.root(|v, cx| v.on_open_detail(&id("nimble-newt"), cx));
    assert_eq!(h.root(|v, _| v.back_to.clone()), Page::Home);
    h.draw();
}

#[gpui::test]
fn the_page_of_an_app_shows_what_is_new_when_the_catalog_has_news_about_it(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::Nb);
    let mut s = state();
    let mut item = news("pp", "Patient Partridge", None);
    item.app_id = Some(id("patient-partridge"));
    s.news = vec![item];
    h.push(Event::State(s));
    h.root(|v, cx| v.on_open_detail(&id("patient-partridge"), cx));
    h.draw();
    h.root(|v, cx| v.on_open_detail(&id("nimble-newt"), cx));
    h.draw();
}

#[gpui::test]
fn the_hover_of_the_banner_is_forgotten_when_home_is_left(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, _| v.carousel.hover = true);
    h.root(|v, cx| v.on_open_detail(&id("nimble-newt"), cx));
    assert!(!h.root(|v, _| v.carousel.hover));
}

#[gpui::test]
fn escape_closes_a_sheet_before_the_menu_that_is_hidden_under_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| {
        v.menu = Some(super::root::OpenMenu::new(
            id("patient-partridge"),
            gpui::point(gpui::px(500.0), gpui::px(400.0)),
        ));
        cx.notify();
    });
    h.push(Event::Failed {
        id: Some(id("patient-partridge")),
        err: OpError::new(OpErrorKind::AppRunning, "running"),
    });
    h.draw();
    h.cx.simulate_keystrokes("escape");
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
    // The menu is still there for the next Escape.
    assert!(h.root(|v, _| v.menu.is_some()));
}

#[gpui::test]
fn a_restart_that_finds_another_hedgerow_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.model.update(h.cx, |m, _| {
        m.startup_error = Some(OpError::new(OpErrorKind::PermissionDenied, "x"))
    });
    h.root(|v, _| {
        v.set_restart(
            || {
                Err(OpError::new(
                    OpErrorKind::Busy,
                    "another Hedgerow is running",
                ))
            },
            None,
        )
    });
    h.root(|v, cx| v.on_retry(cx));
    let banner = h.root(|v, cx| v.banner(cx)).unwrap();
    assert!(banner.text.contains("already open"), "{}", banner.text);
}

// ---- the update of Hedgerow itself -----------------------------------------------------------

fn offered(version: &str, notes: &str) -> Event {
    Event::SelfUpdate(SelfUpdateState::Available {
        version: ver(version),
        notes: notes.to_string(),
    })
}

fn self_update(state: SelfUpdateState) -> Event {
    Event::SelfUpdate(state)
}

#[gpui::test]
fn self_update_pill_appears_when_available(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    // Nothing is said while there is nothing to say.
    assert!(h.root(|v, cx| v.self_update_view(cx)).is_none());
    h.draw();
    h.push(offered("1.2.0", "Fixes and a new side menu."));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Offer);
    assert_eq!(view.text, "New version of Hedgerow – 1.2.0");
    let button = view.button.unwrap();
    assert_eq!(button.action, SelfAction::Install);
    assert_eq!(button.label, "Update and restart");
    assert!(view.notes);
    h.draw();
    // Nothing was sent and nothing is a message at the bottom: the pill is quiet.
    assert!(h.sent().is_empty());
    h.model.read_with(h.cx, |m, _| assert!(m.toasts.is_empty()));
}

#[gpui::test]
fn the_pill_speaks_norwegian_when_the_window_does(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.text, "Ny versjon av Hedgerow – 1.2.0");
    assert_eq!(view.button.unwrap().label, "Oppdater og start på nytt");
    // No notes, no link to them.
    assert!(!view.notes);
    h.draw();
}

#[gpui::test]
fn the_update_button_asks_the_backend_and_the_pill_shows_it_at_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", "Notes"));
    h.root(|v, cx| v.on_self_install(cx));
    assert_eq!(h.sent(), [Command::InstallSelfUpdate]);
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Busy);
    assert!(view.button.is_none());
    h.draw();
}

#[gpui::test]
fn the_update_is_not_asked_for_when_there_is_none(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_self_install(cx));
    h.root(|v, cx| v.on_self_restart(cx));
    assert!(h.sent().is_empty());
}

#[gpui::test]
fn a_download_fills_the_line_and_ends_in_a_restart_that_is_started_by_itself(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_self_install(cx));
    h.push(self_update(SelfUpdateState::Downloading {
        received: 50,
        total: Some(100),
    }));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.text, "Downloading the update\u{a0}· 50\u{a0}%");
    h.draw();
    h.push(self_update(SelfUpdateState::Installing));
    h.draw();
    h.sent();
    // The user asked for "Update and restart": the new version is started when it is in place.
    h.push(self_update(SelfUpdateState::Ready));
    assert_eq!(h.sent(), [Command::Relaunch]);
    h.push(self_update(SelfUpdateState::Relaunching));
    assert_eq!(h.root(|v, _| v.quit_requests), 1);
    h.model.read_with(h.cx, |m, _| assert!(m.quit_requested));
}

#[gpui::test]
fn an_update_that_is_ready_waits_for_the_install_of_an_app_and_then_restarts(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_primary(&id("nimble-newt"), cx));
    h.root(|v, cx| v.on_self_install(cx));
    h.sent();
    h.push(self_update(SelfUpdateState::Ready));
    // The install of the app is not cut short: the restart is held back, in the pill too.
    assert!(h.sent().is_empty());
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Ready);
    let button = view.button.unwrap();
    assert_eq!(button.action, SelfAction::Restart);
    assert!(!button.enabled);
    assert_eq!(
        view.hint.as_deref(),
        Some("Wait until the install is done.")
    );
    h.draw();
    // Pressing it does nothing while the app is being installed.
    h.root(|v, cx| v.on_self_restart(cx));
    assert!(h.sent().is_empty());
    assert_eq!(h.root(|v, _| v.quit_requests), 0);
    // When the install ends the restart that was asked for is made.
    h.push(Event::Done {
        id: id("nimble-newt"),
    });
    assert_eq!(h.sent(), [Command::Relaunch]);
}

#[gpui::test]
fn an_install_that_fails_also_lets_the_waiting_restart_go(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_primary(&id("nimble-newt"), cx));
    h.root(|v, cx| v.on_self_install(cx));
    h.push(self_update(SelfUpdateState::Ready));
    h.sent();
    h.push(Event::Failed {
        id: Some(id("nimble-newt")),
        err: OpError::new(OpErrorKind::Offline, "x"),
    });
    assert_eq!(h.sent(), [Command::Relaunch]);
}

#[gpui::test]
fn the_restart_button_works_when_no_app_is_busy_and_the_restart_was_not_asked_for_by_itself(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    // Ready without the user having asked in this window (a failed start, then dismissed).
    h.push(self_update(SelfUpdateState::Ready));
    assert!(h.sent().is_empty());
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert!(view.button.unwrap().enabled);
    h.root(|v, cx| v.on_self_restart(cx));
    assert_eq!(h.sent(), [Command::Relaunch]);
}

#[gpui::test]
fn a_download_that_is_only_a_guess_is_taken_back_when_the_backend_says_nothing(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_self_install(cx));
    assert_eq!(
        h.root(|v, cx| v.self_update_view(cx)).unwrap().tone,
        SelfTone::Busy
    );
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(400));
    h.cx.run_until_parked();
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Offer);
    assert!(view.button.unwrap().enabled);
    // And the check for updates is not stuck either.
    h.sent();
    h.root(|v, cx| v.on_check_for_updates(cx));
    assert_eq!(h.sent(), [Command::CheckSelfUpdate { manual: true }]);
}

#[gpui::test]
fn a_download_that_waits_in_line_behind_a_check_is_still_believed_after_two_minutes(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_self_install(cx));
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(150));
    h.cx.run_until_parked();
    assert_eq!(
        h.root(|v, cx| v.self_update_view(cx)).unwrap().tone,
        SelfTone::Busy
    );
}

#[gpui::test]
fn a_download_that_the_backend_answers_is_not_taken_back(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_self_install(cx));
    h.push(self_update(SelfUpdateState::Installing));
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(400));
    h.cx.run_until_parked();
    assert_eq!(
        h.root(|v, cx| v.self_update_view(cx)).unwrap().text,
        "Installing the update…"
    );
}

#[gpui::test]
fn the_window_closes_when_the_new_program_has_started(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    assert_eq!(h.root(|v, _| v.quit_requests), 0);
    h.push(self_update(SelfUpdateState::Relaunching));
    assert_eq!(h.root(|v, _| v.quit_requests), 1);
    h.draw();
}

#[gpui::test]
fn a_failed_update_is_in_the_pill_not_in_a_message_and_can_be_tried_again(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", "Notes"));
    h.root(|v, cx| v.on_self_install(cx));
    h.sent();
    h.push(self_update(SelfUpdateState::Failed(OpErrorKind::Offline)));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Problem);
    assert!(view.text.contains("internet"), "{}", view.text);
    assert!(view.can_dismiss);
    h.draw();
    h.model.read_with(h.cx, |m, _| assert!(m.toasts.is_empty()));
    // Try again asks for the same thing.
    h.root(|v, cx| v.on_self_install(cx));
    assert_eq!(h.sent(), [Command::InstallSelfUpdate]);
    h.push(self_update(SelfUpdateState::Failed(OpErrorKind::Offline)));
    // Closing it brings the offer back.
    h.root(|v, cx| v.on_self_dismiss(cx));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Offer);
}

#[gpui::test]
fn a_bad_signature_is_always_shown(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.push(self_update(SelfUpdateState::Failed(
        OpErrorKind::SignatureInvalid,
    )));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert!(view.text.contains("signature"), "{}", view.text);
    h.draw();
}

#[gpui::test]
fn a_program_that_cannot_replace_itself_is_told_where_to_move(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", ""));
    h.root(|v, cx| v.on_self_install(cx));
    h.push(self_update(SelfUpdateState::Failed(
        OpErrorKind::NotWritable,
    )));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    if cfg!(target_os = "macos") {
        assert_eq!(view.text, "Flytt Hedgerow til Programmer og start på nytt.");
    }
    // Trying again would fail the same way.
    assert!(view.button.is_none());
    h.draw();
}

#[gpui::test]
fn a_check_the_user_asked_for_is_answered_for_a_while(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    h.root(|v, cx| v.on_check_for_updates(cx));
    assert_eq!(h.sent(), [Command::CheckSelfUpdate { manual: true }]);
    h.push(self_update(SelfUpdateState::Checking));
    assert_eq!(
        h.root(|v, cx| v.self_update_view(cx)).unwrap().text,
        "Checking for updates…"
    );
    // A second check is not asked for while one is running.
    h.root(|v, cx| v.on_check_for_updates(cx));
    assert!(h.sent().is_empty());
    h.push(self_update(SelfUpdateState::UpToDate));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(view.tone, SelfTone::Quiet);
    assert_eq!(view.text, "Hedgerow is up to date.");
    h.draw();
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    h.cx.run_until_parked();
    assert!(h.root(|v, cx| v.self_update_view(cx)).is_some());
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(10));
    h.cx.run_until_parked();
    assert!(h.root(|v, cx| v.self_update_view(cx)).is_none());
}

#[gpui::test]
fn a_build_without_an_update_key_says_so_for_a_moment(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    h.push(self_update(SelfUpdateState::NotConfigured));
    let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
    assert_eq!(
        view.text,
        "Denne versjonen av Hedgerow ser ikke etter oppdateringer."
    );
    h.cx.executor()
        .advance_clock(std::time::Duration::from_secs(20));
    h.cx.run_until_parked();
    assert!(h.root(|v, cx| v.self_update_view(cx)).is_none());
}

#[gpui::test]
fn the_release_notes_open_in_a_sheet_and_the_button_there_updates(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    // No offer, no notes.
    h.root(|v, cx| v.on_show_self_notes(cx));
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
    h.push(offered("1.2.0", "- One\n\n<b>Two</b>"));
    h.root(|v, cx| v.on_show_self_notes(cx));
    h.model.read_with(h.cx, |m, _| {
        assert_eq!(
            m.sheet,
            Some(Sheet::SelfUpdateNotes {
                version: "1.2.0".to_string(),
                notes: "- One\n\n<b>Two</b>".to_string(),
            })
        )
    });
    h.draw();
    h.cx.run_until_parked();
    // Close and Update and restart: the keyboard goes round the two.
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1));
    // The notes themselves are the third stop, so that they can be scrolled with the keys.
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(2));
    h.cx.simulate_keystrokes("tab");
    assert_eq!(focused_overlay_button(&mut h), Some(0));
    h.cx.simulate_keystrokes("shift-tab");
    h.cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused_overlay_button(&mut h), Some(1));
    // The button of the sheet closes it and asks for the update.
    h.root(|v, cx| v.on_self_install(cx));
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
    assert_eq!(h.sent(), [Command::InstallSelfUpdate]);
    h.draw();
}

#[gpui::test]
fn notes_wait_for_the_app_queue_without_closing_or_taking_button_focus(cx: &mut TestAppContext) {
    for locale in [Locale::En, Locale::Nb] {
        let mut h = Harness::new(cx, locale);
        h.push(Event::State(state()));
        h.push(offered("1.2.0", "Release notes"));
        h.push(Event::UpdateQueue(hedgerow_backend::UpdateQueue {
            active: true,
            ..Default::default()
        }));
        h.root(|v, cx| v.on_show_self_notes(cx));
        h.draw();
        h.cx.run_until_parked();

        let view = h.root(|v, cx| v.self_update_view(cx)).unwrap();
        assert!(!view.button.unwrap().enabled);
        assert_eq!(
            view.hint.as_deref(),
            Some(hedgerow_ui_model::t(locale, "queue.wait"))
        );
        assert_eq!(h.root(|v, _| v.overlay.as_ref().unwrap().handles.len()), 2);
        let button = h.cx.debug_bounds("sheet-self-install").unwrap();
        h.cx.simulate_click(button.center(), gpui::Modifiers::default());
        h.cx.simulate_keystrokes("tab");
        assert_eq!(focused_overlay_button(&mut h), Some(1));
        h.cx.simulate_keystrokes("enter");
        h.cx.update(|window, cx| {
            let keystroke = gpui::Keystroke::parse("enter").unwrap();
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
        h.cx.run_until_parked();
        assert!(h.sent().is_empty());
        h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_some()));

        h.push(Event::UpdateQueue(hedgerow_backend::UpdateQueue::default()));
        h.draw();
        h.cx.run_until_parked();
        assert_eq!(h.root(|v, _| v.overlay.as_ref().unwrap().handles.len()), 3);
        let button = h.cx.debug_bounds("sheet-self-install").unwrap();
        h.cx.simulate_click(button.center(), gpui::Modifiers::default());
        h.cx.run_until_parked();
        assert_eq!(h.sent(), [Command::InstallSelfUpdate]);
        h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
    }
}

#[gpui::test]
fn release_notes_with_headings_and_long_items_draw_and_scroll(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    let item = "launcher: a long line that has to wrap more than once in the sheet ".repeat(6);
    let notes = format!("Bug Fixes\n\n- {item}\n  - nested\n- two\n\nFeatures\n\n- three");
    h.push(offered("1.2.0", &notes));
    h.root(|v, cx| v.on_show_self_notes(cx));
    h.draw();
    h.cx.run_until_parked();
    h.draw();
    // The sheet is up and the keyboard still scrolls what is now drawn as rows.
    h.model.read_with(h.cx, |m, _| {
        assert!(matches!(m.sheet, Some(Sheet::SelfUpdateNotes { .. })))
    });
    h.cx.simulate_keystrokes("tab tab");
    h.cx.simulate_keystrokes("down");
    h.draw();
    assert!(h.root(|v, _| v.notes_scroll.offset().y) < gpui::px(0.0));
}

#[gpui::test]
fn escape_closes_the_release_notes(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    h.push(offered("1.2.0", "Noe nytt"));
    h.root(|v, cx| v.on_show_self_notes(cx));
    h.draw();
    h.cx.simulate_keystrokes("escape");
    h.model.read_with(h.cx, |m, _| assert!(m.sheet.is_none()));
}

#[gpui::test]
fn the_settings_page_draws_every_state_of_the_update_in_both_languages(cx: &mut TestAppContext) {
    for locale in [Locale::En, Locale::Nb] {
        let mut h = Harness::new(cx, locale);
        h.push(Event::State(state()));
        h.root(|v, cx| v.go(Page::Settings, cx));
        let states = [
            SelfUpdateState::Idle,
            SelfUpdateState::Checking,
            SelfUpdateState::UpToDate,
            SelfUpdateState::NotConfigured,
            SelfUpdateState::Available {
                version: ver("1.2.0"),
                notes: "A".repeat(3000),
            },
            SelfUpdateState::Downloading {
                received: 1,
                total: None,
            },
            SelfUpdateState::Installing,
            SelfUpdateState::Ready,
            SelfUpdateState::Failed(OpErrorKind::DiskFull),
        ];
        for state in states {
            h.push(self_update(state));
            h.draw();
        }
        // The notes of the last offer are long and must not break the sheet.
        h.root(|v, cx| v.on_show_self_notes(cx));
        h.draw();
    }
}

#[gpui::test]
fn long_release_notes_scroll_with_the_keyboard(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    h.push(Event::State(state()));
    let long: String = (0..60)
        .map(|n| format!("- Change number {n} of this release\n"))
        .collect();
    h.push(offered("1.2.0", &long));
    h.root(|v, cx| v.on_show_self_notes(cx));
    h.draw();
    h.cx.run_until_parked();
    h.draw();
    h.cx.simulate_keystrokes("tab tab");
    assert_eq!(focused_overlay_button(&mut h), Some(2));
    assert_eq!(h.root(|v, _| v.notes_scroll.offset().y), gpui::px(0.0));
    h.cx.simulate_keystrokes("down");
    h.draw();
    let after_down = h.root(|v, _| v.notes_scroll.offset().y);
    assert!(after_down < gpui::px(0.0), "{after_down:?}");
    h.cx.simulate_keystrokes("end");
    let at_end = h.root(|v, _| v.notes_scroll.offset().y);
    assert!(at_end < after_down, "{at_end:?}");
    h.cx.simulate_keystrokes("home");
    assert_eq!(h.root(|v, _| v.notes_scroll.offset().y), gpui::px(0.0));
}

#[gpui::test]
fn detail_menu_skips_the_current_page_and_traps_focus(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    for (app, count, key) in [
        ("nimble-newt", 1, "enter"),
        ("patient-partridge", 5, "space"),
    ] {
        h.root(|v, cx| v.on_open_detail(&id(app), cx));
        h.draw();
        let trigger = h.root(|v, _| v.detail_menu_focus.clone());
        for _ in 0..20 {
            h.cx.simulate_keystrokes("tab");
            h.draw();
            if h.cx.update(|window, _| trigger.is_focused(window)) {
                break;
            }
        }
        assert!(h.cx.update(|window, _| trigger.is_focused(window)));
        // GPUI activates a focused button on key release. simulate_keystrokes sends only key down.
        h.cx.simulate_keystrokes(key);
        h.cx.update(|window, cx| {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
        h.cx.run_until_parked();
        h.draw();
        h.cx.run_until_parked();
        assert_eq!(focused_overlay_button(&mut h), Some(0));
        assert_eq!(
            h.root(|v, _| v.overlay.as_ref().unwrap().handles.len()),
            count
        );
        h.cx.simulate_keystrokes("shift-tab");
        assert_eq!(focused_overlay_button(&mut h), Some(count - 1));
        h.cx.simulate_keystrokes("escape");
        h.root(|v, _| assert!(v.menu.is_none()));
        h.draw();
        h.cx.run_until_parked();
        assert!(h.cx.update(|window, _| trigger.is_focused(window)));
    }
}

#[gpui::test]
fn detail_actions_fit_during_download_at_minimum_width(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.cx.simulate_resize(gpui::size(
        gpui::px(crate::WINDOW_MIN_SIZE.0),
        gpui::px(crate::WINDOW_MIN_SIZE.1),
    ));
    h.push(Event::State(state()));
    let app = id("nimble-newt");
    h.root(|v, cx| v.on_open_detail(&app, cx));
    h.push(Event::Progress {
        id: app,
        ev: OpEvent::Downloading {
            received: 50,
            total: Some(100),
        },
    });
    h.draw();
    let progress = h.cx.debug_bounds("detail-progress").unwrap();
    let actions = h.cx.debug_bounds("detail-actions").unwrap();
    let button = h.cx.debug_bounds("detail-more").unwrap();
    assert!(progress.size.width > gpui::px(0.0));
    assert!(progress.right() <= gpui::px(crate::WINDOW_MIN_SIZE.0));
    assert!(actions.right() <= gpui::px(crate::WINDOW_MIN_SIZE.0));
    assert!(!progress.intersects(&actions));
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    h.root(|v, _| assert_eq!(v.menu.as_ref().unwrap().id, id("nimble-newt")));
}

#[gpui::test]
fn quick_launcher_opens_installed_apps_and_escape_restores_the_page(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    h.push(Event::State(state()));
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.update(cx, |root, cx| {
            root.go_from_status_menu(Page::QuickLaunch, window, cx)
        });
    });
    h.draw();
    h.cx.simulate_keystrokes("down enter");
    let pending = h.sent();
    let [Command::QuickOpen { id: app, request }] = pending.as_slice() else {
        panic!("expected quick command");
    };
    assert_eq!(app, &id("patient-partridge"));
    assert_eq!(h.root(|root, _| root.page.clone()), Page::QuickLaunch);
    h.push(Event::QuickOpenFinished {
        id: app.clone(),
        request: *request,
        result: Ok(()),
    });
    assert_eq!(h.root(|root, _| root.page.clone()), Page::Home);
    h.cx.update(|window, cx| {
        root.update(cx, |root, cx| {
            root.go_from_status_menu(Page::QuickLaunch, window, cx)
        });
    });
    h.draw();
    h.cx.simulate_keystrokes("escape");
    assert!(h.sent().is_empty());
    assert_eq!(h.root(|root, _| root.page.clone()), Page::Home);
}

#[gpui::test]
fn batch_install_waits_for_confirmation_and_rechecks_the_offered_version(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let mut available = state();
    available.apps[0].view.latest = Some(available.apps[0].entry.latest_version.clone());
    h.push(Event::State(available.clone()));
    h.root(|root, cx| root.go(Page::AllApps, cx));
    h.draw();
    let mark = h.cx.debug_bounds("batch-mark-nimble-newt").unwrap();
    h.cx.simulate_click(mark.center(), gpui::Modifiers::default());
    h.draw();
    let review = h.cx.debug_bounds("batch-review").unwrap();
    h.cx.simulate_click(review.center(), gpui::Modifiers::default());
    h.draw();
    assert!(h.sent().is_empty());
    let model = h.model.clone();
    h.cx.update(|_, cx| {
        assert!(
            matches!(&model.read(cx).sheet, Some(Sheet::ConfirmInstalls { size, .. })
            if size == hedgerow_ui_model::t(Locale::En, "detail.unknown"))
        );
    });
    available.apps[0].entry.latest_version = ver("1.1.0");
    h.push(Event::State(available));
    h.draw();
    let confirm = h.cx.debug_bounds("sheet-install-apps").unwrap();
    h.cx.simulate_click(confirm.center(), gpui::Modifiers::default());
    assert!(h.sent().is_empty());
    assert!(h.root(|root, _| root.install_selection.contains(&id("nimble-newt"))));
}

#[gpui::test]
fn quick_selection_does_not_follow_a_shifted_row_and_failed_open_stays_visible(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, Locale::En);
    let mut known = state();
    known.apps = ["app-a", "app-b", "app-c"]
        .into_iter()
        .map(|id| card(id, id, Some("1.0.0"), "1.0.0"))
        .collect();
    h.push(Event::State(known.clone()));
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.update(cx, |root, cx| {
            root.go_from_status_menu(Page::QuickLaunch, window, cx)
        })
    });
    h.draw();
    h.cx.simulate_keystrokes("down");
    let selected = h
        .root(|root, _| root.quick_selected.clone())
        .expect("selected app");
    known.apps.retain(|app| app.entry.id != selected);
    h.push(Event::State(known));
    h.draw();
    h.cx.simulate_keystrokes("enter");
    assert!(h.sent().is_empty());
    h.cx.simulate_keystrokes("down enter");
    let commands = h.sent();
    let [Command::QuickOpen { id, request }] = commands.as_slice() else {
        panic!("expected quick launch");
    };
    assert_ne!(id, &selected);
    h.push(Event::QuickOpenFinished {
        id: id.clone(),
        request: *request,
        result: Err(OpError::new(OpErrorKind::Other, "fixture failure")),
    });
    assert_eq!(h.root(|root, _| root.page.clone()), Page::QuickLaunch);
    assert!(h.root(|root, cx| !root.model.read(cx).toasts.is_empty()));
    h.cx.simulate_keystrokes("escape");
    h.push(Event::QuickOpenFinished {
        id: id.clone(),
        request: *request,
        result: Ok(()),
    });
    assert_eq!(h.root(|root, _| root.page.clone()), Page::Home);
}

#[cfg(not(any(windows, target_os = "macos")))]
#[gpui::test]
fn a_hidden_quick_launcher_stays_visible_until_a_confirmed_open(cx: &mut TestAppContext) {
    use crate::background;
    let mut h = Harness::new(cx, Locale::Nb);
    let profile = tempfile::tempdir().unwrap();
    h.push(Event::State(state()));
    h.cx.update(|window, cx| {
        let window_id = window.window_handle().downcast::<RootView>().unwrap();
        background::fake_status_menu(window_id, profile.path().to_owned(), true, cx);
        assert!(!background::should_close(window, cx));
    });
    h.cx.run_until_parked();
    h.cx.update(|_, cx| {
        assert!(background::is_hidden(cx));
        cx.defer(background::show_quick_for_test);
    });
    h.cx.run_until_parked();
    h.draw();
    for succeeds in [false, true] {
        h.cx.simulate_keystrokes("enter");
        h.cx.update(|_, cx| assert!(!background::is_hidden(cx)));
        let commands = h.sent();
        let [Command::QuickOpen { id, request }] = commands.as_slice() else {
            panic!("expected quick launch");
        };
        let result = if succeeds {
            Ok(())
        } else {
            Err(OpError::new(OpErrorKind::Other, "fixture failure"))
        };
        h.push(Event::QuickOpenFinished {
            id: id.clone(),
            request: *request,
            result,
        });
        h.cx.update(|_, cx| assert_eq!(background::is_hidden(cx), succeeds));
        h.draw();
    }
}

#[gpui::test]
fn caret_only_navigation_keeps_the_quick_launch_selection(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::En);
    let mut known = state();
    known.apps = ["app-a", "app-b"]
        .into_iter()
        .map(|id| card(id, id, Some("1.0.0"), "1.0.0"))
        .collect();
    h.push(Event::State(known));
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        root.update(cx, |root, cx| {
            root.go_from_status_menu(Page::QuickLaunch, window, cx)
        })
    });
    h.draw();
    let initial = h.root(|root, _| root.quick_selected.clone());
    h.cx.simulate_keystrokes("down");
    let selected = h.root(|root, _| root.quick_selected.clone());
    assert_ne!(initial, selected);
    h.cx.simulate_keystrokes("left enter");
    let commands = h.sent();
    assert!(
        matches!(commands.as_slice(), [Command::QuickOpen { id, .. }] if Some(id) == selected.as_ref())
    );
}

#[gpui::test]
fn repair_notice_is_rediscovered_without_sending_a_path_to_finder(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, Locale::Nb);
    let mut installed = state();
    installed.target = Some(Target::MacUniversal);
    let app = id("patient-partridge");
    installed.news.truncate(1);
    installed.news[0].app_id = Some(app.clone());
    h.push(Event::State(installed));
    h.draw();
    let cta = h.cx.debug_bounds("news-cta").unwrap();
    h.cx.simulate_click(cta.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::ObserveRepairNotice(app.clone())]);
    let copy = PathBuf::from("/Applications/.hedgerow-repair-fixture");
    h.push(Event::RepairNotice {
        id: app.clone(),
        result: Ok(Some(hedgerow_backend::RepairNotice {
            disposition: hedgerow_backend::RepairDisposition::OriginalRetained,
            location: Some(copy.clone()),
        })),
    });
    h.draw();
    assert_eq!(
        h.model
            .read_with(h.cx, |model, _| model.repair_notices[&app].location.clone()),
        Some(copy)
    );
    assert!(h.cx.debug_bounds("repair-move-folder").is_some());
    let button = h.cx.debug_bounds("repair-reveal").unwrap();
    h.cx.simulate_click(button.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::RevealRepairNotice(app.clone())]);

    h.push(Event::AppActionRejected {
        id: app.clone(),
        err: OpError::new(OpErrorKind::Busy, "busy fixture"),
    });
    h.draw();
    assert!(h.cx.debug_bounds("repair-move-folder").is_some());
    assert!(h.cx.debug_bounds("repair-reveal").is_some());

    h.push(Event::RepairNotice {
        id: app.clone(),
        result: Ok(Some(hedgerow_backend::RepairNotice {
            disposition: hedgerow_backend::RepairDisposition::Uncertain,
            location: Some(PathBuf::from("/Applications/.hedgerow-repair-fixture")),
        })),
    });
    h.draw();
    assert!(h.cx.debug_bounds("repair-move-folder").is_none());
    assert!(h.cx.debug_bounds("repair-reveal").is_some());

    h.push(Event::RepairNoticeCleared(app.clone()));
    h.push(Event::RepairNotice {
        id: app.clone(),
        result: Err(OpError::new(OpErrorKind::Other, "unreadable fixture")),
    });
    h.draw();
    assert!(h.cx.debug_bounds("repair-reveal").is_none());
    h.model.read_with(h.cx, |model, _| {
        assert!(!model.repair_notices.contains_key(&app));
        assert!(model.repair_notice_errors.contains(&app));
    });
    let check = h.cx.debug_bounds("repair-check").unwrap();
    h.cx.simulate_click(check.center(), gpui::Modifiers::default());
    h.cx.run_until_parked();
    assert_eq!(h.sent(), [Command::CheckRepairNotice(app)]);
}

//! Tests of the views with gpui's test platform: a fake backend that collects the commands, and
//! events pushed into the model as the real backend would send them.

use std::path::PathBuf;

use async_channel::{Receiver, Sender};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use hedgerow_backend::{
    AppCard, CatalogInfo, CatalogSource, Command, Event, LauncherState, OpError, OpErrorKind,
    OpEvent,
};
use hedgerow_catalog::{AppEntry, AppId, Freshness, NewsItem};
use hedgerow_core::{app_view, InstallKind, Installation, Managed, Offer, Target};
use hedgerow_ui_model::{BannerKind, Locale};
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
        let model = cx.new(|_| LauncherModel::new(locale));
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
            Command::Install(id("patient-partridge")),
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
    assert_eq!(retry, Some(Command::Install(id("patient-partridge"))));
    h.root(|v, cx| v.on_retry_after_close(retry.clone(), cx));
    assert_eq!(h.sent(), [Command::Install(id("patient-partridge"))]);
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
        v.menu = Some(super::root::OpenMenu {
            id: id("patient-partridge"),
            at: gpui::point(gpui::px(300.0), gpui::px(300.0)),
        });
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
        v.menu = Some(super::root::OpenMenu {
            id: id("patient-partridge"),
            at: gpui::point(gpui::px(500.0), gpui::px(400.0)),
        });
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
    h.root(|v, _| v.query.clear());
    let key = |text: &'static str| gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse(text).unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    h.root(|v, cx| {
        let mut ev = key("n");
        ev.keystroke.key_char = Some("n".into());
        v.on_search_key(&ev, cx);
        let mut ev = key("o");
        ev.keystroke.key_char = Some("o".into());
        v.on_search_key(&ev, cx);
    });
    assert_eq!(h.root(|v, _| v.query.clone()), "no");
    h.draw();
    h.root(|v, cx| v.on_search_key(&key("backspace"), cx));
    assert_eq!(h.root(|v, _| v.query.clone()), "n");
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
        v.menu = Some(super::root::OpenMenu {
            id: id("patient-partridge"),
            at: gpui::point(gpui::px(500.0), gpui::px(400.0)),
        });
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
    h.root(|v, _| v.set_restart(restart));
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
    h.root(|v, _| v.set_restart(|| Err(OpError::new(OpErrorKind::NotWritable, "still"))));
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
        v.menu = Some(super::root::OpenMenu {
            id: id("patient-partridge"),
            at: gpui::point(gpui::px(500.0), gpui::px(400.0)),
        });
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
        v.set_restart(|| {
            Err(OpError::new(
                OpErrorKind::Busy,
                "another Hedgerow is running",
            ))
        })
    });
    h.root(|v, cx| v.on_retry(cx));
    let banner = h.root(|v, cx| v.banner(cx)).unwrap();
    assert!(banner.text.contains("already open"), "{}", banner.text);
}

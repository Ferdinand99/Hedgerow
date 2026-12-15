//! Hedgerow: the official desktop launcher for the Hedgerow apps.
// Release builds on Windows are GUI programs: no console window next to the launcher.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// The fake backend must never be in a program that is shipped.
#[cfg(all(feature = "demo", not(debug_assertions)))]
compile_error!("the demo feature must never be in a release build");

mod actions;
mod assets;
mod background;
#[cfg(feature = "demo")]
mod demo;
mod favorites;
mod history;
mod local_storage;
mod model;
mod motion;
#[cfg(any(windows, target_os = "macos", test))]
mod notifications;
#[cfg(not(any(windows, target_os = "macos", test)))]
#[path = "notifications/unsupported.rs"]
mod notifications;
mod preferences;
#[cfg(feature = "smoke")]
mod smoke;
mod theme;
mod ui;

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    point, prelude::*, px, size, App, AsyncApp, Bounds, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions,
};
use hedgerow_backend::{
    acquire_instance_lock, acquire_instance_lock_waiting, cleanup_old, default_data_dir,
    spawn_backend, AppDeps, BackendHandle, Command, InstanceLock, OpError, OpErrorKind,
    RELAUNCHED_ARG,
};
use hedgerow_ui_model::{match_locale, t, Locale};

use crate::model::LauncherModel;
use crate::ui::root::RootView;

/// The window's size at the start, and the smallest size the user can make it.
const WINDOW_SIZE: (f32, f32) = (1180.0, 780.0);
const WINDOW_MIN_SIZE: (f32, f32) = (760.0, 520.0);
/// How long a program that an update has started waits for the old one to let go of the lock of the
/// instance (the old one is still closing its window).
const RELAUNCH_LOCK_WAIT: Duration = Duration::from_secs(15);
/// The size that the pictures of the demo are taken in (the size of the design sketches).
#[cfg(feature = "demo")]
const DEMO_SIZE: (f32, f32) = (1280.0, 800.0);

fn main() {
    let locale = system_locale();
    // The lock comes before anything else: a second launcher must not touch the data folder.
    let background_dir = production_data_dir();
    if is_login_start()
        && !is_relaunched()
        && background_dir
            .as_deref()
            .is_some_and(|dir| !preferences::permits_login(dir))
    {
        return;
    }
    let backend = start_backend();
    let (backend, startup_error) = match backend {
        Started::Running(handle) => (handle, None),
        Started::AlreadyRunning => {
            if !is_relaunched() {
                if let Some(directory) = &background_dir {
                    if let Err(error) = background::request_reopen(directory) {
                        eprintln!("hedgerow: another Hedgerow is running, but its window could not be opened: {error}");
                        report_reopen_failure(locale);
                    }
                }
            }
            return;
        }
        Started::Failed(err) => {
            eprintln!("hedgerow: {err}");
            // The window opens anyway and says what is wrong, with a button that starts the
            // backend again; nothing is installed meanwhile. These ends of the channels are
            // closed, so the window hears nothing and sends nothing until the restart.
            let (commands, _closed) = async_channel::unbounded::<Command>();
            let (_events_tx, events) = async_channel::unbounded();
            (BackendHandle { commands, events }, Some(err))
        }
    };
    let app = gpui_platform::application().with_assets(assets::Assets);
    #[cfg(target_os = "macos")]
    if !background::macos_termination::install(
        objc2::MainThreadMarker::new().expect("launcher starts on the main thread"),
    ) {
        eprintln!("hedgerow: could not install the system quit guard");
    }
    app.on_reopen(background::reopen);
    app.run(move |cx: &mut App| {
        let mut locale = locale;
        if background_dir.is_some() {
            cx.set_app_identity("net.opland.hedgerow.desktop", "Hedgerow");
        }
        let retry_profile = if startup_error.is_some() {
            background_dir
        } else {
            if let Some(directory) = background_dir {
                locale = setup_production_services(directory, locale, cx);
                if let Some(preferences) = preferences::current(cx) {
                    let _ = backend
                        .commands
                        .try_send(Command::SetCatalogInterval(preferences.interval));
                }
            }
            None
        };
        start(locale, backend, startup_error, retry_profile, cx);
    });
}

fn report_reopen_failure(locale: Locale) {
    gpui_platform::application().run(move |cx| {
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(460.0), px(200.0)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some(t(locale, "app.name").into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|_| gpui::EmptyView),
        );
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
        cx.spawn(async move |cx| {
            if let Ok(handle) = opening.await {
                let prompt = cx.update(|cx| {
                    handle.update(cx, |_, window, cx| {
                        window.prompt(
                            gpui::PromptLevel::Warning,
                            t(locale, "background.reopen_failed"),
                            None,
                            &[gpui::PromptButton::ok(t(locale, "common.close"))],
                            cx,
                        )
                    })
                });
                if let Ok(prompt) = prompt {
                    let _ = prompt.await;
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn setup_production_services(directory: PathBuf, system_locale: Locale, cx: &mut App) -> Locale {
    let preferences = preferences::setup(&directory, system_locale, cx);
    let locale = preferences.locale(system_locale);
    favorites::setup(&directory, cx);
    history::setup(&directory, cx);
    notifications::setup(&directory, preferences.notifications, cx);
    background::setup(directory, locale, cx);
    locale
}

/// Norwegian when the system language is Norwegian, else English.
fn system_locale() -> Locale {
    // The demo can be shown in either language (for the screenshots).
    #[cfg(feature = "demo")]
    if let Ok(tag) = std::env::var("HEDGEROW_DEMO_LANG") {
        return match_locale(&tag);
    }
    sys_locale::get_locale()
        .map(|tag| match_locale(&tag))
        .unwrap_or(Locale::En)
}

fn production_data_dir() -> Option<std::path::PathBuf> {
    #[cfg(feature = "demo")]
    if demo::requested().is_some() {
        return None;
    }
    #[cfg(feature = "smoke")]
    if smoke::requested().is_some() {
        return None;
    }
    default_data_dir()
}

enum Started {
    Running(BackendHandle),
    /// The lock of another launcher is held.
    AlreadyRunning,
    Failed(OpError),
}

/// Takes the lock of the instance, then starts the backend. In demo mode the backend is a fake
/// one and there is no lock.
fn start_backend() -> Started {
    #[cfg(feature = "demo")]
    if let Some(request) = demo::requested() {
        if request.scenario == "startfail" {
            return Started::Failed(demo::start_failure());
        }
        return Started::Running(demo::start(&request.scenario));
    }
    // The smoke test photographs the window as it is at the start, with no network and no files
    // of the user: a backend that says nothing.
    #[cfg(feature = "smoke")]
    if smoke::requested().is_some() {
        let (commands, _commands_end) = async_channel::unbounded();
        let (_events_end, events) = async_channel::unbounded();
        return Started::Running(BackendHandle { commands, events });
    }
    let Some(data_dir) = default_data_dir() else {
        return Started::Failed(OpError::new(
            OpErrorKind::NotAvailable,
            "this system has no folder for the files of the launcher",
        ));
    };
    let lock = match take_lock(&data_dir) {
        Ok(lock) => lock,
        Err(e) if e.kind == OpErrorKind::Busy => return Started::AlreadyRunning,
        Err(e) => return Started::Failed(e),
    };
    // The program that an update replaced is deleted now that it has closed (Windows keeps the old
    // file as `hedgerow.exe.old`; elsewhere this does nothing). Off the thread of the window: it
    // may have to try more than once while the old program is still going away.
    if let Ok(exe) = std::env::current_exe() {
        std::thread::spawn(move || cleanup_old(&exe));
    }
    // If the dependencies can not be made, the lock they were given is dropped with them and
    // another launcher may start. That is harmless: it would find the same fault.
    match AppDeps::production(data_dir, lock) {
        Ok(deps) => Started::Running(spawn_backend(deps)),
        Err(e) => Started::Failed(e),
    }
}

/// Takes the lock of the instance. A program that an update has just started (`--relaunched`)
/// waits for a while, because the old one is still closing; any other start gives up at once.
fn take_lock(data_dir: &std::path::Path) -> Result<InstanceLock, OpError> {
    if is_relaunched() {
        acquire_instance_lock_waiting(data_dir, RELAUNCH_LOCK_WAIT)
    } else {
        acquire_instance_lock(data_dir)
    }
}

fn is_login_start() -> bool {
    std::env::args().any(|arg| arg == preferences::LOGIN_ARG)
}

fn is_relaunched() -> bool {
    std::env::args().any(|arg| arg == RELAUNCHED_ARG)
}

/// Starts the backend again, for the "Try again" of a window that opened without one.
fn restart_backend() -> Result<BackendHandle, OpError> {
    match start_backend() {
        Started::Running(handle) => Ok(handle),
        Started::AlreadyRunning => Err(OpError::new(
            OpErrorKind::Busy,
            "another Hedgerow is already running",
        )),
        Started::Failed(err) => Err(err),
    }
}

fn window_options(locale: Locale, cx: &mut App) -> WindowOptions {
    #[allow(unused_mut)]
    let mut dimensions = WINDOW_SIZE;
    #[cfg(feature = "demo")]
    if demo::requested().is_some() {
        dimensions = DEMO_SIZE;
    }
    let bounds = Bounds::centered(None, size(px(dimensions.0), px(dimensions.1)), cx);
    // macOS: the content reaches up under a transparent title bar and the traffic lights sit
    // inside it. Windows keeps its normal title bar.
    let on_mac = cfg!(target_os = "macos");
    let traffic_lights = if on_mac {
        Some(point(px(16.0), px(18.0)))
    } else {
        None
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(WINDOW_MIN_SIZE.0), px(WINDOW_MIN_SIZE.1))),
        titlebar: Some(TitlebarOptions {
            title: Some(t(locale, "app.name").into()),
            appears_transparent: on_mac,
            traffic_light_position: traffic_lights,
        }),
        ..Default::default()
    }
}

fn start(
    locale: Locale,
    backend: BackendHandle,
    startup_error: Option<OpError>,
    retry_profile: Option<PathBuf>,
    cx: &mut App,
) {
    assets::load_fonts(cx);
    actions::bind_keys(cx);
    // gpui does not ask the system for less movement; the launcher does.
    cx.set_reduce_motion(motion::os_reduces_motion());

    // The program ends with its last window (macOS would otherwise keep running).
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    background::bind_quit(cx);
    cx.on_action(|_: &actions::Hide, cx| cx.hide());
    cx.on_action(|_: &actions::HideOthers, cx| cx.hide_other_apps());
    // The menu bar of a Mac has the check for updates; Windows has the settings page only.
    #[cfg(target_os = "macos")]
    cx.set_menus(actions::app_menus(locale, true));

    let BackendHandle { commands, events } = backend;
    let mut options = window_options(locale, cx);
    let start_hidden = is_login_start()
        && !is_relaunched()
        && preferences::current(cx)
            .is_some_and(|preferences| preferences.login && preferences.start_minimized)
        && background::status_menu_ready(cx);
    options.focus = !start_hidden;
    options.show = !start_hidden;
    let opening = cx.open_window(options, move |window, cx| {
        window.on_window_should_close(cx, background::should_close);
        let model = cx.new(|_| {
            let model = LauncherModel::new(locale);
            #[cfg(feature = "demo")]
            let model = if demo::requested().is_some() {
                model.with_clock(demo::clock)
            } else {
                model
            };
            let mut model = model;
            model.startup_error = startup_error;
            model
        });
        LauncherModel::pump(&model, events, cx);
        cx.new(|cx| {
            let mut root = RootView::new(locale, model, commands, window, cx);
            let profile = retry_profile.zip(window.window_handle().downcast::<RootView>());
            root.set_restart(restart_backend, profile);
            root
        })
    });
    if !start_hidden {
        cx.activate(true);
    }

    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => after_open(cx, handle, start_hidden).await,
        Err(error) => {
            eprintln!("hedgerow: cannot open the window: {error:#}");
            std::process::exit(1);
        }
    })
    .detach();
}

/// What is done once the window is there: in demo mode, going to the page asked for; with the
/// `smoke` feature and HEDGEROW_SMOKE_SCREENSHOT set: drawing the window into the file and
/// exiting.
async fn after_open(cx: &mut AsyncApp, handle: WindowHandle<RootView>, hidden: bool) {
    cx.update(|cx| background::attach(handle, hidden, cx));
    #[cfg(feature = "demo")]
    if let Some(request) = demo::requested() {
        ui::demo_setup(
            cx,
            &handle,
            &request.scenario,
            request.page.as_deref(),
            request.list_view,
        );
    }
    #[cfg(feature = "smoke")]
    if let Some(file) = smoke::requested() {
        smoke::run(cx, handle, file).await;
    }
    #[cfg(not(feature = "smoke"))]
    let _ = (cx, handle);
}

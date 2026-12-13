//! Hedgerow: the official desktop launcher for the Hedgerow apps.
// Release builds on Windows are GUI programs: no console window next to the launcher.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
#[cfg(feature = "smoke")]
mod smoke;
mod theme;
mod ui;

use gpui::{
    point, prelude::*, px, size, App, AsyncApp, Bounds, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions,
};
use hedgerow_ui_model::{match_locale, t, Locale};

use crate::ui::root::RootView;

/// The window's size at the start, and the smallest size the user can make it.
const WINDOW_SIZE: (f32, f32) = (1000.0, 700.0);
const WINDOW_MIN_SIZE: (f32, f32) = (720.0, 480.0);

fn main() {
    let locale = system_locale();
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| start(locale, cx));
}

/// Norwegian when the system language is Norwegian, else English.
fn system_locale() -> Locale {
    sys_locale::get_locale()
        .map(|tag| match_locale(&tag))
        .unwrap_or(Locale::En)
}

fn window_options(locale: Locale, cx: &mut App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)), cx);
    // macOS: the content reaches up under a transparent title bar and the traffic lights sit
    // inside it. Windows keeps its normal title bar.
    let on_mac = cfg!(target_os = "macos");
    let traffic_lights = if on_mac {
        Some(point(px(16.0), px(16.0)))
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

fn start(locale: Locale, cx: &mut App) {
    assets::load_fonts(cx);

    // The program ends with its last window (macOS would otherwise keep running).
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    let options = window_options(locale, cx);
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| RootView::new(locale, window, cx))
    });
    cx.activate(true);

    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => after_open(cx, handle).await,
        Err(error) => {
            eprintln!("hedgerow: cannot open the window: {error:#}");
            std::process::exit(1);
        }
    })
    .detach();
}

/// With the `smoke` feature and HEDGEROW_SMOKE_SCREENSHOT set: draws the window into the file and
/// exits. Without the feature, nothing.
#[cfg(feature = "smoke")]
async fn after_open(cx: &mut AsyncApp, handle: WindowHandle<RootView>) {
    if let Some(file) = smoke::requested() {
        smoke::run(cx, handle, file).await;
    }
}

#[cfg(not(feature = "smoke"))]
async fn after_open(_cx: &mut AsyncApp, _handle: WindowHandle<RootView>) {}

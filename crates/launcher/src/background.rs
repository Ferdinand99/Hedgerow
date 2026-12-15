//! Keeps the existing window and its backend alive while the user has opted in.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    px, size, App, AppContext as _, Bounds, Global, Task, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions,
};
use hedgerow_backend::AppId;
use hedgerow_ui_model::{t, Locale, UpdatesStatus};

use crate::ui::root::{Page, RootView};

mod reopen;
pub use reopen::request_reopen;

#[cfg(target_os = "macos")]
pub(crate) mod macos_termination;

#[cfg(any(windows, target_os = "macos"))]
mod native;

#[cfg(not(any(windows, target_os = "macos")))]
mod native {
    use super::*;
    pub(super) struct Tray(pub(super) bool);
    impl Tray {
        pub(super) fn new(_: Locale) -> io::Result<Self> {
            Err(io::Error::new(
                ErrorKind::Unsupported,
                "no desktop status menu",
            ))
        }
        pub(super) fn action(&self) -> Option<MenuAction> {
            None
        }
        pub(super) fn update(&mut self, _: usize, _: bool, _: bool, _: &[crate::favorites::Link]) {}
        pub(super) fn set_locale(&mut self, _: Locale) {}
        pub(super) fn reachable(&self) -> bool {
            self.0
        }
    }
    pub(super) fn set_visible(_: &Window, _: bool) -> bool {
        cfg!(test)
    }
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Clone)]
enum MenuAction {
    Open,
    Updates,
    Check,
    Settings,
    Quit,
    Favorite(AppId),
}

const POLL: Duration = Duration::from_millis(250);
const PROBE_INTERVAL: Duration = Duration::from_secs(10);
const PREFERENCE: &str = "background-mode";

struct ShowRetry {
    page: Option<Page>,
}

struct Background {
    directory: PathBuf,
    preferred: bool,
    hidden: bool,
    tray: Option<native::Tray>,
    window: Option<WindowHandle<RootView>>,
    probe_at: Instant,
    locale: Locale,
    reopen: reopen::Listener,
    show_retry: Option<ShowRetry>,
    warning_open: bool,
}

impl Global for Background {}

fn marker(path: &Path) -> io::Result<bool> {
    let valid = fs::symlink_metadata(path).and_then(|meta| {
        if is_marker_directory(&meta) && fs::read_dir(path)?.next().transpose()?.is_none() {
            Ok(true)
        } else {
            Err(io::Error::new(
                ErrorKind::InvalidData,
                "expected an empty directory marker",
            ))
        }
    });
    match valid {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        result => result,
    }
}

fn is_marker_directory(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_dir() && !meta.file_type().is_symlink()
}

fn write_marker(path: &Path, enabled: bool) -> io::Result<()> {
    if marker(path)? == enabled {
        return Ok(());
    }
    if enabled {
        match fs::create_dir(path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && marker(path)? => Ok(()),
            result => result,
        }
    } else {
        fs::remove_dir(path)
    }
}

fn can_hide(preferred: bool, reachable: bool) -> bool {
    preferred && reachable
}

pub fn setup(directory: PathBuf, locale: Locale, cx: &mut App) {
    if !cfg!(any(windows, target_os = "macos", test)) || cx.try_global::<Background>().is_some() {
        return;
    }
    let preferred = marker(&directory.join(PREFERENCE)).unwrap_or(false);
    let tray = preferred
        .then(|| native::Tray::new(locale))
        .and_then(Result::ok);
    cx.set_global(Background {
        directory,
        preferred,
        tray,
        locale,
        hidden: false,
        window: None,
        probe_at: Instant::now(),
        reopen: reopen::Listener::default(),
        show_retry: None,
        warning_open: false,
    });
}

pub fn attach(handle: WindowHandle<RootView>, hidden: bool, cx: &mut App) {
    let Some(background) = cx.try_global::<Background>() else {
        return;
    };
    if background.window.is_some() {
        return;
    }
    let startup_problem = background.preferred && background.tray.is_none();
    let background = cx.global_mut::<Background>();
    background.window = Some(handle);
    background.hidden = hidden;
    background.reopen.ensure(&background.directory);
    if startup_problem {
        show_status_error(cx);
    }
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(POLL).await;
        if !cx.update(tick) {
            break;
        }
    })
    .detach();
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn fake_status_menu(
    window: WindowHandle<RootView>,
    directory: PathBuf,
    reachable: bool,
    cx: &mut App,
) {
    let mut reopen = reopen::Listener::default();
    reopen.ensure(&directory);
    assert!(reopen.server.is_some());
    cx.set_global(Background {
        directory,
        preferred: true,
        hidden: false,
        tray: Some(native::Tray(reachable)),
        window: Some(window),
        probe_at: Instant::now(),
        locale: Locale::En,
        reopen,
        show_retry: None,
        warning_open: false,
    });
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn is_hidden(cx: &App) -> bool {
    cx.global::<Background>().hidden
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn observe_background_after_probe(cx: &mut App) {
    let now = cx.global::<Background>().probe_at.max(Instant::now());
    assert!(tick_at(now, cx));
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn lose_status_icon(cx: &mut App) {
    cx.global_mut::<Background>().tray.as_mut().unwrap().0 = false;
}

pub fn status_menu_ready(cx: &App) -> bool {
    cx.try_global::<Background>().is_some_and(|background| {
        can_hide(
            background.preferred,
            background
                .tray
                .as_ref()
                .is_some_and(native::Tray::reachable),
        )
    })
}

pub fn set_locale(locale: Locale, cx: &mut App) {
    if cx.try_global::<Background>().is_some() {
        let background = cx.global_mut::<Background>();
        background.locale = locale;
        if let Some(tray) = &mut background.tray {
            tray.set_locale(locale);
        }
    }
}

pub fn status(cx: &App) -> Option<(bool, bool)> {
    let background = cx.try_global::<Background>()?;
    Some((background.preferred, background.tray.is_some()))
}

pub fn set_preferred(enabled: bool, cx: &mut App) -> io::Result<()> {
    let Some(background) = cx.try_global::<Background>() else {
        return Err(io::Error::new(
            ErrorKind::Unsupported,
            "background mode unavailable",
        ));
    };
    let path = background.directory.join(PREFERENCE);
    if enabled {
        if background.preferred && background.tray.is_some() {
            return Ok(());
        }
        // Register the icon first. If registration or writing fails, never hide the window.
        let tray = native::Tray::new(background.locale)?;
        write_marker(&path, true)?;
        let background = cx.global_mut::<Background>();
        background.tray = Some(tray);
        background.preferred = true;
    } else {
        write_marker(&path, false)?;
        let background = cx.global_mut::<Background>();
        background.tray = None;
        background.preferred = false;
    }
    Ok(())
}

/// A reachable status menu can hide a busy window. Closing it would end the process.
pub fn should_close(window: &mut Window, cx: &mut App) -> bool {
    let Some(root) = window.root::<RootView>().flatten() else {
        return true;
    };
    let Some(handle) = window.window_handle().downcast::<RootView>() else {
        return false;
    };
    if !status_menu_ready(cx) {
        if root.read(cx).can_quit(cx) {
            return true;
        }
        let opted_in = cx
            .try_global::<Background>()
            .is_some_and(|background| background.preferred);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |root, _, cx| root.quit_blocked(opted_in, cx));
        });
        return false;
    }
    cx.defer(move |cx| {
        let _ = handle.update(cx, |root, window, cx| {
            if status_menu_ready(cx) && set_window_visible(window, false, cx) {
                let background = cx.global_mut::<Background>();
                background.hidden = true;
                background.probe_at = Instant::now() + PROBE_INTERVAL;
            } else {
                window.activate_window();
                if root.can_quit(cx) {
                    root.background_notice("background.hide_failed", cx);
                } else {
                    root.quit_blocked(true, cx);
                }
            }
        });
    });
    false
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
#[derive(Default)]
struct TestFaults {
    visibility_failures: usize,
    ack_failures: usize,
    shows: usize,
    activations: usize,
    acknowledgements: usize,
    menu_action: Option<MenuAction>,
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
impl Global for TestFaults {}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn fail_next_visibility_change(cx: &mut App) {
    fail_visibility_changes(1, cx);
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn fail_visibility_changes(count: usize, cx: &mut App) {
    cx.default_global::<TestFaults>().visibility_failures = count;
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn fail_acknowledgements(count: usize, cx: &mut App) {
    cx.default_global::<TestFaults>().ack_failures = count;
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn reopen_counts(cx: &App) -> (usize, usize, usize) {
    let calls = cx.global::<TestFaults>();
    (calls.shows, calls.activations, calls.acknowledgements)
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn queue_test_open(page: Option<Page>, cx: &mut App) {
    cx.default_global::<TestFaults>().menu_action = Some(match page {
        None => MenuAction::Open,
        Some(Page::Settings) => MenuAction::Settings,
        Some(Page::Updates) => MenuAction::Updates,
        _ => panic!("the status menu cannot open this page"),
    });
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn show_quick_for_test(cx: &mut App) {
    show_page(Some(Page::QuickLaunch), cx);
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn queue_test_quit(cx: &mut App) {
    cx.default_global::<TestFaults>().menu_action = Some(MenuAction::Quit);
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub fn publish_test_request(directory: &Path) -> reopen::Client {
    reopen::test_client(directory)
}

fn acknowledge_reopens(cx: &mut App) {
    let Some(mut server) = cx.global_mut::<Background>().reopen.server.take() else {
        return;
    };
    server.acknowledge(|| {
        #[cfg(all(test, not(any(windows, target_os = "macos"))))]
        {
            let calls = cx.default_global::<TestFaults>();
            calls.acknowledgements += 1;
            if calls.ack_failures > 0 {
                calls.ack_failures -= 1;
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "test acknowledgement failure",
                ));
            }
        }
        Ok(())
    });
    cx.global_mut::<Background>().reopen.server = Some(server);
}

fn set_window_visible(window: &Window, visible: bool, _cx: &mut App) -> bool {
    #[cfg(all(test, not(any(windows, target_os = "macos"))))]
    {
        let calls = _cx.default_global::<TestFaults>();
        calls.shows += usize::from(visible);
        if calls.visibility_failures > 0 {
            calls.visibility_failures -= 1;
            return false;
        }
    }
    native::set_visible(window, visible)
}

pub fn reopen(cx: &mut App) {
    show_page(None, cx);
}

pub fn open_updates(cx: &mut App) {
    show_page(Some(Page::Updates), cx);
}

fn show_page(page: Option<Page>, cx: &mut App) {
    if let Some(handle) = cx
        .try_global::<Background>()
        .and_then(|background| background.window)
    {
        let visible = show(handle, page.clone(), cx);
        cx.global_mut::<Background>().show_retry = (!visible).then_some(ShowRetry { page });
    }
}

fn retry_show(handle: WindowHandle<RootView>, cx: &mut App) {
    let Some(retry) = cx.global_mut::<Background>().show_retry.take() else {
        return;
    };
    if show(handle, retry.page, cx) {
        return;
    }
    let background = cx.global_mut::<Background>();
    if background.warning_open {
        return;
    }
    background.warning_open = true;
    let locale = background.locale;
    let warning = reopen_warning(locale, "background.show_failed", cx);
    cx.spawn(async move |cx| {
        warning.await;
        cx.update(|cx| cx.global_mut::<Background>().warning_open = false);
    })
    .detach();
}

pub fn reopen_warning(locale: Locale, message: &'static str, cx: &mut App) -> Task<()> {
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
    cx.activate(true);
    cx.spawn(async move |cx| {
        let handle = match opening.await {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("hedgerow: could not show the reopen warning: {error}");
                return;
            }
        };
        let prompt = cx.update(|cx| {
            handle.update(cx, |_, window, cx| {
                window.prompt(
                    gpui::PromptLevel::Warning,
                    t(locale, message),
                    None,
                    &[gpui::PromptButton::ok(t(locale, "common.close"))],
                    cx,
                )
            })
        });
        if let Ok(prompt) = prompt {
            let _ = prompt.await;
        }
        let _ = cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()));
    })
}

pub fn bind_quit(cx: &mut App) {
    cx.on_action(|_: &crate::actions::Quit, cx| {
        // A focused window is temporarily out of App's window list during action dispatch.
        cx.defer(|cx| {
            let launcher = cx
                .windows()
                .into_iter()
                .find_map(|window| window.downcast::<RootView>());
            if let Some(handle) = launcher {
                let _ = handle.update(cx, |root, _, cx| root.request_quit(cx));
            } else {
                cx.quit();
            }
        });
    });
}

pub(crate) fn hide_after_quick_launch(window: &Window, cx: &mut App) -> bool {
    if !status_menu_ready(cx) || !set_window_visible(window, false, cx) {
        return false;
    }
    let background = cx.global_mut::<Background>();
    background.hidden = true;
    background.probe_at = Instant::now() + PROBE_INTERVAL;
    true
}

fn show(handle: WindowHandle<RootView>, page: Option<Page>, cx: &mut App) -> bool {
    let was_hidden = cx.global::<Background>().hidden;
    let visible = handle
        .update(cx, |root, window, cx| {
            let visible = set_window_visible(window, true, cx);
            if visible {
                if let Some(page) = page {
                    let remember_hidden =
                        page == Page::QuickLaunch && root.page != Page::QuickLaunch && was_hidden;
                    root.go_from_status_menu(page, window, cx);
                    if remember_hidden && root.page == Page::QuickLaunch {
                        root.quick_return_hidden = true;
                    }
                }
                #[cfg(all(test, not(any(windows, target_os = "macos"))))]
                {
                    cx.default_global::<TestFaults>().activations += 1;
                }
                window.activate_window();
            }
            visible
        })
        .unwrap_or(false);
    if visible {
        cx.activate(true);
        cx.global_mut::<Background>().hidden = false;
    }
    visible
}

fn show_status_error(cx: &mut App) {
    if let Some(handle) = cx
        .try_global::<Background>()
        .and_then(|background| background.window)
    {
        let _ = handle.update(cx, |root, _, cx| {
            root.background_notice("background.unavailable", cx);
        });
    }
}

fn tick(cx: &mut App) -> bool {
    tick_at(Instant::now(), cx)
}

fn tick_at(now: Instant, cx: &mut App) -> bool {
    let Some(background) = cx.try_global::<Background>() else {
        return false;
    };
    let Some(handle) = background.window else {
        return false;
    };
    let probe = background.hidden && now >= background.probe_at;
    let lost_icon = probe
        && !background
            .tray
            .as_ref()
            .is_some_and(native::Tray::reachable);
    let Ok(root) = handle.read(cx) else {
        // Leave the request pending. The other process reports failure if it cannot be served.
        return true;
    };
    let model = root.model.read(cx);
    let updates = model.app_updates();
    let count = updates.actionable_apps(&model.busy_for_updates()).count();
    let can_check = model.startup_error.is_none() && updates.status != UpdatesStatus::Checking;
    let can_quit = root.can_quit(cx);
    let favorites = crate::favorites::links(model, cx);
    let action = background.tray.as_ref().and_then(native::Tray::action);
    #[cfg(all(test, not(any(windows, target_os = "macos"))))]
    let action = cx
        .default_global::<TestFaults>()
        .menu_action
        .take()
        .or(action);
    let background = cx.global_mut::<Background>();
    if probe {
        background.probe_at = now + PROBE_INTERVAL;
    }
    if let Some(tray) = &mut background.tray {
        tray.update(count, can_check, can_quit, &favorites);
    }

    background.reopen.ensure(&background.directory);
    let pending = background
        .reopen
        .server
        .as_mut()
        .is_some_and(reopen::Server::poll);
    if pending || lost_icon {
        if show(handle, None, cx) {
            let background = cx.global_mut::<Background>();
            if let Some(server) = &mut background.reopen.server {
                server.mark_shown();
            }
            if lost_icon {
                background.tray = None;
                show_status_error(cx);
            }
        } else if lost_icon {
            cx.global_mut::<Background>().probe_at = now + POLL;
        }
    }
    acknowledge_reopens(cx);
    // A newer menu choice supersedes the previous failed one.
    if !matches!(
        action,
        Some(MenuAction::Open | MenuAction::Updates | MenuAction::Settings)
    ) {
        retry_show(handle, cx);
    }
    match action {
        Some(MenuAction::Open) => reopen(cx),
        Some(MenuAction::Updates) => open_updates(cx),
        Some(MenuAction::Settings) => show_page(Some(Page::Settings), cx),
        Some(MenuAction::Check) if can_check => {
            let _ = handle.update(cx, |root, _, cx| root.on_retry(cx));
        }
        Some(MenuAction::Favorite(id)) => {
            let _ = handle.update(cx, |root, _, cx| root.open_favorite(&id, cx));
        }
        Some(MenuAction::Quit) if can_quit => {
            let _ = handle.update(cx, |root, _, cx| root.request_quit(cx));
            // AppKit may refuse the deferred request if the launcher becomes busy.
        }
        _ => {}
    }
    if crate::quick_shortcut::take_press(cx) {
        show_page(Some(Page::QuickLaunch), cx);
    }
    crate::notifications::poll(handle, cx);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_opted_in_reachable_tray_may_hide_the_window() {
        assert!(can_hide(true, true));
        assert!(!can_hide(false, true));
        assert!(!can_hide(true, false));
        assert!(!can_hide(false, false));
    }

    #[test]
    fn nonempty_preference_markers_are_invalid_and_their_contents_are_kept() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join(PREFERENCE);
        fs::create_dir(&path).unwrap();
        let child = path.join("unrelated");
        fs::write(&child, "keep").unwrap();
        assert_eq!(marker(&path).unwrap_err().kind(), ErrorKind::InvalidData);
        assert!(write_marker(&path, true).is_err());
        assert!(write_marker(&path, false).is_err());
        assert_eq!(fs::read_to_string(child).unwrap(), "keep");
        assert!(write_marker(&profile.path().join("missing").join(PREFERENCE), true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_an_empty_directory_is_not_a_marker() {
        let profile = tempfile::tempdir().unwrap();
        let target = profile.path().join("unrelated");
        fs::create_dir(&target).unwrap();
        let link = profile.path().join(PREFERENCE);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(marker(&link).unwrap_err().kind(), ErrorKind::InvalidData);
        assert!(write_marker(&link, false).is_err());
        assert!(link.is_symlink() && target.is_dir());
    }

    #[test]
    fn preferences_default_off_roundtrip_and_keep_unexpected_files() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join(PREFERENCE);
        assert!(!marker(&path).unwrap());
        write_marker(&path, true).unwrap();
        assert!(marker(&path).unwrap());
        write_marker(&path, false).unwrap();
        assert!(!marker(&path).unwrap());
        fs::write(&path, "unrelated").unwrap();
        assert!(write_marker(&path, true).is_err());
        assert!(write_marker(&path, false).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "unrelated");
    }
}

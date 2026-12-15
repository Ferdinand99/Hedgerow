//! Status menus use the same main-thread event loop as GPUI.

use std::io::{self, Cursor};

use gpui::Window;
use hedgerow_ui_model::{t, tf, Locale};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, Submenu},
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

use super::MenuAction;
use crate::favorites::Link;

pub(super) struct Tray {
    icon: TrayIcon,
    items: [(MenuAction, MenuItem); 5],
    locale: Locale,
    favorites_menu: Submenu,
    favorites: Vec<(Link, MenuItem)>,
    menu_state: Option<(usize, bool, bool)>,
}

fn io_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

impl Tray {
    pub(super) fn new(locale: Locale) -> io::Result<Self> {
        let menu = Menu::new();
        let items = [
            (
                MenuAction::Open,
                MenuItem::new(t(locale, "background.open"), true, None),
            ),
            (
                MenuAction::Updates,
                MenuItem::new(updates_label(locale, 0), true, None),
            ),
            (
                MenuAction::Check,
                MenuItem::new(t(locale, "updates.check_now"), false, None),
            ),
            (
                MenuAction::Settings,
                MenuItem::new(t(locale, "settings.title"), true, None),
            ),
            (
                MenuAction::Quit,
                MenuItem::new(t(locale, "background.quit"), false, None),
            ),
        ];
        let favorites_menu = Submenu::new(t(locale, "favorites.title"), false);
        for (action, item) in &items {
            if matches!(action, MenuAction::Quit) {
                menu.append(&favorites_menu).map_err(io_error)?;
            }
            menu.append(item).map_err(io_error)?;
        }

        let image = include_bytes!("../../../../assets/icons/app/icon-32.png");
        let mut reader = png::Decoder::new(Cursor::new(image))
            .read_info()
            .map_err(io_error)?;
        let mut pixels = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or_else(|| io::Error::other("invalid icon size"))?
        ];
        let info = reader.next_frame(&mut pixels).map_err(io_error)?;
        pixels.truncate(info.buffer_size());
        let icon = Icon::from_rgba(pixels, info.width, info.height).map_err(io_error)?;
        // Only menu commands are used. Keep pointer events out of the unbounded tray queue.
        TrayIconEvent::set_event_handler(Some(|_| {}));
        let icon = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("Hedgerow")
            .with_menu_on_left_click(true)
            .with_menu(Box::new(menu))
            .build()
            .map_err(io_error)?;
        let tray = Self {
            icon,
            items,
            locale,
            menu_state: None,
            favorites_menu,
            favorites: Vec::new(),
        };
        if !tray.reachable() {
            return Err(io::Error::other(
                "the system did not register the status icon",
            ));
        }
        Ok(tray)
    }

    pub(super) fn action(&self) -> Option<MenuAction> {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some((action, _)) = self.items.iter().find(|(_, item)| item.id() == event.id()) {
                return Some(action.clone());
            }
            if let Some((link, _)) = self
                .favorites
                .iter()
                .find(|(link, item)| link.can_open && item.id() == event.id())
            {
                return Some(MenuAction::Favorite(link.id.clone()));
            }
        }
        None
    }

    pub(super) fn update(&mut self, count: usize, check: bool, quit: bool, favorites: &[Link]) {
        if !self
            .favorites
            .iter()
            .map(|(link, _)| link)
            .eq(favorites.iter())
        {
            for (_, item) in self.favorites.drain(..) {
                let _ = self.favorites_menu.remove(&item);
            }
            for link in favorites {
                let item = MenuItem::new(&link.title, link.can_open, None);
                if self.favorites_menu.append(&item).is_ok() {
                    self.favorites.push((link.clone(), item));
                }
            }
            self.favorites_menu.set_enabled(!self.favorites.is_empty());
        }
        let state = (count, check, quit);
        if self.menu_state == Some(state) {
            return;
        }
        self.menu_state = Some(state);
        for (action, item) in &self.items {
            match action {
                MenuAction::Updates => item.set_text(updates_label(self.locale, count)),
                MenuAction::Check => item.set_enabled(check),
                MenuAction::Quit => item.set_enabled(quit),
                _ => {}
            }
        }
    }

    pub(super) fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.favorites_menu.set_text(t(locale, "favorites.title"));
        for (action, item) in &self.items {
            match action {
                MenuAction::Open => item.set_text(t(locale, "background.open")),
                MenuAction::Check => item.set_text(t(locale, "updates.check_now")),
                MenuAction::Settings => item.set_text(t(locale, "settings.title")),
                MenuAction::Quit => item.set_text(t(locale, "background.quit")),
                MenuAction::Updates | MenuAction::Favorite(_) => {}
            }
        }
        self.menu_state = None;
    }

    #[cfg(target_os = "macos")]
    pub(super) fn reachable(&self) -> bool {
        self.icon
            .ns_status_item()
            .is_some_and(|item| item.isVisible())
    }

    #[cfg(windows)]
    pub(super) fn reachable(&self) -> bool {
        // On Windows the constructor can succeed before Explorer registers the icon.
        // Modifying the tooltip requires an existing registration, even inside the overflow.
        self.icon.set_tooltip(Some("Hedgerow")).is_ok()
    }
}

fn updates_label(locale: Locale, count: usize) -> String {
    tf(
        locale,
        "background.updates_count",
        &[("count", &count.to_string())],
    )
}

pub(super) fn set_visible(window: &Window, visible: bool) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    set_native_visible(handle.as_raw(), visible)
}

#[cfg(windows)]
fn set_native_visible(handle: RawWindowHandle, visible: bool) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
    };
    let RawWindowHandle::Win32(handle) = handle else {
        return false;
    };
    let hwnd = HWND(handle.hwnd.get() as _);
    // The handle belongs to the still-live GPUI window on this thread.
    unsafe {
        let command = if !visible {
            SW_HIDE
        } else if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(hwnd, command);
        IsWindowVisible(hwnd).as_bool() == visible && (!visible || !IsIconic(hwnd).as_bool())
    }
}

#[cfg(target_os = "macos")]
fn set_native_visible(handle: RawWindowHandle, visible: bool) -> bool {
    let RawWindowHandle::AppKit(handle) = handle else {
        return false;
    };
    // The AppKit raw window handle refers to its live NSView on the main thread.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    let Some(window) = view.window() else {
        return false;
    };
    if visible {
        if window.isMiniaturized() {
            window.deminiaturize(None);
        }
        window.makeKeyAndOrderFront(None);
    } else {
        window.orderOut(None);
    }
    window.isVisible() == visible && (!visible || !window.isMiniaturized())
}

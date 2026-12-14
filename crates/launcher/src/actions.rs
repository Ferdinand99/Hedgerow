//! The keyboard actions of the window and their key bindings.
//!
//! No `secondary-` bindings (they are not the same key on the two systems): the modifier is
//! chosen here, `cmd` on a Mac and `ctrl` elsewhere.

use gpui::{actions, App, KeyBinding};

actions!(
    hedgerow,
    [
        /// Escape: closes the menu or the sheet that is open, else clears the search.
        CloseOverlay,
        /// Ctrl+K or Cmd+K: puts the cursor in the search field.
        FocusSearch,
        /// Ctrl+R or Cmd+R: fetches the catalog again.
        RefreshCatalog,
        /// Tab.
        FocusNext,
        /// Shift+Tab.
        FocusPrev,
        /// Cmd+Q on a Mac.
        Quit,
        /// "Check for updates ..." in the app menu of a Mac: asks whether a newer Hedgerow is
        /// out and says so even when there is none.
        CheckForUpdates,
    ]
);

/// The key context of the window, for the bindings below.
pub const ROOT_CONTEXT: &str = "HedgerowRoot";

pub fn bind_keys(cx: &mut App) {
    let (search, refresh) = if cfg!(target_os = "macos") {
        ("cmd-k", "cmd-r")
    } else {
        ("ctrl-k", "ctrl-r")
    };
    let mut bindings = vec![
        KeyBinding::new("escape", CloseOverlay, Some(ROOT_CONTEXT)),
        KeyBinding::new("tab", FocusNext, Some(ROOT_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(ROOT_CONTEXT)),
        KeyBinding::new(search, FocusSearch, Some(ROOT_CONTEXT)),
        KeyBinding::new(refresh, RefreshCatalog, Some(ROOT_CONTEXT)),
    ];
    if cfg!(target_os = "macos") {
        bindings.push(KeyBinding::new("cmd-q", Quit, None));
    }
    cx.bind_keys(bindings);
}

/// The menu bar of a Mac: the app menu, with the check for updates. (Windows has no menu bar; the
/// check is on the settings page there, as it is on the Mac.)
#[cfg(target_os = "macos")]
pub fn app_menus(locale: hedgerow_ui_model::Locale) -> Vec<gpui::Menu> {
    use gpui::{Menu, MenuItem};
    use hedgerow_ui_model::t;
    vec![Menu::new(t(locale, "app.name")).items([
        MenuItem::action(t(locale, "selfupdate.check"), CheckForUpdates),
        MenuItem::separator(),
        MenuItem::action(t(locale, "menu.quit"), Quit),
    ])]
}

/// The text that names the search shortcut in the field.
pub fn search_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘K"
    } else {
        "Ctrl+K"
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use gpui::MenuItem;
    use hedgerow_ui_model::Locale;

    #[test]
    fn the_app_menu_has_the_check_for_updates_in_both_languages() {
        for (locale, check) in [
            (Locale::En, "Check for updates …"),
            (Locale::Nb, "Se etter oppdateringer …"),
        ] {
            let menus = app_menus(locale);
            assert_eq!(menus.len(), 1);
            assert_eq!(menus[0].name.to_string(), "Hedgerow");
            match &menus[0].items[0] {
                MenuItem::Action { name, action, .. } => {
                    assert_eq!(name.to_string(), check);
                    assert!(action.partial_eq(&CheckForUpdates));
                }
                _ => panic!("the first item is an action"),
            }
        }
    }
}

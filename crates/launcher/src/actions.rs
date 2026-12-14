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
        /// "About Hedgerow" in the app menu of a Mac: the version is on the settings page.
        About,
        /// Cmd+H on a Mac.
        Hide,
        /// Option+Cmd+H on a Mac.
        HideOthers,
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
        bindings.push(KeyBinding::new("cmd-h", Hide, None));
        bindings.push(KeyBinding::new("alt-cmd-h", HideOthers, None));
    }
    cx.bind_keys(bindings);
}

/// The menu bar of a Mac: the app menu, with the check for updates (which is dimmed while a check
/// or an update is going on). Windows has no menu bar; the check is on the settings page there, as
/// it is on the Mac.
#[cfg(target_os = "macos")]
pub fn app_menus(locale: hedgerow_ui_model::Locale, check_enabled: bool) -> Vec<gpui::Menu> {
    use gpui::{Menu, MenuItem, SystemMenuType};
    use hedgerow_ui_model::t;
    vec![Menu::new(t(locale, "app.name")).items([
        MenuItem::action(t(locale, "menu.about"), About),
        MenuItem::separator(),
        MenuItem::action(t(locale, "selfupdate.check"), CheckForUpdates).disabled(!check_enabled),
        MenuItem::separator(),
        MenuItem::os_submenu(t(locale, "menu.services"), SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(t(locale, "menu.hide"), Hide),
        MenuItem::action(t(locale, "menu.hide_others"), HideOthers),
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
            (Locale::En, "Check for updates…"),
            (Locale::Nb, "Se etter oppdateringer …"),
        ] {
            let menus = app_menus(locale, true);
            assert_eq!(menus.len(), 1);
            assert_eq!(menus[0].name.to_string(), "Hedgerow");
            let item = menus[0]
                .items
                .iter()
                .find(|item| match item {
                    MenuItem::Action { action, .. } => action.partial_eq(&CheckForUpdates),
                    _ => false,
                })
                .expect("the check for updates is in the menu");
            match item {
                MenuItem::Action { name, disabled, .. } => {
                    assert_eq!(name.to_string(), check);
                    assert!(!disabled);
                }
                _ => unreachable!(),
            }
            // About, Hide, Hide Others and Quit are there too.
            let actions = menus[0]
                .items
                .iter()
                .filter(|item| matches!(item, MenuItem::Action { .. }))
                .count();
            assert_eq!(actions, 5);
        }
        // While a check or an update is going on the item is dimmed.
        let dimmed = app_menus(Locale::En, false);
        let all_enabled_but_one = dimmed[0]
            .items
            .iter()
            .filter(|item| matches!(item, MenuItem::Action { disabled: true, .. }))
            .count();
        assert_eq!(all_enabled_but_one, 1);
    }
}

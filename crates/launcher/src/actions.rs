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

/// The text that names the search shortcut in the field.
pub fn search_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘K"
    } else {
        "Ctrl+K"
    }
}

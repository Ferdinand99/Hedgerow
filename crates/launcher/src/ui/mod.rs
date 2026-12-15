//! The views of the launcher.

pub mod app_card;
pub mod app_detail;
pub mod banner;
pub mod catalog_list;
pub mod components;
pub mod news;
mod quick_launch;
pub mod root;
mod search;
pub mod self_update;
pub mod settings;
pub mod sheet;
pub mod sidebar;
pub mod toast;
mod update_queue;

/// Demo mode: goes to the page and the view that the environment asks for, and opens the sheet
/// of the scenario that has one.
#[cfg(feature = "demo")]
pub fn demo_setup(
    cx: &mut gpui::AsyncApp,
    handle: &gpui::WindowHandle<root::RootView>,
    scenario: &str,
    page: Option<&str>,
    list_view: bool,
) {
    use hedgerow_catalog::AppId;
    let page = match page {
        Some("apps") => Some(root::Page::AllApps),
        Some("updates") => Some(root::Page::Updates),
        Some("settings") => Some(root::Page::Settings),
        Some(other) => other
            .strip_prefix("app:")
            .and_then(|id| AppId::new(id).ok())
            .map(root::Page::App),
        None => None,
    };
    let uninstall = scenario == "uninstall";
    let notes = scenario == "update-notes";
    let _ = handle.update(cx, |root, _window, cx| {
        if let Some(page) = page {
            root.page = page;
        }
        if list_view {
            root.view_mode = root::ViewMode::List;
        }
        if uninstall {
            if let Ok(id) = AppId::new("nimble-newt") {
                root.on_uninstall_requested(&id, cx);
            }
        }
        if notes {
            root.model.update(cx, |model, cx| {
                model.sheet = Some(crate::model::Sheet::SelfUpdateNotes {
                    version: "1.2.0".to_string(),
                    notes: crate::demo::SELF_NOTES.to_string(),
                });
                cx.notify();
            });
        }
        cx.notify();
    });
}

#[cfg(test)]
mod tests;

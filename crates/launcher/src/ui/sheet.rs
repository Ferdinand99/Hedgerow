//! What lies on top of the window: the menu of a card, and the sheets that ask or tell
//! something before anything else can be done.

use gpui::{
    anchored, deferred, div, prelude::*, px, Anchor, AnyElement, Context, Div, FocusHandle,
    FontWeight, IntoElement, Role, Stateful, Window,
};
use hedgerow_ui_model::{card_model_for, notes_title, notes_view, t, tf, CardModel, NoteLine};

use super::app_card::menu_panel;
use super::components::{button, ButtonKind};
use super::root::{Overlay, OverlayKind, RootView};
use crate::model::Sheet;

impl RootView {
    /// Everything that is drawn over the pages, in order from the bottom.
    pub(crate) fn render_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let menu_card = self.menu_card(cx);
        let sheet_open = self.model.read(cx).sheet.is_some();
        // Long notes and batch selections have a separate keyboard stop for scrolling.
        let sheet_stops = match self.model.read(cx).sheet {
            Some(Sheet::SelfUpdateNotes { .. }) if self.self_install_enabled(cx) => 3,
            Some(Sheet::ConfirmInstalls { .. }) => 3,
            _ => 2,
        };
        // Whatever is on top has the keyboard: a sheet before a menu.
        let want = if sheet_open {
            Some(OverlayKind::Sheet(sheet_stops))
        } else {
            menu_card.as_ref().map(|card| {
                OverlayKind::Menu(
                    card.id.clone(),
                    card.menu.iter().map(|item| item.action).collect(),
                )
            })
        };
        self.sync_overlay(want, window, cx);
        let handles = self
            .overlay
            .as_ref()
            .map(|overlay| overlay.handles.clone())
            .unwrap_or_default();

        let mut layers = Vec::new();
        if let Some(menu) = menu_card.filter(|_| !sheet_open && self.menu.is_some()) {
            layers.push(self.render_menu(&menu, &handles, cx));
        }
        if let Some(sheet) = self.render_sheet(&handles, cx) {
            layers.push(sheet);
        }
        let bar_open = self.model.read(cx).active_download().is_some();
        if let Some(toasts) = self.render_toasts(cx, if bar_open { 100.0 } else { 24.0 }) {
            layers.push(toasts.into_any_element());
        }
        layers
    }

    /// The model of the card whose menu is open.
    fn menu_card(&self, cx: &gpui::App) -> Option<CardModel> {
        let open = self.menu.as_ref()?;
        let model = self.model.read(cx);
        let source = model.card(&open.id)?;
        let target = model.state.as_ref().and_then(|s| s.target);
        let mut card = card_model_for(source, target, self.locale, model.activity(&open.id));
        model.restrict_app_card(&mut card);
        if source.install_location.is_some() {
            use hedgerow_ui_model::{MenuAction, MenuItem};
            let mut push = |action, key| {
                card.menu.push(MenuItem {
                    action,
                    label: t(self.locale, key).into(),
                    danger: false,
                })
            };
            push(MenuAction::CheckUpdates, "updates.check_now");
            if !model.open_or_uninstall_blocked(&open.id) {
                if source.view.actions.open
                    && card.primary.as_ref().is_some_and(|button| {
                        button.action == hedgerow_ui_model::PrimaryAction::Open
                    })
                {
                    push(MenuAction::Open, "action.open");
                }
                if source
                    .install_location
                    .as_ref()
                    .is_some_and(|path| !path.as_os_str().is_empty())
                    && (target != Some(hedgerow_core::Target::MacUniversal)
                        || source.view.actions.uninstall)
                    && !matches!(
                        source.view.status,
                        hedgerow_core::AppStatus::Installed {
                            managed: hedgerow_core::Managed::ByStore,
                            ..
                        }
                    )
                {
                    push(MenuAction::Reveal, "menu.reveal");
                }
                if self.repair_candidate(&open.id, cx).is_some() {
                    push(
                        MenuAction::Repair,
                        if target == Some(hedgerow_core::Target::WindowsX64) {
                            "repair.check_bundle"
                        } else {
                            "menu.repair"
                        },
                    );
                }
                if self.can_check_repair_recovery(&open.id, cx) {
                    push(MenuAction::RepairRecovery, "repair.check_interrupted");
                }
            }
        }
        if matches!(&self.page, super::root::Page::App(id) if id == &open.id) {
            card.menu
                .retain(|item| item.action != hedgerow_ui_model::MenuAction::Details);
        }
        Some(card)
    }

    /// Gives the keyboard to the menu or the sheet that has just opened (its first button), keeps
    /// it there while it is open, and gives it back to where it was when it closes.
    fn sync_overlay(
        &mut self,
        mut want: Option<OverlayKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (
            Some(Overlay {
                kind: OverlayKind::Menu(open_id, old_actions),
                handles,
                ..
            }),
            Some(OverlayKind::Menu(id, actions)),
        ) = (self.overlay.as_mut(), want.as_ref())
        {
            if &*open_id == id && old_actions.as_slice() != actions.as_slice() {
                // Keep each surviving action's handle, even if its position changed. If the
                // focused action was removed, close the menu rather than focus a different action.
                let lost_focus = old_actions
                    .iter()
                    .zip(handles.iter())
                    .any(|(action, handle)| handle.is_focused(window) && !actions.contains(action));
                if lost_focus {
                    self.menu = None;
                    want = None;
                } else {
                    *handles = actions
                        .iter()
                        .map(|action| {
                            old_actions
                                .iter()
                                .position(|old| old == action)
                                .map(|index| handles[index].clone())
                                .unwrap_or_else(|| cx.focus_handle().tab_stop(true))
                        })
                        .collect();
                    old_actions.clone_from(actions);
                    return;
                }
            }
        }
        let mut focus_index = 0;
        match (self.overlay.as_ref(), want.as_ref()) {
            (
                Some(Overlay {
                    kind: OverlayKind::Menu(id, actions),
                    handles,
                    ..
                }),
                Some(OverlayKind::Sheet(_)),
            ) => {
                if let Some(menu) = self.menu.as_mut().filter(|menu| &menu.id == id) {
                    menu.suspended_action = handles
                        .iter()
                        .zip(actions)
                        .find_map(|(handle, action)| handle.is_focused(window).then_some(*action));
                }
            }
            (
                Some(Overlay {
                    kind: OverlayKind::Sheet(_),
                    ..
                }),
                Some(OverlayKind::Menu(id, actions)),
            ) => {
                let remembered = self
                    .menu
                    .as_mut()
                    .filter(|menu| &menu.id == id)
                    .and_then(|menu| menu.suspended_action.take());
                if let Some(action) = remembered {
                    if let Some(index) = actions.iter().position(|item| *item == action) {
                        focus_index = index;
                    } else {
                        // Treat a disappeared action like a removal from a visible menu.
                        self.menu = None;
                        want = None;
                    }
                }
            }
            _ => {}
        }
        match (self.overlay.as_ref(), want) {
            (None, Some(kind)) => {
                let restore = window.focused(cx);
                self.open_overlay(kind, focus_index, restore, window, cx);
            }
            (Some(open), Some(kind)) if open.kind != kind => {
                let restore = open.restore.clone();
                self.open_overlay(kind, focus_index, restore, window, cx);
            }
            (Some(_), None) => {
                let Some(closed) = self.overlay.take() else {
                    return;
                };
                let root = self.focus.clone();
                window.defer(cx, move |window, cx| {
                    match &closed.restore {
                        Some(before) => window.focus(before, cx),
                        None => window.focus(&root, cx),
                    }
                    // What had the focus may be gone (the button of a page that was left): then
                    // the window itself takes it, or no key would reach it.
                    window.on_next_frame(move |window, cx| {
                        if !root.contains_focused(window, cx) {
                            window.focus(&root, cx);
                        }
                    });
                });
            }
            _ => {}
        }
    }

    fn open_overlay(
        &mut self,
        kind: OverlayKind,
        focus_index: usize,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = match &kind {
            OverlayKind::Menu(_, actions) => actions.len(),
            OverlayKind::Sheet(stops) => *stops,
        };
        let handles: Vec<FocusHandle> = (0..count)
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        if let Some(focus) = handles.get(focus_index).cloned() {
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        self.overlay = Some(Overlay {
            kind,
            handles,
            restore,
        });
    }

    /// The menu of a card, with a backdrop that closes it on a click anywhere else.
    fn render_menu(
        &mut self,
        card: &CardModel,
        handles: &[FocusHandle],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(open) = self.menu.clone() else {
            return div().into_any_element();
        };
        let th = self.theme;
        let root = cx.entity().downgrade();
        let at = Self::mouse_position_for_menu(open.at);
        {
            deferred(
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        anchored()
                            .position(at)
                            .anchor(Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.0))
                            .child(menu_panel(root, th, card, handles)),
                    ),
            )
            .priority(10)
            .into_any_element()
        }
    }

    /// A sheet in the middle of the window over a dimmed ground.
    fn render_sheet(
        &mut self,
        handles: &[FocusHandle],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let th = self.theme;
        let locale = self.locale;
        let sheet = self.model.read(cx).sheet.clone()?;
        // The name is looked up when the sheet is drawn: the sheet may have been opened before
        // the catalog was known.
        let name_of = |id: &hedgerow_catalog::AppId, stored: &str, cx: &gpui::App| {
            self.model
                .read(cx)
                .card(id)
                .map(|card| card.entry.name.clone())
                .unwrap_or_else(|| stored.to_string())
        };
        let (safe, other) = (handles.first().cloned(), handles.get(1).cloned());
        // The buttons of the sheet are the stops of the keyboard while it is open.
        let track = |button: Stateful<Div>, handle: &Option<FocusHandle>| match handle {
            Some(handle) => button.track_focus(handle),
            None => button,
        };

        // What a sheet has between its text and its buttons: the release notes, which scroll.
        let mut body: Option<AnyElement> = None;
        let (title, text, buttons): (String, String, Vec<AnyElement>) = match sheet {
            Sheet::CloseApp { id, name, retry } => {
                let name = name_of(&id, &name, cx);
                let retry_button = button(
                    "sheet-retry",
                    t(locale, "common.retry"),
                    ButtonKind::Primary,
                    true,
                    40.0,
                    &th,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.on_retry_after_close(retry.clone(), cx)),
                );
                let close = button(
                    "sheet-close",
                    t(locale, "common.close"),
                    ButtonKind::Plain,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(|this, _, _, cx| this.close_sheet(cx)));
                (
                    tf(locale, "sheet.close.title", &[("app", &name)]),
                    tf(locale, "sheet.close.text", &[("app", &name)]),
                    vec![
                        track(close, &safe).into_any_element(),
                        track(retry_button, &other).into_any_element(),
                    ],
                )
            }
            Sheet::ConfirmUninstall { id, name } => {
                let name = name_of(&id, &name, cx);
                let confirm = button(
                    "sheet-uninstall",
                    t(locale, "sheet.uninstall.confirm"),
                    ButtonKind::Danger,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.on_uninstall_confirmed(&id, cx)));
                let cancel = button(
                    "sheet-cancel",
                    t(locale, "common.cancel"),
                    ButtonKind::Plain,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(|this, _, _, cx| this.close_sheet(cx)));
                (
                    tf(locale, "sheet.uninstall.title", &[("app", &name)]),
                    t(locale, "sheet.uninstall.text").to_string(),
                    vec![
                        track(cancel, &safe).into_any_element(),
                        track(confirm, &other).into_any_element(),
                    ],
                )
            }
            Sheet::ConfirmRepair(app) => {
                let name = self.model.read(cx).app_name(&app.id);
                let version = app.version.to_string();
                let cancel = button(
                    "sheet-cancel",
                    t(locale, "common.cancel"),
                    ButtonKind::Plain,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(|root, _, _, cx| root.close_sheet(cx)));
                let confirm = button(
                    "sheet-repair",
                    t(locale, "menu.repair"),
                    ButtonKind::Primary,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(move |root, _, _, cx| root.on_repair_confirmed(&app, cx)));
                (
                    tf(
                        locale,
                        "repair.title",
                        &[("app", &name), ("version", &version)],
                    ),
                    if self
                        .model
                        .read(cx)
                        .state
                        .as_ref()
                        .and_then(|state| state.target)
                        == Some(hedgerow_core::Target::MacUniversal)
                    {
                        format!(
                            "{} {}",
                            t(locale, "repair.explain"),
                            t(locale, "repair.mac_space")
                        )
                    } else {
                        t(locale, "repair.explain").into()
                    },
                    vec![
                        track(cancel, &safe).into_any_element(),
                        track(confirm, &other).into_any_element(),
                    ],
                )
            }
            Sheet::ConfirmInstalls { apps, size } => {
                let model = self.model.read(cx);
                let list = apps
                    .iter()
                    .map(|app| {
                        div().child(format!(
                            "{} {}",
                            model.app_name(&app.update.id),
                            app.update.version
                        ))
                    })
                    .collect::<Vec<_>>();
                let ring = th.brand;
                body = Some(
                    div()
                        .id("sheet-batch-apps")
                        .role(Role::Group)
                        .aria_label(t(locale, "install_queue.review"))
                        .when_some(handles.get(2), |panel, handle| panel.track_focus(handle))
                        .on_key_down(cx.listener(|root, event, _, cx| root.on_notes_key(event, cx)))
                        .track_scroll(&self.notes_scroll)
                        .max_h(px(230.0))
                        .overflow_y_scroll()
                        .p(px(4.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(gpui::rgba(0x00000000))
                        .focus_visible(move |style| style.border_color(ring))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(list)
                        .into_any_element(),
                );
                let cancel = button(
                    "sheet-cancel",
                    t(locale, "common.cancel"),
                    ButtonKind::Plain,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(|root, _, _, cx| root.close_sheet(cx)));
                let confirm = button(
                    "sheet-install-apps",
                    t(locale, "install_queue.confirm"),
                    ButtonKind::Primary,
                    true,
                    40.0,
                    &th,
                )
                .debug_selector(|| "sheet-install-apps".into())
                .on_click(
                    cx.listener(move |root, _, _, cx| root.apply_install_selection(&apps, cx)),
                );
                (
                    t(locale, "install_queue.review").into(),
                    tf(locale, "install_queue.confirm_text", &[("size", &size)]),
                    vec![
                        track(cancel, &safe).into_any_element(),
                        track(confirm, &other).into_any_element(),
                    ],
                )
            }
            Sheet::SelfUpdateNotes { version, notes } => {
                let close = button(
                    "sheet-close",
                    t(locale, "common.close"),
                    ButtonKind::Plain,
                    true,
                    40.0,
                    &th,
                )
                .on_click(cx.listener(|this, _, _, cx| this.close_sheet(cx)));
                let update_enabled = self.self_install_enabled(cx);
                let update = button(
                    "sheet-self-install",
                    t(locale, "selfupdate.install"),
                    ButtonKind::Primary,
                    update_enabled,
                    40.0,
                    &th,
                )
                .debug_selector(|| "sheet-self-install".into());
                let update = if update_enabled {
                    track(update, &other)
                        .on_click(cx.listener(|this, _, _, cx| this.on_self_install(cx)))
                } else {
                    update
                };
                // Plain text, line by line: nothing in the notes is read as markup. A list item
                // has a bullet of its own, so that a long one wraps under its first word.
                let lines = notes_view(&notes, locale)
                    .into_iter()
                    .map(|line| match line {
                        NoteLine::Blank => div().h(px(8.0)).into_any_element(),
                        NoteLine::Heading(text) => div()
                            .w_full()
                            .mt(px(2.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(th.text)
                            .child(text)
                            .into_any_element(),
                        NoteLine::Item { text, depth } => div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.0))
                            .pl(px(8.0 + 16.0 * f32::from(depth)))
                            .child(div().flex_none().w(px(8.0)).child("\u{2022}"))
                            .child(div().flex_1().min_w_0().child(text))
                            .into_any_element(),
                        NoteLine::Text(text) => div().w_full().child(text).into_any_element(),
                    });
                let ring = th.brand;
                let notes_stop = handles.get(if update_enabled { 2 } else { 1 }).cloned();
                body = Some(
                    div()
                        .id("sheet-notes")
                        .role(Role::Document)
                        .aria_label(t(locale, "selfupdate.notes_link"))
                        .when_some(notes_stop, |d, handle| d.track_focus(&handle))
                        .on_key_down(cx.listener(|this, event, _, cx| this.on_notes_key(event, cx)))
                        .track_scroll(&self.notes_scroll)
                        .max_h(px(300.0))
                        .p(px(4.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(gpui::rgba(0x00000000))
                        .focus_visible(move |s| s.border_color(ring))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .text_size(px(13.5))
                        .line_height(px(20.0))
                        .text_color(th.text_secondary)
                        .children(lines)
                        .into_any_element(),
                );
                (
                    notes_title(&version, locale),
                    if self.model.read(cx).queue_busy() {
                        t(locale, "queue.wait").into()
                    } else {
                        String::new()
                    },
                    vec![
                        track(close, &safe).into_any_element(),
                        update.into_any_element(),
                    ],
                )
            }
        };

        Some(
            deferred(
                div()
                    .id("sheet-scrim")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(th.scrim())
                    .occlude()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_sheet(cx)),
                    )
                    .child(
                        div()
                            .id("sheet")
                            .debug_selector(|| "modal-sheet".into())
                            .role(Role::Dialog)
                            .aria_label(title.clone())
                            .w(px(440.0))
                            .p(px(24.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .rounded(px(18.0))
                            .bg(th.surface_raised)
                            .border_1()
                            .border_color(th.line_strong())
                            .shadow_lg()
                            .occlude()
                            .child(
                                div()
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(title),
                            )
                            .when(!text.is_empty(), |sheet| {
                                sheet.child(
                                    div()
                                        .text_size(px(14.0))
                                        .line_height(px(21.0))
                                        .text_color(th.text_secondary)
                                        .child(text.clone()),
                                )
                            })
                            .children(body)
                            .child(
                                div()
                                    .mt(px(14.0))
                                    .flex()
                                    .justify_end()
                                    .gap(px(10.0))
                                    .children(buttons),
                            ),
                    ),
            )
            .priority(20)
            .into_any_element(),
        )
    }
}

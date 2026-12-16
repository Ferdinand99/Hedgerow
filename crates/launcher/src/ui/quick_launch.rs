//! A compact keyboard-first page in the existing launcher window.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Role, SharedString};
use hedgerow_backend::{AppId, Command};
use hedgerow_ui_model::{filter_apps, t, tf};

use super::components::{button, ButtonKind};
use super::root::{Page, RootView};

const MAX_RESULTS: usize = 7;

impl RootView {
    fn quick_results(&self, cx: &gpui::App) -> Vec<(AppId, String)> {
        let model = self.model.read(cx);
        let Some(state) = model.state.as_ref() else {
            return Vec::new();
        };
        let available = state
            .apps
            .iter()
            .filter(|app| crate::favorites::can_open(model, &app.entry.id))
            .collect();
        filter_apps(available, self.query.text(), self.locale)
            .into_iter()
            .take(MAX_RESULTS)
            .map(|app| (app.entry.id.clone(), app.entry.name.clone()))
            .collect()
    }

    pub(super) fn quick_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !matches!(key, "up" | "down" | "enter") {
            return false;
        }
        let results = self.quick_results(cx);
        let position = results
            .iter()
            .position(|(id, _)| self.quick_selected.as_ref() == Some(id));
        let next = match (key, position) {
            ("up", Some(index)) => index.saturating_sub(1),
            ("down", Some(index)) => (index + 1).min(results.len() - 1),
            ("enter", Some(index)) => {
                self.quick_open(&results[index].0, cx);
                return true;
            }
            ("enter", None) => return true,
            _ => 0,
        };
        self.quick_selected = results.get(next).map(|(id, _)| id.clone());
        cx.notify();
        true
    }

    pub(super) fn reset_quick_selection(&mut self, cx: &gpui::App) {
        self.quick_selection_text = self.query.text().into();
        self.quick_selected = self.quick_results(cx).into_iter().next().map(|(id, _)| id);
    }

    pub(super) fn quick_accessibility_selection(&self, cx: &gpui::App) -> Option<String> {
        if self.page != Page::QuickLaunch {
            return None;
        }
        let results = self.quick_results(cx);
        let index = results
            .iter()
            .position(|(id, _)| self.quick_selected.as_ref() == Some(id))?;
        Some(tf(
            self.locale,
            "quick.selection",
            &[
                ("app", &results[index].1),
                ("position", &(index + 1).to_string()),
                ("total", &results.len().to_string()),
            ],
        ))
    }

    fn quick_open(&mut self, id: &AppId, cx: &mut Context<Self>) {
        if self.quick_pending.is_some() || !crate::favorites::can_open(self.model.read(cx), id) {
            return;
        }
        self.quick_request = self.quick_request.wrapping_add(1);
        let request = self.quick_request;
        if self
            .commands
            .try_send(Command::QuickOpen {
                id: id.clone(),
                request,
            })
            .is_err()
        {
            self.background_notice("quick.open_failed", cx);
            return;
        }
        self.quick_pending = Some(request);
        cx.spawn(async move |root, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(35))
                .await;
            let _ = root.update(cx, |root, cx| {
                if root.quick_pending == Some(request) {
                    root.quick_pending = None;
                    root.background_notice("quick.open_failed", cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_quick_launch(&self, cx: &mut Context<Self>) -> AnyElement {
        let results = self.quick_results(cx);
        let selection = self.quick_accessibility_selection(cx);
        let enabled = self.quick_pending.is_none();
        let th = self.theme;
        let locale = self.locale;
        div()
            .flex_1()
            .flex()
            .justify_center()
            .items_start()
            .p(px(24.0))
            .child(
                div()
                    .id("quick-launch")
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .w_full()
                    .max_w(px(560.0))
                    .max_h(px(520.0))
                    .overflow_y_scroll()
                    .p(px(18.0))
                    .bg(th.card)
                    .border_1()
                    .border_color(th.line)
                    .rounded(px(14.0))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("quick-title")
                                    .role(Role::Heading)
                                    .aria_level(1)
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(20.0))
                                    .child(t(locale, "quick.title")),
                            )
                            .child(self.search_field(cx)),
                    )
                    .when(results.is_empty(), |panel| {
                        panel.child(t(locale, "quick.empty"))
                    })
                    .when_some(selection, |panel, selection| {
                        panel.child(
                            div()
                                .id("quick-selection")
                                .role(Role::Status)
                                .child(selection),
                        )
                    })
                    .children(results.into_iter().map(|(id, name)| {
                        let detail = id.clone();
                        let selected = self.quick_selected.as_ref() == Some(&id);
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                button(
                                    SharedString::from(format!("quick-open-{id}")),
                                    tf(locale, "favorites.open", &[("app", &name)]),
                                    if selected {
                                        ButtonKind::Primary
                                    } else {
                                        ButtonKind::Plain
                                    },
                                    enabled,
                                    36.0,
                                    &th,
                                )
                                .aria_selected(selected)
                                .when(enabled, |button| {
                                    button.on_click(
                                        cx.listener(move |root, _, _, cx| root.quick_open(&id, cx)),
                                    )
                                }),
                            )
                            .child(
                                button(
                                    SharedString::from(format!("quick-detail-{detail}")),
                                    t(locale, "menu.details"),
                                    ButtonKind::Plain,
                                    true,
                                    36.0,
                                    &th,
                                )
                                .aria_label(tf(locale, "quick.details", &[("app", &name)]))
                                .on_click(cx.listener(
                                    move |root, _, window, cx| {
                                        if root.model.read(cx).card(&detail).is_some() {
                                            root.on_open_detail(&detail, cx);
                                            window.focus(&root.focus, cx);
                                        }
                                    },
                                )),
                            )
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                button(
                                    "quick-updates",
                                    t(locale, "nav.updates"),
                                    ButtonKind::Plain,
                                    true,
                                    36.0,
                                    &th,
                                )
                                .on_click(cx.listener(
                                    |root, _, window, cx| {
                                        root.go(Page::Updates, cx);
                                        window.focus(&root.focus, cx);
                                    },
                                )),
                            )
                            .child(
                                button(
                                    "quick-close",
                                    t(locale, "common.close"),
                                    ButtonKind::Plain,
                                    true,
                                    36.0,
                                    &th,
                                )
                                .on_click(cx.listener(
                                    |root, _, window, cx| root.close_quick_launch(window, cx),
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }
}

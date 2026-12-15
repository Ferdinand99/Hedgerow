//! A compact keyboard-first page in the existing launcher window.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Role, SharedString, Window};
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

    pub(super) fn quick_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(key, "up" | "down" | "enter") {
            return false;
        }
        let results = self.quick_results(cx);
        let Some(last) = results.len().checked_sub(1) else {
            return true;
        };
        self.quick_index = self.quick_index.min(last);
        match key {
            "up" => self.quick_index = self.quick_index.saturating_sub(1),
            "down" => self.quick_index = (self.quick_index + 1).min(last),
            _ => self.quick_open(&results[self.quick_index].0, window, cx),
        }
        cx.notify();
        true
    }

    fn quick_open(&mut self, id: &AppId, window: &mut Window, cx: &mut Context<Self>) {
        if crate::favorites::can_open(self.model.read(cx), id) {
            self.send(Command::Open(id.clone()), cx);
            self.close_quick_launch(window, cx);
        }
    }

    pub(super) fn render_quick_launch(&self, cx: &mut Context<Self>) -> AnyElement {
        let results = self.quick_results(cx);
        let selected = self.quick_index.min(results.len().saturating_sub(1));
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
                    .children(results.into_iter().enumerate().map(|(index, (id, name))| {
                        let detail = id.clone();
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
                                    if index == selected {
                                        ButtonKind::Primary
                                    } else {
                                        ButtonKind::Plain
                                    },
                                    true,
                                    36.0,
                                    &th,
                                )
                                .on_click(cx.listener(
                                    move |root, _, window, cx| root.quick_open(&id, window, cx),
                                )),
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

//! The results and controls for the sequence of app updates.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Role};
use hedgerow_backend::Command;
use hedgerow_ui_model::{queue_view, t};

use super::components::{button, ButtonKind};
use super::root::RootView;

impl RootView {
    pub(crate) fn render_update_queue(
        &self,
        new_installs: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let locale = self.locale;
        let theme = self.theme;
        let (view, stopping, can_resume) = {
            let model = self.model.read(cx);
            let queue = &model.update_queue;
            if queue.items.is_empty() || queue.new_installs != new_installs {
                return None;
            }
            (
                queue_view(
                    queue,
                    |id| model.app_name(id),
                    queue.running().and_then(|id| model.progress.get(id)),
                    locale,
                ),
                queue.stopping,
                model.can_start_update_queue(),
            )
        };
        let title = if new_installs {
            "install_queue.title"
        } else {
            "queue.title"
        };
        let rows = view.rows.into_iter().map(|row| {
            div()
                .debug_selector(move || format!("update-queue-{}", row.id))
                .flex()
                .items_baseline()
                .flex_wrap()
                .gap(px(8.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(row.title))
                .child(
                    div()
                        .text_color(if row.failed {
                            theme.updates_warning_text()
                        } else {
                            theme.text_secondary
                        })
                        .child(row.status),
                )
        });

        Some(
            div()
                .id("update-queue")
                .role(Role::Group)
                .aria_label(t(locale, title))
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(10.0))
                .bg(theme.card)
                .border_1()
                .border_color(theme.line)
                .rounded(px(14.0))
                .p(px(14.0))
                .child(
                    div()
                        .id("update-queue-heading")
                        .role(Role::Heading)
                        .aria_level(2)
                        .font_weight(FontWeight::BOLD)
                        .child(t(locale, title)),
                )
                .child(div().text_color(theme.text_secondary).child(view.progress))
                .children(rows)
                .when(stopping, |panel| panel.child(t(locale, "queue.stopping")))
                .when(view.can_stop, |panel| {
                    panel.child(
                        div().child(
                            button(
                                "queue-stop",
                                t(locale, "queue.stop"),
                                ButtonKind::Plain,
                                true,
                                36.0,
                                &theme,
                            )
                            .debug_selector(|| "queue-stop".into())
                            .on_click(
                                cx.listener(|view, _, _, cx| view.send(Command::StopUpdates, cx)),
                            ),
                        ),
                    )
                })
                .when(view.can_retry, |panel| {
                    panel.child(
                        div().child(
                            button(
                                "queue-retry",
                                t(
                                    locale,
                                    if new_installs {
                                        "install_queue.retry"
                                    } else {
                                        "queue.retry"
                                    },
                                ),
                                ButtonKind::Plain,
                                can_resume,
                                36.0,
                                &theme,
                            )
                            .debug_selector(|| "queue-retry".into())
                            .when(can_resume, |b| {
                                b.on_click(cx.listener(|view, _, _, cx| {
                                    view.send(Command::RetryUpdates, cx)
                                }))
                            }),
                        ),
                    )
                })
                .into_any_element(),
        )
    }
}

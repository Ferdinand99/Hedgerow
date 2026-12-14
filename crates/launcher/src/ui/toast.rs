//! The messages at the bottom right of the window.

use gpui::{div, prelude::*, px, Context, ElementId, IntoElement, Role, SharedString};
use hedgerow_ui_model::t;

use super::components::{icon, icon_button};
use super::root::RootView;

impl RootView {
    pub(crate) fn render_toasts(
        &mut self,
        cx: &mut Context<Self>,
        bottom: f32,
    ) -> Option<impl IntoElement> {
        let th = self.theme;
        let locale = self.locale;
        let toasts = self.model.read(cx).toasts.clone();
        if toasts.is_empty() {
            return None;
        }
        let items = toasts.into_iter().map(|toast| {
            let id = toast.id;
            let model = self.model.clone();
            div()
                .id(ElementId::Name(SharedString::from(format!("toast-{id}"))))
                .role(Role::Alert)
                .aria_label(toast.text.clone())
                .w(px(380.0))
                .pl(px(16.0))
                .pr(px(8.0))
                .py(px(10.0))
                .flex()
                .items_start()
                .gap(px(12.0))
                .rounded(px(14.0))
                .bg(th.surface_raised)
                .border_1()
                .border_color(th.line_strong())
                .shadow_lg()
                .text_size(px(13.5))
                .line_height(px(19.0))
                .child(
                    div()
                        .mt(px(2.0))
                        .child(icon("icons/alert.svg", 16.0, th.warn)),
                )
                .child(div().flex_1().min_w_0().child(toast.text))
                .child(
                    icon_button(
                        ElementId::Name(SharedString::from(format!("toast-close-{id}"))),
                        t(locale, "toast.dismiss"),
                        "icons/x.svg",
                        12.0,
                        28.0,
                        8.0,
                        &th,
                    )
                    .on_click(move |_, _, cx| {
                        model.update(cx, |model, cx| model.dismiss_toast(id, cx));
                    }),
                )
        });
        Some(
            div()
                .absolute()
                .right(px(24.0))
                .bottom(px(bottom))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(10.0))
                .children(items),
        )
    }
}

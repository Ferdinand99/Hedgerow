//! What lies on top of the window: the menu of a card, and the sheets that ask or tell
//! something before anything else can be done.

use gpui::{
    anchored, deferred, div, prelude::*, px, Anchor, AnyElement, Context, FontWeight, IntoElement,
    Role, Window,
};
use hedgerow_ui_model::{card_model_for, t, tf, Activity};

use super::app_card::menu_panel;
use super::components::{button, ButtonKind};
use super::root::RootView;
use crate::model::Sheet;

impl RootView {
    /// Everything that is drawn over the pages, in order from the bottom.
    pub(crate) fn render_overlays(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut layers = Vec::new();
        if let Some(menu) = self.render_menu(cx) {
            layers.push(menu);
        }
        if let Some(sheet) = self.render_sheet(cx) {
            layers.push(sheet);
        }
        let bar_open = self.model.read(cx).active_download().is_some();
        if let Some(toasts) = self.render_toasts(cx, if bar_open { 100.0 } else { 24.0 }) {
            layers.push(toasts.into_any_element());
        }
        layers
    }

    /// The menu of a card, with a backdrop that closes it on a click anywhere else.
    fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.menu.clone()?;
        let th = self.theme;
        let card = {
            let model = self.model.read(cx);
            let source = model.card(&open.id)?;
            let target = model.state.as_ref().and_then(|s| s.target);
            let activity = if model.uninstalling.contains(&open.id) {
                Some(Activity::Uninstalling)
            } else {
                model.progress.get(&open.id).map(Activity::Op)
            };
            card_model_for(source, target, self.locale, activity)
        };
        let root = cx.entity().downgrade();
        let at = Self::mouse_position_for_menu(open.at);
        Some(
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
                            .child(menu_panel(root, th, &card)),
                    ),
            )
            .priority(10)
            .into_any_element(),
        )
    }

    /// A sheet in the middle of the window over a dimmed ground.
    fn render_sheet(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let th = self.theme;
        let locale = self.locale;
        let sheet = self.model.read(cx).sheet.clone()?;

        let (title, text, buttons): (String, String, Vec<AnyElement>) = match sheet {
            Sheet::CloseApp { name, retry, .. } => {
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
                    vec![close.into_any_element(), retry_button.into_any_element()],
                )
            }
            Sheet::ConfirmUninstall { id, name } => {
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
                    vec![cancel.into_any_element(), confirm.into_any_element()],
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
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .line_height(px(21.0))
                                    .text_color(th.text_secondary)
                                    .child(text),
                            )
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

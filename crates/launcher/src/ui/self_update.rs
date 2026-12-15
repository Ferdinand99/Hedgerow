//! The update of Hedgerow itself: the quiet pill above the status of the catalog in the side menu,
//! and what its buttons do. What it says and which buttons it has is decided in
//! `hedgerow_ui_model::self_update`; this file draws it and sends the commands.

use gpui::{div, point, prelude::*, px, AnyElement, Context, FontWeight, KeyDownEvent, Role};
use hedgerow_backend::Command;
use hedgerow_ui_model::{
    self_update_model, t, SelfAction, SelfProgress, SelfTone, SelfUpdateModel,
};

use super::components::{compact_button, icon, icon_button, progress_bar, ButtonKind};
use super::root::RootView;
use crate::model::Sheet;
use crate::theme::with_alpha;

impl RootView {
    /// What the pill says now, or `None` when there is nothing to say (read by the tests).
    pub(crate) fn self_update_view(&self, cx: &gpui::App) -> Option<SelfUpdateModel> {
        let model = self.model.read(cx);
        let mut view = self_update_model(
            &model.self_update,
            self.locale,
            cfg!(target_os = "macos"),
            model.apps_busy(),
        )?;
        if model.queue_busy() {
            if let Some(button) = &mut view.button {
                button.enabled = false;
                view.hint = Some(t(self.locale, "queue.wait").into());
            }
        }
        Some(view)
    }

    // ---- what the buttons do ------------------------------------------------------------

    /// "Check for updates": the user asks, and is told the answer even when there is no update.
    pub fn on_check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.model.read(cx).self_update.is_busy() {
            return;
        }
        self.send(Command::CheckSelfUpdate { manual: true }, cx);
    }

    pub(crate) fn self_install_enabled(&self, cx: &gpui::App) -> bool {
        let model = self.model.read(cx);
        model.self_update.can_install() && !model.app_commands_blocked()
    }

    /// "Update and restart": downloads the new version and puts it in place.
    pub fn on_self_install(&mut self, cx: &mut Context<Self>) {
        if !self.self_install_enabled(cx) {
            return;
        }
        self.close_notes_sheet(cx);
        self.send(Command::InstallSelfUpdate, cx);
    }

    /// "Restart": starts the new version; the window closes when the backend says it has started.
    pub fn on_self_restart(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        // Not while an app is being installed or removed: that is never cut short.
        if !model.self_update.can_restart() || model.apps_busy() {
            return;
        }
        self.send(Command::Relaunch, cx);
    }

    /// The cross on a failure.
    pub fn on_self_dismiss(&mut self, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.dismiss_self_update(cx));
    }

    /// Opens the release notes of the version on offer.
    pub fn on_show_self_notes(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.model.read(cx).self_update.offer().cloned() else {
            return;
        };
        self.notes_scroll
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        self.model.update(cx, |model, cx| {
            model.sheet = Some(Sheet::SelfUpdateNotes {
                version: offer.version.to_string(),
                notes: offer.notes,
            });
            cx.notify();
        });
    }

    /// Scrolls the release notes with the keyboard (the notes are a tab stop of the sheet).
    pub(crate) fn on_notes_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let scroll = &self.notes_scroll;
        let max = f32::from(scroll.max_offset().y).abs();
        let now = f32::from(scroll.offset().y);
        let target = match event.keystroke.key.as_str() {
            "down" => now - 40.0,
            "up" => now + 40.0,
            "pagedown" => now - 240.0,
            "pageup" => now + 240.0,
            "home" => 0.0,
            "end" => -max,
            _ => return,
        };
        scroll.set_offset(point(scroll.offset().x, px(target.clamp(-max, 0.0))));
        cx.stop_propagation();
        cx.notify();
    }

    /// Closes the sheet when it is the release notes (the update has been asked for).
    fn close_notes_sheet(&mut self, cx: &mut Context<Self>) {
        let open = matches!(
            self.model.read(cx).sheet,
            Some(Sheet::SelfUpdateNotes { .. })
        );
        if open {
            self.close_sheet(cx);
        }
    }

    // ---- the pill ---------------------------------------------------------------------------

    /// The pill in the side menu, or nothing.
    pub(crate) fn render_self_update_pill(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.self_update_view(cx)?;
        let th = self.theme;
        let locale = self.locale;

        // The colours speak quietly: the brand colour for good news, the warning colour for a
        // failure, the plain card for everything else.
        let (icon_path, accent, fill, border) = match view.tone {
            SelfTone::Offer => (
                "icons/download.svg",
                th.link,
                th.brand_soft,
                with_alpha(th.brand, 0.45),
            ),
            SelfTone::Ready => (
                "icons/check.svg",
                th.ok,
                th.brand_soft,
                with_alpha(th.brand, 0.45),
            ),
            SelfTone::Problem => (
                "icons/alert.svg",
                th.warn,
                with_alpha(th.warn, 0.13),
                with_alpha(th.warn, 0.35),
            ),
            SelfTone::Busy => ("icons/refresh.svg", th.text_secondary, th.card, th.line),
            SelfTone::Quiet => ("icons/info.svg", th.info, th.card, th.line),
        };
        let ring = th.brand;

        let mut pill = div()
            .id("self-update")
            .role(if view.tone == SelfTone::Problem {
                Role::Alert
            } else {
                Role::Group
            })
            .aria_label(view.text.clone())
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(fill)
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .child(div().mt(px(1.0)).child(icon(icon_path, 16.0, accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.0))
                            .line_height(px(18.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(view.text.clone()),
                    )
                    .when(view.can_dismiss, |row| {
                        row.child(
                            icon_button(
                                "self-update-dismiss",
                                t(locale, "selfupdate.dismiss"),
                                "icons/x.svg",
                                11.0,
                                24.0,
                                7.0,
                                &th,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.on_self_dismiss(cx))),
                        )
                    }),
            );

        if let Some(progress) = view.progress {
            let fraction = match progress {
                SelfProgress::Known(f) => Some(f),
                SelfProgress::Unknown => None,
            };
            pill = pill.child(progress_bar(
                "self-update-progress",
                t(locale, "selfupdate.progress"),
                fraction,
                5.0,
                &th,
            ));
        }

        if let Some(hint) = view.hint.clone() {
            pill = pill.child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(th.text_secondary)
                    .child(hint),
            );
        }

        if view.notes {
            // In a row of its own, so that the link is only as wide as its text.
            pill = pill.child(
                div().flex().child(
                    div()
                        .id("self-update-notes")
                        .role(Role::Button)
                        .aria_label(t(locale, "selfupdate.notes_link"))
                        .focusable()
                        .tab_stop(true)
                        .px(px(4.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(gpui::rgba(0x00000000))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(th.link)
                        .cursor_pointer()
                        .hover(|s| s.text_color(th.link_hover))
                        .focus_visible(move |s| s.border_color(ring))
                        .on_click(cx.listener(|this, _, _, cx| this.on_show_self_notes(cx)))
                        .child(t(locale, "selfupdate.notes_link")),
                ),
            );
        }

        if let Some(button) = view.button {
            let (id, kind) = match button.action {
                SelfAction::Install => ("self-update-install", ButtonKind::Primary),
                SelfAction::Restart => ("self-update-restart", ButtonKind::Primary),
            };
            let action = button.action;
            let pressed = compact_button(id, button.label, kind, button.enabled, &th);
            pill = pill.child(if button.enabled {
                pressed
                    .on_click(cx.listener(move |this, _, _, cx| match action {
                        SelfAction::Install => this.on_self_install(cx),
                        SelfAction::Restart => this.on_self_restart(cx),
                    }))
                    .into_any_element()
            } else {
                pressed.into_any_element()
            });
        }
        Some(pill.into_any_element())
    }
}

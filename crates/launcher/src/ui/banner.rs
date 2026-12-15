//! The strip at the top of the window when the catalog is not as it should be, and the bar of
//! downloads at the bottom.

use gpui::{div, prelude::*, px, Context, FontWeight, IntoElement, Role};
use hedgerow_ui_model::{t, BannerKind, DownloadBarModel};

use super::components::{app_icon, button, icon, icon_button, progress_bar, ButtonKind};
use super::root::RootView;
use crate::theme::with_alpha;

impl RootView {
    /// The banner about the catalog, when there is one.
    pub(crate) fn render_banner(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let th = self.theme;
        let banner = self.banner(cx)?;
        let locale = self.locale;
        let problem = matches!(
            banner.kind,
            BannerKind::Outdated | BannerKind::ClockSuspect | BannerKind::StartFailed
        );
        let accent = if problem { th.warn } else { th.info };
        Some(
            div()
                .id("catalog-banner")
                .role(Role::Alert)
                .aria_label(banner.text.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.0))
                .px(px(PAD))
                .py(px(10.0))
                .bg(with_alpha(accent, 0.13))
                .border_b_1()
                .border_color(with_alpha(accent, 0.35))
                .child(icon(
                    if problem {
                        "icons/alert.svg"
                    } else {
                        "icons/info.svg"
                    },
                    18.0,
                    accent,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .child(banner.text.clone()),
                )
                .when(banner.retry, |d| {
                    d.child(
                        button(
                            "banner-retry",
                            t(locale, "common.retry"),
                            ButtonKind::Plain,
                            true,
                            32.0,
                            &th,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.on_retry(cx))),
                    )
                }),
        )
    }

    /// The bar at the bottom while an app is downloaded or installed.
    pub(crate) fn render_download_bar(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let th = self.theme;
        let locale = self.locale;
        let (bar, picture, name) = {
            let model = self.model.read(cx);
            let (id, event) = model.active_download()?;
            let eta = model.time_left(id);
            let name = model.app_name(id);
            let mut bar =
                DownloadBarModel::new(id, &name, model.install_release(id), event, eta, locale);
            bar.can_cancel &= !model.queue_busy();
            (
                bar,
                model
                    .card(id)
                    .and_then(|card| model.picture(&card.entry.icon_url))
                    .cloned(),
                name,
            )
        };
        let id = bar.id.clone();
        Some(
            div().px(px(PAD)).pb(px(18.0)).child(
                div()
                    .id("download-bar")
                    .role(Role::Group)
                    .aria_label(t(locale, "dl.bar"))
                    .h(px(62.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .rounded(px(14.0))
                    .bg(th.card)
                    .border_1()
                    .border_color(th.line_strong())
                    .child(app_icon(picture.as_ref(), &name, 30.0, 8.0, &th))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .text_size(px(13.0))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .debug_selector(|| {
                                                format!("download-title-{}", bar.title)
                                            })
                                            .child(bar.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(th.text_secondary)
                                            .child(bar.detail.clone()),
                                    ),
                            )
                            .child(progress_bar(
                                "download-progress",
                                t(locale, "dl.progress"),
                                bar.fraction,
                                5.0,
                                &th,
                            )),
                    )
                    .child(if bar.can_cancel {
                        icon_button(
                            "download-cancel",
                            t(locale, "dl.cancel"),
                            "icons/x.svg",
                            13.0,
                            34.0,
                            9.0,
                            &th,
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.on_cancel_download(&id, cx)),
                        )
                        .into_any_element()
                    } else {
                        div().size(px(34.0)).flex_none().into_any_element()
                    }),
            ),
        )
    }
}

/// The space at the sides of the banner and the bar, the same as that of the pages.
const PAD: f32 = 32.0;

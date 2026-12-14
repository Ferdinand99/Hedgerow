//! The settings page: what version this is and how the catalog stands. (The language follows
//! the system; there is nothing to choose yet.)

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, IntoElement, Role};
use hedgerow_backend::CatalogSource;
use hedgerow_ui_model::{format, settings_status, sidebar_status, t};

use super::components::{button, ButtonKind};
use super::root::RootView;

impl RootView {
    pub(crate) fn render_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let th = self.theme;
        let locale = self.locale;
        let (version, info, loading, update_status, update_busy) = {
            let model = self.model.read(cx);
            (
                model.state.as_ref().map(|s| s.launcher_version.to_string()),
                model.state.as_ref().and_then(|s| s.catalog.clone()),
                (model.state.is_none() || model.refreshing) && model.startup_error.is_none(),
                settings_status(&model.self_update, locale, cfg!(target_os = "macos")),
                model.self_update.is_busy(),
            )
        };
        let version = version.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        let (_, status_text) = sidebar_status(info.as_ref(), loading, locale);

        let section = |title: &'static str, rows: Vec<gpui::Div>| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .id(title)
                        .role(Role::Heading)
                        .aria_level(2)
                        .aria_label(title)
                        .text_size(px(18.0))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    div()
                        .px(px(18.0))
                        .py(px(4.0))
                        .flex()
                        .flex_col()
                        .rounded(px(16.0))
                        .bg(th.card)
                        .border_1()
                        .border_color(th.line)
                        .children(rows),
                )
        };

        let mut catalog_rows = Vec::new();
        catalog_rows.push(row_labelled(
            t(locale, "settings.catalog_state"),
            status_text,
            info.is_none(),
            &th,
        ));
        if let Some(info) = &info {
            catalog_rows.push(row_labelled(
                t(locale, "settings.catalog_made"),
                format::date_label(info.generated_at),
                false,
                &th,
            ));
            catalog_rows.push(row_labelled(
                t(locale, "settings.catalog_expires"),
                format::date_label(info.expires_at),
                false,
                &th,
            ));
            catalog_rows.push(row_labelled(
                t(locale, "settings.catalog_source"),
                t(
                    locale,
                    match info.source {
                        CatalogSource::Network => "settings.source_network",
                        CatalogSource::Cache => "settings.source_cache",
                    },
                )
                .to_string(),
                true,
                &th,
            ));
        }

        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .px(px(32.0))
            .pt(px(24.0))
            .pb(px(18.0))
            .overflow_y_scroll()
            .child(
                div()
                    .id("settings-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(t(locale, "settings.title"))
                    .text_size(px(28.0))
                    .font_weight(FontWeight::BOLD)
                    .child(t(locale, "settings.title")),
            )
            .child(section(
                t(locale, "settings.hedgerow"),
                vec![
                    row_labelled(t(locale, "settings.version"), version, false, &th),
                    row_labelled(
                        t(locale, "settings.language"),
                        t(locale, "settings.language_value").to_string(),
                        true,
                        &th,
                    ),
                ],
            ))
            .child(section(
                t(locale, "settings.updates"),
                vec![row_labelled(
                    t(locale, "settings.update_status"),
                    update_status,
                    true,
                    &th,
                )],
            ))
            .child(section(t(locale, "settings.catalog"), catalog_rows))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        button(
                            "settings-check-update",
                            t(locale, "selfupdate.check"),
                            ButtonKind::Plain,
                            !update_busy,
                            40.0,
                            &th,
                        )
                        .when(!update_busy, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.on_check_for_updates(cx)))
                        }),
                    )
                    .child(
                        button(
                            "settings-refresh",
                            t(locale, "settings.refresh"),
                            ButtonKind::Plain,
                            true,
                            40.0,
                            &th,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.on_retry(cx))),
                    ),
            )
            .into_any_element()
    }
}

fn row_labelled(
    label: &'static str,
    value: String,
    last: bool,
    th: &crate::theme::Theme,
) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .gap(px(16.0))
        .py(px(12.0))
        .text_size(px(14.0))
        .when(!last, |d| d.border_b_1().border_color(th.line))
        .child(div().text_color(th.text_secondary).child(label))
        .child(div().child(value))
}

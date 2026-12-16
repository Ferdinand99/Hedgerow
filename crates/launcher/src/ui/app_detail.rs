//! The page of one app, in the style of an app store page: a big icon, badges, the screenshots,
//! what the app is, and a panel with what Hedgerow knows about it.

use gpui::{
    div, prelude::*, px, AnyElement, Context, ElementId, FontWeight, IntoElement, Role,
    SharedString, Window,
};
use hedgerow_backend::Command;
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{detail_model_for, t, tf, Activity};

use super::app_card::{more_button, status_line};
use super::components::{app_icon, button, icon, picture_top_left, progress_bar, ButtonKind};
use super::root::{Page, RootView};
use super::sidebar::SIDEBAR_WIDTH;
use crate::model::Picture;
use crate::theme::with_alpha;

const PAD: f32 = 36.0;
const ASIDE_WIDTH: f32 = 300.0;
const SHOT_HEIGHT: f32 = 250.0;

impl RootView {
    fn render_repair_notice(&self, id: &AppId, cx: &mut Context<Self>) -> Option<AnyElement> {
        use hedgerow_backend::RepairDisposition as Kind;
        let model = self.model.read(cx);
        let notice = model.repair_notices.get(id).cloned();
        let mac = model.state.as_ref().and_then(|state| state.target)
            == Some(hedgerow_core::Target::MacUniversal);
        let key = match notice.as_ref().map(|notice| notice.disposition) {
            None if model.repair_notice_errors.contains(id) => "repair.check_failed",
            None => return None,
            Some(Kind::OriginalRetained) => "repair.original_retained",
            Some(Kind::CandidateRetained) => "repair.candidate_retained",
            Some(Kind::OriginalRestored) => "repair.original_restored",
            Some(Kind::Uncertain) => "repair.outcome_uncertain",
            Some(Kind::PlacementConfirmedRecoveryRequired) => "repair.placed_cleanup",
            Some(Kind::UnfinishedStaging) => "repair.staging_cleanup",
            Some(Kind::RetiredResidue) => "repair.retired_cleanup",
        };
        let location = notice.as_ref().and_then(|notice| notice.location.as_ref());
        let confirmed = notice.as_ref().is_some_and(|notice| {
            matches!(
                notice.disposition,
                Kind::OriginalRetained | Kind::OriginalRestored | Kind::CandidateRetained
            )
        });
        let check = id.clone();
        let reveal = id.clone();
        Some(
            div()
                .id("repair-notice")
                .role(Role::Group)
                .aria_label(t(self.locale, key))
                .mx(px(PAD))
                .mt(px(12.0))
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(self.theme.card)
                .border_1()
                .border_color(self.theme.line)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(t(self.locale, key))
                .when(mac && confirmed, |panel| {
                    panel.child(
                        div()
                            .id("repair-move-folder")
                            .debug_selector(|| "repair-move-folder".into())
                            .child(t(self.locale, "repair.move_folder")),
                    )
                })
                .when_some(location, |panel, path| {
                    panel.child(
                        div()
                            .text_color(self.theme.text_secondary)
                            .truncate()
                            .child(path.display().to_string()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .when(mac && location.is_some(), |row| {
                            row.child(
                                button(
                                    "repair-reveal",
                                    t(self.locale, "repair.finder"),
                                    ButtonKind::Plain,
                                    true,
                                    36.0,
                                    &self.theme,
                                )
                                .debug_selector(|| "repair-reveal".into())
                                .on_click(cx.listener(
                                    move |root, _, _, cx| {
                                        root.send(Command::RevealRepairNotice(reveal.clone()), cx)
                                    },
                                )),
                            )
                        })
                        .child(
                            button(
                                "repair-check",
                                t(self.locale, "repair.check_copy"),
                                ButtonKind::Plain,
                                true,
                                36.0,
                                &self.theme,
                            )
                            .debug_selector(|| "repair-check".into())
                            .on_click(cx.listener(
                                move |root, _, _, cx| {
                                    root.send(Command::CheckRepairNotice(check.clone()), cx)
                                },
                            )),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_app_page(
        &mut self,
        id: &AppId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let th = self.theme;
        let locale = self.locale;
        let dark = th.mode == crate::theme::Mode::Dark;

        let data = {
            let model = self.model.read(cx);
            model.card(id).map(|card| {
                let target = model.state.as_ref().and_then(|s| s.target);
                let activity = if model.uninstalling.contains(id) {
                    Some(Activity::Uninstalling)
                } else {
                    model.progress.get(id).map(Activity::Op)
                };
                let news = model
                    .state
                    .as_ref()
                    .map(|s| s.news.as_slice())
                    .unwrap_or(&[]);
                let mut detail = detail_model_for(card, target, locale, dark, activity, news);
                if target == Some(hedgerow_core::Target::WindowsX64)
                    && hedgerow_backend::windows_repair_repository(&card.entry).is_some()
                    && matches!(
                        &card.view.status,
                        hedgerow_core::AppStatus::UpdateAvailable { .. }
                    )
                {
                    detail.info_rows.push((
                        t(locale, "menu.repair").into(),
                        t(locale, "repair.older_offer").into(),
                    ));
                }
                if model.progress.contains_key(id) || model.install_release(id).is_some() {
                    detail.show_active_install(model.install_release(id), news, locale);
                }
                model.restrict_app_card(&mut detail.card);
                detail.can_uninstall &= !model.open_or_uninstall_blocked(id);
                let icon_picture = model.picture(&card.entry.icon_url).cloned();
                let shots: Vec<(Picture, String)> = detail
                    .screenshots
                    .iter()
                    .filter_map(|(url, alt)| Some((model.picture(url).cloned()?, alt.clone())))
                    .collect();
                (detail, icon_picture, shots)
            })
        };

        // Back goes to the page the app was opened from.
        let back_to = self.back_to.clone();
        let back_name = t(
            locale,
            match back_to {
                Page::Home => "nav.home",
                Page::Updates => "nav.updates",
                Page::Settings => "nav.settings",
                _ => "nav.all_apps",
            },
        );
        let back = div()
            .id("detail-back")
            .role(Role::Link)
            .aria_label(tf(locale, "detail.back_to", &[("page", back_name)]))
            .focusable()
            .tab_stop(true)
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(th.link)
            .cursor_pointer()
            .hover(|s| s.text_color(th.link_hover))
            .focus_visible(|s| s.underline())
            .child(icon("icons/chevron-left.svg", 14.0, th.link))
            .child(back_name)
            .on_click(cx.listener(move |this, _, _, cx| this.go(back_to.clone(), cx)));

        let Some((detail, icon_picture, shots)) = data else {
            return div()
                .flex_1()
                .p(px(PAD))
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(back)
                .child(
                    div()
                        .text_color(th.text_secondary)
                        .child(t(locale, "detail.not_found")),
                )
                .into_any_element();
        };
        let card = detail.card.clone();
        let app_id = card.id.clone();

        let primary = card.primary.clone().map(|p| {
            let target = app_id.clone();
            let mut b = button(
                ElementId::Name(SharedString::from(format!("detail-primary-{app_id}"))),
                p.label.clone(),
                ButtonKind::Primary,
                p.enabled,
                44.0,
                &th,
            )
            .px(px(28.0));
            if p.enabled {
                b = b.on_click(cx.listener(move |this, _, _, cx| {
                    this.on_rendered_primary(&target, &p, false, cx);
                }));
            }
            b
        });

        let badge = |text: String| {
            div()
                .px(px(10.0))
                .py(px(4.0))
                .rounded_full()
                .bg(th.line)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(th.text_secondary)
                .child(text)
        };

        let header = div()
            .px(px(PAD))
            .pt(px(20.0))
            .pb(px(26.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .bg(th.hero())
            .border_b_1()
            .border_color(th.line)
            .child(back)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(22.0))
                    .child(app_icon(
                        icon_picture.as_ref(),
                        &card.title,
                        104.0,
                        24.0,
                        &th,
                    ))
                    .child(
                        div()
                            .flex_1()
                            // Wrap the actions onto their own row before the text gets squeezed.
                            .min_w(px(280.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("detail-title")
                                    .role(Role::Heading)
                                    .aria_level(1)
                                    .aria_label(card.title.clone())
                                    .text_size(px(34.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(card.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .text_color(th.text_secondary)
                                    .child(card.summary.clone()),
                            )
                            .child(if let Some(progress) = &card.progress {
                                div()
                                    .mt(px(6.0))
                                    .debug_selector(|| "detail-progress".into())
                                    .w_full()
                                    .max_w(px(360.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(status_line(&card, &th))
                                    .child(progress_bar(
                                        "detail-progress",
                                        t(locale, "dl.progress"),
                                        progress.fraction,
                                        5.0,
                                        &th,
                                    ))
                                    .into_any_element()
                            } else {
                                div()
                                    .mt(px(6.0))
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .children(detail.badges.iter().cloned().map(badge))
                                    .into_any_element()
                            })
                            .when_some(
                                card.progress.is_none().then(|| card.note.clone()).flatten(),
                                |d, note| {
                                    d.child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(th.text_secondary)
                                            .child(note),
                                    )
                                },
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_none()
                            .debug_selector(|| "detail-actions".into())
                            .children(primary)
                            .child(
                                more_button(&cx.entity().downgrade(), &card, locale, &th)
                                    .track_focus(&self.detail_menu_focus)
                                    .debug_selector(|| "detail-more".into()),
                            ),
                    ),
            );

        // The left column: screenshots and the text about the app.
        let viewport: f32 = window.viewport_size().width.into();
        let left = viewport - SIDEBAR_WIDTH - 2.0 * PAD - ASIDE_WIDTH - 28.0;
        let shown: Vec<_> = shots.into_iter().take(2).collect();
        let shot_width = if shown.len() > 1 {
            (left - 14.0) / 2.0
        } else {
            (left * 0.7).min(560.0)
        }
        .max(160.0);
        let screenshots =
            div()
                .flex()
                .gap(px(14.0))
                .children(shown.into_iter().map(|(picture, alt)| {
                    div()
                        .w(px(shot_width))
                        .h(px(SHOT_HEIGHT))
                        .flex_none()
                        .rounded(px(14.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(th.line_strong())
                        .child(picture_top_left(
                            &picture,
                            shot_width,
                            SHOT_HEIGHT,
                            13.0,
                            alt,
                        ))
                }));
        let whats_new = detail.whats_new.clone().map(|news| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.0))
                        .child(
                            div()
                                .id("detail-whats-new")
                                .role(Role::Heading)
                                .aria_level(2)
                                .aria_label(t(locale, "detail.whats_new"))
                                .text_size(px(18.0))
                                .font_weight(FontWeight::BOLD)
                                .child(t(locale, "detail.whats_new")),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(th.text_secondary)
                                .child(news.date),
                        ),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(news.title),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .line_height(px(21.0))
                        .text_color(with_alpha(th.text, 0.86))
                        .child(news.text),
                )
        });
        let about = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .id("detail-about")
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(t(locale, "detail.description"))
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .child(t(locale, "detail.description")),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .line_height(px(21.0))
                    .text_color(with_alpha(th.text, 0.86))
                    .child(detail.description.clone()),
            );

        let rows = detail
            .info_rows
            .iter()
            .enumerate()
            .map(|(i, (label, value))| {
                let last = i + 1 == detail.info_rows.len();
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.0))
                    .when(label == t(locale, "detail.location"), |d| {
                        d.flex_col().gap(px(4.0))
                    })
                    .py(px(11.0))
                    .text_size(px(13.0))
                    .when(!last, |d| d.border_b_1().border_color(th.line))
                    .child(div().text_color(th.text_secondary).child(label.clone()))
                    .child(
                        div()
                            .min_w_0()
                            .when(label != t(locale, "detail.location"), |d| d.text_right())
                            .child(value.clone()),
                    )
            });
        let panel = |children: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .rounded(px(16.0))
                .bg(th.card)
                .border_1()
                .border_color(th.line)
                .children(children)
        };
        let signature = div()
            .flex()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(14.0))
            .rounded(px(16.0))
            .bg(th.card)
            .border_1()
            .border_color(th.line)
            .child(
                div()
                    .mt(px(1.0))
                    .child(icon("icons/shield-check.svg", 20.0, th.ok)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .text_size(px(13.0))
                    .line_height(px(19.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(locale, "detail.signature.title")),
                    )
                    .child(
                        div()
                            .text_color(th.text_secondary)
                            .child(t(locale, "detail.signature.text")),
                    ),
            );

        let website_id = app_id.clone();
        let website = div()
            .id("detail-website")
            .role(Role::Link)
            .aria_label(t(locale, "detail.website"))
            .focusable()
            .tab_stop(true)
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .rounded(px(11.0))
            .border_1()
            .border_color(th.line_strong())
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(th.line))
            .focus_visible(|s| s.border_2().border_color(th.brand))
            .child(t(locale, "detail.website"))
            .child(icon("icons/external.svg", 13.0, th.text))
            .on_click(cx.listener(move |this, _, _, cx| this.on_open_website(&website_id, cx)));

        let uninstall = detail.can_uninstall.then(|| {
            let target = app_id.clone();
            button(
                "detail-uninstall",
                t(locale, "detail.uninstall"),
                ButtonKind::Danger,
                true,
                40.0,
                &th,
            )
            .w_full()
            .on_click(cx.listener(move |this, _, _, cx| this.on_uninstall_requested(&target, cx)))
        });

        let aside = div()
            .w(px(ASIDE_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(panel(vec![div()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element()]))
            .child(signature)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(website)
                    .children(uninstall),
            );

        div()
            .id(ElementId::Name(SharedString::from(format!(
                "page-{app_id}"
            ))))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(header)
            .children(self.render_repair_notice(id, cx))
            .when_some(crate::favorites::contains(id, cx), |page, favorite| {
                let id = id.clone();
                page.child(
                    div().px(px(PAD)).pt(px(12.0)).child(
                        button(
                            "detail-favorite",
                            t(
                                locale,
                                if favorite {
                                    "favorites.remove"
                                } else {
                                    "favorites.add"
                                },
                            ),
                            ButtonKind::Plain,
                            true,
                            36.0,
                            &th,
                        )
                        .debug_selector(|| "detail-favorite".into())
                        .on_click(cx.listener(move |root, _, _, cx| {
                            if let Err(error) = crate::favorites::toggle(&id, cx) {
                                eprintln!("hedgerow: {error}");
                                root.model.update(cx, |model, cx| {
                                    model.push_toast(t(locale, "favorites.error").into(), cx);
                                });
                            }
                            cx.notify();
                        })),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(28.0))
                    .px(px(PAD))
                    .py(px(24.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(22.0))
                            .child(screenshots)
                            .children(whats_new)
                            .child(about),
                    )
                    .child(aside),
            )
            .into_any_element()
    }
}

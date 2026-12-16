//! The news banner: a carousel on light "paper" with a drawing of nature, the same in both
//! themes. It goes on by itself every seven seconds until the user uses a button, and does not
//! move by itself at all when the system asks for less movement.

use gpui::{
    div, img, prelude::*, px, Context, ElementId, FontWeight, IntoElement, Role, SharedString,
};
use hedgerow_backend::Command;
use hedgerow_ui_model::{news_slides, t, tf, welcome_slide, NewsAction, NewsSlide};

use super::components::icon;
use super::root::RootView;
use crate::theme::{paper, with_alpha};

/// The height of the banner.
pub const NEWS_HEIGHT: f32 = 172.0;

impl RootView {
    /// The slides to show: the news of the catalog, or a welcome with the drawing of the hedge.
    fn slides(&self, cx: &gpui::App) -> Vec<NewsSlide> {
        let model = self.model.read(cx);
        let slides = model
            .state
            .as_ref()
            .map(|s| news_slides(&s.news, &s.apps, self.locale))
            .unwrap_or_default();
        if slides.is_empty() {
            vec![welcome_slide(self.locale)]
        } else {
            slides
        }
    }

    pub(crate) fn render_news(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let p = paper();
        let slides = self.slides(cx);
        let count = slides.len();
        let index = self.carousel.index.min(count - 1);
        let slide = slides[index].clone();
        let picture = slide
            .illustration
            .as_ref()
            .and_then(|url| self.model.read(cx).picture(url).cloned());

        let arrow_button = |id: &'static str, label: &'static str, path: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .size(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(with_alpha(p.title, 0.18))
                .bg(gpui::rgba(0xffffffb3))
                .cursor_pointer()
                .hover(|s| s.bg(gpui::rgba(0xffffffff)))
                .focus_visible(|s| s.border_2().border_color(p.accent))
                .child(icon(path, 14.0, p.title))
        };

        let cta = slide.cta.clone().map(|(label, action)| {
            div()
                .id("news-cta")
                .debug_selector(|| "news-cta".into())
                .role(Role::Link)
                .aria_label(label.clone())
                .focusable()
                .tab_stop(true)
                .mt(px(2.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.accent)
                .cursor_pointer()
                .focus_visible(|s| s.underline())
                .hover(|s| s.underline())
                .child(label)
                .child(icon("icons/arrow-right.svg", 15.0, p.accent))
                .on_click(cx.listener(move |this, _, _, cx| match &action {
                    NewsAction::OpenApp(id) => this.on_open_detail(id, cx),
                    NewsAction::OpenLink(url) => this.send(Command::OpenLink(url.clone()), cx),
                }))
        });

        let dots = (0..count).map(|k| {
            let on = k == index;
            div()
                .id(ElementId::Name(SharedString::from(format!("news-dot-{k}"))))
                .role(Role::Button)
                .aria_label(tf(
                    locale,
                    "news.dot",
                    &[("n", &(k + 1).to_string()), ("title", &slides[k].title)],
                ))
                .focusable()
                .tab_stop(true)
                .h(px(8.0))
                .w(px(if on { 22.0 } else { 8.0 }))
                .rounded_full()
                .bg(if on {
                    p.accent
                } else {
                    with_alpha(p.accent, 0.3)
                })
                .cursor_pointer()
                .focus_visible(|s| s.border_1().border_color(p.title))
                .on_click(cx.listener(move |this, _, _, cx| this.on_carousel_goto(k, cx)))
        });

        div()
            .id("news")
            // The banner stands still while the pointer or the keyboard is in it.
            .track_focus(&self.news_focus)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.carousel.hover = *hovered;
                cx.notify();
            }))
            .role(Role::Region)
            .aria_label(t(locale, "news.region"))
            .relative()
            .w_full()
            .h(px(NEWS_HEIGHT))
            .flex_none()
            .overflow_hidden()
            .rounded(px(18.0))
            .bg(p.background)
            .border_1()
            .border_color(p.border)
            .text_color(p.title)
            .when_some(picture, |d, picture| {
                d.child(
                    div().absolute().right(px(16.0)).top(px(6.0)).child(
                        img(picture.image.clone())
                            .h(px(160.0))
                            .flex_none()
                            .role(Role::Image),
                    ),
                )
            })
            .child(
                div()
                    .px(px(32.0))
                    .pt(px(22.0))
                    .max_w(px(520.0))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.accent)
                            .truncate()
                            .child(slide.eyebrow.clone()),
                    )
                    .child(
                        div()
                            .id("news-title")
                            .role(Role::Heading)
                            .aria_level(2)
                            .aria_label(slide.title.clone())
                            .text_size(px(24.0))
                            .line_height(px(30.0))
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(slide.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .line_height(px(20.0))
                            .text_color(p.body)
                            .line_clamp(2)
                            .child(slide.text.clone()),
                    )
                    .children(cta),
            )
            .when(count > 1, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(32.0))
                        .bottom(px(14.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .children(dots),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(14.0))
                        .bottom(px(12.0))
                        .flex()
                        .gap(px(6.0))
                        .child(
                            arrow_button(
                                "news-prev",
                                t(locale, "news.prev"),
                                "icons/chevron-left.svg",
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.on_carousel_step(-1, cx))),
                        )
                        .child(
                            arrow_button(
                                "news-next",
                                t(locale, "news.next"),
                                "icons/chevron-right.svg",
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.on_carousel_step(1, cx))),
                        ),
                )
            })
    }
}

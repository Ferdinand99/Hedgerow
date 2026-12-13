//! The window's root view. For now: the title, and the empty state while the catalog loads.

use gpui::{div, prelude::*, px, svg, Context, FontWeight, Subscription, Window};
use hedgerow_ui_model::{t, tf, Locale, METRICS};

use crate::assets::FONT_FAMILY;
use crate::theme::Theme;

/// Room for the traffic lights at the left of the header on macOS.
const HEADER_LEFT_MAC: f32 = 84.0;

pub struct RootView {
    locale: Locale,
    theme: Theme,
    _appearance: Subscription,
}

impl RootView {
    pub fn new(locale: Locale, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The theme follows the system's light or dark appearance, also while the program runs.
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = Theme::resolve(window.appearance());
            cx.notify();
        });
        RootView {
            locale,
            theme: Theme::resolve(window.appearance()),
            _appearance: appearance,
        }
    }

    /// The text of the empty state.
    pub fn status_text(&self) -> &'static str {
        t(self.locale, "catalog.loading")
    }

    /// The colours the view is drawn with (read by the tests and by the smoke mode).
    #[cfg(any(test, feature = "smoke"))]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let th = self.theme;
        let [_, _, sp3, sp4, ..] = METRICS.space;
        let header_left = if cfg!(target_os = "macos") {
            HEADER_LEFT_MAC
        } else {
            sp4
        };

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.0))
            .pl(px(header_left))
            .pr(px(sp4))
            .border_b_1()
            .border_color(th.line)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(15.0))
            .child(t(self.locale, "app.name"));

        let empty_state = div()
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(sp3))
            .child(
                svg()
                    .path("icons/refresh.svg")
                    .size(px(24.0))
                    .flex_none()
                    .text_color(th.text_secondary),
            )
            .child(
                div()
                    .text_color(th.text_secondary)
                    .child(self.status_text()),
            );

        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(32.0))
            .px(px(sp4))
            .text_size(px(12.0))
            .text_color(th.text_secondary)
            .child(tf(
                self.locale,
                "about.version",
                &[("version", env!("CARGO_PKG_VERSION"))],
            ));

        div()
            .id("root")
            .size_full()
            .flex()
            .flex_col()
            .bg(th.bg)
            .text_color(th.text)
            .font_family(FONT_FAMILY)
            .text_size(px(14.0))
            .child(header)
            .child(empty_state)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use hedgerow_ui_model::Locale;

    use super::*;
    use crate::theme::Mode;

    #[gpui::test]
    fn root_shows_loading_text(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|w, cx| RootView::new(Locale::En, w, cx));
        view.read_with(cx, |v, _| {
            assert_eq!(v.status_text(), "Loading the catalog…")
        });
    }

    #[gpui::test]
    fn root_shows_norwegian_text(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|w, cx| RootView::new(Locale::Nb, w, cx));
        view.read_with(cx, |v, _| assert_eq!(v.status_text(), "Henter katalog …"));
    }

    #[gpui::test]
    fn root_follows_the_window_appearance(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|w, cx| RootView::new(Locale::En, w, cx));
        // The test platform's windows are light.
        view.read_with(cx, |v, _| assert_eq!(v.theme().mode, Mode::Light));
    }
}

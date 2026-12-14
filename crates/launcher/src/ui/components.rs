//! The small parts that the pages are made of: buttons, the progress line, icons and pictures.

use std::time::Duration;

use gpui::{
    div, img, prelude::*, px, relative, svg, Animation, AnimationExt as _, AnyElement, Div,
    ElementId, ObjectFit, Rgba, Role, SharedString, Stateful, Svg, Window,
};

use crate::model::Picture;
use crate::theme::{with_alpha, Theme};

/// A line icon of the built-in set, coloured like text.
pub fn icon(path: &'static str, size: f32, color: Rgba) -> Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(color)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The brand colour: the one main thing to do.
    Primary,
    /// An outline.
    Plain,
    /// An outline in the colour of a risky action.
    Danger,
}

/// The colour of a risky action on the dark and on the light ground.
pub fn danger_color(th: &Theme) -> Rgba {
    match th.mode {
        crate::theme::Mode::Dark => gpui::rgba(0xff6961ff),
        crate::theme::Mode::Light => gpui::rgba(0xc4291fff),
    }
}

/// A text button. The caller adds `on_click` (a button that can not be used gets none and is
/// drawn dim). It is a tab stop, and Enter and Space press it.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    enabled: bool,
    height: f32,
    th: &Theme,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    // On the brand fill of a main button the ring is the colour of the text on it.
    let ring = th.focus_ring(kind == ButtonKind::Primary);
    let base = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(height))
        .px(px(22.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(11.0))
        .border_1()
        .text_size(px(15.0))
        .font_weight(gpui::FontWeight::BOLD)
        .whitespace_nowrap();
    let styled = match kind {
        ButtonKind::Primary => base
            .bg(th.brand)
            .border_color(th.brand)
            .text_color(th.on_brand)
            .when(enabled, |b| {
                b.hover(|s| s.bg(th.link_hover).border_color(th.link_hover))
            }),
        ButtonKind::Plain => base
            .border_color(th.line_strong())
            .text_color(th.text)
            .text_size(px(14.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .when(enabled, |b| b.hover(|s| s.bg(th.line))),
        ButtonKind::Danger => base
            .border_color(with_alpha(danger_color(th), 0.4))
            .text_color(danger_color(th))
            .text_size(px(14.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .when(enabled, |b| {
                b.hover(|s| s.bg(with_alpha(danger_color(th), 0.1)))
            }),
    };
    if enabled {
        styled
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .focus_visible(move |s| s.border_2().border_color(ring))
            .child(label)
    } else {
        styled.opacity(0.45).child(label)
    }
}

/// A small text button as wide as the box it is in, for the narrow side menu. The label may
/// break into two lines. Otherwise it is made and used like [`button`].
pub fn compact_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    enabled: bool,
    th: &Theme,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let ring = th.focus_ring(kind == ButtonKind::Primary);
    let base = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .w_full()
        .min_h(px(34.0))
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(10.0))
        .border_1()
        .text_center()
        .text_size(px(13.0))
        .line_height(px(17.0))
        .font_weight(gpui::FontWeight::BOLD);
    let styled = match kind {
        ButtonKind::Primary => base
            .bg(th.brand)
            .border_color(th.brand)
            .text_color(th.on_brand)
            .when(enabled, |b| {
                b.hover(|s| s.bg(th.link_hover).border_color(th.link_hover))
            }),
        ButtonKind::Plain | ButtonKind::Danger => base
            .border_color(th.line_strong())
            .text_color(th.text)
            .when(enabled, |b| b.hover(|s| s.bg(th.line))),
    };
    if enabled {
        styled
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .focus_visible(move |s| s.border_2().border_color(ring))
            .child(label)
    } else {
        styled.opacity(0.45).child(label)
    }
}

/// A square button with an icon (the "..." of a card, the cross of the download bar).
pub fn icon_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_path: &'static str,
    icon_size: f32,
    size: f32,
    radius: f32,
    th: &Theme,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let ring = th.focus_ring(false);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .size(px(size))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .border_1()
        .border_color(th.line_strong())
        .text_color(th.text)
        .cursor_pointer()
        .hover(|s| s.bg(th.line))
        .focusable()
        .tab_stop(true)
        .focus_visible(move |s| s.border_2().border_color(ring))
        .child(icon(icon_path, icon_size, th.text))
}

/// The line that fills while something is downloaded, or slides back and forth while the end is
/// not known. With reduced motion the unknown one stands still at the start of its movement (the
/// first 35 % of the line). The value is in the label for a screen reader.
pub fn progress_bar(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    fraction: Option<f32>,
    height: f32,
    th: &Theme,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let label: SharedString = match fraction {
        Some(f) => format!(
            "{} · {} %",
            label.into(),
            (f.clamp(0.0, 1.0) * 100.0).floor() as u32
        )
        .into(),
        None => label.into(),
    };
    let track = div()
        .id(id.clone())
        .role(Role::ProgressIndicator)
        .aria_label(label)
        .when_some(fraction, |d, f| {
            d.aria_numeric_value((f.clamp(0.0, 1.0) * 100.0).floor() as f64)
                .aria_min_numeric_value(0.0)
                .aria_max_numeric_value(100.0)
        })
        .h(px(height))
        .w_full()
        .flex()
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(th.progress_track());
    match fraction {
        Some(f) => track.child(
            div()
                .h_full()
                .w(relative(f.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(th.brand),
        ),
        None => {
            let brand = th.brand;
            track.child(
                div()
                    .h_full()
                    .w(relative(0.35))
                    .rounded_full()
                    .bg(brand)
                    .with_animation(
                        SharedString::from(format!("{id}-slide")),
                        Animation::new(Duration::from_millis(1400)).repeat(),
                        |bar, delta| {
                            // Out and back: 0 to 0.65 of the track and then home again.
                            let phase = if delta < 0.5 {
                                delta * 2.0
                            } else {
                                (1.0 - delta) * 2.0
                            };
                            bar.ml(relative(0.65 * phase))
                        },
                    ),
            )
        }
    }
}

/// A round dot of a status colour.
pub fn dot(color: Rgba, size: f32) -> Div {
    div().size(px(size)).flex_none().rounded_full().bg(color)
}

/// The icon of an app, or the first letter of its name on a tile while the picture is on its way.
pub fn app_icon(
    picture: Option<&Picture>,
    name: &str,
    size: f32,
    radius: f32,
    th: &Theme,
) -> AnyElement {
    match picture {
        Some(p) => img(p.image.clone())
            .size(px(size))
            .flex_none()
            .rounded(px(radius))
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => div()
            .size(px(size))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(radius))
            .bg(th.brand_soft)
            .text_color(th.link)
            .text_size(px(size * 0.45))
            .font_weight(gpui::FontWeight::BOLD)
            .child(name.chars().next().map(String::from).unwrap_or_default())
            .into_any_element(),
    }
}

/// A picture that fills a box of `width` x `height`, anchored at its top left corner and cut off
/// at the right and the bottom (the way the screenshots of the cards are shown). A picture whose
/// shape is not known is scaled to cover the box instead.
pub fn picture_top_left(
    picture: &Picture,
    width: f32,
    height: f32,
    top_radius: f32,
    alt: impl Into<SharedString>,
) -> AnyElement {
    let frame = div()
        .id("picture")
        .role(Role::Image)
        .aria_label(alt)
        .w_full()
        .h(px(height))
        .flex_none()
        .overflow_hidden();
    match picture.aspect {
        Some(aspect) => {
            // Wide enough to fill the box, and no shorter than the box.
            let (w, h) = if width / aspect >= height {
                (width, width / aspect)
            } else {
                (height * aspect, height)
            };
            frame
                .child(
                    img(picture.image.clone())
                        .w(px(w))
                        .h(px(h))
                        .flex_none()
                        .rounded_t(px(top_radius)),
                )
                .into_any_element()
        }
        None => frame
            .child(
                img(picture.image.clone())
                    .size_full()
                    .rounded_t(px(top_radius))
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element(),
    }
}

/// Whether the window is wide enough for two cards side by side (each at least 430 px).
pub fn two_columns(window: &Window) -> bool {
    window.viewport_size().width >= px(1170.0)
}

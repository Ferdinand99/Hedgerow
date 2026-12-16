//! Native input, hit testing and painting share one shaped line and one scroll offset.
use std::ops::Range;

use gpui::{
    canvas, fill, point, prelude::*, px, Bounds, ClipboardItem, Context, ElementInputHandler,
    EntityInputHandler, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    ShapedLine, SharedString, TextAlign, TextRun, UTF16Selection, Window,
};
use hedgerow_ui_model::{search::Step, t};

use super::root::RootView;

pub(crate) struct Layout {
    line: ShapedLine,
    bounds: Bounds<Pixels>,
    scroll: Pixels,
}

impl Layout {
    fn x(&self, index: usize) -> Pixels {
        self.bounds.left() + self.line.x_for_index(index) - self.scroll
    }

    fn rect(&self, range: Range<usize>) -> Bounds<Pixels> {
        let a = self.x(range.start);
        let b = self.x(range.end);
        Bounds::from_corners(
            point(a.min(b), self.bounds.top()),
            point(a.max(b), self.bounds.bottom()),
        )
    }
}

impl RootView {
    pub(super) fn search_line(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let root = cx.entity();
        let theme = self.theme;
        let focus = self.search_focus.clone();
        let empty = self.query.text().is_empty();
        let text = SharedString::from(if empty {
            t(self.locale, "search.placeholder").to_owned()
        } else {
            self.query.text().to_owned()
        });
        let selection = self.query.selection();
        let caret = self.query.caret();
        let marked = self.query.marked();
        let scroll = self.search_layout.as_ref().map_or(px(0.), |l| l.scroll);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, root.clone()), cx);
                let style = window.text_style();
                let run = TextRun {
                    len: text.len(),
                    font: style.font(),
                    color: if empty { theme.text_muted } else { theme.text }.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    text,
                    style.font_size.to_pixels(window.rem_size()),
                    &[run],
                    None,
                );
                let width = (bounds.size.width - px(1.)).max(px(0.));
                let x = line.x_for_index(caret);
                let scroll = scroll
                    .min(x)
                    .max(x - width)
                    .min((line.width - width).max(px(0.)));
                let layout = Layout {
                    line,
                    bounds,
                    scroll,
                };
                let focused = focus.is_focused(window);
                if focused && !selection.is_empty() {
                    window.paint_quad(fill(layout.rect(selection.clone()), theme.brand_soft));
                }
                let _ = layout.line.paint(
                    point(bounds.left() - scroll, bounds.top()),
                    bounds.size.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                if focused {
                    if let Some(range) = marked {
                        let mut underline = layout.rect(range);
                        underline.origin.y = bounds.bottom() - px(1.);
                        underline.size.height = px(1.);
                        window.paint_quad(fill(underline, theme.brand));
                    }
                    if selection.is_empty() {
                        let mut cursor = layout.rect(selection);
                        cursor.size.width = px(1.);
                        window.paint_quad(fill(cursor, theme.brand));
                    }
                }
                root.update(cx, |view, _| view.search_layout = Some(layout));
            },
        )
        .w_full()
        .h(px(20.))
    }

    fn hit(&self, x: Pixels) -> Option<usize> {
        let layout = self.search_layout.as_ref()?;
        if self.query.text().is_empty() {
            return Some(0);
        }
        (layout.line.text.as_ref() == self.query.text()).then(|| {
            let index = layout
                .line
                .closest_index_for_x(x - layout.bounds.left() + layout.scroll);
            self.query.hit_boundary(index)
        })
    }

    pub(super) fn search_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.search_focus, cx);
        if let Some(index) = self.hit(event.position.x) {
            self.query.move_to(index, event.modifiers.shift);
            if event.click_count == 2 {
                self.query.select_word();
            } else if event.click_count > 2 {
                self.query.select(0..self.query.text().len());
            }
            // Preserve the whole initial word or line until the drag leaves it.
            // Single clicks extend from the fixed anchor, including Shift-click.
            self.search_drag_origin = Some(if event.click_count >= 2 {
                self.query.selection()
            } else {
                self.query.anchor()..self.query.anchor()
            });
            self.search_changed(window, cx);
        }
    }

    pub(super) fn search_drag(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(origin) = self.search_drag_origin.clone() else {
            return;
        };
        let Some(index) = self.hit(event.position.x) else {
            return;
        };
        if index < origin.start {
            self.query.move_to(origin.end, false);
            self.query.move_to(index, true);
        } else {
            self.query.move_to(origin.start, false);
            self.query.move_to(index.max(origin.end), true);
        }
        self.search_changed(window, cx);
    }

    pub(super) fn search_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == super::root::Page::QuickLaunch
            && self.query.text() != self.quick_selection_text
        {
            self.reset_quick_selection(cx);
        }
        window.notify_text_input_changed(&self.search_focus);
        cx.notify();
    }

    pub(super) fn on_search_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Leave character input (including AltGr) and composition to the platform.
        if event.prefer_character_input || self.query.marked().is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let m = event.keystroke.modifiers;
        if self.page == super::root::Page::QuickLaunch
            && !m.platform
            && !m.control
            && !m.alt
            && !m.shift
            && self.quick_key(key, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let mac = cfg!(target_os = "macos");
        let shortcut = if mac { m.platform } else { m.control };
        let step = if mac && m.platform {
            Step::Line
        } else if (mac && m.alt) || (!mac && m.control) {
            Step::Word
        } else {
            Step::Character
        };
        match key {
            "a" if shortcut && !m.alt => self.query.select(0..self.query.text().len()),
            "c" | "x" if shortcut && !m.alt => {
                let selection = self.query.selection();
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.query.text()[selection].to_owned(),
                    ));
                    if key == "x" {
                        self.query.delete(false, Step::Character);
                    }
                }
            }
            "v" if shortcut && !m.alt => {
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste(item, window, cx);
                }
            }
            "home" | "end" => self.query.navigate(key == "end", Step::Line, m.shift),
            "right" | "left" => self.query.navigate(key == "right", step, m.shift),
            "delete" | "backspace" => self.query.delete(key == "delete", step),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
        self.search_changed(window, cx);
    }
}

impl EntityInputHandler for RootView {
    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> gpui::TextInputConfiguration {
        gpui::TextInputConfiguration {
            input_action: gpui::TextInputAction::Search,
            ..Default::default()
        }
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes = self.query.from_utf16(range);
        *adjusted = Some(self.query.utf16(bytes.clone()));
        Some(self.query.text()[bytes].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = self.query.selection();
        Some(UTF16Selection {
            reversed: self.query.caret() < range.end,
            range: self.query.utf16(range),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.select(self.query.from_utf16(range));
        self.search_changed(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.query.text().encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.query.marked().map(|r| self.query.utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.unmark();
        self.search_changed(window, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.replace(range, text, false, None);
        self.search_changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.replace(range, text, true, selection);
        self.search_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.search_layout.as_ref()?;
        if !self.query.text().is_empty() && layout.line.text.as_ref() != self.query.text() {
            return None;
        }
        Some(layout.rect(self.query.from_utf16(range)))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.search_layout.as_ref()?.bounds.localize(&point)?;
        let index = self.hit(point.x)?;
        Some(self.query.utf16(0..index).end)
    }
}

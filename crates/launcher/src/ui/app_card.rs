//! The card of an app: a big one for the grid (screenshot, icon, name, status, main button and
//! the "..." menu) and a row for the list. It only draws a [`CardModel`]; the buttons call the
//! methods of the root view.

use gpui::{
    div, prelude::*, px, App, ClickEvent, ElementId, FocusHandle, FontWeight, IntoElement, Role,
    SharedString, WeakEntity, Window,
};
use hedgerow_backend::AppCard;
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{t, tf, CardModel, Chip, Locale, UpdateRow};

use super::components::{app_icon, button, dot, icon_button, picture_top_left, ButtonKind};
use super::root::{OpenMenu, RootView};
use crate::model::Picture;
use crate::theme::Theme;

/// How tall the screenshot on a card is.
pub const SHOT_HEIGHT: f32 = 208.0;

/// The colour of the dot before a status text.
fn dot_color(chip: Chip, th: &Theme) -> Option<gpui::Rgba> {
    match chip {
        Chip::Installed | Chip::ManagedByApp | Chip::ManagedByStore => Some(th.ok),
        Chip::UpdateAvailable => Some(th.brand),
        Chip::Unavailable | Chip::DetectionFailed => Some(th.warn),
        Chip::Checking => Some(th.text_muted),
        // A ring and not a dot: there is nothing here yet.
        Chip::NotInstalled => None,
    }
}

/// The line under the name: a dot and the status, or how far the install has come, and the note
/// that says why an app can not be had when there is one.
pub fn status_line(card: &CardModel, th: &Theme) -> gpui::Div {
    let first = match &card.progress {
        Some(progress) => div()
            .min_w_0()
            .truncate()
            .text_color(th.link)
            .font_weight(FontWeight::SEMIBOLD)
            .child(progress.label.clone()),
        None => div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_color(th.text_secondary)
            .child(match dot_color(card.chip, th) {
                Some(color) => dot(color, 8.0),
                None => div()
                    .size(px(8.0))
                    .flex_none()
                    .rounded_full()
                    .border_1()
                    .border_color(th.text_muted),
            })
            .child(div().min_w_0().truncate().child(card.chip_label.clone())),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .min_w_0()
        .text_size(px(14.0))
        .child(first)
        .when_some(card.note.clone(), |d, note| {
            d.child(
                div()
                    .text_size(px(13.0))
                    .text_color(th.text_secondary)
                    .child(note),
            )
        })
}

/// What a card needs to be drawn.
#[derive(IntoElement)]
pub struct AppCardView {
    pub root: WeakEntity<RootView>,
    pub theme: Theme,
    pub locale: Locale,
    pub card: CardModel,
    pub icon: Option<Picture>,
    pub shot: Option<(Picture, String)>,
    /// The width the card gets, for cutting the screenshot to the box.
    pub width: f32,
    pub list: bool,
    pub update: Option<UpdateRow>,
}

/// The text that names the screenshot of a card for a screen reader.
pub fn screenshot_alt(source: &AppCard, dark: bool, locale: Locale) -> String {
    source
        .entry
        .screenshots
        .iter()
        .find(|s| (s.theme == hedgerow_catalog::Theme::Dark) == dark)
        .or_else(|| source.entry.screenshots.first())
        .map(|s| match locale {
            Locale::Nb => s.alt.nb.clone(),
            Locale::En => s.alt.en.clone(),
        })
        .unwrap_or_else(|| source.entry.name.clone())
}

fn with_root(
    root: &WeakEntity<RootView>,
    id: &AppId,
    f: impl Fn(&mut RootView, &AppId, &ClickEvent, &mut gpui::Context<RootView>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let (root, id) = (root.clone(), id.clone());
    move |event, _, cx| {
        let _ = root.update(cx, |root, cx| f(root, &id, event, cx));
    }
}

pub(super) fn more_button(
    root: &WeakEntity<RootView>,
    card: &CardModel,
    locale: Locale,
    th: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let id = &card.id;
    let selector = format!("more-{id}");
    icon_button(
        ElementId::Name(SharedString::from(selector.clone())),
        tf(locale, "menu.more", &[("app", &card.title)]),
        "icons/more.svg",
        16.0,
        40.0,
        11.0,
        th,
    )
    .debug_selector(move || selector.clone())
    .on_click(with_root(root, id, |root, id, event, cx| {
        let same = root.menu.as_ref().is_some_and(|m| &m.id == id);
        root.menu = if same {
            None
        } else {
            Some(OpenMenu::new(id.clone(), event.position()))
        };
        cx.notify();
    }))
}

impl RenderOnce for AppCardView {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let th = self.theme;
        let card = &self.card;
        let id = card.id.clone();
        let locale = self.locale;
        let is_update_row = self.update.is_some();

        let primary = card.primary.clone().map(|p| {
            let element_id = ElementId::Name(SharedString::from(format!("primary-{id}")));
            let kind = ButtonKind::Primary;
            let action_id = id.clone();
            let mut b = button(element_id, p.label.clone(), kind, p.enabled, 40.0, &th)
                .debug_selector(move || format!("primary-{action_id}"))
                .when(
                    is_update_row && p.action == hedgerow_ui_model::PrimaryAction::Update,
                    |b| b.aria_label(tf(locale, "updates.action", &[("app", &card.title)])),
                );
            if p.enabled {
                let on = with_root(&self.root, &id, move |root, id, _, cx| {
                    root.on_rendered_primary(id, &p, is_update_row, cx);
                });
                b = b.on_click(on);
            }
            b
        });
        let more = more_button(&self.root, card, locale, &th);

        let icon_tile = |size: f32, inner: f32, radius: f32| {
            div()
                .size(px(size))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(radius))
                .bg(th.surface_raised)
                .child(app_icon(
                    self.icon.as_ref(),
                    &card.title,
                    inner,
                    radius - 3.0,
                    &th,
                ))
        };

        let heading = |size: f32| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .truncate()
                        .text_size(px(size))
                        .font_weight(FontWeight::BOLD)
                        .child(card.title.clone()),
                )
                .child(self.update.as_ref().map_or_else(
                    || status_line(card, &th),
                    |update| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .text_size(px(13.0))
                            .text_color(th.text_secondary)
                            .when_some(update.versions.as_ref(), |row, versions| {
                                let label = versions.label.clone();
                                row.child(
                                    div()
                                        .id("update-versions")
                                        .debug_selector(move || format!("update-versions-{label}"))
                                        .role(Role::Group)
                                        .aria_label(versions.description.clone())
                                        .child(versions.label.clone()),
                                )
                            })
                            .when_some(update.download_size.as_ref(), |row, size| {
                                let label = size.clone();
                                row.child(
                                    div()
                                        .debug_selector(move || format!("update-size-{label}"))
                                        .child(tf(locale, "updates.download", &[("size", size)])),
                                )
                            })
                            .when_some(card.progress.as_ref(), |row, progress| {
                                row.child(
                                    div()
                                        .text_color(th.link)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(progress.label.clone()),
                                )
                            })
                    },
                ))
        };

        let frame = div()
            .id(ElementId::Name(SharedString::from(format!("card-{id}"))))
            .debug_selector(move || format!("card-{id}"))
            .role(Role::Group)
            .aria_label(card.title.clone())
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(th.card)
            .border_1()
            .border_color(th.line)
            .when(card.greyed, |d| d.opacity(0.6));

        if self.list {
            return frame
                .rounded(px(14.0))
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .child(icon_tile(48.0, 40.0, 12.0))
                        .child(heading(17.0))
                        .children(primary)
                        .child(more),
                )
                .when_some(
                    self.update.as_ref().and_then(|row| row.whats_new.as_ref()),
                    |frame, news| {
                        let app = card.id.clone();
                        frame.child(
                            div()
                                .debug_selector(move || format!("update-news-{app}"))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .border_t_1()
                                .border_color(th.line)
                                .px(px(14.0))
                                .py(px(10.0))
                                .text_size(px(13.0))
                                .child(
                                    div()
                                        .id("update-whats-new")
                                        .role(Role::Heading)
                                        .aria_level(2)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(t(locale, "detail.whats_new")),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(news.title.clone()),
                                )
                                .child(
                                    div().text_color(th.text_secondary).child(news.text.clone()),
                                ),
                        )
                    },
                )
                .into_any_element();
        }

        let shot_area = div()
            .w_full()
            .h(px(SHOT_HEIGHT))
            .flex_none()
            .border_b_1()
            .border_color(th.line)
            .rounded_t(px(17.0))
            .overflow_hidden()
            .map(|area| match &self.shot {
                Some((picture, alt)) => area.child(picture_top_left(
                    picture,
                    self.width,
                    SHOT_HEIGHT,
                    17.0,
                    alt.clone(),
                )),
                None => area
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(th.surface_raised)
                    .child(div().opacity(0.7).child(app_icon(
                        self.icon.as_ref(),
                        &card.title,
                        64.0,
                        16.0,
                        &th,
                    ))),
            });

        frame
            .rounded(px(18.0))
            .child(shot_area)
            .child(
                div()
                    .px(px(18.0))
                    .py(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(icon_tile(54.0, 44.0, 14.0))
                    .child(heading(19.0))
                    .children(primary)
                    .child(more),
            )
            .into_any_element()
    }
}

/// The entries of the open menu, as buttons in a small panel.
pub fn menu_panel(
    root: WeakEntity<RootView>,
    th: Theme,
    card: &CardModel,
    handles: &[FocusHandle],
) -> impl IntoElement {
    use hedgerow_ui_model::MenuAction;
    let mut panel = div()
        .id("card-menu")
        .role(Role::Menu)
        .min_w(px(200.0))
        .p(px(6.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .rounded(px(12.0))
        .bg(th.surface_raised)
        .border_1()
        .border_color(th.line_strong())
        .shadow_lg()
        .occlude();
    for (index, item) in card.menu.iter().enumerate() {
        let (action, danger) = (item.action, item.danger);
        let id = card.id.clone();
        let weak = root.clone();
        let color = if danger {
            super::components::danger_color(&th)
        } else {
            th.text
        };
        let selector = format!("menu-{}-{action:?}", card.id);
        panel = panel.child(
            div()
                .id(ElementId::Name(SharedString::from(selector.clone())))
                .debug_selector(move || selector.clone())
                .role(Role::MenuItem)
                .aria_label(item.label.clone())
                .when_some(handles.get(index), |row, handle| row.track_focus(handle))
                .h(px(36.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .text_size(px(14.0))
                .text_color(color)
                .cursor_pointer()
                .hover(|s| s.bg(th.line))
                .border_1()
                .border_color(gpui::rgba(0x00000000))
                .focus_visible(|s| s.bg(th.brand_soft).border_color(th.brand))
                .child(item.label.clone())
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |root, cx| match action {
                        MenuAction::Open => {
                            root.menu = None;
                            root.send(hedgerow_backend::Command::Open(id.clone()), cx);
                        }
                        MenuAction::Details => root.on_open_detail(&id, cx),
                        MenuAction::Website => root.on_open_website(&id, cx),
                        MenuAction::Uninstall => root.on_uninstall_requested(&id, cx),
                        MenuAction::CheckUpdates => root.on_app_check_requested(cx),
                        MenuAction::Repair => root.on_repair_requested(&id, cx),
                        MenuAction::RepairRecovery => root.on_repair_recovery_requested(&id, cx),
                        MenuAction::Reveal => {
                            root.menu = None;
                            root.send(hedgerow_backend::Command::Reveal(id.clone()), cx);
                            cx.notify();
                        }
                    });
                }),
        );
    }
    panel
}

//! The pages with lists of apps: Home (the library and the news), All apps and Updates.

use gpui::{
    div, prelude::*, px, AnyElement, Context, ElementId, FontWeight, IntoElement, Role,
    SharedString, Window,
};
use hedgerow_backend::{AppCard, Command};
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{
    active_update_row, card_model_for, filter_apps, format, library, t, tf, update_row, CardModel,
    UpdatesStatus,
};

use super::app_card::{screenshot_alt, AppCardView};
use super::components::{button, icon, ButtonKind};
use super::root::{Page, RootView, ViewMode};
use super::sidebar::SIDEBAR_WIDTH;
use crate::actions::search_shortcut;
use crate::model::Picture;

/// The space around the page.
const PAGE_PAD_X: f32 = 32.0;
const GRID_GAP: f32 = 18.0;

/// What one card needs, read from the model so that the model can be let go of.
struct CardData {
    model: CardModel,
    source: AppCard,
    icon: Option<Picture>,
    shot: Option<Picture>,
}

impl RootView {
    /// The cards for `ids` (in that order), with their pictures.
    fn card_data(&self, ids: &[AppId], dark: bool, cx: &gpui::App) -> Vec<CardData> {
        let model = self.model.read(cx);
        let target = model.state.as_ref().and_then(|s| s.target);
        ids.iter()
            .filter_map(|id| {
                let source = model.card(id)?;
                let mut card = card_model_for(source, target, self.locale, model.activity(id));
                model.restrict_app_card(&mut card);
                let wanted = if dark {
                    hedgerow_catalog::Theme::Dark
                } else {
                    hedgerow_catalog::Theme::Light
                };
                let shot = source
                    .entry
                    .screenshots
                    .iter()
                    .find(|s| s.theme == wanted)
                    .or_else(|| source.entry.screenshots.first())
                    .and_then(|s| model.picture(&s.url).cloned());
                Some(CardData {
                    icon: model.picture(&source.entry.icon_url).cloned(),
                    model: card,
                    source: source.clone(),
                    shot,
                })
            })
            .collect()
    }

    /// The apps of the library that the search lets through.
    fn visible_library(&self, cx: &gpui::App) -> Vec<AppId> {
        let model = self.model.read(cx);
        let Some(state) = model.state.as_ref() else {
            return Vec::new();
        };
        let cards = library(state, &model.busy_apps());
        filter_apps(cards, self.query.text(), self.locale)
            .into_iter()
            .map(|c| c.entry.id.clone())
            .collect()
    }

    pub(super) fn visible_apps(&self, cx: &gpui::App) -> Vec<AppId> {
        let model = self.model.read(cx);
        let Some(state) = model.state.as_ref() else {
            return Vec::new();
        };
        filter_apps(state.apps.iter().collect(), self.query.text(), self.locale)
            .into_iter()
            .map(|c| c.entry.id.clone())
            .collect()
    }

    /// The width of one card in the grid, for cutting the screenshot to the box.
    fn card_width(&self, window: &Window, columns: usize) -> f32 {
        let viewport: f32 = window.viewport_size().width.into();
        let main = viewport - SIDEBAR_WIDTH - 2.0 * PAGE_PAD_X;
        ((main - GRID_GAP * (columns as f32 - 1.0)) / columns as f32).max(200.0)
    }

    /// The cards of `ids` as a grid of two columns (one in a narrow window) or as a list.
    fn card_collection(
        &self,
        ids: &[AppId],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dark = self.theme.mode == crate::theme::Mode::Dark;
        let data = self.card_data(ids, dark, cx);
        let list = self.view_mode == ViewMode::List;
        let columns = if list || !super::components::two_columns(window) {
            1
        } else {
            2
        };
        let width = self.card_width(window, columns);
        let root = cx.entity().downgrade();
        let views = data.into_iter().map(|d| AppCardView {
            root: root.clone(),
            theme: self.theme,
            locale: self.locale,
            shot: d
                .shot
                .map(|p| (p, screenshot_alt(&d.source, dark, self.locale))),
            card: d.model,
            icon: d.icon,
            width,
            list,
            update: None,
        });
        if list || columns == 1 {
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(if list { 10.0 } else { GRID_GAP }))
                .children(views)
                .into_any_element()
        } else {
            div()
                .grid()
                .flex_none()
                .grid_cols(2)
                .gap(px(GRID_GAP))
                .children(views)
                .into_any_element()
        }
    }

    /// The title of a page with the search field to its right.
    fn page_header(
        &self,
        title: &'static str,
        greeting: Option<&'static str>,
        with_search: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let th = self.theme;
        div()
            .flex()
            .flex_none()
            .items_start()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .when_some(greeting, |d, text| {
                        d.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(th.text_secondary)
                                .child(text),
                        )
                    })
                    .child(
                        div()
                            .id(ElementId::Name(SharedString::from(format!(
                                "title-{title}"
                            ))))
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(title)
                            .mt(px(2.0))
                            .text_size(px(28.0))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    ),
            )
            .when(with_search, |d| d.child(self.search_field(cx)))
    }

    pub(super) fn search_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let th = self.theme;
        let ring = th.brand;
        div()
            .id("search")
            .role(Role::SearchInput)
            .aria_label(t(self.locale, "search.label"))
            .track_focus(&self.search_focus)
            .aria_value(self.query.text().to_owned())
            .when_some(self.quick_accessibility_selection(cx), |field, label| {
                field.aria_description(label)
            })
            .on_key_down(cx.listener(Self::on_search_key))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::search_down))
            .on_mouse_move(cx.listener(Self::search_drag))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.search_drag_origin = None),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.search_drag_origin = None),
            )
            .w(px(260.0))
            .h(px(40.0))
            .px(px(12.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .rounded(px(11.0))
            .bg(th.card)
            .border_1()
            .border_color(th.line_strong())
            .text_size(px(13.0))
            .cursor_text()
            .focus(move |s| s.border_color(ring))
            .child(icon("icons/search.svg", 15.0, th.text_muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.search_line(cx)),
            )
            .child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(th.line_strong())
                    .text_size(px(11.0))
                    .text_color(th.text_muted)
                    .child(search_shortcut()),
            )
    }

    fn view_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let th = self.theme;
        let locale = self.locale;
        let segment = |id: &'static str, label: &'static str, path: &'static str, on: bool| {
            // On the brand fill of the selected segment the ring is the colour of its icon.
            let ring = th.focus_ring(on);
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focusable()
                .tab_stop(true)
                .w(px(34.0))
                .h(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .border_1()
                .border_color(gpui::rgba(0x00000000))
                .cursor_pointer()
                .focus_visible(move |s| s.border_2().border_color(ring))
                .when(on, |d| d.bg(th.brand))
                .when(!on, |d| d.hover(|s| s.bg(th.line)))
                .child(icon(
                    path,
                    15.0,
                    if on { th.on_brand } else { th.text_secondary },
                ))
        };
        div()
            .id("view-toggle")
            .role(Role::Group)
            .aria_label(t(locale, "view.label"))
            .flex()
            .p(px(3.0))
            .rounded(px(10.0))
            .bg(th.card)
            .border_1()
            .border_color(th.line_strong())
            .child(
                segment(
                    "view-grid",
                    t(locale, "view.grid"),
                    "icons/apps.svg",
                    self.view_mode == ViewMode::Grid,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_mode = ViewMode::Grid;
                    cx.notify();
                })),
            )
            .child(
                segment(
                    "view-list",
                    t(locale, "view.list"),
                    "icons/list.svg",
                    self.view_mode == ViewMode::List,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_mode = ViewMode::List;
                    cx.notify();
                })),
            )
    }

    /// What a page says while the backend has not said anything, or before the catalog is in.
    fn loading_state(&self, failed: bool) -> impl IntoElement {
        let th = self.theme;
        div()
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .text_color(th.text_secondary)
            .child(if failed {
                icon("icons/alert.svg", 24.0, th.warn)
            } else {
                icon("icons/refresh.svg", 24.0, th.text_secondary)
            })
            .child(if failed {
                t(self.locale, "sidebar.missing")
            } else {
                t(self.locale, "loading.title")
            })
    }

    fn empty_message(&self, text: &'static str) -> impl IntoElement {
        let th = self.theme;
        div()
            .py(px(36.0))
            .flex()
            .flex_none()
            .justify_center()
            .text_color(th.text_secondary)
            .child(text)
    }

    /// The frame of a page that scrolls.
    fn page_frame(&self, id: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .px(px(PAGE_PAD_X))
            .pt(px(24.0))
            .pb(px(18.0))
            .overflow_y_scroll()
    }

    pub(crate) fn render_home(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.model.read(cx).state.is_none() {
            return self
                .loading_state(self.model.read(cx).startup_error.is_some())
                .into_any_element();
        }
        let locale = self.locale;
        let hour = jiff::Timestamp::now()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .hour() as u8;
        let ids = self.visible_library(cx);
        let any_library = !self.library_ids(cx).is_empty();
        let th = self.theme;

        let body = if ids.is_empty() && !any_library {
            self.library_empty(cx).into_any_element()
        } else if ids.is_empty() {
            self.empty_message(t(locale, "library.no_match"))
                .into_any_element()
        } else {
            self.card_collection(&ids, window, cx)
        };

        self.page_frame("home")
            .child(self.page_header(
                t(locale, "home.title"),
                Some(format::greeting(hour, locale)),
                true,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("library-title")
                            .role(Role::Heading)
                            .aria_level(2)
                            .aria_label(t(locale, "home.library"))
                            .text_size(px(20.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(th.text)
                            .child(t(locale, "home.library")),
                    )
                    .child(self.view_toggle(cx)),
            )
            .children(self.render_favorites(cx))
            .children(self.render_personal_home(cx))
            .child(body)
            .child(self.render_news(cx))
            .into_any_element()
    }

    fn render_favorites(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let links = crate::favorites::links(self.model.read(cx), cx);
        if links.is_empty() {
            return None;
        }
        let locale = self.locale;
        let theme = self.theme;
        let count = links.len();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .id("library-favorites")
                        .role(Role::Heading)
                        .aria_level(3)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(locale, "favorites.title")),
                )
                .child(div().flex().flex_wrap().gap(px(8.0)).children(
                    links.into_iter().enumerate().map(|(index, link)| {
                        let selector = format!("favorite-{}", link.id);
                        let label = if link.can_open {
                            tf(locale, "favorites.open", &[("app", &link.title)])
                        } else {
                            tf(locale, "favorites.unavailable", &[("app", &link.title)])
                        };
                        let id = link.id.clone();
                        let open_id = id.clone();
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(4.0))
                            .child(
                                button(
                                    SharedString::from(selector.clone()),
                                    link.title.clone(),
                                    ButtonKind::Plain,
                                    link.can_open,
                                    36.0,
                                    &theme,
                                )
                                .max_w(px(360.0))
                                .truncate()
                                .aria_label(label)
                                .debug_selector(move || selector.clone())
                                .when(link.can_open, |button| {
                                    button.on_click(cx.listener(move |root, _, _, cx| {
                                        root.open_favorite(&open_id, cx)
                                    }))
                                }),
                            )
                            .children(
                                [
                                    (-1, "favorites.earlier", index > 0),
                                    (1, "favorites.later", index + 1 < count),
                                ]
                                .into_iter()
                                .filter_map(
                                    |(offset, key, enabled)| {
                                        if !enabled {
                                            return None;
                                        }
                                        let moved = id.clone();
                                        Some(
                                            button(
                                                SharedString::from(format!(
                                                    "favorite-move-{offset}-{moved}"
                                                )),
                                                t(
                                                    locale,
                                                    if offset < 0 {
                                                        "favorites.earlier_short"
                                                    } else {
                                                        "favorites.later_short"
                                                    },
                                                ),
                                                ButtonKind::Plain,
                                                true,
                                                36.0,
                                                &theme,
                                            )
                                            .aria_label(tf(locale, key, &[("app", &link.title)]))
                                            .on_click(
                                                cx.listener(move |root, _, window, cx| {
                                                    if let Err(error) = crate::favorites::move_by(
                                                        &moved, offset, cx,
                                                    ) {
                                                        eprintln!("hedgerow: {error}");
                                                        root.model.update(cx, |model, cx| {
                                                            model.push_toast(
                                                                t(root.locale, "favorites.error")
                                                                    .into(),
                                                                cx,
                                                            );
                                                        });
                                                    } else {
                                                        window.focus(&root.focus, cx);
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    },
                                ),
                            )
                            .when(link.missing, |row| {
                                let selector = format!("favorite-remove-{id}");
                                row.child(
                                    button(
                                        SharedString::from(selector.clone()),
                                        t(locale, "favorites.remove_short"),
                                        ButtonKind::Plain,
                                        true,
                                        36.0,
                                        &theme,
                                    )
                                    .aria_label(tf(
                                        locale,
                                        "favorites.remove_missing",
                                        &[("app", &link.title)],
                                    ))
                                    .debug_selector(move || selector.clone())
                                    .on_click(cx.listener(
                                        move |root, _, window, cx| {
                                            if !crate::favorites::missing(root.model.read(cx), &id)
                                            {
                                                return;
                                            }
                                            if let Err(error) = crate::favorites::remove(&id, cx) {
                                                eprintln!("hedgerow: {error}");
                                                root.model.update(cx, |model, cx| {
                                                    model.push_toast(
                                                        t(root.locale, "favorites.error").into(),
                                                        cx,
                                                    );
                                                });
                                            } else {
                                                window.focus(&root.focus, cx);
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                    }),
                ))
                .into_any_element(),
        )
    }

    fn render_personal_home(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.query.text().trim().is_empty() {
            return None;
        }
        let model = self.model.read(cx);
        let state = model.state.as_ref()?;
        let mut recent = Vec::new();
        for id in crate::personal_home::recent(cx) {
            if crate::favorites::can_open(model, id) {
                recent.push((id.clone(), model.app_name(id)));
            }
            if recent.len() == 5 {
                break;
            }
        }
        let mut news = Vec::new();
        let mut suggestions = Vec::new();
        let current_catalog = model.catalog_is_current();
        for app in &state.apps {
            let id = &app.entry.id;
            if app.install_location.is_some() {
                if let Some(item) = crate::personal_home::latest_for(state, id) {
                    if crate::personal_home::is_unread(id, item, cx) {
                        let title = match self.locale {
                            hedgerow_ui_model::Locale::En => &item.title.en,
                            hedgerow_ui_model::Locale::Nb => &item.title.nb,
                        };
                        news.push((id.clone(), format!("{} · {title}", app.entry.name)));
                    }
                }
            } else if current_catalog && app.view.actions.install && suggestions.len() < 3 {
                suggestions.push((id.clone(), app.entry.name.clone()));
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .children(
                    [
                        ("home.recent", recent, true),
                        ("home.unread", news, false),
                        ("home.suggestions", suggestions, false),
                    ]
                    .into_iter()
                    .filter(|(_, rows, _)| !rows.is_empty())
                    .map(|(key, rows, open)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id(key)
                                    .role(Role::Heading)
                                    .aria_level(3)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t(self.locale, key)),
                            )
                            .child(div().flex().flex_wrap().gap(px(8.0)).children(
                                rows.into_iter().map(|(id, title)| {
                                    button(
                                        SharedString::from(format!("{key}-{id}")),
                                        title.clone(),
                                        ButtonKind::Plain,
                                        true,
                                        36.0,
                                        &self.theme,
                                    )
                                    .max_w(px(360.0))
                                    .truncate()
                                    .aria_label(title)
                                    .on_click(cx.listener(
                                        move |root, _, _, cx| {
                                            if open {
                                                if crate::favorites::can_open(
                                                    root.model.read(cx),
                                                    &id,
                                                ) {
                                                    root.send(Command::Open(id.clone()), cx);
                                                }
                                            } else if root.model.read(cx).card(&id).is_some() {
                                                root.on_open_detail(&id, cx);
                                            }
                                        },
                                    ))
                                }),
                            ))
                    }),
                )
                .into_any_element(),
        )
    }

    /// The first start: nothing is installed yet.
    fn library_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let th = self.theme;
        let locale = self.locale;
        div()
            .py(px(28.0))
            .px(px(24.0))
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .rounded(px(18.0))
            .border_1()
            .border_color(th.line_strong())
            .bg(th.card)
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(locale, "library.empty.title")),
            )
            .child(
                div()
                    .text_color(th.text_secondary)
                    .child(t(locale, "library.empty.text")),
            )
            .child(
                div().mt(px(8.0)).child(
                    button(
                        "library-empty-button",
                        t(locale, "library.empty.button"),
                        ButtonKind::Primary,
                        true,
                        40.0,
                        &th,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::AllApps, cx))),
                ),
            )
    }

    fn batch_installable(card: &AppCard) -> bool {
        card.view.actions.install
            && card
                .view
                .latest
                .as_ref()
                .is_none_or(|latest| latest == &card.entry.latest_version)
    }

    fn selected_installs(
        &self,
        cx: &gpui::App,
    ) -> Option<(Vec<hedgerow_backend::InstallApproval>, Option<u64>)> {
        let model = self.model.read(cx);
        let state = model.state.as_ref()?;
        if !model.catalog_is_current() || self.install_selection.is_empty() {
            return None;
        }
        let mut total = Some(0u64);
        let mut apps = Vec::with_capacity(self.install_selection.len());
        for id in &self.install_selection {
            let app = model
                .card(id)
                .filter(|card| Self::batch_installable(card))?;
            let approval =
                hedgerow_backend::InstallApproval::from_entry(&app.entry, state.target?)?;
            total = total.and_then(|sum| sum.checked_add(approval.download_bytes?));
            apps.push(approval);
        }
        Some((apps, total))
    }

    pub(super) fn apply_install_selection(
        &mut self,
        approved: &[hedgerow_backend::InstallApproval],
        cx: &mut Context<Self>,
    ) {
        self.close_sheet(cx);
        if self.model.read(cx).can_start_update_queue()
            && self
                .selected_installs(cx)
                .is_some_and(|(current, _)| current.as_slice() == approved)
        {
            self.send(Command::StartInstalls(approved.to_vec()), cx);
            self.install_selection.clear();
        } else {
            self.model.update(cx, |model, cx| {
                model.push_toast(t(self.locale, "queue.offer_changed").into(), cx);
            });
        }
    }

    fn render_install_selection(&self, ids: &[AppId], cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let candidates = ids
            .iter()
            .chain(self.install_selection.iter().filter(|id| !ids.contains(id)))
            .filter_map(|id| {
                let selected = self.install_selection.contains(id);
                let available = model.card(id).is_some_and(Self::batch_installable);
                (selected || available).then(|| (id.clone(), model.app_name(id), selected))
            })
            .collect::<Vec<_>>();
        let plan = self.selected_installs(cx);
        let total = plan.as_ref().and_then(|(_, total)| *total);
        let size = total.map_or_else(
            || t(self.locale, "detail.unknown").to_owned(),
            |bytes| format::bytes_label(bytes, self.locale),
        );
        let enabled = plan.is_some() && model.can_start_update_queue();
        let locale = self.locale;
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(!candidates.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("batch-install-heading")
                        .role(Role::Heading)
                        .aria_level(2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(locale, "install_queue.select")),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .children(candidates.into_iter().map(|(id, name, selected)| {
                        let key = if selected {
                            "install_queue.unselect"
                        } else {
                            "install_queue.mark"
                        };
                        let selector = format!("batch-mark-{id}");
                        button(
                            SharedString::from(selector.clone()),
                            tf(locale, key, &[("app", &name)]),
                            ButtonKind::Plain,
                            true,
                            36.0,
                            &self.theme,
                        )
                        .debug_selector(move || selector.clone())
                        .aria_toggled(if selected {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .on_click(cx.listener(move |root, _, _, cx| {
                            if !root.install_selection.remove(&id)
                                && root
                                    .model
                                    .read(cx)
                                    .card(&id)
                                    .is_some_and(Self::batch_installable)
                            {
                                root.install_selection.insert(id.clone());
                            }
                            cx.notify();
                        }))
                    })),
            )
            .when(!self.install_selection.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(tf(locale, "install_queue.size", &[("size", &size)]))
                        .child(
                            button(
                                "batch-review",
                                t(locale, "install_queue.review"),
                                ButtonKind::Primary,
                                enabled,
                                36.0,
                                &self.theme,
                            )
                            .debug_selector(|| "batch-review".into())
                            .when(enabled, |button| {
                                button.on_click(cx.listener(move |root, _, _, cx| {
                                    if let Some((apps, total)) = root.selected_installs(cx) {
                                        let size = total.map_or_else(
                                            || t(root.locale, "detail.unknown").to_owned(),
                                            |bytes| format::bytes_label(bytes, root.locale),
                                        );
                                        root.model.update(cx, |model, cx| {
                                            model.sheet =
                                                Some(crate::model::Sheet::ConfirmInstalls {
                                                    apps,
                                                    size,
                                                });
                                            cx.notify();
                                        });
                                    }
                                }))
                            }),
                        ),
                )
            })
            .into_any_element()
    }

    pub(crate) fn render_all_apps(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.model.read(cx).state.is_none() {
            return self
                .loading_state(self.model.read(cx).startup_error.is_some())
                .into_any_element();
        }
        let locale = self.locale;
        let ids = self.visible_apps(cx);
        let th = self.theme;
        let body = if ids.is_empty() {
            self.empty_message(t(locale, "library.no_match"))
                .into_any_element()
        } else {
            self.card_collection(&ids, window, cx)
        };
        self.page_frame("all-apps")
            .child(self.page_header(t(locale, "apps.title"), None, true, cx))
            .child(self.render_install_selection(&ids, cx))
            .children(self.render_update_queue(true, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .text_color(th.text)
                    .child(self.view_toggle(cx)),
            )
            .child(body)
            .into_any_element()
    }

    pub(crate) fn render_updates(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let root = cx.entity().downgrade();
        let width = self.card_width(window, 1);
        let (
            offers,
            active,
            managed_elsewhere,
            summary,
            status,
            last_success,
            approved,
            can_start,
            queue_busy,
        ) = {
            let model = self.model.read(cx);
            let updates = model.app_updates();
            let state = model.state.as_ref();
            let target = state.and_then(|s| s.target);
            let news = state.map_or(&[][..], |s| s.news.as_slice());
            let is_active = |source: &AppCard| model.update_in_progress(&source.entry.id);
            let row = |source: &AppCard, update, active| {
                let mut card =
                    card_model_for(source, target, locale, model.activity(&source.entry.id));
                model.restrict_app_card(&mut card);
                if active {
                    card.primary = None;
                }
                AppCardView {
                    root: root.clone(),
                    theme: self.theme,
                    locale,
                    card,
                    icon: model.picture(&source.entry.icon_url).cloned(),
                    shot: None,
                    width,
                    list: true,
                    update,
                }
            };
            let busy = model.busy_for_updates();
            (
                updates
                    .apps
                    .iter()
                    .copied()
                    .filter(|source| !is_active(source))
                    .map(|source| row(source, update_row(source, target, news, locale), false))
                    .collect::<Vec<_>>(),
                state
                    .into_iter()
                    .flat_map(|state| &state.apps)
                    .filter(|source| is_active(source))
                    .map(|source| {
                        let id = &source.entry.id;
                        let update = active_update_row(id, model.install_release(id), news, locale);
                        row(source, Some(update), true)
                    })
                    .collect::<Vec<_>>(),
                updates
                    .managed_elsewhere
                    .iter()
                    .copied()
                    .filter(|source| !is_active(source))
                    .map(|source| row(source, None, false))
                    .collect::<Vec<_>>(),
                updates.summary(&busy, target),
                updates.status,
                updates.last_success_text(locale),
                updates.approved_updates(&busy),
                model.can_start_update_queue(),
                model.app_commands_blocked(),
            )
        };
        let can_check = status != UpdatesStatus::Checking;
        let check = button(
            "updates-check",
            t(locale, "updates.check_now"),
            ButtonKind::Plain,
            can_check,
            36.0,
            &self.theme,
        )
        .debug_selector(|| "updates-check".into())
        .when(can_check, |b| {
            b.on_click(cx.listener(|this, _, _, cx| {
                if this.model.read(cx).app_updates().status != UpdatesStatus::Checking {
                    this.on_retry(cx);
                }
            }))
        });
        let has_rows = !offers.is_empty() || !active.is_empty();
        let queue = self.render_update_queue(false, cx);
        let show_status = match status {
            UpdatesStatus::Available => false,
            UpdatesStatus::NoInstalledApps
            | UpdatesStatus::NoneManaged
            | UpdatesStatus::UpToDate => !has_rows && !queue_busy,
            _ => true,
        };
        self.page_frame("updates")
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(self.page_header(t(locale, "updates.title"), None, false, cx))
                    .child(check),
            )
            .when_some(last_success, |page, text| {
                page.child(div().text_color(self.theme.text_secondary).child(text))
            })
            .when(summary.count != 0 && !queue_busy, |page| {
                page.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(8.0))
                        .debug_selector(|| "updates-summary".into())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(summary.text(locale))
                        .when(approved.len() > 1, |summary| {
                            let label = tf(
                                locale,
                                "queue.update_all",
                                &[("count", &approved.len().to_string())],
                            );
                            summary.child(
                                button(
                                    "queue-start",
                                    label,
                                    ButtonKind::Primary,
                                    can_start,
                                    36.0,
                                    &self.theme,
                                )
                                .debug_selector(|| "queue-start".into())
                                .when(can_start, |b| {
                                    b.on_click(cx.listener(move |view, _, _, cx| {
                                        view.send(Command::StartUpdates(approved.clone()), cx);
                                    }))
                                }),
                            )
                        }),
                )
            })
            .when(show_status, |page| {
                let text = status.text(locale);
                page.child(
                    div()
                        .debug_selector(|| "updates-status".into())
                        .child(if has_rows {
                            div()
                                .text_color(self.theme.text_secondary)
                                .when(status == UpdatesStatus::Incomplete, |message| {
                                    message
                                        .debug_selector(|| "updates-incomplete".into())
                                        .text_color(self.theme.updates_warning_text())
                                })
                                .child(text)
                                .into_any_element()
                        } else {
                            self.empty_message(text).into_any_element()
                        }),
                )
            })
            .children(queue)
            .when(has_rows, |page| {
                page.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(10.0))
                        .children(active.into_iter().chain(offers)),
                )
            })
            .when(!managed_elsewhere.is_empty(), |page| {
                page.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .id("updates-managed-elsewhere")
                                .debug_selector(|| "updates-managed-elsewhere".into())
                                .role(Role::Heading)
                                .aria_level(2)
                                .text_size(px(18.0))
                                .font_weight(FontWeight::BOLD)
                                .child(t(locale, "updates.managed_elsewhere")),
                        )
                        .children(managed_elsewhere),
                )
            })
            .into_any_element()
    }
}

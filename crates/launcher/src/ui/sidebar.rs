//! The side menu: the mark, the pages, the installed apps, and the state of the catalog.

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Rgba, Role, SharedString, Stateful,
    Window,
};
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{sidebar_status, t, SidebarStatus, UpdatesStatus};

use super::components::{app_icon, dot, icon};
use super::root::{Page, RootView};

/// The width of the side menu.
pub const SIDEBAR_WIDTH: f32 = 232.0;

impl RootView {
    pub(crate) fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let th = self.theme;
        let locale = self.locale;

        // Read what the menu shows, then let go of the model before the listeners are made.
        let (update_count, update_status, installed, status) = {
            let model = self.model.read(cx);
            let state = model.state.as_ref();
            let updates = model.app_updates();
            let busy = model.busy_apps();
            let busy_for_updates = model.busy_for_updates();
            let actionable: Vec<_> = updates.actionable_apps(&busy_for_updates).collect();
            let update_count = actionable.len();
            let installed: Vec<(AppId, String, bool, Option<crate::model::Picture>)> = state
                .map(|s| {
                    hedgerow_ui_model::library(s, &busy)
                        .into_iter()
                        .map(|c| {
                            (
                                c.entry.id.clone(),
                                c.entry.name.clone(),
                                actionable.iter().any(|app| app.entry.id == c.entry.id),
                                model.picture(&c.entry.icon_url).cloned(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let info = state.and_then(|s| s.catalog.as_ref());
            let loading =
                (state.is_none() || model.is_refreshing()) && model.startup_error.is_none();
            let status = sidebar_status(info, loading, locale);
            (update_count, updates.status, installed, status)
        };

        // On a Mac the traffic lights sit in the top left corner of the menu.
        let top_space = if cfg!(target_os = "macos") { 36.0 } else { 4.0 };

        let brand = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(6.0))
            .pb(px(20.0))
            .child(
                div()
                    .size(px(30.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.0))
                    .bg(th.brand)
                    .child(icon("icons/mark.svg", 17.0, th.on_brand)),
            )
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::BOLD)
                    .child(t(locale, "app.name")),
            );

        let page = self.page.clone();
        let mut nav = div()
            .id("nav")
            .role(Role::Navigation)
            .aria_label(t(locale, "nav.main"))
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(4.0))
            .pt(px(16.0 + top_space))
            .pb(px(18.0))
            .px(px(12.0))
            .bg(th.sidebar)
            .border_r_1()
            .border_color(th.line)
            .child(brand);

        nav = nav
            .child(
                self.nav_item(
                    "nav-home",
                    "icons/home.svg",
                    t(locale, "nav.home"),
                    page == Page::Home,
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Home, cx))),
            )
            .child(
                self.nav_item(
                    "nav-apps",
                    "icons/apps.svg",
                    t(locale, "nav.all_apps"),
                    page == Page::AllApps,
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::AllApps, cx))),
            )
            .child(
                self.nav_item(
                    "nav-updates",
                    "icons/download.svg",
                    t(locale, "nav.updates"),
                    page == Page::Updates,
                    Some(update_count).filter(|n| *n > 0),
                )
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Updates, cx))),
            )
            .when(update_status != UpdatesStatus::Available, |nav| {
                let status = update_status.text(locale);
                nav.child(
                    div()
                        .mx(px(10.0))
                        .text_size(px(11.0))
                        .text_color(th.sidebar_updates_status_text())
                        .debug_selector(|| "nav-updates-status".into())
                        .child(status),
                )
            });

        if !installed.is_empty() {
            nav = nav.child(
                div()
                    .mt(px(18.0))
                    .mb(px(6.0))
                    .mx(px(10.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(th.text_muted)
                    .child(t(locale, "nav.installed")),
            );
        }
        // The installed apps, as many as fit; the list scrolls when there are more.
        let mut list = div()
            .id("nav-installed")
            .flex()
            .flex_col()
            .gap(px(4.0))
            .min_h_0()
            .overflow_y_scroll();
        for (id, name, has_update, picture) in installed {
            let selected = page == Page::App(id.clone());
            let target = id.clone();
            list = list.child(
                self.nav_row(
                    ElementId::Name(SharedString::from(format!("nav-app-{id}"))),
                    selected,
                )
                .aria_label(name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.on_open_detail(&target, cx);
                }))
                .child(app_icon(picture.as_ref(), &name, 22.0, 6.0, &th))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(has_update, |row| {
                    row.child(
                        div()
                            .id("nav-update-dot")
                            .debug_selector(move || format!("nav-update-dot-{id}"))
                            .role(Role::Image)
                            .aria_label(t(locale, "nav.update_ready"))
                            .child(dot(th.brand, 7.0)),
                    )
                }),
            );
        }
        nav = nav.child(list);

        let self_update = self.render_self_update_pill(cx);
        let (status_kind, status_text) = status;
        let (status_icon, status_color) = match status_kind {
            SidebarStatus::Verified | SidebarStatus::VerifiedOffline => {
                ("icons/shield-check.svg", th.ok)
            }
            SidebarStatus::Problem => ("icons/shield-alert.svg", th.warn),
            SidebarStatus::Checking => ("icons/refresh.svg", th.text_secondary),
        };
        nav.child(div().flex_1()).child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(self_update)
                .child(
                    div()
                        .h(px(46.0))
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .rounded(px(12.0))
                        .bg(th.card)
                        .border_1()
                        .border_color(th.line)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon(status_icon, 18.0, status_color))
                        .child(status_text),
                )
                .child(
                    self.nav_item(
                        "nav-settings",
                        "icons/gear.svg",
                        t(locale, "nav.settings"),
                        page == Page::Settings,
                        None,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx))),
                ),
        )
    }

    /// The frame of a row of the menu: a tab stop that Enter and Space press.
    fn nav_row(&self, id: ElementId, selected: bool) -> Stateful<Div> {
        let th = self.theme;
        let ring = th.brand;
        div()
            .id(id)
            .role(Role::Link)
            .focusable()
            .tab_stop(true)
            .h(px(38.0))
            .px(px(10.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(gpui::rgba(0x00000000))
            .text_size(px(14.0))
            .cursor_pointer()
            .focus_visible(move |s| s.border_color(ring))
            .when(selected, |row| {
                row.bg(th.brand_soft)
                    .text_color(th.text)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!selected, |row| {
                row.text_color(th.text_secondary)
                    .hover(|s| s.bg(th.line).text_color(th.text))
            })
    }

    /// One of the pages in the menu: an icon, the name and perhaps a count.
    fn nav_item(
        &self,
        id: &'static str,
        icon_path: &'static str,
        label: &'static str,
        selected: bool,
        badge: Option<usize>,
    ) -> Stateful<Div> {
        let th = self.theme;
        let icon_color: Rgba = if selected { th.link } else { th.text_secondary };
        self.nav_row(ElementId::Name(id.into()), selected)
            .h(px(40.0))
            .aria_label(label)
            .child(icon(icon_path, 17.0, icon_color))
            .child(div().flex_1().child(label))
            .when_some(badge, |row, count| {
                row.aria_label(format!("{label} ({count})")).child(
                    div()
                        .debug_selector(move || format!("nav-update-count-{count}"))
                        .min_w(px(20.0))
                        .h(px(20.0))
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(th.brand)
                        .text_color(th.on_brand)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .child(count.to_string()),
                )
            })
    }
}

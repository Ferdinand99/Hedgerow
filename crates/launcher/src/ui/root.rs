//! The window's root view: the side menu, the page that is open, the banner and the bar of
//! downloads, and what lies on top of them (the menu of a card, the sheet, the messages).
//!
//! The pages themselves are in the other files of this folder (`impl RootView` blocks); this file
//! has the state of the navigation and what the buttons do. Everything that changes anything goes
//! to the backend as a [`Command`]; nothing here touches the system.

use std::time::Duration;

use gpui::{
    div, point, prelude::*, px, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, Pixels,
    Point, Subscription, Window,
};
use hedgerow_backend::Command;
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{banner_model, card_model, library, Locale, PrimaryAction};

use crate::actions::{
    CloseOverlay, FocusNext, FocusPrev, FocusSearch, Quit, RefreshCatalog, ROOT_CONTEXT,
};
use crate::assets::FONT_FAMILY;
use crate::model::{LauncherModel, Sheet};
use crate::theme::Theme;

/// The page of the window that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    Home,
    AllApps,
    Updates,
    Settings,
    /// The page of one app.
    App(AppId),
}

/// How the apps are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Grid,
    List,
}

/// The menu of a card that is open, and where it hangs.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenMenu {
    pub id: AppId,
    pub at: Point<Pixels>,
}

/// How the news banner stands.
pub struct Carousel {
    pub index: usize,
    /// Goes on by itself until the user has used a button of the banner.
    pub auto: bool,
}

/// How long a news slide stays before the next comes.
const CAROUSEL_EVERY: Duration = Duration::from_secs(7);

pub struct RootView {
    pub(crate) locale: Locale,
    pub(crate) theme: Theme,
    pub(crate) model: Entity<LauncherModel>,
    commands: async_channel::Sender<Command>,
    pub(crate) page: Page,
    pub(crate) view_mode: ViewMode,
    pub(crate) query: String,
    pub(crate) menu: Option<OpenMenu>,
    pub(crate) carousel: Carousel,
    pub(crate) focus: FocusHandle,
    pub(crate) search_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl RootView {
    pub fn new(
        locale: Locale,
        model: Entity<LauncherModel>,
        commands: async_channel::Sender<Command>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The theme follows the system's light or dark appearance, also while the program runs.
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = Theme::resolve(window.appearance());
            cx.notify();
        });
        let observed = cx.observe(&model, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let search_focus = cx.focus_handle().tab_stop(true);
        let view = RootView {
            locale,
            theme: Theme::resolve(window.appearance()),
            model,
            commands,
            page: Page::Home,
            view_mode: ViewMode::Grid,
            query: String::new(),
            menu: None,
            carousel: Carousel {
                index: 0,
                auto: true,
            },
            focus,
            search_focus,
            _subscriptions: vec![appearance, observed],
        };
        view.start_carousel(cx);
        view
    }

    /// The colours the view is drawn with (read by the tests and by the smoke mode).
    #[cfg(feature = "smoke")]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// The banner for the state of the catalog, if there is one (read by the tests).
    pub fn banner(&self, cx: &gpui::App) -> Option<hedgerow_ui_model::BannerModel> {
        let model = self.model.read(cx);
        let info = model.state.as_ref().and_then(|s| s.catalog.as_ref());
        // Before the first word of the backend there is nothing to say yet.
        model.state.as_ref()?;
        banner_model(info, self.locale)
    }

    // ---- what the buttons do ------------------------------------------------------------

    /// Sends a command to the backend, and tells the model so that the window shows what it
    /// will cause (an install that has begun) at once.
    pub fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.sent(&command, cx));
        // The channel has no limit; it only fails when the backend is gone.
        let _ = self.commands.try_send(command);
    }

    /// The main button of an app: install, update or open.
    pub fn on_primary(&mut self, id: &AppId, cx: &mut Context<Self>) {
        let action = {
            let model = self.model.read(cx);
            let Some(card) = model.card(id) else { return };
            let target = model.state.as_ref().and_then(|s| s.target);
            let activity = model.progress.get(id);
            card_model(card, target, self.locale, activity)
                .primary
                .filter(|p| p.enabled)
                .map(|p| p.action)
        };
        match action {
            Some(PrimaryAction::Install | PrimaryAction::Update) => {
                self.send(Command::Install(id.clone()), cx)
            }
            Some(PrimaryAction::Open) => self.send(Command::Open(id.clone()), cx),
            None => {}
        }
    }

    /// Opens the page of an app.
    pub fn on_open_detail(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.menu = None;
        self.page = Page::App(id.clone());
        cx.notify();
    }

    pub fn on_open_website(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.menu = None;
        self.send(Command::OpenHomepage(id.clone()), cx);
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.menu = None;
        self.page = page;
        cx.notify();
    }

    /// Asks before an app is removed.
    pub fn on_uninstall_requested(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.menu = None;
        let name = self
            .model
            .read(cx)
            .card(id)
            .map(|c| c.entry.name.clone())
            .unwrap_or_else(|| id.to_string());
        let id = id.clone();
        self.model.update(cx, |m, cx| {
            m.sheet = Some(Sheet::ConfirmUninstall { id, name });
            cx.notify();
        });
    }

    pub fn on_uninstall_confirmed(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.close_sheet(cx);
        self.send(Command::Uninstall(id.clone()), cx);
    }

    /// Fetches the catalog again.
    pub fn on_retry(&mut self, cx: &mut Context<Self>) {
        self.send(Command::Refresh, cx);
    }

    pub fn on_cancel_download(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.send(Command::Cancel(id.clone()), cx);
    }

    /// Sends again what was asked before the app turned out to be running.
    pub fn on_retry_after_close(&mut self, retry: Option<Command>, cx: &mut Context<Self>) {
        self.close_sheet(cx);
        if let Some(command) = retry {
            self.send(command, cx);
        }
    }

    pub fn close_sheet(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| {
            m.sheet = None;
            cx.notify();
        });
    }

    fn on_close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        } else if self.model.read(cx).sheet.is_some() {
            self.close_sheet(cx);
        } else if !self.query.is_empty() {
            self.query.clear();
            cx.notify();
        } else {
            window.focus(&self.focus, cx);
        }
    }

    fn on_focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.page, Page::Home | Page::AllApps) {
            self.page = Page::Home;
        }
        window.focus(&self.search_focus, cx);
        cx.notify();
    }

    // ---- the search field ---------------------------------------------------------------

    /// Typing into the search field. gpui has no text field, so this takes the keys itself:
    /// letters are added, Backspace takes one away. (No input method; version 1.)
    pub(crate) fn on_search_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.platform || key.modifiers.alt {
            return;
        }
        match key.key.as_str() {
            "backspace" => {
                self.query.pop();
            }
            _ => match &key.key_char {
                Some(text) if !text.chars().any(char::is_control) => self.query.push_str(text),
                _ => return,
            },
        }
        cx.notify();
    }

    // ---- the news carousel --------------------------------------------------------------

    fn start_carousel(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(CAROUSEL_EVERY).await;
            let alive = this.update(cx, |this, cx| this.on_carousel_tick(cx));
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    fn on_carousel_tick(&mut self, cx: &mut Context<Self>) {
        // Nothing moves by itself once the user has used the buttons, or when the system asks
        // for less movement.
        if !self.carousel.auto || cx.reduce_motion() {
            return;
        }
        let count = self.slide_count(cx);
        if count > 1 {
            self.carousel.index = (self.carousel.index + 1) % count;
            cx.notify();
        }
    }

    /// A step of the user: the banner stops going on by itself.
    pub fn on_carousel_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.carousel.auto = false;
        let count = self.slide_count(cx).max(1) as isize;
        self.carousel.index = (self.carousel.index as isize + delta).rem_euclid(count) as usize;
        cx.notify();
    }

    pub fn on_carousel_goto(&mut self, index: usize, cx: &mut Context<Self>) {
        self.carousel.auto = false;
        self.carousel.index = index;
        cx.notify();
    }

    pub(crate) fn slide_count(&self, cx: &gpui::App) -> usize {
        let model = self.model.read(cx);
        model.state.as_ref().map_or(0, |s| s.news.len())
    }

    /// The apps of the library, for the side menu and the home page.
    pub(crate) fn library_ids(&self, cx: &gpui::App) -> Vec<AppId> {
        let model = self.model.read(cx);
        let Some(state) = model.state.as_ref() else {
            return Vec::new();
        };
        library(state, &model.busy_apps())
            .into_iter()
            .map(|c| c.entry.id.clone())
            .collect()
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = self.theme;
        let sidebar = self.render_sidebar(window, cx);
        let content = self.render_content(window, cx);
        let overlays = self.render_overlays(window, cx);

        div()
            .id("root")
            .key_context(ROOT_CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &CloseOverlay, window, cx| this.on_close_overlay(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FocusSearch, window, cx| this.on_focus_search(window, cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshCatalog, _, cx| this.on_retry(cx)))
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|_, _: &Quit, _, cx| cx.quit()))
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(th.bg)
            .text_color(th.text)
            .font_family(FONT_FAMILY)
            .font_weight(FontWeight::NORMAL)
            .text_size(px(14.0))
            .child(sidebar)
            .child(content)
            .children(overlays)
    }
}

impl RootView {
    /// The area to the right of the side menu: the banner, the page, the bar of downloads.
    fn render_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let banner = self.render_banner(cx);
        let page = match self.page.clone() {
            Page::Home => self.render_home(window, cx).into_any_element(),
            Page::AllApps => self.render_all_apps(window, cx).into_any_element(),
            Page::Updates => self.render_updates(window, cx).into_any_element(),
            Page::Settings => self.render_settings(cx).into_any_element(),
            Page::App(id) => self.render_app_page(&id, window, cx).into_any_element(),
        };
        let downloads = self.render_download_bar(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(banner)
            .child(page)
            .children(downloads)
    }

    pub(crate) fn mouse_position_for_menu(at: Point<Pixels>) -> Point<Pixels> {
        point(at.x + px(10.0), at.y + px(8.0))
    }
}

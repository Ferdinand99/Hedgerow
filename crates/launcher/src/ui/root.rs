//! The window's root view: the side menu, the page that is open, the banner and the bar of
//! downloads, and what lies on top of them (the menu of a card, the sheet, the messages).
//!
//! The pages themselves are in the other files of this folder (`impl RootView` blocks); this file
//! has the state of the navigation and what the buttons do. Everything that changes anything goes
//! to the backend as a [`Command`]; nothing here touches the system.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    div, point, prelude::*, px, App, Context, Entity, FocusHandle, FontWeight, Pixels, Point,
    ScrollHandle, Subscription, Window, WindowHandle,
};
use hedgerow_backend::{AppUpdate, BackendHandle, Command, OpError};
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{
    banner_model, card_model, library, startup_banner, t, ButtonModel, Locale, MenuAction,
    PrimaryAction,
};

use crate::actions::{
    About, CheckForUpdates, CloseOverlay, FocusNext, FocusPrev, FocusSearch, RefreshCatalog,
    ROOT_CONTEXT,
};
use crate::assets::FONT_FAMILY;
use crate::model::{LauncherModel, Sheet};
use crate::motion;
use crate::theme::Theme;

/// The page of the window that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    Home,
    AllApps,
    Updates,
    Settings,
    QuickLaunch,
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
    /// The action that had focus before a sheet covered this menu.
    pub(crate) suspended_action: Option<MenuAction>,
}

impl OpenMenu {
    pub fn new(id: AppId, at: Point<Pixels>) -> Self {
        Self {
            id,
            at,
            suspended_action: None,
        }
    }
}

/// How the news banner stands.
pub struct Carousel {
    pub index: usize,
    /// Goes on by itself until the user has used a button of the banner.
    pub auto: bool,
    /// The pointer is over the banner: it stands still.
    pub hover: bool,
    /// The keyboard is in the banner: it stands still (a slide that changes under the focus
    /// changes what a press of Enter does).
    pub focus_within: bool,
}

/// What lies over the page and has taken the keyboard: the menu of a card or a sheet. While it is
/// open Tab goes round its own buttons, and when it closes the focus goes back to where it was.
pub struct Overlay {
    pub kind: OverlayKind,
    /// The buttons of the overlay, in order; the first one has the focus when it opens.
    pub handles: Vec<FocusHandle>,
    pub(crate) restore: Option<FocusHandle>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayKind {
    Menu(AppId, Vec<MenuAction>),
    Sheet(usize),
}

/// Starts the backend again after it could not be started (see [`RootView::set_restart`]).
pub type RestartBackend = fn() -> Result<BackendHandle, OpError>;

struct BackendRestart {
    run: RestartBackend,
    profile: Option<(PathBuf, WindowHandle<RootView>)>,
}

/// How long a news slide stays before the next comes.
const CAROUSEL_EVERY: Duration = Duration::from_secs(7);

pub struct RootView {
    pub(crate) locale: Locale,
    pub(crate) theme: Theme,
    pub(crate) model: Entity<LauncherModel>,
    pub(super) commands: async_channel::Sender<Command>,
    restart: Option<BackendRestart>,
    pub(crate) page: Page,
    /// Where the page of an app goes back to.
    pub(crate) back_to: Page,
    pub(crate) view_mode: ViewMode,
    pub(crate) install_selection: std::collections::BTreeSet<AppId>,
    pub(crate) quick_selected: Option<AppId>,
    pub(crate) quick_selection_text: String,
    pub(crate) quick_request: u64,
    pub(crate) quick_pending: Option<u64>,
    pub(crate) quick_return_hidden: bool,
    quick_previous: Option<(Page, hedgerow_ui_model::search::Search)>,
    pub(crate) query: hedgerow_ui_model::search::Search,
    pub(crate) search_layout: Option<super::search::Layout>,
    pub(crate) search_drag_origin: Option<std::ops::Range<usize>>,
    pub(crate) menu: Option<OpenMenu>,
    pub(crate) carousel: Carousel,
    pub(crate) focus: FocusHandle,
    pub(crate) search_focus: FocusHandle,
    pub(crate) detail_menu_focus: FocusHandle,
    pub(crate) news_focus: FocusHandle,
    pub(crate) overlay: Option<Overlay>,
    /// A confirmed replacement needs just one termination request.
    handoff_quit_sent: bool,
    #[cfg(test)]
    pub(crate) quit_requests: usize,
    /// The release notes, which scroll (also with the keyboard).
    pub(crate) notes_scroll: ScrollHandle,
    /// Whether the menu bar shows the check for updates as dimmed (a check or an update is going on).
    menu_busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl RootView {
    pub(crate) fn can_quit(&self, cx: &App) -> bool {
        self.model.read(cx).can_quit()
    }

    pub(crate) fn request_quit(&mut self, cx: &mut App) {
        if self.can_quit(cx) {
            self.send_quit(cx);
        } else {
            self.quit_blocked(false, cx);
        }
    }

    pub(crate) fn quit_blocked(&self, hide_failed: bool, cx: &mut App) {
        let key = if hide_failed {
            "background.hide_busy"
        } else {
            "background.quit_busy"
        };
        self.background_notice(key, cx);
    }

    pub(crate) fn background_notice(&self, key: &str, cx: &mut App) {
        let message = t(self.locale, key);
        self.model
            .update(cx, |model, cx| model.push_toast(message.into(), cx));
    }

    fn send_quit(&mut self, cx: &App) {
        #[cfg(test)]
        {
            self.quit_requests += 1;
        }
        cx.quit();
    }

    fn finish_handoff(&mut self, cx: &App) {
        if !self.handoff_quit_sent {
            self.handoff_quit_sent = true;
            self.send_quit(cx);
        }
    }

    pub fn new(
        locale: Locale,
        model: Entity<LauncherModel>,
        commands: async_channel::Sender<Command>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The theme follows the system's light or dark appearance, also while the program runs.
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = crate::preferences::theme(window.appearance(), cx);
            cx.notify();
        });
        let observed = cx.observe_in(&model, window, |this, model, window, cx| {
            // What the model has found out that only the window can act on: the restart that the
            // user asked for is due, or the new program is running and this one ends.
            let (restart, quit, opened) = model.update(cx, |model, _| {
                (
                    model.take_restart_due(),
                    model.quit_requested,
                    model.quick_open_finished.take(),
                )
            });
            if let Some((request, succeeded)) = opened {
                if this.quick_pending == Some(request) && this.page == Page::QuickLaunch {
                    this.quick_pending = None;
                    if succeeded {
                        this.close_quick_launch(window, cx);
                    }
                }
            }
            if restart {
                this.send(Command::Relaunch, cx);
            }
            if quit {
                // The updater has already started the replacement process.
                this.finish_handoff(cx);
            }
            if let Some(menu) = &this.menu {
                if model.read(cx).card(&menu.id).is_none() {
                    this.menu = None;
                    // The detail button is gone. Let overlay closing focus the window instead.
                    if let Some(overlay) = &mut this.overlay {
                        if matches!(overlay.kind, OverlayKind::Menu(..)) {
                            overlay.restore = None;
                        }
                    }
                }
            }
            let busy = model.read(cx).self_update.is_busy();
            if busy != this.menu_busy {
                this.menu_busy = busy;
                #[cfg(target_os = "macos")]
                cx.set_menus(crate::actions::app_menus(this.locale, !busy));
            }
            cx.notify();
        });
        // The system can change the wish for less movement while the program runs; gpui is told
        // again whenever the window is activated.
        let activation = cx.observe_window_activation(window, |root, _, cx| {
            cx.set_reduce_motion(motion::os_reduces_motion());
            if root.page == Page::Settings {
                crate::preferences::refresh_login_status(cx);
                cx.notify();
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let search_focus = cx.focus_handle().tab_stop(true);
        let blur = cx.on_blur(&search_focus, window, |this, _, cx| {
            this.query.unmark();
            this.search_drag_origin = None;
            cx.notify();
        });
        let news_focus = cx.focus_handle();
        let view = RootView {
            locale,
            theme: crate::preferences::theme(window.appearance(), cx),
            model,
            commands,
            restart: None,
            page: Page::Home,
            back_to: Page::AllApps,
            view_mode: ViewMode::Grid,
            install_selection: Default::default(),
            quick_selected: None,
            quick_selection_text: String::new(),
            quick_request: 0,
            quick_pending: None,
            quick_return_hidden: false,
            quick_previous: None,
            query: Default::default(),
            search_layout: None,
            search_drag_origin: None,
            menu: None,
            carousel: Carousel {
                index: 0,
                auto: true,
                hover: false,
                focus_within: false,
            },
            focus,
            search_focus,
            detail_menu_focus: cx.focus_handle().tab_stop(true),
            news_focus,
            overlay: None,
            handoff_quit_sent: false,
            #[cfg(test)]
            quit_requests: 0,
            notes_scroll: ScrollHandle::new(),
            menu_busy: false,
            _subscriptions: vec![appearance, observed, activation, blur],
        };
        view.start_carousel(cx);
        view
    }

    /// The colours the view is drawn with (read by the tests and by the smoke mode).
    #[cfg(feature = "smoke")]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Tells the window how to start the backend again, for the "Try again" of a backend that
    /// could not start.
    pub fn set_restart(
        &mut self,
        run: RestartBackend,
        profile: Option<(PathBuf, WindowHandle<RootView>)>,
    ) {
        self.restart = Some(BackendRestart { run, profile });
    }

    /// The banner for the state of the catalog, if there is one (read by the tests).
    pub fn banner(&self, cx: &gpui::App) -> Option<hedgerow_ui_model::BannerModel> {
        let model = self.model.read(cx);
        if let Some(err) = &model.startup_error {
            return Some(startup_banner(err, self.locale));
        }
        let info = model.state.as_ref().and_then(|s| s.catalog.as_ref());
        // Before the first word of the backend there is nothing to say yet.
        model.state.as_ref()?;
        banner_model(info, self.locale)
    }

    // ---- what the buttons do ------------------------------------------------------------

    /// Sends a command to the backend, and tells the model so that the window shows what it
    /// will cause (an install that has begun) at once.
    pub fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        match &command {
            Command::StartUpdates(_) | Command::StartInstalls(_) | Command::RetryUpdates
                if !model.can_start_update_queue() =>
            {
                return
            }
            Command::Install(_)
            | Command::Update(_)
            | Command::Repair(_)
            | Command::RecoverWindowsRepair(_)
                if model.install_blocked() =>
            {
                return
            }
            Command::Uninstall(id) | Command::Open(id) | Command::Reveal(id)
                if model.open_or_uninstall_blocked(id) =>
            {
                return
            }
            Command::InstallSelfUpdate | Command::Relaunch if model.app_commands_blocked() => {
                return
            }
            _ => {}
        }
        // The channel has no limit; it only fails when the backend is gone.
        if self.commands.try_send(command.clone()).is_ok() {
            self.model.update(cx, |model, cx| model.sent(&command, cx));
        }
    }

    fn current_primary(&self, id: &AppId, cx: &gpui::App) -> Option<ButtonModel> {
        let model = self.model.read(cx);
        let card = model.card(id)?;
        let target = model.state.as_ref().and_then(|s| s.target);
        card_model(card, target, self.locale, model.progress.get(id))
            .primary
            .filter(|button| button.enabled)
    }

    #[cfg(test)]
    pub fn on_primary(&mut self, id: &AppId, cx: &mut Context<Self>) {
        if let Some(button) = self.current_primary(id, cx) {
            self.on_rendered_primary(id, &button, false, cx);
        }
    }

    /// An update approves the version on the rendered button, even if a refresh races the click.
    pub(crate) fn on_rendered_primary(
        &mut self,
        id: &AppId,
        button: &ButtonModel,
        from_updates: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.current_primary(id, cx).is_some_and(|current| {
            current.action == button.action && current.approved_update == button.approved_update
        }) {
            return;
        }
        if from_updates {
            let model = self.model.read(cx);
            if !model
                .app_updates()
                .actionable_apps(&model.busy_for_updates())
                .any(|app| &app.entry.id == id)
            {
                return;
            }
        }
        match button.action {
            PrimaryAction::Install => self.send(Command::Install(id.clone()), cx),
            PrimaryAction::Update => {
                if let Some(version) = button.approved_update.clone() {
                    self.send(
                        Command::Update(AppUpdate {
                            id: id.clone(),
                            version,
                        }),
                        cx,
                    );
                }
            }
            PrimaryAction::Open => self.send(Command::Open(id.clone()), cx),
        }
    }

    pub(crate) fn open_favorite(&mut self, id: &AppId, cx: &mut Context<Self>) {
        if crate::favorites::contains(id, cx) == Some(true)
            && crate::favorites::can_open(self.model.read(cx), id)
        {
            self.send(Command::Open(id.clone()), cx);
        }
    }

    /// Opens the page of an app.
    pub fn on_open_detail(&mut self, id: &AppId, cx: &mut Context<Self>) {
        let news = self
            .model
            .read(cx)
            .state
            .as_ref()
            .and_then(|state| crate::personal_home::latest_for(state, id).cloned());
        if let Some(news) = news {
            crate::personal_home::read(id.clone(), &news, cx);
        }
        self.go(Page::App(id.clone()), cx);
        let model = self.model.read(cx);
        let target = model.state.as_ref().and_then(|state| state.target);
        if target == Some(hedgerow_core::Target::MacUniversal)
            || (target == Some(hedgerow_core::Target::WindowsX64)
                && model.card(id).is_some_and(|app| {
                    hedgerow_backend::windows_repair_repository(&app.entry).is_some()
                }))
        {
            self.send(Command::ObserveRepairNotice(id.clone()), cx);
        }
    }

    pub fn on_open_website(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.menu = None;
        self.send(Command::OpenHomepage(id.clone()), cx);
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.menu = None;
        if self.page == Page::QuickLaunch && page != Page::QuickLaunch {
            self.quick_return_hidden = false;
            self.quick_pending = None;
            if let Some((previous_page, query)) = self.quick_previous.take() {
                self.page = previous_page;
                self.query = query;
            }
        }
        // The page of an app goes back to the page it was opened from.
        if matches!(page, Page::App(_)) && !matches!(self.page, Page::App(_)) {
            self.back_to = self.page.clone();
        }
        self.page = page;
        if self.page == Page::Settings {
            crate::preferences::refresh_login_status(cx);
        }
        // The banner is gone from the screen, and with it the hover that it would have ended.
        if self.page != Page::Home {
            self.carousel.hover = false;
        }
        cx.notify();
    }

    pub(crate) fn go_from_status_menu(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if page == Page::QuickLaunch {
            if self.model.read(cx).sheet.is_some() {
                return;
            }
            if self.page != Page::QuickLaunch {
                self.quick_previous = Some((self.page.clone(), std::mem::take(&mut self.query)));
                self.go(Page::QuickLaunch, cx);
                self.reset_quick_selection(cx);
                self.overlay = None;
            }
            window.focus(&self.search_focus, cx);
            return;
        }
        if self.page == page {
            return;
        }
        self.go(page, cx);
        if let Some(overlay) = self.overlay.as_mut() {
            overlay.restore = Some(self.focus.clone());
            if matches!(overlay.kind, OverlayKind::Sheet(_)) {
                return;
            }
        }
        window.focus(&self.focus, cx);
    }

    /// Asks before an app is removed.
    pub(super) fn repair_candidate(&self, id: &AppId, cx: &App) -> Option<AppUpdate> {
        use hedgerow_core::{AppStatus, Managed, Target};
        let model = self.model.read(cx);
        if model.install_blocked() || !model.catalog_is_current() {
            return None;
        }
        let target = model.state.as_ref()?.target?;
        let app = model.card(id)?;
        if target == Target::WindowsX64
            && hedgerow_backend::windows_repair_repository(&app.entry).is_none()
        {
            return None;
        }
        let AppStatus::Installed {
            version: Some(installed),
            managed: Managed::ByLauncher,
        } = &app.view.status
        else {
            return None;
        };
        let version = &app.entry.latest_version;
        let same = match target {
            Target::WindowsX64 => {
                installed == version && version.pre.is_empty() && version.build.is_empty()
            }
            Target::MacUniversal => installed.cmp_precedence(version).is_eq(),
        };
        same.then(|| AppUpdate {
            id: id.clone(),
            version: version.clone(),
        })
    }

    /// An authenticated older installation can have a recoverable journal even when its
    /// release is no longer on offer. The platform checks whether a journal actually exists.
    pub(super) fn can_check_repair_recovery(&self, id: &AppId, cx: &App) -> bool {
        let model = self.model.read(cx);
        !model.install_blocked()
            && model.state.as_ref().and_then(|state| state.target)
                == Some(hedgerow_core::Target::WindowsX64)
            && model.card(id).is_some_and(|card| {
                card.install_location
                    .as_ref()
                    .is_some_and(|path| !path.as_os_str().is_empty())
                    && card.view.actions.uninstall
                    && hedgerow_backend::windows_repair_repository(&card.entry).is_some()
            })
    }

    pub(crate) fn on_repair_recovery_requested(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.menu = None;
        if self.can_check_repair_recovery(id, cx) {
            self.go(Page::App(id.clone()), cx);
            self.send(Command::RecoverWindowsRepair(id.clone()), cx);
        }
        cx.notify();
    }

    pub(crate) fn on_repair_requested(&mut self, id: &AppId, cx: &mut Context<Self>) {
        self.menu = None;
        let app = self.repair_candidate(id, cx);
        if app.is_some() {
            self.go(Page::App(id.clone()), cx);
        }
        self.model.update(cx, |model, cx| {
            if let Some(app) = app {
                model.sheet = Some(Sheet::ConfirmRepair(app));
                cx.notify();
            } else {
                model.push_toast(t(self.locale, "repair.unavailable").into(), cx);
            }
        });
    }

    pub(crate) fn on_repair_confirmed(&mut self, approved: &AppUpdate, cx: &mut Context<Self>) {
        self.close_sheet(cx);
        if self.repair_candidate(&approved.id, cx).as_ref() == Some(approved) {
            self.send(Command::Repair(approved.clone()), cx);
        } else {
            self.model.update(cx, |model, cx| {
                model.push_toast(t(self.locale, "repair.unavailable").into(), cx);
            });
        }
    }

    pub(crate) fn on_app_check_requested(&mut self, cx: &mut Context<Self>) {
        self.go(Page::Updates, cx);
        if !self.model.read(cx).is_refreshing() {
            self.on_retry(cx);
        }
    }

    pub fn on_uninstall_requested(&mut self, id: &AppId, cx: &mut Context<Self>) {
        if self.model.read(cx).open_or_uninstall_blocked(id) {
            return;
        }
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

    /// Fetches the catalog again. When the backend could not be started it is started again
    /// first.
    pub fn on_retry(&mut self, cx: &mut Context<Self>) {
        if self.model.read(cx).startup_error.is_some() {
            self.restart_backend(cx);
        } else {
            self.send(Command::Refresh, cx);
        }
    }

    fn restart_backend(&mut self, cx: &mut Context<Self>) {
        let Some(restart) = &self.restart else { return };
        match (restart.run)() {
            Ok(handle) => {
                let profile = self.restart.take().and_then(|restart| restart.profile);
                if let Some((directory, window)) = profile {
                    self.locale = crate::setup_production_services(directory, self.locale, cx);
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |root, window, cx| {
                            root.theme = crate::preferences::theme(window.appearance(), cx);
                            #[cfg(target_os = "macos")]
                            cx.set_menus(crate::actions::app_menus(
                                root.locale,
                                !root.model.read(cx).self_update.is_busy(),
                            ));
                            cx.notify();
                        });
                        crate::background::attach(window, false, cx);
                    });
                }
                self.commands = handle.commands;
                if let Some(preferences) = crate::preferences::current(cx) {
                    self.send(Command::SetCatalogInterval(preferences.interval), cx);
                }
                self.model.update(cx, |model, cx| {
                    model.locale = self.locale;
                    model.startup_error = None;
                    cx.notify();
                });
                LauncherModel::pump(&self.model, handle.events, cx);
            }
            Err(err) => {
                self.model.update(cx, |model, cx| {
                    model.startup_error = Some(err);
                    cx.notify();
                });
            }
        }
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

    pub(super) fn close_quick_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_pending = None;
        if let Some((page, query)) = self.quick_previous.take() {
            self.page = page;
            self.query = query;
        } else {
            self.page = Page::Home;
        }
        window.focus(&self.focus, cx);
        if std::mem::take(&mut self.quick_return_hidden)
            && !crate::background::hide_after_quick_launch(window, cx)
        {
            self.background_notice("background.hide_failed", cx);
        }
        cx.notify();
    }

    fn on_close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A sheet is on top of a menu (which is hidden under it): it goes first.
        if self.model.read(cx).sheet.is_some() {
            self.close_sheet(cx);
        } else if self.menu.take().is_some() {
            cx.notify();
        } else if self.query.marked().is_some() {
            // Escape during composition cancels the preedit, preserving the rest of the query.
            self.query.cancel_composition();
            self.search_changed(window, cx);
        } else if self.page == Page::QuickLaunch {
            self.close_quick_launch(window, cx);
        } else if !self.query.text().is_empty() {
            self.query = Default::default();
            self.search_changed(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    /// Tab and Shift+Tab. While a menu or a sheet is open they go round its buttons only.
    fn cycle_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(overlay) = &self.overlay {
            let count = overlay.handles.len();
            if count > 0 {
                let now = overlay.handles.iter().position(|h| h.is_focused(window));
                let next = match now {
                    Some(i) if forward => (i + 1) % count,
                    Some(i) => (i + count - 1) % count,
                    None => 0,
                };
                window.focus(&overlay.handles[next], cx);
                return;
            }
        }
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
    }

    fn on_focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() || self.model.read(cx).sheet.is_some() {
            return;
        }
        if !matches!(self.page, Page::Home | Page::AllApps | Page::QuickLaunch) {
            self.page = Page::Home;
        }
        window.focus(&self.search_focus, cx);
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
        // Nothing moves by itself once the user has used the buttons, while the pointer or the
        // keyboard is in the banner, while another page is open, or when the system asks for less
        // movement.
        if !self.carousel.auto
            || self.carousel.hover
            || self.carousel.focus_within
            || self.page != Page::Home
            || cx.reduce_motion()
        {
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
        self.carousel.focus_within = self.news_focus.contains_focused(window, cx);
        let sidebar = (self.page != Page::QuickLaunch).then(|| self.render_sidebar(window, cx));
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
            .on_action(
                cx.listener(|this, _: &CheckForUpdates, _, cx| this.on_check_for_updates(cx)),
            )
            .on_action(cx.listener(|this, _: &About, _, cx| this.go(Page::Settings, cx)))
            .on_action(
                cx.listener(|this, _: &FocusNext, window, cx| this.cycle_focus(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FocusPrev, window, cx| this.cycle_focus(false, window, cx)),
            )
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(th.bg)
            .text_color(th.text)
            .font_family(FONT_FAMILY)
            .font_weight(FontWeight::NORMAL)
            .text_size(px(14.0))
            .children(sidebar)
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
            Page::QuickLaunch => self.render_quick_launch(cx),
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

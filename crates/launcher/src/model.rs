//! What the window knows: the state that the backend sent, how far the installs have come, the
//! messages to show and the pictures that are ready. The model has no idea how it is drawn.
//!
//! The backend's [`Event`]s come in through [`LauncherModel::apply`]; the views read the fields
//! and send [`Command`]s through the channel of the root view.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, Entity, Image, ImageFormat};
use hedgerow_backend::{
    AppCard, Command, Event, InstallSelection, LauncherState, OpError, OpErrorKind, OpEvent,
    SelfUpdateState, UpdateCheckStatus, UpdateQueue, MAX_IMAGE_BYTES,
};
use hedgerow_catalog::AppId;
use hedgerow_ui_model::{
    format, is_picture, message_for, picture_aspect, t, updates_status, Activity, CardModel,
    Locale, MenuAction, PrimaryAction, SelfUpdateTracker, UpdatesModel,
};
use jiff::Timestamp;
use url::Url;

/// How long a message stays before it goes away on its own.
const TOAST_FOR: Duration = Duration::from_secs(9);
/// The most messages on screen at once; the oldest goes first.
const MAX_TOASTS: usize = 3;
/// How long an answer to "Check for updates" ("up to date") stays before it goes away.
const SELF_ANSWER_FOR: Duration = Duration::from_secs(8);
/// How long the window believes in a download that it has shown as begun without hearing the
/// backend. The backend confirms an install as soon as it takes it up, but it takes commands one at
/// a time, so the install can wait behind a check that is running (two minutes at most when the
/// release host does not answer). Five minutes is longer than that, and only covers a backend that
/// is gone.
const SELF_GUESS_FOR: Duration = Duration::from_secs(300);

/// A message at the bottom of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub text: String,
}

/// A question or a notice that covers the window until it is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sheet {
    /// The app is running and has to be closed by the user first. `retry` is what to send again.
    CloseApp {
        id: AppId,
        name: String,
        retry: Option<Command>,
    },
    /// Asks before an app is removed ("Your data is kept").
    ConfirmUninstall {
        id: AppId,
        name: String,
    },
    ConfirmRepair(hedgerow_backend::AppUpdate),
    ConfirmInstalls {
        apps: Vec<hedgerow_backend::InstallApproval>,
        size: String,
    },
    /// What is new in the version of Hedgerow that is on offer: the notes of the release, as plain
    /// text.
    SelfUpdateNotes {
        version: String,
        notes: String,
    },
}

/// A picture that is ready to be drawn.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    /// Width divided by height, when the file says.
    pub aspect: Option<f32>,
}

/// When a download started, for the time that is left.
struct Track {
    started: Instant,
}

pub struct LauncherModel {
    pub locale: Locale,
    clock: fn() -> Timestamp,
    /// `None` until the backend has said anything.
    pub state: Option<LauncherState>,
    /// What the installs that are running have done so far.
    pub progress: HashMap<AppId, OpEvent>,
    installing_slot: Option<AppId>,
    install_releases: HashMap<AppId, InstallSelection>,
    requested_updates: HashMap<AppId, Option<String>>,
    /// Apps that are being removed.
    pub uninstalling: HashSet<AppId>,
    pub update_queue: UpdateQueue,
    pub repair_notice_errors: HashSet<AppId>,
    pub repair_notices: HashMap<AppId, hedgerow_backend::RepairNotice>,
    queue_requested: Option<HashSet<AppId>>,
    pub restart_requested: bool,
    pub toasts: Vec<Toast>,
    pub sheet: Option<Sheet>,
    /// Requests awaiting admission, independent of the last snapshot.
    pending_refreshes: usize,
    /// Why the backend could not be started, until it has been started again. The window shows
    /// it as a banner and does not wait for a catalog that can not come.
    pub startup_error: Option<OpError>,
    /// How the update of Hedgerow itself stands.
    pub self_update: SelfUpdateTracker,
    /// The window is to close: the new program has been started.
    pub quit_requested: bool,
    pub quick_open_finished: Option<(u64, bool)>,
    /// The user has asked for "Update and restart": the new version is started when it is in place
    /// and no app is being installed or removed (it waits for the last one to end).
    restart_when_ready: bool,
    /// The restart is due now (taken by the window, which sends the command).
    restart_due: bool,
    /// Counts the states of the update, so that an answer that is only shown for a moment is
    /// taken away only if it is still the one that is shown.
    self_generation: u64,
    pictures: HashMap<Url, Picture>,
    tracks: HashMap<AppId, Track>,
    /// The install or uninstall that was asked for last, by app, to be sent again after the user
    /// has closed the app.
    last_command: HashMap<AppId, Command>,
    next_toast: u64,
}

impl LauncherModel {
    pub fn is_refreshing(&self) -> bool {
        self.pending_refreshes != 0
            || self
                .state
                .as_ref()
                .is_some_and(|state| state.update_check.status == UpdateCheckStatus::Checking)
    }

    pub(crate) fn catalog_is_current(&self) -> bool {
        self.state
            .as_ref()
            .and_then(|state| state.catalog.as_ref())
            .is_some_and(|catalog| {
                catalog.freshness == hedgerow_catalog::Freshness::Fresh
                    && catalog.expires_at > (self.clock)()
                    && catalog.last_error.is_none()
            })
    }

    pub fn app_updates(&self) -> UpdatesModel<'_> {
        updates_status(
            self.state.as_ref(),
            self.is_refreshing(),
            self.startup_error.is_some(),
            (self.clock)(),
        )
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) fn notification_clock(&self) -> fn() -> Timestamp {
        self.clock
    }

    pub fn new(locale: Locale) -> LauncherModel {
        LauncherModel {
            locale,
            clock: Timestamp::now,
            state: None,
            progress: HashMap::new(),
            installing_slot: None,
            install_releases: HashMap::new(),
            requested_updates: HashMap::new(),
            uninstalling: HashSet::new(),
            update_queue: UpdateQueue::default(),
            repair_notice_errors: HashSet::new(),
            repair_notices: HashMap::new(),
            queue_requested: None,
            restart_requested: false,
            toasts: Vec::new(),
            sheet: None,
            pending_refreshes: 0,
            startup_error: None,
            self_update: SelfUpdateTracker::new(),
            quit_requested: false,
            quick_open_finished: None,
            restart_when_ready: false,
            restart_due: false,
            self_generation: 0,
            pictures: HashMap::new(),
            tracks: HashMap::new(),
            last_command: HashMap::new(),
            next_toast: 0,
        }
    }

    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn with_clock(mut self, clock: fn() -> Timestamp) -> Self {
        self.clock = clock;
        self
    }

    /// Takes the events of the backend as they come, for as long as the backend lives.
    pub fn pump(
        model: &Entity<LauncherModel>,
        events: async_channel::Receiver<Event>,
        cx: &mut App,
    ) {
        let model = model.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(event) = events.recv().await {
                let alive = model.update(cx, |model, cx| model.apply(event, cx));
                if alive.is_err() {
                    return;
                }
            }
            model
                .update(cx, |model, cx| {
                    if model.is_refreshing() {
                        model.pending_refreshes = 0;
                        if let Some(state) = &mut model.state {
                            state.update_check.status =
                                UpdateCheckStatus::Failed(OpErrorKind::Other);
                        }
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }

    /// The card of an app.
    pub fn card(&self, id: &AppId) -> Option<&AppCard> {
        self.state
            .as_ref()
            .and_then(|s| s.apps.iter().find(|c| &c.entry.id == id))
    }

    pub(crate) fn app_name(&self, id: &AppId) -> String {
        self.card(id)
            .map(|c| c.entry.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// How far the download of an app has come, from 0 to 1 (read by the tests).
    #[cfg(test)]
    pub fn progress_fraction(&self, id: &str) -> Option<f32> {
        match self.progress.iter().find(|(k, _)| k.as_str() == id)?.1 {
            OpEvent::Downloading { received, total } => format::fraction(*received, *total),
            _ => None,
        }
    }

    /// The time that is left of a download, once it has gone on long enough to say.
    pub fn time_left(&self, id: &AppId) -> Option<Duration> {
        let track = self.tracks.get(id)?;
        match self.progress.get(id)? {
            OpEvent::Downloading { received, total } => {
                format::eta(*received, *total, track.started.elapsed())
            }
            _ => None,
        }
    }

    /// The install that the bar at the bottom shows: the first by name when there are several.
    pub fn active_download(&self) -> Option<(&AppId, &OpEvent)> {
        self.progress.iter().min_by(|a, b| a.0.cmp(b.0))
    }

    /// The apps that are being installed or removed now.
    pub fn busy_apps(&self) -> HashSet<AppId> {
        self.progress
            .keys()
            .chain(self.uninstalling.iter())
            .cloned()
            .collect()
    }

    pub fn activity(&self, id: &AppId) -> Option<Activity<'_>> {
        if self.uninstalling.contains(id) {
            Some(Activity::Uninstalling)
        } else {
            self.progress.get(id).map(Activity::Op)
        }
    }

    pub fn install_release(&self, id: &AppId) -> Option<&InstallSelection> {
        self.install_releases.get(id)
    }

    pub fn update_in_progress(&self, id: &AppId) -> bool {
        self.install_release(id)
            .is_some_and(|release| release.installed.is_some())
            || (self.progress.contains_key(id)
                && (self.requested_updates.contains_key(id)
                    || self.update_queue.running() == Some(id)))
    }

    pub fn queue_busy(&self) -> bool {
        self.queue_requested.is_some() || self.update_queue.active
    }

    pub fn app_commands_blocked(&self) -> bool {
        self.queue_busy() || self.restart_requested || self.quit_requested
    }

    pub fn open_or_uninstall_blocked(&self, id: &AppId) -> bool {
        self.app_commands_blocked() || self.app_has_work(id)
    }

    pub(crate) fn app_has_work(&self, id: &AppId) -> bool {
        self.installing_slot.as_ref() == Some(id)
            || self
                .queue_requested
                .as_ref()
                .is_some_and(|apps| apps.contains(id))
            || self.update_queue.items.iter().any(|item| {
                self.update_queue.active
                    && &item.update.id == id
                    && matches!(
                        item.status,
                        hedgerow_backend::QueueItemStatus::Waiting
                            | hedgerow_backend::QueueItemStatus::Running
                    )
            })
            || self.install_releases.contains_key(id)
            || self.progress.contains_key(id)
            || self.uninstalling.contains(id)
    }

    pub fn install_blocked(&self) -> bool {
        self.app_commands_blocked()
            || self.installing_slot.is_some()
            || !self.install_releases.is_empty()
            || !self.progress.is_empty()
    }

    /// The shared installer rules for buttons, counts, dots and versions offered for approval.
    pub fn busy_for_updates(&self) -> HashSet<AppId> {
        let mut busy = self.busy_apps();
        if self.install_blocked() {
            if let Some(state) = &self.state {
                busy.extend(state.apps.iter().map(|app| app.entry.id.clone()));
            }
        }
        busy
    }

    pub fn can_start_update_queue(&self) -> bool {
        !self.apps_busy()
            && !self.app_commands_blocked()
            && !self.self_update.is_busy()
            && !self.restart_when_ready
            && !self.restart_due
    }

    pub fn restrict_app_card(&self, card: &mut CardModel) {
        let open_or_uninstall_blocked = self.open_or_uninstall_blocked(&card.id);
        if let Some(primary) = card.primary.as_mut() {
            let blocked = match primary.action {
                PrimaryAction::Install | PrimaryAction::Update => self.install_blocked(),
                PrimaryAction::Open => open_or_uninstall_blocked,
            };
            primary.enabled &= !blocked;
        }
        if open_or_uninstall_blocked {
            card.menu
                .retain(|item| !matches!(item.action, MenuAction::Open | MenuAction::Uninstall));
        }
    }

    pub fn picture(&self, url: &Url) -> Option<&Picture> {
        self.pictures.get(url)
    }

    /// Notes that a command is about to be sent, so that the window shows what it will cause.
    pub fn sent(&mut self, command: &Command, cx: &mut Context<Self>) {
        match command {
            Command::Install(id)
            | Command::Update(hedgerow_backend::AppUpdate { id, .. })
            | Command::Repair(hedgerow_backend::AppUpdate { id, .. }) => {
                if matches!(command, Command::Update(_)) {
                    let installed = self.installed_version(id);
                    self.requested_updates.insert(id.clone(), installed);
                }
                self.last_command.insert(id.clone(), command.clone());
                // Shown at once, before the first word from the backend.
                self.progress
                    .entry(id.clone())
                    .or_insert(OpEvent::Downloading {
                        received: 0,
                        total: None,
                    });
                self.tracks.entry(id.clone()).or_insert_with(|| Track {
                    started: Instant::now(),
                });
            }
            Command::RecoverWindowsRepair(id) => {
                self.last_command.insert(id.clone(), command.clone());
                self.progress.insert(id.clone(), OpEvent::Verifying);
            }
            Command::Uninstall(id) => {
                self.last_command.insert(id.clone(), command.clone());
                self.uninstalling.insert(id.clone());
            }
            Command::Refresh => self.pending_refreshes += 1,
            Command::StartUpdates(updates) => {
                self.queue_requested =
                    Some(updates.iter().map(|update| update.id.clone()).collect());
            }
            Command::StartInstalls(apps) => {
                self.queue_requested = Some(apps.iter().map(|app| app.update.id.clone()).collect());
            }
            Command::RetryUpdates => {
                self.queue_requested = Some(
                    self.update_queue
                        .items
                        .iter()
                        .filter(|item| {
                            item.status.can_retry()
                                || item.status == hedgerow_backend::QueueItemStatus::Waiting
                        })
                        .map(|item| item.update.id.clone())
                        .collect(),
                );
            }
            Command::Relaunch => self.restart_requested = true,
            Command::InstallSelfUpdate => {
                self.restart_when_ready = true;
                // Shown at once, before the first word from the backend (which has to ask for the
                // release first).
                let before = self.self_update.clone();
                let guess = SelfUpdateState::Downloading {
                    received: 0,
                    total: None,
                };
                self.set_self_update(guess.clone(), cx);
                // The backend answers every command. If it does not (it is gone), the guess is
                // taken back after a while and the button is there again.
                let generation = self.self_generation;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SELF_GUESS_FOR).await;
                    this.update(cx, |this, cx| {
                        if this.self_generation == generation && *this.self_update.state() == guess
                        {
                            this.self_generation += 1;
                            this.restart_when_ready = false;
                            this.self_update = before;
                            this.publish_termination_policy();
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
        self.publish_termination_policy();
        crate::notifications::invalidate(self, cx);
        cx.notify();
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }

    pub fn push_toast(&mut self, text: String, cx: &mut Context<Self>) {
        let id = self.next_toast;
        self.next_toast += 1;
        self.toasts.push(Toast { id, text });
        while self.toasts.len() > MAX_TOASTS {
            self.toasts.remove(0);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_FOR).await;
            this.update(cx, |this, cx| this.dismiss_toast(id, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// One event of the backend.
    pub fn apply(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::State(state) => self.state = Some(state),
            Event::RefreshHandled => {
                self.pending_refreshes = self.pending_refreshes.saturating_sub(1);
            }
            Event::InstallSlot(id) => {
                self.installing_slot = id;
                self.restart_if_free();
            }
            Event::InstallSelected { id, release } => {
                self.install_releases.insert(id, release);
            }
            Event::Progress { id, ev } => {
                self.tracks.entry(id.clone()).or_insert_with(|| Track {
                    started: Instant::now(),
                });
                self.progress.insert(id, ev);
            }
            Event::Done { id } => {
                let outcome = if self.progress.get(&id) == Some(&OpEvent::Installing) {
                    crate::history::Outcome::Updated
                } else {
                    crate::history::Outcome::Current
                };
                self.record_individual_result(&id, outcome, None, cx);
                self.finish(&id);
                self.restart_if_free();
            }
            Event::QuickOpenFinished {
                request,
                id,
                result,
            } => {
                self.quick_open_finished = Some((request, result.is_ok()));
                if let Err(error) = result {
                    let name = self.app_name(&id);
                    self.push_toast(message_for(&error, Some(&name), self.locale), cx);
                }
            }
            Event::AppOpened(id) => crate::personal_home::opened(id, cx),
            Event::RepairNoticeCleared(id) => {
                self.repair_notices.remove(&id);
                self.repair_notice_errors.remove(&id);
            }
            Event::RepairNotice { id, result } => {
                self.repair_notices.remove(&id);
                self.repair_notice_errors.remove(&id);
                match result {
                    Ok(Some(notice)) => {
                        self.repair_notices.insert(id, notice);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        self.repair_notice_errors.insert(id);
                    }
                }
            }
            Event::RepairRecoveryAbsent(id) => {
                self.finish(&id);
                let key = if self.repair_notices.contains_key(&id) {
                    "repair.no_active_with_leftovers"
                } else {
                    "repair.no_interruption"
                };
                self.push_toast(t(self.locale, key).into(), cx);
                self.restart_if_free();
            }
            Event::AppOfferChanged(id) => {
                self.record_individual_result(&id, crate::history::Outcome::Changed, None, cx);
                self.finish(&id);
                self.push_toast(t(self.locale, "queue.offer_changed").into(), cx);
                self.restart_if_free();
            }
            Event::SelfUpdate(state) => self.set_self_update(state, cx),
            Event::SelfUpdateRejected { kind, state } => {
                self.restart_requested = false;
                self.restart_when_ready = false;
                self.restart_due = false;
                self.set_self_update(state, cx);
                self.push_toast(
                    t(
                        self.locale,
                        hedgerow_ui_model::self_update::error_key(kind, cfg!(target_os = "macos")),
                    )
                    .into(),
                    cx,
                );
            }
            Event::UpdateQueue(queue) => {
                self.record_queue_results(&queue, cx);
                if queue.active {
                    self.queue_requested = None;
                }
                if let Some(previous) = self.update_queue.running().cloned() {
                    if queue.running() != Some(&previous) {
                        self.finish(&previous);
                    }
                }
                if queue.active {
                    self.restart_when_ready = false;
                    self.restart_due = false;
                }
                self.update_queue = queue;
            }
            Event::UpdateQueueRejected(kind) => {
                self.queue_requested = None;
                let key = match kind {
                    OpErrorKind::Busy => "queue.busy",
                    OpErrorKind::NotAvailable => "queue.no_items",
                    kind => hedgerow_ui_model::errors::global_message_key(kind),
                };
                self.push_toast(t(self.locale, key).into(), cx);
            }
            Event::Failed { id, err } => {
                self.failed(id, err, cx);
                self.restart_if_free();
            }
            Event::AppActionRejected { id, err } => {
                let name = self.app_name(&id);
                eprintln!("hedgerow: {err}");
                self.push_toast(message_for(&err, Some(&name), self.locale), cx);
            }
            Event::LinkFailed { id, err } => {
                eprintln!("hedgerow: {err}");
                let text = match id {
                    Some(id) => hedgerow_ui_model::tf(
                        self.locale,
                        "error.website",
                        &[("app", &self.app_name(&id))],
                    ),
                    None => t(self.locale, "error.global.website").into(),
                };
                self.push_toast(text, cx);
            }
            Event::ImageReady { url, path } => self.load_picture(url, path, cx),
        }
        self.publish_termination_policy();
        crate::notifications::invalidate(self, cx);
        cx.notify();
    }

    /// A new state of the update of Hedgerow itself.
    fn set_self_update(&mut self, state: SelfUpdateState, cx: &mut Context<Self>) {
        self.self_generation += 1;
        if matches!(
            state,
            SelfUpdateState::Failed(_) | SelfUpdateState::Relaunching
        ) {
            self.restart_requested = false;
        }
        match &state {
            SelfUpdateState::Relaunching => self.quit_requested = true,
            // The restart that the user asked for is decided by `restart_if_free`, below.
            SelfUpdateState::Ready
            | SelfUpdateState::Downloading { .. }
            | SelfUpdateState::Installing => {}
            _ => self.restart_when_ready = false,
        }
        let brief = matches!(
            state,
            SelfUpdateState::UpToDate | SelfUpdateState::NotConfigured
        );
        self.self_update.apply(state);
        self.restart_if_free();
        if brief {
            let generation = self.self_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SELF_ANSWER_FOR).await;
                this.update(cx, |this, cx| {
                    if this.self_generation == generation {
                        this.self_update.expire();
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Whether an app is being installed or removed.
    pub fn apps_busy(&self) -> bool {
        self.queue_busy()
            || self.installing_slot.is_some()
            || !self.install_releases.is_empty()
            || !self.progress.is_empty()
            || !self.uninstalling.is_empty()
    }

    pub fn can_quit(&self) -> bool {
        !self.apps_busy() && !self.self_update.is_busy() && !self.restart_requested
    }

    #[cfg(any(target_os = "macos", all(test, not(windows))))]
    pub(crate) fn permits_native_termination(&self) -> bool {
        self.quit_requested || self.can_quit()
    }

    fn publish_termination_policy(&self) {
        #[cfg(target_os = "macos")]
        // AppKit can call into the delegate while GPUI is already borrowed.
        crate::background::macos_termination::set_termination_allowed(
            self.permits_native_termination(),
        );
    }

    /// The restart that the user asked for is due when the update is in place and no app is being
    /// installed or removed: an install is never cut short.
    fn restart_if_free(&mut self) {
        if self.restart_when_ready
            && *self.self_update.state() == SelfUpdateState::Ready
            && !self.apps_busy()
        {
            self.restart_when_ready = false;
            self.restart_due = true;
        }
    }

    /// Whether the restart of an update that has been asked for is due now. Taken once.
    pub fn take_restart_due(&mut self) -> bool {
        std::mem::take(&mut self.restart_due)
    }

    /// The user closed the failure of the update.
    pub fn dismiss_self_update(&mut self, cx: &mut Context<Self>) {
        self.self_generation += 1;
        self.self_update.dismiss();
        cx.notify();
    }

    fn installed_version(&self, id: &AppId) -> Option<String> {
        match &self.card(id)?.view.status {
            hedgerow_core::AppStatus::Installed { version, .. } => {
                version.as_ref().map(ToString::to_string)
            }
            hedgerow_core::AppStatus::UpdateAvailable { installed, .. } => {
                Some(installed.to_string())
            }
            _ => None,
        }
    }

    fn record_individual_result(
        &self,
        id: &AppId,
        outcome: crate::history::Outcome,
        reason: Option<crate::history::FailureReason>,
        cx: &mut App,
    ) {
        let Some(Command::Update(update)) = self.last_command.get(id) else {
            return;
        };
        self.record_result(update, outcome, reason, cx);
    }

    fn record_queue_results(&self, queue: &UpdateQueue, cx: &mut App) {
        if queue.new_installs {
            return;
        }
        use crate::history::Outcome;
        use hedgerow_backend::QueueItemStatus as Status;
        for row in &queue.items {
            let previous = self
                .update_queue
                .items
                .iter()
                .find(|item| item.update == row.update);
            let (result, reason) = match (previous.map(|row| row.status), row.status) {
                (Some(Status::Running), Status::Updated) => (Outcome::Updated, None),
                (Some(Status::Running), Status::AlreadyCurrent) => (Outcome::Current, None),
                (Some(Status::Running), Status::OfferChanged) => (Outcome::Changed, None),
                (Some(Status::Running), Status::Failed(kind)) => {
                    (Outcome::Failed, Some(kind.into()))
                }
                (Some(Status::Waiting), Status::Stopped) => (Outcome::Stopped, None),
                _ => continue,
            };
            self.record_result(&row.update, result, reason, cx);
        }
    }

    fn record_result(
        &self,
        update: &hedgerow_backend::AppUpdate,
        outcome: crate::history::Outcome,
        reason: Option<crate::history::FailureReason>,
        cx: &mut App,
    ) {
        let id = &update.id;
        let release = self.install_releases.get(id);
        let from = release
            .and_then(|release| release.installed.as_ref())
            .map(ToString::to_string)
            .or_else(|| self.requested_updates.get(id).cloned().flatten())
            .or_else(|| {
                (outcome != crate::history::Outcome::Updated)
                    .then(|| self.installed_version(id))
                    .flatten()
            });
        let to = if outcome == crate::history::Outcome::Current {
            self.installed_version(id)
                .unwrap_or_else(|| update.version.to_string())
        } else {
            update.version.to_string()
        };
        crate::history::record(
            crate::history::Entry {
                app: id.clone(),
                from,
                to,
                outcome,
                reason,
                at: (self.clock)().to_string(),
            },
            cx,
        );
    }

    fn finish(&mut self, id: &AppId) {
        self.install_releases.remove(id);
        self.requested_updates.remove(id);
        self.progress.remove(id);
        self.uninstalling.remove(id);
        self.tracks.remove(id);
        self.last_command.remove(id);
    }

    fn failed(&mut self, id: Option<AppId>, err: OpError, cx: &mut Context<Self>) {
        // The detail is for whoever reads the log; the user gets the message of the kind.
        eprintln!("hedgerow: {err}");
        let name = id.as_ref().map(|id| self.app_name(id));
        if let Some(id) = &id {
            let outcome = if err.kind == OpErrorKind::Cancelled {
                crate::history::Outcome::Stopped
            } else {
                crate::history::Outcome::Failed
            };
            let reason = (outcome == crate::history::Outcome::Failed).then(|| err.kind.into());
            self.record_individual_result(id, outcome, reason, cx);
            self.install_releases.remove(id);
            self.requested_updates.remove(id);
            self.progress.remove(id);
            self.uninstalling.remove(id);
            self.tracks.remove(id);
        }
        let retry = id.as_ref().and_then(|id| self.last_command.remove(id));
        match (err.kind, id) {
            (OpErrorKind::AppRunning, Some(id)) => {
                let name = name.unwrap_or_else(|| id.to_string());
                self.sheet = Some(Sheet::CloseApp { id, name, retry });
            }
            // The user stopped it themselves.
            (OpErrorKind::Cancelled, _) => {}
            // The banner says that the catalog could not be fetched.
            (OpErrorKind::Offline, None) => {}
            _ => {
                let text = message_for(&err, name.as_deref(), self.locale);
                self.push_toast(text, cx);
            }
        }
    }

    fn load_picture(&mut self, url: Url, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { read_picture(&path) })
                .await;
            if let Some(picture) = loaded {
                this.update(cx, |this, cx| {
                    this.pictures.insert(url, picture);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

/// Reads a picture of the cache. Only a PNG of the allowed size is kept; the file may not be
/// larger than what the cache keeps.
pub fn read_picture(path: &Path) -> Option<Picture> {
    use std::io::Read;
    #[cfg(feature = "demo")]
    if path.extension().is_some_and(|e| e == "svg") {
        return demo_svg_picture(path);
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    picture_from_bytes(bytes)
}

/// A picture from the bytes of a file: only a PNG of the allowed size, never anything else.
pub fn picture_from_bytes(bytes: Vec<u8>) -> Option<Picture> {
    if !is_picture(&bytes) {
        return None;
    }
    let aspect = picture_aspect(&bytes);
    Some(Picture {
        image: Arc::new(Image::from_bytes(ImageFormat::Png, bytes)),
        aspect,
    })
}

/// The demo draws its pictures as SVG written by the demo itself into its own folder, so they
/// are the one place where an SVG is taken from a file. (Debug builds with the `demo` feature
/// only; a shipped program has no such path.)
#[cfg(feature = "demo")]
pub fn demo_svg_picture(path: &Path) -> Option<Picture> {
    let text = std::fs::read_to_string(path).ok()?;
    let aspect = text
        .split("viewBox=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|numbers| {
            let numbers: Vec<f32> = numbers
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect();
            match numbers[..] {
                [_, _, width, height] if height > 0.0 => Some(width / height),
                _ => None,
            }
        });
    Some(Picture {
        image: Arc::new(Image::from_bytes(ImageFormat::Svg, text.into_bytes())),
        aspect,
    })
}

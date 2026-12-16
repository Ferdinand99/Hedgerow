//! The loop that runs on the thread of the backend: it takes the commands of the window, keeps the
//! picture of the world (catalog, what is installed, what the releases offer, the pictures) and
//! tells the window what changed.
//!
//! Everything that blocks (the registry, the process list, the installers, hashing a big file)
//! runs on blocking threads of the runtime with a time limit; nothing here ever runs on the thread
//! of the window.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use hedgerow_catalog::{
    freshness, AppEntry, AppId, Freshness, Platforms, TrustedKeys, VerifiedCatalog,
};
use hedgerow_core::{
    parse_latest, ArtifactError, Installation, LatestManifest, Net, Target, MAX_LATEST_BYTES,
};
use hedgerow_platform::{Platform, PlatformError, RepairNotice};
use jiff::Timestamp;
use semver::Version;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;
use url::Url;

use crate::catalog_store::CatalogStore;
use crate::deps::AppDeps;
use crate::errors::{OpError, OpErrorKind};
use crate::fsutil::{clear_dir, ensure_private_dir};
use crate::images::ImageCache;
use crate::instance::InstanceLock;
use crate::ops::InstallOutcome;
use crate::self_update::{SelfUpdate, SelfWork};
use crate::state::{
    build_state, has_target, CatalogSource, Inputs, LauncherState, UpdateCheckStatus,
};
use crate::{AppUpdate, CatalogInterval, Command, Event, UpdateQueue, HEDGEROW_ILLUSTRATION_URL};

/// A cached catalog can expire between checks while the window is idle.
const CHECK_FRESHNESS_EVERY: Duration = Duration::from_secs(30);
/// How many requests for `latest.json` or for pictures are in flight at once.
const PARALLEL_FETCHES: usize = 4;
/// How long finding what is installed may take (it asks the registry, the store and the disk).
const DETECT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the check of the process list may take.
const RUNNING_TIMEOUT: Duration = Duration::from_secs(60);

/// Removes the addresses that are there twice, keeping the order.
fn dedup(urls: Vec<Url>) -> Vec<Url> {
    let mut seen = HashSet::new();
    urls.into_iter()
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

/// What is known, behind one lock that is never held across an `await`.
pub(crate) struct Shared {
    pub catalog: Option<VerifiedCatalog>,
    pub source: CatalogSource,
    pub last_error: Option<OpErrorKind>,
    installations: Installations,
    repair_notice_requests: HashMap<AppId, u64>,
    deferred_repair_notices: HashSet<AppId>,
    /// What `latest.json` of each app said when it was last fetched.
    pub manifests: HashMap<AppId, Result<LatestManifest, ArtifactError>>,
    pub checked_manifests: HashSet<AppId>,
    /// Offers an operation invalidated during the only refresh allowed to be in flight.
    /// Its guard discards these when that refresh ends.
    superseded_offers: HashMap<AppId, Version>,
    pub last_success: Option<Timestamp>,
    /// A later app operation can change what is installed, but cannot complete a failed check.
    check_succeeded: bool,
    pub icons: HashMap<Url, PathBuf>,
    pub refreshing: bool,
    check_generation: u64,
    /// False once the check of the folders at the start failed: nothing is installed or written
    /// to the cache until the program is started again.
    pub storage_ok: bool,
    /// Whether the leftovers of installs that did not finish have been cleaned up (once per run).
    pub swept: bool,
}

impl Shared {
    fn current_app(&self, id: &AppId) -> Option<&AppEntry> {
        self.catalog
            .as_ref()?
            .catalog()
            .apps
            .iter()
            .find(|app| &app.id == id)
    }

    fn detection_revision(&self, app: &AppEntry, target: Option<Target>) -> Option<u64> {
        let current = self.current_app(&app.id)?;
        same_detection_target(current, app, target)
            .then(|| self.installations.target_revision(&app.id))
    }

    /// Called with the state lock held before the platform job can start.
    pub(crate) fn reserve_mutation(
        &mut self,
        app: &AppEntry,
        target: Option<Target>,
    ) -> Result<u64, OpError> {
        let revision = self
            .detection_revision(app, target)
            .ok_or_else(changed_detection_target)?;
        self.installations.mutating.insert(app.id.clone());
        Ok(revision)
    }

    fn set_catalog(&mut self, verified: VerifiedCatalog, target: Option<Target>) -> Vec<AppId> {
        let mut changed = Vec::new();
        if let Some(previous) = &self.catalog {
            for old in &previous.catalog().apps {
                let next = verified.catalog().apps.iter().find(|app| app.id == old.id);
                let same_target = next.is_some_and(|app| same_detection_target(old, app, target));
                if !same_target {
                    self.installations.invalidate_target(&old.id);
                }
                if !same_target
                    || next.is_some_and(|app| {
                        old.update_pubkey != app.update_pubkey
                            || old.latest_json_url != app.latest_json_url
                    })
                {
                    changed.push(old.id.clone());
                }
            }
        }
        self.catalog = Some(verified);
        changed
    }
}

/// Compare the platform fields that identify an installation. With no target, compare both
/// platforms for the conservative pre-install check. Download sizes describe releases.
pub(crate) fn same_detection_target(a: &AppEntry, b: &AppEntry, target: Option<Target>) -> bool {
    fn detection_platforms(platforms: &Platforms, target: Option<Target>) -> Platforms {
        let mut platforms = platforms.clone();
        match target {
            Some(Target::WindowsX64) => platforms.darwin_universal = None,
            Some(Target::MacUniversal) => platforms.windows_x86_64 = None,
            None => {}
        }
        if let Some(windows) = &mut platforms.windows_x86_64 {
            windows.download_bytes = None;
        }
        if let Some(mac) = &mut platforms.darwin_universal {
            mac.download_bytes = None;
        }
        platforms
    }

    a.id == b.id
        && detection_platforms(&a.platforms, target) == detection_platforms(&b.platforms, target)
}

fn changed_detection_target() -> OpError {
    OpError::new(
        OpErrorKind::CatalogInvalid,
        "the catalog changed which installation to look for; try again",
    )
}

type Detection = Result<Option<Installation>, ()>;

#[derive(Default)]
struct Installations {
    /// An absent entry has not been looked up yet.
    known: HashMap<AppId, Option<Installation>>,
    failed: HashSet<AppId>,
    /// The platform is changing these installations or has not yet been checked afterwards.
    mutating: HashSet<AppId>,
    /// A bulk scan must not overwrite a result published by an app operation after it began.
    revisions: HashMap<AppId, u64>,
    /// Changes even if a target later returns to the same identity. Ordinary detections do
    /// not change it.
    target_revisions: HashMap<AppId, u64>,
}

impl Installations {
    fn revision(&self, id: &AppId) -> u64 {
        self.revisions.get(id).copied().unwrap_or_default()
    }

    fn target_revision(&self, id: &AppId) -> u64 {
        self.target_revisions.get(id).copied().unwrap_or_default()
    }

    fn invalidate_target(&mut self, id: &AppId) {
        *self.target_revisions.entry(id.clone()).or_default() += 1;
        self.known.remove(id);
        self.record(id, Err(()));
    }

    fn record(&mut self, id: &AppId, found: Detection) {
        *self.revisions.entry(id.clone()).or_default() += 1;
        match found {
            Ok(found) => {
                self.failed.remove(id);
                self.known.insert(id.clone(), found);
            }
            Err(()) => {
                self.failed.insert(id.clone());
            }
        }
    }

    fn record_scan(
        &mut self,
        scanned: Vec<(AppId, u64)>,
        found: Result<Vec<Detection>, OpError>,
    ) -> Vec<(AppId, bool)> {
        let mut accepted = Vec::new();
        let mut found = found.unwrap_or_default().into_iter();
        for (id, revision) in scanned {
            // A timed-out scan has no answers. Only mark apps that still have the same revision.
            let result = found.next().unwrap_or(Err(()));
            if self.revision(&id) == revision && !self.mutating.contains(&id) {
                let conclusive = result.is_ok();
                self.record(&id, result);
                accepted.push((id, conclusive));
            }
        }
        accepted
    }
}

/// Which operations are running.
#[derive(Default)]
pub(crate) struct Busy {
    apps: HashMap<AppId, ReservationKind>,
    pub installing: Option<AppId>,
    pub cancels: HashMap<AppId, watch::Sender<bool>>,
    pub queue: UpdateQueue,
    pub install_approvals: Vec<crate::InstallApproval>,
    /// A mandatory catalog failure survives transient errors until a fresh catalog is verified.
    pub catalog_block: Option<OpErrorKind>,
    /// The active sequence stays stopped even if the catalog is repaired before its worker ends.
    pub queue_catalog_stop: Option<OpErrorKind>,
    self_installs: usize,
    relaunches: usize,
    pub relaunch_started: bool,
}

impl Busy {
    pub(crate) fn has_app_work(&self) -> bool {
        !self.apps.is_empty()
    }

    pub(crate) fn self_work_pending(&self) -> bool {
        self.self_installs != 0 || self.relaunches != 0 || self.relaunch_started
    }
}

/// Reserves launcher self-update work at admission, even while it waits behind a self-check.
pub(crate) struct SelfWorkGuard {
    ctx: Arc<Ctx>,
    relaunch: bool,
}

impl Drop for SelfWorkGuard {
    fn drop(&mut self) {
        let mut busy = self.ctx.lock_busy();
        if self.relaunch {
            busy.relaunches -= 1;
        } else {
            busy.self_installs -= 1;
        }
    }
}

pub(crate) struct Ctx {
    pub net_catalog: Net,
    pub net_releases: Net,
    pub keys: TrustedKeys,
    pub platform: Arc<dyn Platform>,
    pub data_dir: PathBuf,
    pub clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    pub launcher_version: Version,
    pub target: Option<Target>,
    pub store: CatalogStore,
    pub images: ImageCache,
    image_requests: watch::Sender<()>,
    pub events: Sender<Event>,
    pub shared: Mutex<Shared>,
    pub busy: Mutex<Busy>,
    /// Set when the backend stops: running downloads end.
    pub shutdown: watch::Sender<bool>,
    /// The update of the launcher itself.
    pub self_update: SelfUpdate,
    /// Held for as long as the backend runs.
    _instance_lock: InstanceLock,
    #[cfg(feature = "test-support")]
    pub url_map: Option<crate::deps::UrlMap>,
    #[cfg(feature = "test-support")]
    mutation_timeout: Option<Duration>,
    #[cfg(feature = "test-support")]
    pub before_install_admission: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// The slot of one operation on one app. Dropping it, however the operation ended, frees the app
/// (and the one place for an install) again.
pub(crate) struct OpGuard {
    ctx: Arc<Ctx>,
    id: AppId,
    installing: bool,
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        let lookup = {
            let mut busy = self.ctx.lock_busy();
            let kind = busy.apps.remove(&self.id);
            busy.cancels.remove(&self.id);
            if self.installing && busy.installing.as_ref() == Some(&self.id) {
                busy.installing = None;
                self.ctx.send(Event::InstallSlot(None));
            }
            kind.filter(|kind| *kind != ReservationKind::Open)
                .and_then(|_| {
                    let mut shared = self.ctx.lock_shared();
                    if shared.deferred_repair_notices.remove(&self.id) {
                        self.ctx.begin_repair_notice_locked(&mut shared, &self.id)
                    } else {
                        None
                    }
                })
        };
        if let Some(lookup) = lookup {
            self.ctx.spawn_repair_notice(lookup, None);
        }
    }
}

/// Ends the refresh flag when the refresh ends, however it ends.
struct RefreshGuard<'a> {
    ctx: &'a Ctx,
    finished: bool,
}

impl Drop for RefreshGuard<'_> {
    fn drop(&mut self) {
        let mut shared = self.ctx.lock_shared();
        shared.refreshing = false;
        shared.superseded_offers.clear();
        if !self.finished {
            shared.last_error.get_or_insert(OpErrorKind::Other);
        }
        let now = self.ctx.now();
        let mut state = self.ctx.state(&shared, now, self.finished);
        shared.check_succeeded = state.update_check.status == UpdateCheckStatus::Complete;
        if shared.check_succeeded {
            shared.last_success = Some(now);
            state.update_check.last_success = Some(now);
        }
        self.ctx.send(Event::State(state));
    }
}

impl Ctx {
    fn new(deps: AppDeps, events: Sender<Event>, image_requests: watch::Sender<()>) -> Ctx {
        let data_dir = deps.data_dir;
        let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::from(deps.clock);
        let store = CatalogStore::new(&data_dir);
        #[cfg(feature = "test-support")]
        let store = match &deps.url_map {
            Some(map) => store.with_url_map(map.clone()),
            None => store,
        };
        Ctx {
            net_catalog: deps.net_catalog,
            net_releases: deps.net_releases,
            keys: deps.keys,
            platform: Arc::from(deps.platform),
            images: ImageCache::new(data_dir.join("images")).with_clock(clock.clone()),
            image_requests,
            data_dir,
            clock,
            launcher_version: deps.launcher_version,
            target: deps.target,
            store,
            events,
            shared: Mutex::new(Shared {
                catalog: None,
                source: CatalogSource::Cache,
                last_error: None,
                installations: Installations::default(),
                repair_notice_requests: HashMap::new(),
                deferred_repair_notices: HashSet::new(),
                manifests: HashMap::new(),
                checked_manifests: HashSet::new(),
                superseded_offers: HashMap::new(),
                last_success: None,
                check_succeeded: false,
                icons: HashMap::new(),
                refreshing: false,
                check_generation: 0,
                storage_ok: true,
                swept: false,
            }),
            busy: Mutex::new(Busy::default()),
            shutdown: watch::channel(false).0,
            self_update: SelfUpdate::new(deps.self_update),
            _instance_lock: deps.instance_lock,
            #[cfg(feature = "test-support")]
            url_map: deps.url_map,
            #[cfg(feature = "test-support")]
            mutation_timeout: deps.mutation_timeout,
            #[cfg(feature = "test-support")]
            before_install_admission: deps.before_install_admission,
        }
    }

    pub(crate) fn lock_shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn lock_busy(&self) -> MutexGuard<'_, Busy> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn now(&self) -> Timestamp {
        (self.clock)()
    }

    pub(crate) fn downloads_dir(&self) -> PathBuf {
        self.data_dir.join("downloads")
    }

    /// An address from the catalog, as it is fetched (the tests send them to a local server).
    pub(crate) fn map_url(&self, url: &Url) -> Url {
        #[cfg(feature = "test-support")]
        if let Some(map) = &self.url_map {
            return map(url);
        }
        url.clone()
    }

    pub(crate) fn send(&self, event: Event) {
        // The channel has no limit, so this only fails when the window is gone.
        let _ = self.events.try_send(event);
    }

    fn state(&self, shared: &Shared, now: Timestamp, check_succeeded: bool) -> LauncherState {
        build_state(&Inputs {
            catalog: shared.catalog.as_ref(),
            source: shared.source,
            last_error: shared.last_error,
            now,
            target: self.target,
            launcher_version: &self.launcher_version,
            installs: &shared.installations.known,
            detect_failed: &shared.installations.failed,
            mutating: &shared.installations.mutating,
            manifests: &shared.manifests,
            checked_manifests: &shared.checked_manifests,
            last_success: shared.last_success,
            check_succeeded,
            icons: &shared.icons,
            checking: shared.refreshing,
            check_generation: shared.check_generation,
        })
    }

    pub(crate) fn emit_state(&self) {
        let shared = self.lock_shared();
        self.send(Event::State(self.state(
            &shared,
            self.now(),
            shared.check_succeeded,
        )));
    }

    /// Runs `f` on a blocking thread and waits for it, at most `limit`. When the time is up the
    /// call is given up on, but the thread goes on to the end (whatever it holds is released
    /// when it is done).
    pub(crate) async fn blocking<T: Send + 'static>(
        &self,
        limit: Duration,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, OpError> {
        match tokio::time::timeout(limit, tokio::task::spawn_blocking(f)).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => Err(OpError::other(format!("a task of the program failed: {e}"))),
            Err(_) => Err(OpError::other("it took too long")),
        }
    }

    /// The app of the catalog and how fresh the catalog is now.
    pub(crate) fn app_entry(&self, id: &AppId) -> Result<(AppEntry, Freshness), OpError> {
        self.app_entry_for_install(id, false)
    }

    pub(crate) fn app_entry_for_install(
        &self,
        id: &AppId,
        check_catalog_block: bool,
    ) -> Result<(AppEntry, Freshness), OpError> {
        let mut busy = self.lock_busy();
        let shared = self.lock_shared();
        self.install_entry_locked(&mut busy, &shared, id, check_catalog_block)
    }

    /// The caller holds Busy before Shared, in the same order as catalog rejection.
    pub(crate) fn install_entry_locked(
        &self,
        busy: &mut Busy,
        shared: &Shared,
        id: &AppId,
        check_catalog_block: bool,
    ) -> Result<(AppEntry, Freshness), OpError> {
        if check_catalog_block {
            let blocked = if busy.queue.active {
                busy.queue_catalog_stop.or(busy.catalog_block)
            } else {
                busy.catalog_block
            };
            if let Some(kind) = blocked {
                return Err(OpError::new(
                    kind,
                    "the catalog must be verified before updating apps",
                ));
            }
        }
        let verified = shared.catalog.as_ref().ok_or_else(|| {
            OpError::new(OpErrorKind::CatalogOutdated, "there is no catalog to go by")
        })?;
        let app = verified
            .catalog()
            .apps
            .iter()
            .find(|a| &a.id == id)
            .cloned()
            .ok_or_else(|| {
                OpError::new(
                    OpErrorKind::NotAvailable,
                    format!("{id} is not in the catalog"),
                )
            })?;
        let fresh = freshness(verified.catalog(), self.now());
        if check_catalog_block && fresh != Freshness::Fresh {
            self.block_catalog_updates(busy, OpErrorKind::CatalogOutdated);
        }
        Ok((app, fresh))
    }

    /// Takes the place of an operation on `id` (and, for an install, the one place for an
    /// install), or says [`OpErrorKind::Busy`].
    pub(crate) fn acquire(
        self: &Arc<Self>,
        id: &AppId,
        kind: ReservationKind,
        queued: bool,
    ) -> Result<(Arc<OpGuard>, watch::Receiver<bool>), AdmissionError> {
        let mut busy = self.lock_busy();
        let occupied = busy
            .apps
            .get(id)
            .is_some_and(|active| *active != ReservationKind::Open);
        if busy.relaunches != 0 || busy.relaunch_started || (busy.queue.active && !queued) {
            return Err(AdmissionError {
                occupied,
                error: OpError::new(
                    OpErrorKind::Busy,
                    "an update queue or launcher restart is in progress",
                ),
            });
        }
        if busy.apps.contains_key(id) {
            return Err(AdmissionError {
                occupied,
                error: OpError::new(
                    OpErrorKind::Busy,
                    format!("something is already being done with {id}"),
                ),
            });
        }
        let installing = matches!(kind, ReservationKind::Install | ReservationKind::Repair);
        if installing {
            if let Some(other) = &busy.installing {
                return Err(AdmissionError {
                    occupied: false,
                    error: OpError::new(
                        OpErrorKind::Busy,
                        format!("{other} is being installed; one install at a time"),
                    ),
                });
            }
            busy.installing = Some(id.clone());
            self.send(Event::InstallSlot(Some(id.clone())));
        }
        if kind != ReservationKind::Open {
            let mut shared = self.lock_shared();
            if shared.repair_notice_requests.contains_key(id) {
                self.clear_repair_notice(&mut shared, id);
                // Repair already checks its result in the command's completion path.
                if kind != ReservationKind::Repair {
                    shared.deferred_repair_notices.insert(id.clone());
                }
            }
        }
        busy.apps.insert(id.clone(), kind);
        let (tx, rx) = watch::channel(false);
        busy.cancels.insert(id.clone(), tx);
        Ok((
            Arc::new(OpGuard {
                ctx: self.clone(),
                id: id.clone(),
                installing,
            }),
            rx,
        ))
    }

    async fn detect(&self, app: &AppEntry) -> Result<Option<Installation>, OpError> {
        let platform = self.platform.clone();
        let entry = app.clone();
        self.blocking(DETECT_TIMEOUT, move || platform.detect(&entry))
            .await
            .and_then(|result| result.map_err(OpError::from))
    }

    fn clear_repair_notice(&self, shared: &mut Shared, id: &AppId) -> u64 {
        let request = shared.repair_notice_requests.entry(id.clone()).or_default();
        *request += 1;
        self.send(Event::RepairNoticeCleared(id.clone()));
        *request
    }

    fn begin_repair_notice(&self, id: &AppId, automatic: bool) -> Option<(AppEntry, u64, u64)> {
        let busy = self.lock_busy();
        let mut shared = self.lock_shared();
        match busy.apps.get(id) {
            None | Some(ReservationKind::Open) => {}
            Some(kind) if automatic => {
                self.clear_repair_notice(&mut shared, id);
                if *kind != ReservationKind::Repair {
                    shared.deferred_repair_notices.insert(id.clone());
                }
                return None;
            }
            Some(_) => {
                self.send(Event::AppActionRejected {
                    id: id.clone(),
                    err: OpError::new(
                        OpErrorKind::Busy,
                        "the repair status cannot be checked while the app is changing",
                    ),
                });
                return None;
            }
        }
        self.begin_repair_notice_locked(&mut shared, id)
    }

    fn begin_repair_notice_locked(
        &self,
        shared: &mut Shared,
        id: &AppId,
    ) -> Option<(AppEntry, u64, u64)> {
        let request = self.clear_repair_notice(shared, id);
        let Some(app) = shared.current_app(id).cloned() else {
            self.send(Event::RepairNotice {
                id: id.clone(),
                result: Err(changed_detection_target()),
            });
            return None;
        };
        let target = shared.installations.target_revision(id);
        Some((app, target, request))
    }

    /// Called only for accepted installation observations, with Busy before Shared.
    fn observed_installation_locked(
        &self,
        busy: &Busy,
        shared: &mut Shared,
        id: &AppId,
        conclusive: bool,
    ) -> Option<(AppEntry, u64, u64)> {
        if !shared.repair_notice_requests.contains_key(id) {
            return None;
        }
        match busy.apps.get(id) {
            Some(ReservationKind::Repair) => {
                self.clear_repair_notice(shared, id);
                None
            }
            Some(ReservationKind::Install | ReservationKind::Uninstall) => {
                self.clear_repair_notice(shared, id);
                shared.deferred_repair_notices.insert(id.clone());
                None
            }
            _ if conclusive => self.begin_repair_notice_locked(shared, id),
            _ => {
                self.clear_repair_notice(shared, id);
                self.send(Event::RepairNotice {
                    id: id.clone(),
                    result: Err(OpError::other("the installed app could not be checked")),
                });
                None
            }
        }
    }

    fn repair_finished_notice(&self, id: &AppId) -> Option<(AppEntry, u64, u64)> {
        let busy = self.lock_busy();
        let mut shared = self.lock_shared();
        if busy
            .apps
            .get(id)
            .is_some_and(|kind| *kind != ReservationKind::Open)
        {
            // A blocking platform call may still hold the reservation after a timeout.
            self.clear_repair_notice(&mut shared, id);
            shared.deferred_repair_notices.insert(id.clone());
            return None;
        }
        self.begin_repair_notice_locked(&mut shared, id)
    }

    fn spawn_repair_notice(
        self: &Arc<Self>,
        lookup: (AppEntry, u64, u64),
        reveal: Option<Arc<OpGuard>>,
    ) {
        let ctx = self.clone();
        tokio::spawn(async move { ctx.repair_notice_action(lookup, reveal).await });
    }

    async fn read_repair_notice(&self, app: &AppEntry) -> Result<Option<RepairNotice>, OpError> {
        // macOS finds the record by signed bundle ID, even if the live app is absent.
        // Windows detection is read-only here; a notice can never publish installation state.
        let installed = if self.target == Some(Target::MacUniversal) {
            None
        } else {
            self.detect(app).await?
        };
        let platform = self.platform.clone();
        let app = app.clone();
        self.blocking(Duration::from_secs(30), move || {
            platform.repair_notice(&app, installed.as_ref())
        })
        .await?
        .map_err(OpError::from)
    }

    async fn repair_notice_action(
        self: &Arc<Self>,
        lookup: (AppEntry, u64, u64),
        reveal: Option<Arc<OpGuard>>,
    ) {
        let (app, target, request) = lookup;
        let current = |busy: &Busy, shared: &Shared| {
            shared.detection_revision(&app, self.target) == Some(target)
                && shared.repair_notice_requests.get(&app.id) == Some(&request)
                && busy
                    .apps
                    .get(&app.id)
                    .is_none_or(|kind| *kind == ReservationKind::Open)
        };
        let result = if let Some(guard) = reveal {
            {
                let busy = self.lock_busy();
                let shared = self.lock_shared();
                if !current(&busy, &shared) {
                    return;
                }
            }
            let platform = self.platform.clone();
            let entry = app.clone();
            self.blocking(Duration::from_secs(30), move || {
                let _guard = guard;
                platform.reveal_repair(&entry)
            })
            .await
            .and_then(|result| result.map(Some).map_err(OpError::from))
        } else {
            self.read_repair_notice(&app).await
        };
        let busy = self.lock_busy();
        let shared = self.lock_shared();
        if current(&busy, &shared) {
            self.send(Event::RepairNotice {
                id: app.id.clone(),
                result,
            });
        }
    }

    /// Looks the app up on the system and records even an inconclusive result or timeout.
    pub(crate) async fn detect_one(
        self: &Arc<Self>,
        app: &AppEntry,
    ) -> Result<Option<Installation>, OpError> {
        let revision = self
            .lock_shared()
            .detection_revision(app, self.target)
            .ok_or_else(changed_detection_target)?;
        let found = self.detect(app).await;
        let lookup = {
            let busy = self.lock_busy();
            let mut shared = self.lock_shared();
            if shared.detection_revision(app, self.target) != Some(revision) {
                return Err(changed_detection_target());
            }
            shared
                .installations
                .record(&app.id, found.as_ref().cloned().map_err(|_| ()));
            // Equal metadata cannot identify the directory a previous notice verified.
            self.observed_installation_locked(&busy, &mut shared, &app.id, found.is_ok())
        };
        if let Some(lookup) = lookup {
            self.spawn_repair_notice(lookup, None);
        }
        found
    }

    /// A deadline makes the status uncertain. The operation holding the app slot still waits
    /// for the platform and publishes a fresh detection before reporting any terminal result.
    pub(crate) async fn mutate_app(
        &self,
        app: &AppEntry,
        original_revision: u64,
        deadline: Duration,
        change: impl FnOnce() -> Result<(), PlatformError> + Send + 'static,
        confirm: impl FnOnce(Option<Installation>) -> Result<(), OpError>,
    ) -> Result<(), OpError> {
        #[cfg(feature = "test-support")]
        let deadline = self.mutation_timeout.unwrap_or(deadline);
        let mut worker = tokio::task::spawn_blocking(change);
        let result = match tokio::time::timeout(deadline, &mut worker).await {
            Ok(result) => result,
            Err(_) => {
                self.lock_shared().installations.record(&app.id, Err(()));
                self.emit_state();
                worker.await
            }
        };

        let found = self.detect(app).await;
        let still_current = self.publish_mutation(app, original_revision, &found).await;
        result
            .map_err(|e| OpError::other(format!("a task of the program failed: {e}")))?
            .map_err(OpError::from)?;
        confirm(found?)?;
        if !still_current {
            return Err(changed_detection_target());
        }
        Ok(())
    }

    async fn publish_mutation(
        &self,
        app: &AppEntry,
        original_revision: u64,
        found: &Result<Option<Installation>, OpError>,
    ) -> bool {
        let replacement = {
            let mut shared = self.lock_shared();
            // The original observation must belong to the same target since the platform
            // operation began, including throughout its final detection.
            if shared.detection_revision(app, self.target) == Some(original_revision) {
                shared.installations.mutating.remove(&app.id);
                shared
                    .installations
                    .record(&app.id, found.as_ref().cloned().map_err(|_| ()));
                return true;
            }
            shared
                .current_app(&app.id)
                .cloned()
                .map(|current| (current, shared.installations.target_revision(&app.id)))
        };
        // A refresh skips this ID while the platform is changing it. Look up the replacement
        // after the change, while the app slot is still held.
        let observation = match replacement {
            Some((current, revision)) => {
                let found = self.detect(&current).await.map_err(|_| ());
                Some((current, revision, found))
            }
            None => None,
        };
        let mut shared = self.lock_shared();
        shared.installations.mutating.remove(&app.id);
        let result = match observation {
            Some((current, revision, found))
                if shared.detection_revision(&current, self.target) == Some(revision) =>
            {
                found
            }
            // If the target changed during detection, leave it uncertain for the next scan.
            _ => Err(()),
        };
        shared.installations.record(&app.id, result);
        false
    }

    /// Whether the installed app runs now.
    pub(crate) async fn is_running(self: &Arc<Self>, inst: &Installation) -> bool {
        let platform = self.platform.clone();
        let inst = inst.clone();
        // An answer that does not come is taken as "not running": the platform checks again
        // itself when it installs.
        self.blocking(RUNNING_TIMEOUT, move || platform.is_running(&inst))
            .await
            .unwrap_or(false)
    }

    // ---- start, refresh -------------------------------------------------------------------

    async fn startup(self: &Arc<Self>) {
        let data = self.data_dir.clone();
        let downloads = self.downloads_dir();
        let prepared = self
            .blocking(Duration::from_secs(60), move || {
                ensure_private_dir(&data)?;
                ensure_private_dir(&downloads)?;
                // Whatever an earlier run left (a download that was cut off, an installer that
                // was not removed) is gone before anything new is downloaded.
                clear_dir(&downloads).map_err(OpError::from)
            })
            .await
            .and_then(|r| r);
        if let Err(e) = prepared {
            // The folders can not be trusted: nothing is installed, and nothing is read from or
            // written to the cache, until the program is started again.
            {
                let mut shared = self.lock_shared();
                shared.storage_ok = false;
                shared.last_error = Some(e.kind);
            }
            self.send(Event::Failed { id: None, err: e });
            self.emit_state();
            return;
        }

        let store = self.store.clone();
        let keys = self.keys.clone();
        let now = self.now();
        let cached = self
            .blocking(Duration::from_secs(60), move || {
                store.load_cached(&keys, now)
            })
            .await
            .ok()
            .flatten();
        if let Some(verified) = cached {
            let mut shared = self.lock_shared();
            for id in shared.set_catalog(verified, self.target) {
                if shared.repair_notice_requests.contains_key(&id) {
                    self.clear_repair_notice(&mut shared, &id);
                }
            }
            shared.source = CatalogSource::Cache;
        }
        self.after_catalog_known().await;
        self.emit_state();
    }

    /// What follows once there is a catalog: clean up after unfinished installs (once), and look
    /// at what is installed.
    async fn after_catalog_known(self: &Arc<Self>) {
        let apps: Vec<AppEntry> = match &self.lock_shared().catalog {
            Some(v) => v.catalog().apps.clone(),
            None => return,
        };
        let sweep = {
            let mut shared = self.lock_shared();
            !std::mem::replace(&mut shared.swept, true)
        };
        if sweep {
            // Every app the launcher manages on a Mac: its bundle name and bundle id.
            let managed: Vec<(String, String)> = apps
                .iter()
                .filter_map(|a| a.platforms.darwin_universal.as_ref())
                .map(|m| (m.app_name.clone(), m.bundle_id.clone()))
                .collect();
            let platform = self.platform.clone();
            let _ = self
                .blocking(DETECT_TIMEOUT, move || {
                    let refs: Vec<(&str, &str)> = managed
                        .iter()
                        .map(|(a, b)| (a.as_str(), b.as_str()))
                        .collect();
                    platform.sweep_leftovers(&refs);
                })
                .await;
        }
        self.detect_all(&apps).await;
    }

    async fn detect_all(self: &Arc<Self>, apps: &[AppEntry]) {
        let scanned = {
            let shared = self.lock_shared();
            apps.iter()
                .map(|app| (app.id.clone(), shared.installations.revision(&app.id)))
                .collect()
        };
        let platform = self.platform.clone();
        let list = apps.to_vec();
        let found = self
            .blocking(DETECT_TIMEOUT, move || {
                list.iter()
                    .map(|app| match platform.detect(app) {
                        Ok(installation) => Ok(installation),
                        // No build for this system is represented as unavailable.
                        Err(PlatformError::NotSupported) => Ok(None),
                        Err(_) => Err(()),
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        let lookups = {
            let busy = self.lock_busy();
            let mut shared = self.lock_shared();
            let accepted = shared.installations.record_scan(scanned, found);
            // A replacement can have the same path and version. Recheck previously
            // observed notices even when an accepted scan reports unchanged metadata.
            accepted
                .into_iter()
                .filter_map(|(id, conclusive)| {
                    self.observed_installation_locked(&busy, &mut shared, &id, conclusive)
                })
                .collect::<Vec<_>>()
        };
        for lookup in lookups {
            self.spawn_repair_notice(lookup, None);
        }
    }

    fn stop_queue_for_expired_catalog(&self) {
        let mut busy = self.lock_busy();
        let shared = self.lock_shared();
        if shared
            .catalog
            .as_ref()
            .is_some_and(|catalog| freshness(catalog.catalog(), self.now()) != Freshness::Fresh)
        {
            self.block_catalog_updates(&mut busy, OpErrorKind::CatalogOutdated);
        }
    }

    fn catalog_refresh_failed(&self, err: OpError) {
        let mut busy = self.lock_busy();
        if matches!(
            err.kind,
            OpErrorKind::SignatureInvalid
                | OpErrorKind::CatalogInvalid
                | OpErrorKind::CatalogOutdated
                | OpErrorKind::NotWritable
                | OpErrorKind::DiskFull
        ) {
            self.block_catalog_updates(&mut busy, err.kind);
        }
        self.lock_shared().last_error = busy.catalog_block.or(Some(err.kind));
        self.send(Event::Failed { id: None, err });
    }

    /// Admit a new check, or attach a manual request to the active one. Publish admission
    /// while holding the state lock, in order with artwork and terminal snapshots.
    fn request_refresh(self: &Arc<Self>, manual: bool) {
        let started = {
            let mut shared = self.lock_shared();
            let started = !shared.refreshing;
            if started {
                shared.refreshing = true;
                shared.check_generation += 1;
                shared.checked_manifests.clear();
            }
            if started || manual {
                let state = self.state(&shared, self.now(), shared.check_succeeded);
                self.send(Event::State(state));
            }
            if manual {
                self.send(Event::RefreshHandled);
            }
            started
        };
        if started {
            let ctx = self.clone();
            tokio::spawn(async move { ctx.refresh().await });
        }
    }

    async fn refresh(self: &Arc<Self>) {
        let mut flag = RefreshGuard {
            ctx: self,
            finished: false,
        };
        self.stop_queue_for_expired_catalog();
        self.refresh_steps().await;
        flag.finished = true;
        // Artwork is separate from the update check and does not delay its result.
        drop(flag);
        if self.lock_shared().storage_ok {
            self.image_requests.send_replace(());
        }
    }

    async fn refresh_steps(self: &Arc<Self>) {
        if !self.lock_shared().storage_ok {
            let err = OpError::new(
                OpErrorKind::NotWritable,
                "the folder of the program can not be used; start the program again",
            );
            self.catalog_refresh_failed(err);
            return;
        }
        let result = self
            .store
            .refresh(&self.net_catalog, &self.keys, self.now())
            .await;
        match result {
            Ok(verified) => {
                let mut busy = self.lock_busy();
                let mut shared = self.lock_shared();
                if freshness(verified.catalog(), self.now()) == Freshness::Fresh {
                    busy.catalog_block = None;
                } else {
                    self.block_catalog_updates(&mut busy, OpErrorKind::CatalogOutdated);
                }
                for id in shared.set_catalog(verified, self.target) {
                    if shared.repair_notice_requests.contains_key(&id) {
                        self.clear_repair_notice(&mut shared, &id);
                    }
                }
                shared.source = CatalogSource::Network;
                shared.last_error = busy.catalog_block;
            }
            Err(e) => self.catalog_refresh_failed(e),
        }
        if self.lock_busy().catalog_block.is_some() || self.lock_shared().catalog.is_none() {
            return;
        }
        self.after_catalog_known().await;
        self.emit_state();
        self.fetch_offers().await;
    }

    /// `latest.json` of every app that has a build for this system, a few at a time.
    async fn fetch_offers(self: &Arc<Self>) {
        let apps: Vec<AppEntry> = {
            let shared = self.lock_shared();
            let Some(verified) = shared.catalog.as_ref() else {
                return;
            };
            if freshness(verified.catalog(), self.now()) != Freshness::Fresh {
                return;
            }
            verified
                .catalog()
                .apps
                .iter()
                .filter(|app| has_target(app, self.target))
                .cloned()
                .collect()
        };
        let gate = Arc::new(Semaphore::new(PARALLEL_FETCHES));
        let mut tasks = JoinSet::new();
        for app in apps {
            let net = self.net_releases.clone();
            let url = self.map_url(&app.latest_json_url);
            let gate = gate.clone();
            tasks.spawn(async move {
                let _permit = gate.acquire().await;
                (app.id, net.get_small(&url, MAX_LATEST_BYTES).await)
            });
        }
        while let Some(done) = tasks.join_next().await {
            let Ok((id, fetched)) = done else { continue };
            // A release that can not be asked now keeps what it said the last time.
            if let Ok(bytes) = fetched {
                let manifest = parse_latest(&bytes);
                let mut shared = self.lock_shared();
                if manifest.as_ref().is_ok_and(|manifest| {
                    shared.superseded_offers.get(&id) == Some(&manifest.version)
                }) {
                    continue;
                }
                shared.checked_manifests.insert(id.clone());
                shared.manifests.insert(id, manifest);
            }
        }
    }

    pub(crate) fn invalidate_offer(&self, update: &AppUpdate) {
        let mut shared = self.lock_shared();
        if shared.refreshing {
            shared
                .superseded_offers
                .insert(update.id.clone(), update.version.clone());
        }
        if matches!(shared.manifests.get(&update.id), Some(Ok(manifest)) if manifest.version == update.version)
        {
            shared.manifests.remove(&update.id);
            shared.checked_manifests.remove(&update.id);
        }
    }

    /// A refresh can request another pass while pictures load. Only the latest catalog needs a
    /// pass, and no other worker can write the same cached image out of order.
    async fn image_worker(self: &Arc<Self>, mut requests: watch::Receiver<()>) {
        let mut shutdown = self.shutdown.subscribe();
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => {}
            _ = async {
                while requests.changed().await.is_ok() {
                    self.load_images().await;
                }
            } => {}
        }
    }

    /// The icons first, then the drawings of the news, then the screenshots and the drawings of
    /// the apps, from the cache or the network. Drawings are fetched in their light variant only
    /// (the launcher draws them on paper in both themes).
    async fn load_images(self: &Arc<Self>) {
        let (icons, news, shots): (Vec<Url>, Vec<Url>, Vec<Url>) = {
            let shared = self.lock_shared();
            let Some(verified) = shared.catalog.as_ref() else {
                return;
            };
            let catalog = verified.catalog();
            let apps = &catalog.apps;
            let mut news: Vec<Url> = vec![Url::parse(HEDGEROW_ILLUSTRATION_URL)
                .expect("the address of the Hedgerow drawing is valid")];
            news.extend(
                catalog
                    .news
                    .iter()
                    .filter_map(|n| n.illustration.as_ref().map(|i| i.light.clone())),
            );
            let mut shots: Vec<Url> = apps
                .iter()
                .flat_map(|a| a.screenshots.iter().map(|s| s.url.clone()))
                .collect();
            shots.extend(
                apps.iter()
                    .filter_map(|a| a.illustration.as_ref().map(|i| i.light.clone())),
            );
            (
                dedup(apps.iter().map(|a| a.icon_url.clone()).collect()),
                dedup(news),
                dedup(shots),
            )
        };
        self.fetch_images(icons).await;
        self.emit_state();
        self.fetch_images(news).await;
        self.fetch_images(shots).await;
    }

    async fn fetch_images(self: &Arc<Self>, urls: Vec<Url>) {
        let gate = Arc::new(Semaphore::new(PARALLEL_FETCHES));
        let mut tasks = JoinSet::new();
        for url in urls {
            let net = self.net_catalog.clone();
            let cache = self.images.clone();
            let fetch_url = self.map_url(&url);
            let gate = gate.clone();
            tasks.spawn(async move {
                let _permit = gate.acquire().await;
                (url, cache.get(&net, &fetch_url).await)
            });
        }
        while let Some(done) = tasks.join_next().await {
            let Ok((url, result)) = done else { continue };
            // A picture that does not come is left out; the window draws a placeholder.
            if let Ok(path) = result {
                self.lock_shared().icons.insert(url.clone(), path.clone());
                self.send(Event::ImageReady { url, path });
            }
        }
    }

    // ---- commands -------------------------------------------------------------------------

    fn request_self_change(self: &Arc<Self>, relaunch: bool) {
        {
            let mut busy = self.lock_busy();
            let overlaps = busy.queue.active
                || (relaunch && !busy.apps.is_empty())
                || (!relaunch && busy.relaunch_started);
            if overlaps {
                drop(busy);
                self.reject_self_change();
                return;
            }
            if relaunch {
                busy.relaunches += 1;
            } else {
                busy.self_installs += 1;
            }
        }
        let reservation = SelfWorkGuard {
            ctx: self.clone(),
            relaunch,
        };
        self.queue_self_work(if relaunch {
            SelfWork::Relaunch(reservation)
        } else {
            SelfWork::Install(reservation)
        });
    }

    fn dispatch(self: &Arc<Self>, command: Command) {
        let ctx = self.clone();
        match command {
            Command::Refresh => ctx.request_refresh(true),
            Command::SetCatalogInterval(_) => {
                unreachable!("cadence is handled by the backend loop")
            }
            Command::Install(id) => Self::run_op(ctx, id, Op::Install(None)),
            Command::Update(update) => {
                Self::run_op(ctx, update.id, Op::Install(Some(update.version)))
            }
            Command::StartUpdates(updates) => {
                ctx.start_updates(Some(crate::update_queue::QueuePlan::Updates(updates)))
            }
            Command::StartInstalls(apps) => {
                ctx.start_updates(Some(crate::update_queue::QueuePlan::Installs(apps)))
            }
            Command::RetryUpdates => ctx.start_updates(None),
            Command::StopUpdates => ctx.stop_updates(),
            Command::ObserveRepairNotice(ref id) | Command::CheckRepairNotice(ref id) => {
                let automatic = matches!(command, Command::ObserveRepairNotice(_));
                if let Some(lookup) = ctx.begin_repair_notice(id, automatic) {
                    ctx.spawn_repair_notice(lookup, None);
                }
            }
            Command::RevealRepairNotice(id) => match ctx.acquire(&id, ReservationKind::Open, false)
            {
                Ok((guard, _)) => {
                    // Reserve before changing the notice. A refused Finder action
                    // leaves the last verified status and never schedules a launch.
                    let lookup = ctx.begin_repair_notice_locked(&mut ctx.lock_shared(), &id);
                    if let Some(lookup) = lookup {
                        ctx.spawn_repair_notice(lookup, Some(guard));
                    }
                }
                Err(refusal) => ctx.send(Event::AppActionRejected {
                    id,
                    err: refusal.error,
                }),
            },
            Command::Repair(app) => Self::run_op(ctx, app.id, Op::Repair(app.version)),
            Command::RecoverWindowsRepair(id) => Self::run_op(ctx, id, Op::RecoverWindowsRepair),
            Command::Reveal(id) => Self::run_op(ctx, id, Op::Reveal),
            Command::Uninstall(id) => Self::run_op(ctx, id, Op::Uninstall),
            Command::Open(id) => Self::run_op(ctx, id, Op::Open),
            Command::QuickOpen { id, request } => Self::run_op(ctx, id, Op::QuickOpen(request)),
            Command::OpenHomepage(id) => Self::run_op(ctx, id, Op::OpenHomepage),
            Command::OpenLink(url) => {
                tokio::spawn(async move {
                    if let Err(err) = ctx.open_link(&url).await {
                        ctx.send(Event::LinkFailed { id: None, err });
                    }
                });
            }
            // In line, in the order they came: see `Ctx::self_update_worker`.
            Command::CheckSelfUpdate { manual } => {
                ctx.queue_self_work(SelfWork::Check { manual });
            }
            Command::InstallSelfUpdate => ctx.request_self_change(false),
            Command::Relaunch => ctx.request_self_change(true),
            Command::Cancel(id) => {
                if let Some(cancel) = self.lock_busy().cancels.get(&id) {
                    let _ = cancel.send(true);
                }
            }
        }
    }

    /// Runs an operation in a task of its own, so that one that panics still ends with a
    /// `Failed` and not with a window that waits for ever.
    fn run_op(ctx: Arc<Ctx>, id: AppId, op: Op) {
        let report_done = matches!(
            op,
            Op::Install(_) | Op::Repair(_) | Op::RecoverWindowsRepair | Op::Uninstall
        );
        let opening_link = matches!(op, Op::OpenHomepage);
        let recovery = matches!(op, Op::RecoverWindowsRepair);
        let repair = recovery || matches!(op, Op::Repair(_));
        let opening_app = matches!(op, Op::Open | Op::QuickOpen(_));
        let request = match &op {
            Op::QuickOpen(request) => Some(*request),
            _ => None,
        };
        let revealing_app = matches!(op, Op::Reveal);
        let kind = match op {
            Op::Install(_) => Some(ReservationKind::Install),
            Op::Repair(_) | Op::RecoverWindowsRepair => Some(ReservationKind::Repair),
            Op::Uninstall => Some(ReservationKind::Uninstall),
            Op::Open | Op::QuickOpen(_) | Op::Reveal => Some(ReservationKind::Open),
            Op::OpenHomepage => None,
        };
        let reservation = match kind {
            None => None,
            Some(kind) => match ctx.acquire(&id, kind, false) {
                Ok(reservation) => Some(reservation),
                Err(rejection) => {
                    let err = rejection.error;
                    ctx.send(if let Some(request) = request {
                        Event::QuickOpenFinished {
                            request,
                            id,
                            result: Err(err),
                        }
                    } else if opening_app || revealing_app || rejection.occupied {
                        Event::AppActionRejected { id, err }
                    } else {
                        Event::Failed { id: Some(id), err }
                    });
                    return;
                }
            },
        };
        tokio::spawn(async move {
            let inner = {
                let (ctx, id) = (ctx.clone(), id.clone());
                tokio::spawn(async move {
                    match (op, reservation) {
                        (Op::Install(approved), Some((guard, cancel))) => {
                            // Keep the app reserved through the queue update so a retry cannot
                            // take the old result between completion and reconciliation.
                            let outcome = ctx
                                .install(
                                    &id,
                                    Arc::clone(&guard),
                                    cancel,
                                    approved.as_ref(),
                                    None,
                                    false,
                                )
                                .await?;
                            match outcome {
                                InstallOutcome::OfferChanged => {
                                    let version =
                                        approved.expect("only an approved offer can change");
                                    ctx.invalidate_offer(&AppUpdate { id, version });
                                    Ok(true)
                                }
                                InstallOutcome::Installed(version)
                                | InstallOutcome::Current(version) => {
                                    ctx.resolve_individual_update(&id, &version);
                                    Ok(false)
                                }
                            }
                        }
                        (Op::Repair(version), Some((guard, cancel))) => ctx
                            .install(&id, guard, cancel, Some(&version), None, true)
                            .await
                            .map(|outcome| matches!(outcome, InstallOutcome::OfferChanged)),
                        (Op::RecoverWindowsRepair, Some((guard, _))) => {
                            ctx.recover_windows_repair(&id, guard).await.map(|()| false)
                        }
                        (Op::Reveal, Some((guard, _))) => {
                            ctx.reveal(&id, guard).await.map(|()| false)
                        }
                        (Op::Uninstall, Some((guard, _))) => {
                            ctx.uninstall(&id, guard).await.map(|()| false)
                        }
                        (Op::Open | Op::QuickOpen(_), Some((guard, _))) => {
                            ctx.open(&id, guard).await.map(|()| false)
                        }
                        (Op::OpenHomepage, None) => ctx.open_homepage(&id).await.map(|()| false),
                        _ => unreachable!("only app operations reserve a slot"),
                    }
                })
            };
            let result = inner.await.unwrap_or_else(|e| {
                Err(OpError::other(format!(
                    "the operation failed unexpectedly: {e}"
                )))
            });
            let lookup = repair.then(|| ctx.repair_finished_notice(&id)).flatten();
            if let Some(lookup) = lookup {
                ctx.repair_notice_action(lookup, None).await;
            }
            if opening_link {
                if let Err(err) = result {
                    ctx.send(Event::LinkFailed { id: Some(id), err });
                }
            } else if opening_app {
                // Detection may have changed the installed status even if opening was refused.
                ctx.emit_state();
                if result.is_ok() {
                    ctx.send(Event::AppOpened(id.clone()));
                }
                if let Some(request) = request {
                    ctx.send(Event::QuickOpenFinished {
                        request,
                        id,
                        result: result.map(|_| ()),
                    });
                } else if let Err(err) = result {
                    ctx.send(Event::AppActionRejected { id, err });
                }
            } else if revealing_app {
                if let Err(err) = result {
                    ctx.send(Event::AppActionRejected { id, err });
                }
            } else if recovery
                && matches!(&result, Err(err) if err.kind == OpErrorKind::NoInterruptedRepair)
            {
                ctx.emit_state();
                ctx.send(Event::RepairRecoveryAbsent(id));
            } else if matches!(result, Ok(true)) {
                ctx.emit_state();
                ctx.send(Event::AppOfferChanged(id));
            } else {
                ctx.finish(Some(id), result.map(|_| ()), report_done);
            }
        });
    }

    /// Tells the window how an operation ended. After a success the state comes first, so that
    /// the window that hears `Done` already has the new status.
    fn finish(&self, id: Option<AppId>, result: Result<(), OpError>, report_done: bool) {
        match result {
            Ok(()) => {
                self.emit_state();
                if let (Some(id), true) = (id, report_done) {
                    self.send(Event::Done { id });
                }
            }
            Err(err) => {
                self.emit_state();
                self.send(Event::Failed { id, err });
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReservationKind {
    Install,
    Repair,
    Uninstall,
    Open,
}

pub(crate) struct AdmissionError {
    occupied: bool,
    error: OpError,
}

impl From<AdmissionError> for OpError {
    fn from(rejection: AdmissionError) -> Self {
        rejection.error
    }
}

enum Op {
    Install(Option<Version>),
    Repair(Version),
    RecoverWindowsRepair,
    Reveal,
    Uninstall,
    Open,
    QuickOpen(u64),
    OpenHomepage,
}

fn catalog_ticker(cadence: CatalogInterval) -> Option<tokio::time::Interval> {
    let period = cadence.period()?;
    let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    Some(ticker)
}

struct CatalogSchedule {
    cadence: CatalogInterval,
    ticker: Option<tokio::time::Interval>,
}

impl CatalogSchedule {
    fn new() -> Self {
        let cadence = CatalogInterval::default();
        Self {
            cadence,
            ticker: catalog_ticker(cadence),
        }
    }

    fn set(&mut self, next: CatalogInterval) {
        if self.cadence != next {
            self.cadence = next;
            self.ticker = catalog_ticker(next);
        }
    }

    async fn tick(&mut self) {
        match &mut self.ticker {
            Some(ticker) => {
                ticker.tick().await;
            }
            None => std::future::pending().await,
        }
    }
}

/// Runs the backend until the window drops its end of the commands.
pub(crate) async fn run(deps: AppDeps, commands: Receiver<Command>, events: Sender<Event>) {
    let (image_requests, requests) = watch::channel(());
    let ctx = Arc::new(Ctx::new(deps, events, image_requests));
    ctx.startup().await;
    let mut catalog_schedule = CatalogSchedule::new();
    let mut freshness_ticker = tokio::time::interval(CHECK_FRESHNESS_EVERY);
    freshness_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_freshness = None;
    ctx.request_refresh(false);
    {
        let ctx = ctx.clone();
        tokio::spawn(async move { ctx.image_worker(requests).await });
    }
    {
        let ctx = ctx.clone();
        tokio::spawn(async move { ctx.self_update_worker().await });
    }
    {
        let ctx = ctx.clone();
        tokio::spawn(async move { ctx.self_update_loop().await });
    }
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Ok(Command::SetCatalogInterval(next)) => catalog_schedule.set(next),
                Ok(command) => ctx.dispatch(command),
                Err(_) => break,
            },
            _ = catalog_schedule.tick() => {
                ctx.request_refresh(false);
            }
            _ = freshness_ticker.tick() => {
                ctx.stop_queue_for_expired_catalog();
                let shared = ctx.lock_shared();
                let now = ctx.now();
                let current = shared.catalog.as_ref().map(|catalog| freshness(catalog.catalog(), now));
                if current != last_freshness {
                    last_freshness = current;
                    ctx.send(Event::State(ctx.state(&shared, now, shared.check_succeeded)));
                }
            }
        }
    }
    // The window is gone: downloads that are running end, and take their partial files with them.
    ctx.shutdown.send_replace(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn periodic_catalog_checks_default_to_six_hours_and_can_be_disabled() {
        let now = tokio::time::Instant::now();
        let mut ticker = catalog_ticker(CatalogInterval::default()).unwrap();
        assert_eq!(ticker.period(), Duration::from_secs(6 * 3600));
        assert!(tokio::time::timeout_at(now, ticker.tick()).await.is_err());
        assert!(catalog_ticker(CatalogInterval::Off).is_none());
        assert_eq!(
            catalog_ticker(CatalogInterval::Hourly).unwrap().period(),
            Duration::from_secs(3600)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn replacing_disabling_and_waking_the_catalog_timer_never_replays_checks() {
        use tokio::time::{advance, timeout};

        let hour = Duration::from_secs(3600);
        let mut schedule = CatalogSchedule::new();
        schedule.set(CatalogInterval::Hourly);
        advance(hour / 2).await;
        schedule.set(CatalogInterval::Hourly);
        // Repeating the setting should not postpone the already scheduled check.
        advance(hour / 2).await;
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_ok());

        schedule.set(CatalogInterval::Daily);
        // Sleep past several periods. Only one pending check should run on wake.
        advance(hour * 75).await;
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_ok());
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_err());
        advance(hour * 23).await;
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_err());
        advance(hour).await;
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_ok());

        schedule.set(CatalogInterval::Off);
        advance(hour * 72).await;
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_err());
        schedule.set(CatalogInterval::Hourly);
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_err());
        advance(hour).await;
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_ok());
        assert!(timeout(Duration::ZERO, schedule.tick()).await.is_err());
    }

    #[test]
    fn a_scan_timeout_only_marks_apps_without_a_newer_result() {
        let removed = AppId::new("nimble-newt").unwrap();
        let untouched = AppId::new("patient-partridge").unwrap();
        let mut installations = Installations::default();
        let scan = vec![
            (removed.clone(), installations.revision(&removed)),
            (untouched.clone(), installations.revision(&untouched)),
        ];
        installations.record(&removed, Ok(None));

        let observations = installations.record_scan(scan, Err(OpError::other("it took too long")));
        assert_eq!(observations, [(untouched.clone(), false)]);

        assert_eq!(installations.known.get(&removed), Some(&None));
        assert!(!installations.failed.contains(&removed));
        assert!(installations.failed.contains(&untouched));
    }
}

//! Everything the launcher does besides drawing.
//!
//! The window sends [`Command`]s and gets [`Event`]s back; nothing else goes between them. The
//! backend runs on a thread of its own with its own runtime ([`spawn_backend`]), so the window
//! never waits for the network, the registry or an installer.
//!
//! - [`CatalogStore`]: the signed catalog on the disk, checked again at every start, and the
//!   state that keeps an old catalog from coming back (`seen.json`).
//! - [`state`]: the whole state of the launcher as plain values ([`LauncherState`]), made with the
//!   rules of `hedgerow_core::app_view`.
//! - [`ImageCache`]: icons and screenshots, fetched here and drawn from the file.
//! - install, update, uninstall and open: one operation per app and one install at a time, only
//!   from a fresh catalog, only with a file that [`hedgerow_core::verify_artifact`] has checked.
//! - [`acquire_instance_lock`]: one launcher at a time.
//! - [`self_update`]: the launcher replacing itself, with its own key and its own `latest.json`.
//!
//! The backend can not be started without the instance lock ([`AppDeps::instance_lock`]): it
//! cleans up downloads and unfinished installs when it starts, which is only right while no other
//! launcher runs.

// The test hooks (a way to send the catalog and the releases to a local server) must never be in
// a program that is shipped.
#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!("test-support must never be in a release build");

mod catalog_store;
mod deps;
mod engine;
mod errors;
mod fsutil;
mod images;
mod instance;
mod ops;
mod self_update;
mod state;

pub use catalog_store::CatalogStore;
#[cfg(feature = "test-support")]
pub use deps::UrlMap;
pub use deps::{default_data_dir, AppDeps};
pub use errors::{OpError, OpErrorKind};
pub use hedgerow_platform::winrepair::repository as windows_repair_repository;
pub use hedgerow_platform::{RepairDisposition, RepairNotice};
pub use images::{is_acceptable_png, png_size, ImageCache, MAX_IMAGE_BYTES, MAX_IMAGE_SIDE};
pub use instance::{acquire_instance_lock, acquire_instance_lock_waiting, InstanceLock};
pub use ops::is_homepage_url;
#[doc(hidden)]
pub use self_update::enabled_for as self_update_enabled_for;
pub use self_update::{
    classify_location, cleanup_old, extract_launcher_zip, launcher_update_key,
    launcher_update_key_from, windows_swap, InstallLocation, SelfUpdateDeps, SelfUpdateState,
    LAUNCHER_APP_NAME, LAUNCHER_BUNDLE_ID, LAUNCHER_DISPLAY_KEY, LAUNCHER_LATEST_URL,
    LAUNCHER_ZIP_FILES, RELAUNCHED_ARG,
};

/// The drawing of the hedge that the launcher shows in the news banner when the catalog has no
/// news. It is on the catalog host, so the image cache fetches it like any other picture.
pub const HEDGEROW_ILLUSTRATION_URL: &str =
    "https://hedgerow.tools/assets/apps/hedgerow-illustration-light.png";
pub use state::{
    AppCard, CatalogInfo, CatalogSource, LauncherState, UpdateCheck, UpdateCheckStatus,
};

use std::path::PathBuf;
use std::time::Duration;

pub use fsutil::{read_limited, write_atomic};

pub use hedgerow_catalog::AppId;
mod update_queue;
pub use update_queue::{AppUpdate, InstallApproval, QueueItem, QueueItemStatus, UpdateQueue};
use url::Url;

/// The user's automatic catalog check cadence. A manual check is always available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogInterval {
    Off,
    Hourly,
    #[default]
    SixHours,
    Daily,
}

impl CatalogInterval {
    pub(crate) fn period(self) -> Option<Duration> {
        match self {
            Self::Off => None,
            Self::Hourly => Some(Duration::from_secs(3600)),
            Self::SixHours => Some(Duration::from_secs(6 * 3600)),
            Self::Daily => Some(Duration::from_secs(24 * 3600)),
        }
    }
}

/// What the window asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Fetch the catalog again.
    Refresh,
    SetCatalogInterval(CatalogInterval),
    /// Install the app from its latest release.
    Install(AppId),
    /// Update an installed app to the exact version shown to the user.
    Update(AppUpdate),
    /// Process this exact sequence of versions with one app install at a time.
    StartUpdates(Vec<AppUpdate>),
    /// Process only fresh installations at the approved catalog versions.
    StartInstalls(Vec<InstallApproval>),
    /// Allow the current operation to settle, then leave the remaining items waiting for a retry.
    StopUpdates,
    /// Try the remaining eligible items again, keeping their previously approved versions.
    RetryUpdates,
    Repair(AppUpdate),
    RecoverWindowsRepair(AppId),
    /// Discover recovery status when entering app details. May wait for an app writer.
    ObserveRepairNotice(AppId),
    CheckRepairNotice(AppId),
    RevealRepairNotice(AppId),
    Reveal(AppId),
    Uninstall(AppId),
    Open(AppId),
    QuickOpen {
        id: AppId,
        request: u64,
    },
    /// Open the page of the app on `hedgerow.tools` in the browser.
    OpenHomepage(AppId),
    /// Open an address from the news of the catalog in the browser. Only a link that the current
    /// catalog names (the `link` of a news item, the `homepage` of an app) on `hedgerow.tools` is
    /// opened; anything else is refused with `HostNotAllowed`.
    OpenLink(Url),
    /// Stop the download of the app that is running. Once the file is downloaded and being
    /// checked or installed, it can no longer be stopped.
    Cancel(AppId),
    /// Ask whether a newer launcher is published. `manual` is true when the user asked (a menu
    /// item): then the answer is always shown (`Checking`, then `UpToDate`, `Available` or
    /// `Failed`); a check the program makes on its own is quiet unless there is something to offer
    /// or a signature is wrong.
    CheckSelfUpdate {
        manual: bool,
    },
    /// Download, verify and put in place the newer launcher that `SelfUpdateState::Available`
    /// announced. The program keeps running; the state ends in `Ready`.
    InstallSelfUpdate,
    /// Start the new launcher (after `SelfUpdateState::Ready`). The state becomes `Relaunching`,
    /// and then the window should close and the process end.
    Relaunch,
}

/// How far an install has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpEvent {
    Downloading { received: u64, total: Option<u64> },
    Verifying,
    Installing,
}

/// The release chosen for an installation after fetching its current manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallSelection {
    pub installed: Option<semver::Version>,
    pub version: semver::Version,
    pub download_bytes: Option<u64>,
}

/// What the backend tells the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The whole state, whenever something in it changed.
    State(LauncherState),
    /// A manual refresh started or joined the check in the preceding state.
    RefreshHandled,
    /// The app that holds the shared installation slot, if any.
    InstallSlot(Option<AppId>),
    InstallSelected {
        id: AppId,
        release: InstallSelection,
    },
    Progress {
        id: AppId,
        ev: OpEvent,
    },
    /// The install or uninstall of the app ended well. The state that goes with it was sent first.
    Done {
        id: AppId,
    },
    /// Something failed. `id` is `None` for what is not about one app (the catalog).
    Failed {
        id: Option<AppId>,
        err: OpError,
    },
    /// An open failed, or a conflicting request was refused before it could replace active work.
    AppActionRejected {
        id: AppId,
        err: OpError,
    },
    /// Opening a website did not work. Any app operation is still independent of this link.
    LinkFailed {
        id: Option<AppId>,
        err: OpError,
    },
    /// A picture is in the cache and can be drawn from this file.
    ImageReady {
        url: Url,
        path: PathBuf,
    },
    /// How the update of the launcher itself stands. Not about an app, so it never comes as
    /// `Failed`.
    SelfUpdate(SelfUpdateState),
    /// A command was refused while the current self-update state remained in effect.
    SelfUpdateRejected {
        kind: OpErrorKind,
        state: SelfUpdateState,
    },
    AppOfferChanged(AppId),
    RepairRecoveryAbsent(AppId),
    RepairNoticeCleared(AppId),
    RepairNotice {
        id: AppId,
        result: Result<Option<RepairNotice>, OpError>,
    },
    AppOpened(AppId),
    QuickOpenFinished {
        request: u64,
        id: AppId,
        result: Result<(), OpError>,
    },
    UpdateQueue(UpdateQueue),
    UpdateQueueRejected(OpErrorKind),
}

/// The two ends of the channels to the backend.
pub struct BackendHandle {
    pub commands: async_channel::Sender<Command>,
    pub events: async_channel::Receiver<Event>,
}

/// Starts the backend on a thread of its own, with a runtime of its own. It runs until the
/// `commands` sender (and all its clones) is dropped; running downloads then end.
pub fn spawn_backend(deps: AppDeps) -> BackendHandle {
    let (commands, command_rx) = async_channel::unbounded();
    let (event_tx, events) = async_channel::unbounded();
    let failed_tx = event_tx.clone();
    let spawned = std::thread::Builder::new()
        .name("hedgerow-backend".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("hedgerow-backend-worker")
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(engine::run(deps, command_rx, event_tx)),
                Err(e) => {
                    let _ = event_tx.try_send(Event::Failed {
                        id: None,
                        err: OpError::other(format!("the backend could not start: {e}")),
                    });
                }
            }
        });
    if let Err(e) = spawned {
        let _ = failed_tx.try_send(Event::Failed {
            id: None,
            err: OpError::other(format!("the backend could not start: {e}")),
        });
    }
    BackendHandle { commands, events }
}

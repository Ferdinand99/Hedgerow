//! What the backend is given: the network clients, the keys, the system, the clock.
//!
//! Everything the backend depends on that the outside world decides is a field here, so that the
//! tests can put their own in: a client that trusts a test certificate, keys made for the test, a
//! platform that records what it is asked to do, a clock that stands still.

use std::path::PathBuf;

use hedgerow_catalog::{embedded_keys, TrustedKeys};
use hedgerow_core::{current_target, Net, NetPolicy, Target};
use hedgerow_platform::Platform;
use jiff::Timestamp;
use semver::Version;

use crate::errors::OpError;
use crate::instance::InstanceLock;
use crate::self_update::SelfUpdateDeps;

/// Changes an address before it is fetched. Only the tests have one: it sends the addresses of
/// the catalog and of the releases to a local server. What it gives is still checked against the
/// [`NetPolicy`] of the client.
#[cfg(feature = "test-support")]
pub type UrlMap = std::sync::Arc<dyn Fn(&url::Url) -> url::Url + Send + Sync>;

/// The things the backend needs from outside.
pub struct AppDeps {
    /// For the catalog, icons and screenshots (`hedgerow.tools`).
    pub net_catalog: Net,
    /// For `latest.json` and the files of the releases (GitHub).
    pub net_releases: Net,
    /// The keys the catalog may be signed with.
    pub keys: TrustedKeys,
    pub platform: Box<dyn Platform>,
    /// Where the launcher keeps its files: the catalog cache, `seen.json`, the images, the
    /// downloads and the lock of the instance. It must be an absolute path.
    pub data_dir: PathBuf,
    pub clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
    pub launcher_version: Version,
    /// The system the program runs on, `None` when it is not supported. (Not in the first list of
    /// fields of the plan: the tests run on Linux and have to say which system they stand in for.)
    pub target: Option<Target>,
    /// The lock that keeps a second launcher from starting. The backend cleans up downloads and
    /// unfinished installs when it starts, which is only right while no other launcher runs, so it
    /// can not be started without the lock; it keeps it until it stops.
    pub instance_lock: InstanceLock,
    /// What the launcher needs to update itself: its key, its program file and the schedule.
    pub self_update: SelfUpdateDeps,
    /// Test hook, see [`UrlMap`].
    #[cfg(feature = "test-support")]
    pub url_map: Option<UrlMap>,
    /// The test deadline for a platform install or uninstall.
    #[cfg(feature = "test-support")]
    pub mutation_timeout: Option<std::time::Duration>,
    /// Test barrier immediately before the final install admission.
    #[cfg(feature = "test-support")]
    pub before_install_admission: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl AppDeps {
    /// The dependencies of the program as it is shipped: the keys that are built into it, the
    /// network clients for the catalog and for GitHub, the platform of this system and the clock
    /// of the computer. This is the only way to the embedded keys: the tests make their own.
    pub fn production(data_dir: PathBuf, instance_lock: InstanceLock) -> Result<AppDeps, OpError> {
        if !data_dir.is_absolute() {
            // The installers are started from a path in this folder, and the platform code only
            // starts a file that it is given an absolute path to.
            return Err(OpError::other("the data folder must be an absolute path"));
        }
        let keys = embedded_keys();
        if keys.is_empty() {
            return Err(OpError::other("there are no catalog keys in this program"));
        }
        let launcher_version: Version = env!("CARGO_PKG_VERSION")
            .parse()
            .map_err(|_| OpError::other("the version of the program is not a version"))?;
        Ok(AppDeps {
            net_catalog: Net::new(NetPolicy::catalog())?,
            net_releases: Net::new(NetPolicy::releases())?,
            keys,
            platform: hedgerow_platform::native(),
            data_dir,
            clock: Box::new(Timestamp::now),
            launcher_version,
            target: current_target(),
            instance_lock,
            self_update: SelfUpdateDeps::production(),
            #[cfg(feature = "test-support")]
            url_map: None,
            #[cfg(feature = "test-support")]
            mutation_timeout: None,
            #[cfg(feature = "test-support")]
            before_install_admission: None,
        })
    }
}

/// Where the launcher keeps its files for this user, when the system says: `%LOCALAPPDATA%\
/// net.opland.hedgerow.desktop` on Windows (where the platform code expects the downloads) and
/// `~/Library/Application Support/net.opland.hedgerow.desktop` on a Mac.
pub fn default_data_dir() -> Option<PathBuf> {
    const NAME: &str = "net.opland.hedgerow.desktop";
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        Some(PathBuf::from(base).join(NAME))
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").filter(|v| !v.is_empty())?;
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(NAME),
        )
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = NAME;
        None
    }
}

//! The operations the window can ask for: install (which is also update), uninstall, open.
//!
//! The rules, in the order they are applied to an install:
//!
//! 1. One operation per app and one install at a time ([`OpErrorKind::Busy`]); the slot is freed
//!    again however the operation ends.
//! 2. The catalog must be fresh ([`OpErrorKind::CatalogOutdated`]), and the app must be one that
//!    can be installed here and that the launcher looks after (the same rules as the buttons,
//!    `hedgerow_core::app_view`).
//! 3. `latest.json` is fetched and judged ([`hedgerow_core::check_offer`]): never below the
//!    minimum of the catalog, never an older version than the installed one.
//! 4. If the app runs, nothing is downloaded ([`OpErrorKind::AppRunning`]). Nothing is ever closed
//!    by force.
//! 5. The file is downloaded into a folder of its own below `downloads/`, under the file name
//!    that the signature gives, within a time limit, and can be cancelled.
//! 6. [`hedgerow_core::verify_artifact`], with the key of the app from the catalog, is the only
//!    way to something the platform will install; the same catalog entry is then handed to the
//!    platform.
//! 7. Whatever was downloaded is deleted afterwards, whether the install worked or not.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hedgerow_catalog::{AppId, Freshness};
use hedgerow_core::{
    app_view, check_artifact_metadata, check_offer, parse_latest, select_asset_entry_for_arch,
    signed_file_name_hint, verify_artifact, AppStatus, Installation, Managed, Offer, Target,
    UnavailableReason, MAX_ARTIFACT_BYTES, MAX_LATEST_BYTES,
};
use semver::Version;
use tokio::sync::watch;
use url::Url;

use crate::engine::{same_detection_target, Ctx, OpGuard};
use crate::errors::{OpError, OpErrorKind};
use crate::fsutil::ensure_private_dir;
use crate::state::{installer_kind, measured_asset};
use crate::{Event, InstallSelection, OpEvent};

/// The longest a download may take in all, however slowly the bytes come.
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(45 * 60);
/// Hashing the file against its signature.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The installer of an app may take a while.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a progress event is sent while a download goes on.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

pub(crate) enum InstallOutcome {
    Installed(Version),
    Current(Version),
    OfferChanged,
}

fn queued_position(
    installed: Option<&Installation>,
    approved: &Version,
    new_install: bool,
) -> Result<Option<InstallOutcome>, OpError> {
    if new_install {
        // The confirmation is for a fresh install. A copy that appeared independently
        // needs a new decision, even when already at the requested version.
        return Ok(installed.map(|_| InstallOutcome::OfferChanged));
    }
    let inst = installed
        .ok_or_else(|| OpError::new(OpErrorKind::NotAvailable, "the app is no longer installed"))?;
    if inst.managed != Managed::ByLauncher {
        return Err(OpError::new(
            OpErrorKind::ManagedElsewhere,
            "this installation is now managed elsewhere",
        ));
    }
    let version = inst
        .version
        .as_ref()
        .ok_or_else(|| OpError::other("the installed version could not be read"))?;
    if version == approved || version.cmp_precedence(approved).is_gt() {
        return Ok(Some(InstallOutcome::Current(version.clone())));
    }
    if version.cmp_precedence(approved).is_eq() {
        return Ok(Some(InstallOutcome::OfferChanged));
    }
    Ok(None)
}

/// Removes a folder when it is dropped.
struct CleanupDir(PathBuf);

impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn outdated(freshness: Freshness) -> OpError {
    match freshness {
        Freshness::ClockSuspect => OpError::new(
            OpErrorKind::CatalogOutdated,
            "the catalog is from the future of the clock of this computer: check the date and time",
        ),
        _ => OpError::new(
            OpErrorKind::CatalogOutdated,
            "the catalog has expired: connect to the internet, or check the date and time of this computer",
        ),
    }
}

/// Resolves when the operation or the whole backend is cancelled; never when the senders are
/// gone.
async fn cancelled(mut op: watch::Receiver<bool>, mut all: watch::Receiver<bool>) {
    let op = async {
        if op.wait_for(|v| *v).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    let all = async {
        if all.wait_for(|v| *v).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! { () = op => {}, () = all => {} }
}

/// Whether `url` is an address that `OpenHomepage` may open: `https://hedgerow.tools/...`, on the
/// default port, without a user name, and made only of characters that no program that is given
/// the address as an argument reads as anything else (`explorer.exe` takes a comma for the
/// separator of switches, for one): letters, digits and `-._~:/?#=&%+@`.
pub fn is_homepage_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("hedgerow.tools")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url
            .as_str()
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._~:/?#=&%+@".contains(c))
}

/// Opens the address in the browser of the user with the program of the system, without a shell.
fn open_in_browser(url: &Url) -> Result<(), OpError> {
    #[cfg(windows)]
    {
        let explorer = std::env::var_os("SystemRoot")
            .map(|root| Path::new(&root).join("explorer.exe"))
            .unwrap_or_else(|| PathBuf::from("explorer.exe"));
        let mut child = std::process::Command::new(explorer)
            .arg(url.as_str())
            .spawn()?;
        // explorer.exe answers with 1 even when it opened the address: the code says nothing.
        let _ = child.wait();
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("/usr/bin/open")
            .arg(url.as_str())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(OpError::other("the browser could not be opened"))
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = url;
        Err(OpError::new(
            OpErrorKind::NotAvailable,
            "this system can not open a browser",
        ))
    }
}

impl Ctx {
    /// Installs the newest release of the app, or updates it to that.
    pub(crate) async fn install(
        self: &Arc<Self>,
        id: &AppId,
        guard: Arc<OpGuard>,
        cancel: watch::Receiver<bool>,
        approved: Option<&Version>,
        install_approval: Option<&crate::InstallApproval>,
        repair: bool,
    ) -> Result<InstallOutcome, OpError> {
        // The folders were checked at the start; a failed check stays failed, and they are
        // looked at again now, since they are what everything below is written to.
        if !self.lock_shared().storage_ok {
            return Err(OpError::new(
                OpErrorKind::NotWritable,
                "the folder of the program can not be used; start the program again",
            ));
        }
        ensure_private_dir(&self.data_dir)?;
        let new_install = install_approval.is_some();
        let (app, freshness) = self.app_entry_for_install(id, approved.is_some())?;
        if let Some(plan) = install_approval {
            let shared = self.lock_shared();
            if !plan.matches(&app, self.target, shared.manifests.get(id)) {
                return Ok(InstallOutcome::OfferChanged);
            }
        }
        if freshness != Freshness::Fresh {
            return Err(outdated(freshness));
        }
        let target = self.target.ok_or_else(|| {
            OpError::new(OpErrorKind::NotAvailable, "this system is not supported")
        })?;
        if repair && target == Target::WindowsX64 {
            let approved = approved.ok_or_else(repair_unavailable)?;
            return self.repair_windows(app, approved, guard, cancel).await;
        }
        let existing = self.detect_one(&app).await?;
        if repair {
            if !repair_matches(existing.as_ref(), approved) || approved != Some(&app.latest_version)
            {
                return Ok(InstallOutcome::OfferChanged);
            }
        } else if let Some(approved) = approved {
            if let Some(outcome) = queued_position(existing.as_ref(), approved, new_install)? {
                return Ok(outcome);
            }
            if (new_install && approved != &app.latest_version)
                || approved.cmp_precedence(&app.latest_version).is_lt()
            {
                return Ok(InstallOutcome::OfferChanged);
            }
        }

        // The rules of the buttons, so that a command that arrives some other way is refused the
        // same way.
        let view = app_view(
            &app,
            Some(target),
            existing.as_ref(),
            None,
            freshness,
            &self.launcher_version,
        );
        if let AppStatus::Unavailable(reason) = &view.status {
            return Err(match reason {
                UnavailableReason::Platform => OpError::new(
                    OpErrorKind::NotAvailable,
                    "there is no build of the app for this system",
                ),
                UnavailableReason::LauncherTooOld { required } => OpError::new(
                    OpErrorKind::LauncherTooOld,
                    format!("the app needs Hedgerow {required} or newer"),
                ),
                UnavailableReason::LicenseRequired => OpError::new(
                    OpErrorKind::LicenseRequired,
                    "the app needs a licence, which this version does not support yet",
                ),
            });
        }
        if let Some(inst) = &existing {
            if inst.managed != Managed::ByLauncher {
                return Err(OpError::new(
                    OpErrorKind::ManagedElsewhere,
                    "the app is installed in a way that updates itself, or that a store looks after",
                ));
            }
            if inst.version.is_none() {
                // Nothing to compare the offer with: an old copy of `latest.json` could take an
                // app that updated itself back to an older release.
                return Err(OpError::new(
                    OpErrorKind::VersionRejected,
                    "the installed version can not be read, so no update is made: remove the app and install it again",
                ));
            }
            if self.is_running(inst).await {
                return Err(app_running());
            }
        }

        if repair {
            let installation = existing.as_ref().cloned().ok_or_else(repair_unavailable)?;
            let platform = self.platform.clone();
            let entry = app.clone();
            let guard = Arc::clone(&guard);
            self.blocking(OPEN_TIMEOUT, move || {
                let _guard = guard;
                platform.prepare_repair(&entry, &installation)
            })
            .await??;
        }

        // A catalog rejection during preflight must stop the queued app before it contacts
        // the release server.
        if approved.is_some() {
            let (_, freshness) = self.app_entry_for_install(id, true)?;
            if freshness != Freshness::Fresh {
                return Err(outdated(freshness));
            }
        }
        // What the release offers now, not what it offered when the catalog was loaded.
        let latest_url = self.map_url(&app.latest_json_url);
        let bytes = self
            .net_releases
            .get_small(&latest_url, MAX_LATEST_BYTES)
            .await
            .map_err(OpError::from_release_net)?;
        let manifest = parse_latest(&bytes)?;
        if approved.is_some_and(|approved| approved != &manifest.version) {
            return Ok(InstallOutcome::OfferChanged);
        }
        let installed_version = existing.as_ref().and_then(|i| i.version.as_ref());
        let version = match check_offer(
            &manifest,
            &app.min_version,
            if repair { None } else { installed_version },
        )? {
            Offer::UpToDate => {
                let installed =
                    installed_version.expect("an up-to-date offer has an installed version");
                return Ok(InstallOutcome::Current(installed.clone()));
            }
            Offer::Available(version) => version,
        };
        let (asset_key, asset) =
            select_asset_entry_for_arch(&manifest, target, std::env::consts::ARCH)?;
        let asset = asset.clone();
        let kind = installer_kind(target);
        if approved.is_some() {
            check_artifact_metadata(&asset.signature, &version, kind)?;
        }

        // The folder of this operation. The file in it carries the name the signature gives:
        // the platform code runs an installer only when its name is the signed one.
        let file_name = signed_file_name_hint(&asset.signature, kind).ok_or_else(|| {
            OpError::new(
                OpErrorKind::SignatureInvalid,
                "the signature does not name a usable file",
            )
        })?;
        let downloads = self.downloads_dir();
        ensure_private_dir(&downloads).map_err(shared_download_error)?;
        let op_dir = downloads.join(format!("{id}-{version}"));
        let _ = std::fs::remove_dir_all(&op_dir);
        // Declared before anything is put in the folder, so it is removed last of all.
        let cleanup = CleanupDir(op_dir.clone());
        ensure_private_dir(&op_dir).map_err(shared_download_error)?;
        let path = op_dir.join(&file_name);

        let download_bytes = if version == app.latest_version && measured_asset(target, asset_key) {
            match target {
                Target::WindowsX64 => app
                    .platforms
                    .windows_x86_64
                    .as_ref()
                    .and_then(|p| p.download_bytes),
                Target::MacUniversal => app
                    .platforms
                    .darwin_universal
                    .as_ref()
                    .and_then(|p| p.download_bytes),
            }
        } else {
            None
        };
        if install_approval.is_some_and(|plan| {
            plan.download_bytes.is_some() && plan.download_bytes != download_bytes
        }) {
            return Ok(InstallOutcome::OfferChanged);
        }
        if let Some(bytes) = download_bytes.filter(|_| new_install || repair) {
            self.blocking(OPEN_TIMEOUT, move || {
                let available = hedgerow_platform::available_bytes(&downloads)
                    .map_err(|error| shared_download_error(error.into()))?;
                if available.is_some_and(|available| bytes > available) {
                    Err(OpError::new(
                        OpErrorKind::DiskFull,
                        "there is not enough space for the confirmed download",
                    ))
                } else {
                    Ok(())
                }
            })
            .await
            .map_err(shared_download_error)??;
        }
        {
            let mut busy = self.lock_busy();
            let shared = self.lock_shared();
            // The manifest request may have been pending while a catalog rejection stopped the
            // queue. Admit the transfer at this boundary, with no network I/O under either lock.
            let (current, fresh) =
                self.install_entry_locked(&mut busy, &shared, id, approved.is_some())?;
            if fresh != Freshness::Fresh {
                return Err(outdated(fresh));
            }
            if install_approval
                .is_some_and(|plan| !plan.matches(&current, self.target, shared.manifests.get(id)))
                || ((new_install || repair)
                    && (current.latest_version != version || !same_install_entry(&current, &app)))
            {
                return Ok(InstallOutcome::OfferChanged);
            }
            self.send(Event::InstallSelected {
                id: id.clone(),
                release: InstallSelection {
                    installed: installed_version.cloned(),
                    version: version.clone(),
                    download_bytes,
                },
            });
        }
        // The UI may show an unknown estimate. A signed byte count is binding only when
        // it refers to this exact selected release and asset.
        self.download_limited(
            id,
            &asset.url,
            &path,
            cancel,
            MAX_ARTIFACT_BYTES,
            install_approval.and(download_bytes),
        )
        .await?;

        self.send(Event::Progress {
            id: id.clone(),
            ev: OpEvent::Verifying,
        });
        let verified = {
            let (path, signature, key, version) = (
                path.clone(),
                asset.signature.clone(),
                app.update_pubkey.clone(),
                version.clone(),
            );
            self.blocking(VERIFY_TIMEOUT, move || {
                verify_artifact(&path, &signature, &key, &version, kind)
            })
            .await??
        };
        if verified.file_name() != file_name {
            return Err(OpError::new(
                OpErrorKind::SignatureInvalid,
                "the signed file name is not the one the download was saved under",
            ));
        }

        // An app can update itself or be removed during a long download. A queued update is
        // only approved for an existing, managed installation that still needs this version.
        let existing = if let Some(approved) = approved {
            let observed = self.detect_one(&app).await?;
            if repair {
                if observed != existing || !repair_matches(observed.as_ref(), Some(approved)) {
                    return Ok(InstallOutcome::OfferChanged);
                }
            } else if let Some(outcome) = queued_position(observed.as_ref(), approved, new_install)?
            {
                return Ok(outcome);
            }
            observed
        } else {
            existing
        };
        // The last look at the process list before the installer starts. This is the only
        // guard in some cases: the NSIS installer of a Tauri app closes the running app by force
        // when it runs silently. A window of a few milliseconds is left between this check and
        // the start of the installer; the platform code checks once more, and the race is
        // accepted.
        if let Some(inst) = &existing {
            if self.is_running(inst).await {
                return Err(app_running());
            }
        }
        #[cfg(feature = "test-support")]
        if let Some(barrier) = self.before_install_admission.clone() {
            self.blocking(INSTALL_TIMEOUT, move || barrier()).await?;
        }

        // The catalog must still authorize this installer. Check and reserve the platform
        // operation under the same locks as the catalog stop. After admission the operation
        // settles independently, with both locks released before the platform job.
        let revision = {
            let mut busy = self.lock_busy();
            let mut shared = self.lock_shared();
            let (current, fresh) =
                self.install_entry_locked(&mut busy, &shared, id, approved.is_some())?;
            if fresh != Freshness::Fresh {
                return Err(outdated(fresh));
            }
            if !same_install_entry(&current, &app) {
                return Err(OpError::new(
                    OpErrorKind::CatalogInvalid,
                    "the catalog changed while the file was downloaded; nothing was installed, try again",
                ));
            }
            if install_approval
                .is_some_and(|plan| !plan.matches(&current, self.target, shared.manifests.get(id)))
                || ((new_install || repair) && version != current.latest_version)
                || (approved.is_some() && version.cmp_precedence(&current.latest_version).is_lt())
            {
                return Ok(InstallOutcome::OfferChanged);
            }
            shared.reserve_mutation(&app, self.target)?
        };
        self.send(Event::Progress {
            id: id.clone(),
            ev: OpEvent::Installing,
        });
        let platform = self.platform.clone();
        let entry = app.clone();
        let platform_guard = Arc::clone(&guard);
        self.mutate_app(
            &app,
            revision,
            INSTALL_TIMEOUT,
            move || {
                // The platform task also retains the slot if its caller is dropped.
                // The artifact is closed before the folder is removed.
                let _guard = platform_guard;
                let _cleanup = cleanup;
                if repair {
                    let installed = existing.as_ref().ok_or(hedgerow_platform::PlatformError::NotSupported)?;
                    platform.repair(&entry, verified, installed).map(|_| ())
                } else if new_install {
                    platform.install_new(&entry, verified).map(|_| ())
                } else {
                    platform.install(&entry, verified, existing.as_ref()).map(|_| ())
                }
            },
            |installed| {
                let actual = installed.and_then(|inst| inst.version);
                match actual {
                    Some(actual) if actual.cmp_precedence(&version).is_eq() => Ok(()),
                    Some(actual) => Err(OpError::other(format!(
                        "the installer finished, but version {actual} was found instead of {version}"
                    ))),
                    None => Err(OpError::other(format!(
                        "the installer finished, but version {version} could not be confirmed"
                    ))),
                }
            },
        )
        .await?;
        Ok(InstallOutcome::Installed(version))
    }

    async fn repair_windows(
        self: &Arc<Self>,
        app: hedgerow_catalog::AppEntry,
        approved: &Version,
        guard: Arc<OpGuard>,
        cancel: watch::Receiver<bool>,
    ) -> Result<InstallOutcome, OpError> {
        let repo = hedgerow_platform::winrepair::repository(&app).ok_or_else(repair_unavailable)?;
        if approved != &app.latest_version
            || !approved.pre.is_empty()
            || !approved.build.is_empty()
            || app.license != hedgerow_catalog::License::Free
            || app
                .min_launcher_version
                .cmp_precedence(&self.launcher_version)
                .is_gt()
            || approved.cmp_precedence(&app.min_version).is_lt()
        {
            return Err(repair_unavailable());
        }
        let existing = self
            .detect_one(&app)
            .await?
            .filter(|installed| {
                installed.kind == hedgerow_core::InstallKind::NsisUser
                    && installed.managed == Managed::ByLauncher
                    && installed.version.as_ref() == Some(approved)
            })
            .ok_or_else(repair_unavailable)?;
        if self.is_running(&existing).await {
            return Err(app_running());
        }
        use hedgerow_platform::winrepair::ASSET;
        let release =
            format!("https://github.com/Ferdinand99/{repo}/releases/download/v{approved}");
        let file = Url::parse(&format!("{release}/{ASSET}")).map_err(|_| repair_unavailable())?;
        let sig =
            Url::parse(&format!("{release}/{ASSET}.sig")).map_err(|_| repair_unavailable())?;
        let signature = self
            .net_releases
            .get_small(&self.map_url(&sig), 4096)
            .await
            .map_err(OpError::from_release_net)
            .map_err(as_repair_error)?;
        let signature = std::str::from_utf8(&signature)
            .map_err(|_| {
                OpError::new(
                    OpErrorKind::SignatureInvalid,
                    "invalid repair signature text",
                )
            })?
            .trim()
            .to_owned();
        let kind = hedgerow_core::ArtifactKind::WindowsRepair;
        check_artifact_metadata(&signature, approved, kind)?;
        if signed_file_name_hint(&signature, kind).as_deref() != Some(ASSET) {
            return Err(OpError::new(
                OpErrorKind::SignatureInvalid,
                "the repair signature names a different file",
            ));
        }
        let downloads = self.downloads_dir();
        ensure_private_dir(&downloads)?;
        let directory = tempfile::Builder::new()
            .prefix("repair-")
            .tempdir_in(downloads)?;
        let (current, fresh) = self.app_entry_for_install(&app.id, true)?;
        if fresh != Freshness::Fresh {
            return Err(outdated(fresh));
        }
        if current.latest_version != *approved || !same_install_entry(&current, &app) {
            return Ok(InstallOutcome::OfferChanged);
        }
        let path = directory.path().join(ASSET);
        self.send(Event::InstallSelected {
            id: app.id.clone(),
            release: InstallSelection {
                installed: Some(approved.clone()),
                version: approved.clone(),
                download_bytes: None,
            },
        });
        self.download_limited(
            &app.id,
            &self.map_url(&file),
            &path,
            cancel,
            hedgerow_platform::winrepair::MAX_BYTES,
            None,
        )
        .await
        .map_err(as_repair_error)?;
        self.send(Event::Progress {
            id: app.id.clone(),
            ev: OpEvent::Verifying,
        });
        let version = approved.clone();
        let key = app.update_pubkey.clone();
        let verification_signature = signature.clone();
        let verified = self
            .blocking(VERIFY_TIMEOUT, move || {
                verify_artifact(&path, &verification_signature, &key, &version, kind)
            })
            .await??;

        if verified.file_name() != ASSET {
            return Err(OpError::new(
                OpErrorKind::SignatureInvalid,
                "the verified repair has another file name",
            ));
        }
        if self.detect_one(&app).await?.as_ref() != Some(&existing) {
            return Ok(InstallOutcome::OfferChanged);
        }
        if self.is_running(&existing).await {
            return Err(app_running());
        }
        let revision = {
            let mut busy = self.lock_busy();
            let mut shared = self.lock_shared();
            let (current, fresh) = self.install_entry_locked(&mut busy, &shared, &app.id, true)?;
            if fresh != Freshness::Fresh {
                return Err(outdated(fresh));
            }
            if current.latest_version != *approved || !same_install_entry(&current, &app) {
                return Ok(InstallOutcome::OfferChanged);
            }
            shared.reserve_mutation(&app, self.target)?
        };
        self.send(Event::Progress {
            id: app.id.clone(),
            ev: OpEvent::Installing,
        });
        let expected = existing.clone();
        let platform = self.platform.clone();
        let entry = app.clone();
        self.mutate_app(
            &app,
            revision,
            INSTALL_TIMEOUT,
            move || {
                let _guard = guard;
                let _directory = directory;
                platform
                    .repair_windows(&entry, verified, &signature, &existing)
                    .map(|_| ())
            },
            |current| {
                if current.as_ref() == Some(&expected) {
                    Ok(())
                } else {
                    Err(OpError::new(
                        OpErrorKind::VersionRejected,
                        "the repaired installation changed",
                    ))
                }
            },
        )
        .await?;
        Ok(InstallOutcome::Installed(approved.clone()))
    }

    pub(crate) async fn recover_windows_repair(
        self: &Arc<Self>,
        id: &AppId,
        guard: Arc<OpGuard>,
    ) -> Result<(), OpError> {
        if self.target != Some(Target::WindowsX64) {
            return Err(repair_unavailable());
        }
        // The catalog store has already cryptographically authenticated this entry. A stale
        // but authenticated entry may identify the original app and key for local recovery.
        // The normal catalog, version and download gates still apply to any new repair.
        let (app, _) = self.app_entry(id)?;
        if hedgerow_platform::winrepair::repository(&app).is_none() {
            return Err(repair_unavailable());
        }
        let existing = self
            .detect_one(&app)
            .await?
            .filter(|inst| {
                inst.kind == hedgerow_core::InstallKind::NsisUser
                    && inst.managed == Managed::ByLauncher
                    && inst.version.is_some()
            })
            .ok_or_else(repair_unavailable)?;
        let revision = {
            let mut busy = self.lock_busy();
            let mut shared = self.lock_shared();
            let (current, _) = self.install_entry_locked(&mut busy, &shared, id, false)?;
            if !same_install_entry(&current, &app) {
                return Err(repair_unavailable());
            }
            shared.reserve_mutation(&app, self.target)?
        };
        self.send(Event::Progress {
            id: id.clone(),
            ev: OpEvent::Installing,
        });
        let entry = app.clone();
        let expected = existing.clone();
        let platform = self.platform.clone();
        self.mutate_app(
            &app,
            revision,
            INSTALL_TIMEOUT,
            move || {
                let _guard = guard;
                platform.recover_windows_repair(&entry, &existing)
            },
            |detected| {
                if detected.as_ref() == Some(&expected) {
                    Ok(())
                } else {
                    Err(OpError::new(
                        OpErrorKind::VersionRejected,
                        "the recovered installation changed",
                    ))
                }
            },
        )
        .await
    }

    /// Downloads `url` to `path`, with progress events, a time limit and the possibility to
    /// cancel. Nothing is left under `path` unless the whole file arrived.
    async fn download_limited(
        self: &Arc<Self>,
        id: &AppId,
        url: &Url,
        path: &Path,
        cancel: watch::Receiver<bool>,
        limit: u64,
        expected_bytes: Option<u64>,
    ) -> Result<(), OpError> {
        let events = self.events.clone();
        let progress_id = id.clone();
        let mut last = Instant::now();
        let mut sent_first = false;
        let mut progress = move |received: u64, total: Option<u64>| {
            if sent_first && last.elapsed() < PROGRESS_EVERY {
                return;
            }
            sent_first = true;
            last = Instant::now();
            let _ = events.try_send(Event::Progress {
                id: progress_id.clone(),
                ev: OpEvent::Downloading { received, total },
            });
        };
        let download = self.net_releases.download_to(
            url,
            path,
            expected_bytes.map_or(limit, |size| size.min(limit)),
            &mut progress,
        );
        let written = tokio::select! {
            result = tokio::time::timeout(DOWNLOAD_DEADLINE, download) => match result {
                Ok(Ok(written)) => written,
                Ok(Err(hedgerow_core::NetError::TooLarge)) if expected_bytes.is_some() => {
                    return Err(wrong_download_length());
                }
                Ok(Err(e)) => return Err(OpError::from_release_net(e)),
                Err(_) => {
                    return Err(OpError::new(
                        OpErrorKind::Offline,
                        "the download took too long",
                    ))
                }
            },
            () = cancelled(cancel, self.shutdown.subscribe()) => {
                return Err(OpError::new(
                    OpErrorKind::Cancelled,
                    "the download was cancelled",
                ));
            }
        };
        if expected_bytes.is_some_and(|expected| expected != written) {
            return Err(wrong_download_length());
        }
        // The last piece may have been left out above: the window should see the end.
        self.send(Event::Progress {
            id: id.clone(),
            ev: OpEvent::Downloading {
                received: written,
                total: Some(written),
            },
        });
        Ok(())
    }

    /// Removes the app with the uninstaller of the system. What the app keeps for the user stays.
    pub(crate) async fn uninstall(
        self: &Arc<Self>,
        id: &AppId,
        guard: Arc<OpGuard>,
    ) -> Result<(), OpError> {
        // An expired catalog is no reason to keep an app: only the entry is needed.
        let (app, _) = self.app_entry(id)?;
        let Some(inst) = self.detect_one(&app).await? else {
            return Ok(());
        };
        if inst.managed != Managed::ByLauncher {
            return Err(OpError::new(
                OpErrorKind::ManagedElsewhere,
                "the app is installed in a way that the launcher does not remove",
            ));
        }
        if self.is_running(&inst).await {
            return Err(app_running());
        }
        let platform = self.platform.clone();
        let (entry, found) = (app.clone(), inst.clone());
        let platform_guard = Arc::clone(&guard);
        let revision = self.lock_shared().reserve_mutation(&app, self.target)?;
        // The uninstaller said it worked: look, rather than believe it.
        self.mutate_app(
            &app,
            revision,
            UNINSTALL_TIMEOUT,
            move || {
                let _guard = platform_guard;
                platform.uninstall(&entry, &found)
            },
            |remaining| match remaining {
                Some(still) => Err(OpError::other(format!(
                    "the uninstaller finished, but the app is still on the disk at {}",
                    still.location.display()
                ))),
                None => Ok(()),
            },
        )
        .await
    }

    pub(crate) async fn open(
        self: &Arc<Self>,
        id: &AppId,
        guard: Arc<OpGuard>,
    ) -> Result<(), OpError> {
        let (app, _) = self.app_entry(id)?;
        let Some(inst) = self.detect_one(&app).await? else {
            return Err(OpError::new(
                OpErrorKind::NotAvailable,
                "the app is not installed",
            ));
        };
        let platform = self.platform.clone();
        self.blocking(OPEN_TIMEOUT, move || {
            let _guard = guard;
            platform.open(&app, &inst)
        })
        .await?
        .map_err(OpError::from)
    }

    pub(crate) async fn repair_notice_action(
        self: &Arc<Self>,
        id: &AppId,
        reveal: bool,
    ) -> Result<(), OpError> {
        let (app, _) = self.app_entry(id)?;
        let platform = self.platform.clone();
        // macOS discovers the record from its signed application identifier and known
        // application folders, even if the live bundle cannot currently be detected.
        let installed = if self.target == Some(Target::MacUniversal) {
            None
        } else {
            self.detect_one(&app).await?
        };
        let notice = self
            .blocking(OPEN_TIMEOUT, move || {
                if reveal {
                    platform.reveal_repair(&app, installed.as_ref())?;
                }
                platform.repair_notice(&app, installed.as_ref())
            })
            .await??;
        self.send(Event::RepairNotice {
            id: id.clone(),
            notice,
        });
        Ok(())
    }

    pub(crate) async fn reveal(
        self: &Arc<Self>,
        id: &AppId,
        guard: Arc<OpGuard>,
    ) -> Result<(), OpError> {
        let (app, _) = self.app_entry(id)?;
        let installed = self
            .detect_one(&app)
            .await?
            .ok_or_else(|| OpError::new(OpErrorKind::NotAvailable, "the app is not installed"))?;
        let platform = self.platform.clone();
        self.blocking(OPEN_TIMEOUT, move || {
            let _guard = guard;
            platform.reveal(&app, &installed)
        })
        .await?
        .map_err(OpError::from)
    }

    /// Opens an address that the catalog names (a news link or the page of an app) in the
    /// browser. Anything else is refused: the window can not make the launcher open an address of
    /// its own choosing.
    pub(crate) async fn open_link(self: &Arc<Self>, url: &Url) -> Result<(), OpError> {
        let named = {
            let shared = self.lock_shared();
            shared.catalog.as_ref().is_some_and(|verified| {
                let catalog = verified.catalog();
                catalog.news.iter().any(|n| n.link.as_ref() == Some(url))
                    || catalog.apps.iter().any(|a| &a.homepage == url)
            })
        };
        if !named || !is_homepage_url(url) {
            return Err(OpError::new(
                OpErrorKind::HostNotAllowed,
                "only pages of the catalog on hedgerow.tools are opened",
            ));
        }
        let url = url.clone();
        self.blocking(OPEN_TIMEOUT, move || open_in_browser(&url))
            .await?
    }

    /// Opens the page of the app on `hedgerow.tools` in the browser.
    pub(crate) async fn open_homepage(self: &Arc<Self>, id: &AppId) -> Result<(), OpError> {
        let (app, _) = self.app_entry(id)?;
        if !is_homepage_url(&app.homepage) {
            return Err(OpError::new(
                OpErrorKind::HostNotAllowed,
                "only pages on hedgerow.tools are opened",
            ));
        }
        let url = app.homepage;
        self.blocking(OPEN_TIMEOUT, move || open_in_browser(&url))
            .await?
    }
}

/// Whether two catalog entries ask for the same install: the same key, the same place to look,
/// the same way to find and start the app, the same requirements.
fn same_install_entry(a: &hedgerow_catalog::AppEntry, b: &hedgerow_catalog::AppEntry) -> bool {
    a.update_pubkey == b.update_pubkey
        && a.latest_json_url == b.latest_json_url
        && a.min_version == b.min_version
        && a.min_launcher_version == b.min_launcher_version
        && same_detection_target(a, b, None)
        && a.license == b.license
}

fn wrong_download_length() -> OpError {
    OpError::new(
        OpErrorKind::SignatureInvalid,
        "download size differs from the approved signed measurement",
    )
}

fn shared_download_error(error: OpError) -> OpError {
    match error.kind {
        OpErrorKind::PermissionDenied | OpErrorKind::Other => {
            OpError::new(OpErrorKind::NotWritable, error.detail)
        }
        _ => error,
    }
}

fn repair_unavailable() -> OpError {
    OpError::new(
        OpErrorKind::RepairUnavailable,
        "no compatible signed repair bundle",
    )
}

fn as_repair_error(error: OpError) -> OpError {
    if error.kind == OpErrorKind::NotAvailable {
        repair_unavailable()
    } else {
        error
    }
}

fn repair_matches(installed: Option<&Installation>, version: Option<&Version>) -> bool {
    installed.is_some_and(|installed| {
        installed.managed == Managed::ByLauncher
            && installed
                .version
                .as_ref()
                .zip(version)
                .is_some_and(|(installed, approved)| installed.cmp_precedence(approved).is_eq())
    })
}

fn app_running() -> OpError {
    OpError::new(
        OpErrorKind::AppRunning,
        "the app is running: close it and try again",
    )
}

#[cfg(test)]
mod install_position_tests {
    use super::*;
    use hedgerow_core::InstallKind;

    #[test]
    fn shared_volume_errors_stop_admission_without_claiming_an_identity_failure() {
        let error = shared_download_error(
            std::io::Error::from(std::io::ErrorKind::PermissionDenied).into(),
        );
        assert_eq!(error.kind, OpErrorKind::NotWritable);
        assert_eq!(wrong_download_length().kind, OpErrorKind::SignatureInvalid);
        assert_eq!(
            shared_download_error(OpError::new(OpErrorKind::DiskFull, "fixture")).kind,
            OpErrorKind::DiskFull
        );
    }

    #[test]
    fn repair_requires_the_installed_release_and_launcher_management() {
        let mut installed = Installation {
            kind: InstallKind::MacApp,
            managed: Managed::ByLauncher,
            version: Some(Version::parse("1.2.3+installed").unwrap()),
            location: PathBuf::from("App.app"),
        };
        assert!(repair_matches(
            Some(&installed),
            Some(&Version::new(1, 2, 3))
        ));
        assert!(!repair_matches(
            Some(&installed),
            Some(&Version::new(1, 2, 2))
        ));
        assert!(!repair_matches(
            Some(&installed),
            Some(&Version::new(1, 2, 4))
        ));
        installed.managed = Managed::ByApp;
        assert!(!repair_matches(
            Some(&installed),
            Some(&Version::new(1, 2, 3))
        ));
        installed.managed = Managed::ByLauncher;
        installed.version = None;
        assert!(!repair_matches(
            Some(&installed),
            Some(&Version::new(1, 2, 3))
        ));
    }

    #[test]
    fn a_new_install_does_not_repurpose_an_existing_copy() {
        let version = Version::new(1, 2, 3);
        let existing = Installation {
            kind: InstallKind::NsisUser,
            managed: Managed::ByLauncher,
            version: Some(version.clone()),
            location: PathBuf::from("app"),
        };
        assert!(matches!(
            queued_position(Some(&existing), &version, true),
            Ok(Some(InstallOutcome::OfferChanged))
        ));
        assert!(matches!(queued_position(None, &version, true), Ok(None)));
        assert!(queued_position(None, &version, false).is_err());
    }
}

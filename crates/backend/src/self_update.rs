//! The launcher updating itself.
//!
//! This is not the Tauri updater: the launcher publishes its own `latest.json` with its releases
//! (in the format of the apps, see [`hedgerow_core::latest`]) and verifies what it downloads with
//! a key of its own that is built into the program ([`launcher_update_key`]), never with a key
//! that comes from the catalog. The steps are the ones of an app install:
//!
//! 1. A check asks for `latest.json` ([`LAUNCHER_LATEST_URL`]). Only a release that is newer than
//!    the running program is offered ([`SelfUpdateState::Available`]); an older one, which an old
//!    cached copy of `latest.json` can be, is never offered. The check is made 4 seconds after
//!    the start and every 6 hours, and when the user asks (`Command::CheckSelfUpdate`). A check
//!    the user did not ask for is silent when the network fails, and only says so when the
//!    signature in `latest.json` is not a signature at all.
//! 2. `Command::InstallSelfUpdate` downloads the file for this system and verifies it with
//!    [`hedgerow_core::artifact::verify_artifact_with_reserve`] before replacing the launcher.
//!    The reserve key is currently disabled, so only the embedded primary key is trusted.
//!    - Windows: `Hedgerow_<version>_windows_x86_64.zip` holds `hedgerow.exe`, `LICENSE` and
//!      `THIRD-PARTY-NOTICES`, and nothing else is accepted. The files are unpacked into a folder
//!      next to the program (`.hedgerow-update-<random>`), and [`windows_swap`] renames the running program
//!      to `hedgerow.exe.old` and the new one to `hedgerow.exe` (Windows lets a running program be
//!      renamed, but not overwritten). The old file is deleted at the next start
//!      ([`cleanup_old`]). Between the two renames there is a tiny window: a crash in it leaves
//!      `hedgerow.exe.old` and no `hedgerow.exe`, and renaming the file back (or installing again)
//!      restores the program.
//!    - macOS: `Hedgerow.app.tar.gz` is unpacked and put in place by the same code that installs
//!      the apps (`hedgerow_platform::macos::install_bundle`): into a staging folder next to the
//!      bundle (two renames: the old bundle is moved aside, the new one moved in; the old one comes
//!      back if the second fails).
//!
//!    A program that can not replace itself where it is (a bundle in App Translocation or on a
//!    disk image, a folder the user may not write to) is told so before anything is downloaded
//!    ([`classify_location`]).
//! 3. The update is then in place but not running ([`SelfUpdateState::Ready`]); `Command::Relaunch`
//!    starts the new program with `--relaunched` ([`RELAUNCHED_ARG`]) and the window closes. The
//!    new program has to wait for the instance lock of the old one
//!    ([`crate::acquire_instance_lock_waiting`]).
//!
//! Without a key in the program (a placeholder in `crates/launcher/keys/update.pub`) nothing is
//! asked and nothing is downloaded ([`SelfUpdateState::NotConfigured`]).

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use hedgerow_core::artifact::verify_artifact_with_reserve;
use hedgerow_core::{
    check_offer, parse_latest, select_asset, signed_file_name_hint, ArtifactError, ArtifactKind,
    Offer, PlatformAsset, Target, VerifiedArtifact, MAX_LATEST_BYTES,
};
use hedgerow_platform::macos::install_bundle;
use hedgerow_platform::windows::set_display_version_at;
use semver::Version;
use url::Url;

use crate::engine::{Ctx, SelfWorkGuard};
use crate::errors::{OpError, OpErrorKind};
use crate::fsutil::ensure_private_dir;
use crate::Event;

mod launcher_zip;

pub use launcher_zip::{extract_launcher_zip, LAUNCHER_ZIP_FILES};

/// Where the launcher publishes its newest release. A release that is not published yet (a draft)
/// is not there.
pub const LAUNCHER_LATEST_URL: &str =
    "https://github.com/Ferdinand99/Hedgerow/releases/latest/download/latest.json";
/// The bundle id of the launcher; what `Info.plist` of the new bundle must say.
pub const LAUNCHER_BUNDLE_ID: &str = "net.opland.hedgerow.desktop";
/// The name of the launcher's own entry in the list of installed programs of Windows (the NSIS
/// installer names the key after the product).
pub const LAUNCHER_DISPLAY_KEY: &str = "Hedgerow";
/// The bundle of the launcher on macOS.
pub const LAUNCHER_APP_NAME: &str = "Hedgerow.app";
/// What the new program is started with, so that it knows it replaces one that is closing.
pub const RELAUNCHED_ARG: &str = "--relaunched";

/// The key the launcher's own releases are signed with, as it is committed
/// (`crates/launcher/keys/update.pub`).
const EMBEDDED_UPDATE_KEY: &str = include_str!("../../launcher/keys/update.pub");
/// Disabled until a dedicated launcher reserve public key is pinned here.
const EMBEDDED_UPDATE_RESERVE: Option<&str> = None;
/// What stands in the key file until the real key exists.
const PLACEHOLDER_PREFIX: &str = "REPLACE_WITH_";
/// The longest key (base64) that is looked at.
const MAX_KEY_CHARS: usize = 1024;

/// How long after the start the first check is made.
pub(crate) const FIRST_CHECK_AFTER: Duration = Duration::from_secs(4);
/// How often the check is made after that.
pub(crate) const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// The largest file of a launcher release that is downloaded.
const MAX_SELF_BYTES: u64 = 300 * 1024 * 1024;
/// The longest the download may take in all.
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(45 * 60);
const VERIFY_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// The longest release notes that are passed on. They are plain text from `latest.json`.
const MAX_NOTES_CHARS: usize = 8000;

/// The key from the text of a key file, or `None` when the file still holds a placeholder (or
/// nothing, or something that is too long to be a key).
pub fn launcher_update_key_from(text: &str) -> Option<&str> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_KEY_CHARS || text.starts_with(PLACEHOLDER_PREFIX) {
        None
    } else {
        Some(text)
    }
}

/// The public key of the launcher's own releases, in the form that
/// [`hedgerow_core::verify_artifact`] takes (base64 of the minisign key file). `None` while the
/// key file in the repository is a placeholder: the launcher then does not look for updates.
pub fn launcher_update_key() -> Option<&'static str> {
    launcher_update_key_from(EMBEDDED_UPDATE_KEY)
}

/// How far the update of the launcher itself has come. The window gets every change as
/// [`Event::SelfUpdate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUpdateState {
    /// Nothing to offer: nothing newer is published, or no check has been made.
    Idle,
    /// A check that the user asked for is running (a check in the background is not shown).
    Checking,
    /// A check that the user asked for found nothing newer than the running program.
    UpToDate,
    /// The program has no update key (a build without one), so it does not look for updates.
    NotConfigured,
    /// A newer release is published. `notes` is plain text (the changelog) and is not trusted: show
    /// it as text, never as markup.
    Available {
        version: Version,
        notes: String,
    },
    /// The file is coming down.
    Downloading {
        received: u64,
        total: Option<u64>,
    },
    /// The file is verified and put in place.
    Installing,
    /// The new version is in place; `Command::Relaunch` starts it.
    Ready,
    /// The new program is started: the window should close now.
    Relaunching,
    Failed(OpErrorKind),
}

/// Where the running program is, and whether it can replace itself there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallLocation {
    /// It can. The path is what is replaced: the `.app` bundle on macOS, the `.exe` on Windows.
    Writable(PathBuf),
    /// A bundle that macOS has copied to a random place to run it (App Translocation), which is
    /// what happens to an app that is run from the Downloads folder: replacing it would change a
    /// copy that is gone at the next start.
    Translocated,
    /// The folder is read-only for this user, or lives on a read-only volume (a disk image). The
    /// path is the bundle or the folder.
    ReadOnly(PathBuf),
}

/// Whether the file exists as a plain folder the user can make files in.
fn is_writable_dir(dir: &Path) -> bool {
    fs::metadata(dir).is_ok_and(|m| m.is_dir())
        && tempfile::Builder::new()
            .prefix(".hedgerow-probe-")
            .tempfile_in(dir)
            .is_ok()
}

/// The `.app` bundle that the program file `current_exe` is in, if it is in one
/// (`<name>.app/Contents/MacOS/<program>`).
fn bundle_of(current_exe: &Path) -> Option<PathBuf> {
    let macos = current_exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

/// Whether the launcher can replace itself where it is, given the path of its program file
/// (`std::env::current_exe()`).
///
/// - A path in App Translocation (`.../AppTranslocation/...`) is [`InstallLocation::Translocated`].
/// - A bundle (macOS) is replaced as a whole, with a staging folder next to it, so the folder it
///   is in must be writable; if it is not (`/Applications` for a user who may not write there, a
///   disk image) the answer is [`InstallLocation::ReadOnly`].
/// - Any other program file (Windows) is replaced where it is, which needs a writable folder.
pub fn classify_location(current_exe: &Path) -> InstallLocation {
    let text = current_exe.to_string_lossy().replace('\\', "/");
    if text.contains("/AppTranslocation/") {
        return InstallLocation::Translocated;
    }
    match bundle_of(current_exe) {
        Some(bundle) => match bundle.parent() {
            Some(parent) if is_writable_dir(parent) => InstallLocation::Writable(bundle),
            _ => InstallLocation::ReadOnly(bundle),
        },
        None => match current_exe.parent() {
            Some(dir) if is_writable_dir(dir) => {
                InstallLocation::Writable(current_exe.to_path_buf())
            }
            Some(dir) => InstallLocation::ReadOnly(dir.to_path_buf()),
            None => InstallLocation::ReadOnly(current_exe.to_path_buf()),
        },
    }
}

/// `<program>.old`: where the running program goes while it is replaced.
fn old_path(current: &Path) -> PathBuf {
    let mut name: OsString = current.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

/// How often a rename that fails is tried again (a virus scanner can hold a file for a moment),
/// and how long it waits in between.
const RENAME_TRIES: u32 = 4;
const RENAME_WAIT: Duration = Duration::from_millis(250);

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut last = None;
    for attempt in 0..RENAME_TRIES {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            // Nothing to wait for: the file is not there.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(e) => last = Some(e),
        }
        if attempt + 1 < RENAME_TRIES {
            std::thread::sleep(RENAME_WAIT);
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("the file could not be renamed")))
}

fn rename_error(what: &str, e: io::Error) -> OpError {
    let kind = match e.kind() {
        io::ErrorKind::PermissionDenied => OpErrorKind::NotWritable,
        io::ErrorKind::StorageFull => OpErrorKind::DiskFull,
        _ => OpErrorKind::Other,
    };
    OpError::new(kind, format!("{what}: {e}"))
}

/// Replaces the program `current` with the file `new_exe` (in the same folder or on the same
/// volume) by names: `current` is renamed to `<current>.old`, then `new_exe` to `current`. If the
/// second step fails the first is undone, so `current` is the old program again. Nothing is done
/// when `new_exe` is not a plain file.
///
/// A running program can be renamed on Windows but not overwritten, which is why this is not a
/// copy. The `.old` file stays until the next start, when [`cleanup_old`] removes it; one that is
/// still there (and in use) from an earlier update stops this with an error before anything is
/// changed.
pub fn windows_swap(current: &Path, new_exe: &Path) -> Result<(), OpError> {
    swap_with(current, new_exe, &rename_with_retry)
}

type Rename<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

pub(crate) fn swap_with(current: &Path, new_exe: &Path, rename: Rename<'_>) -> Result<(), OpError> {
    match fs::symlink_metadata(new_exe) {
        Ok(m) if m.is_file() => {}
        Ok(_) => {
            return Err(OpError::other(format!(
                "{} is not a plain file",
                new_exe.display()
            )))
        }
        Err(e) => return Err(rename_error("the new program is not there", e)),
    }
    if !fs::symlink_metadata(current).is_ok_and(|m| m.is_file()) {
        return Err(OpError::other(format!(
            "{} is not a plain file",
            current.display()
        )));
    }
    let old = old_path(current);
    match fs::remove_file(&old) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(rename_error(
                "the file of an earlier update is still in use",
                e,
            ))
        }
    }
    rename(current, &old).map_err(|e| rename_error("the running program can not be renamed", e))?;
    if let Err(e) = rename(new_exe, current) {
        return match rename(&old, current) {
            Ok(()) => Err(rename_error("the new program can not be put in place", e)),
            Err(back) => Err(OpError::other(format!(
                "the new program can not be put in place ({e}), and the old one could not be put \
                 back ({back}); it is at {}",
                old.display()
            ))),
        };
    }
    Ok(())
}

/// The start of the name of the folder an update is unpacked into, next to the program.
const STAGE_PREFIX: &str = ".hedgerow-update-";
/// The start of the name of the file a text (licence, notices) is copied to before it is renamed.
const TEXT_PREFIX: &str = ".hedgerow-text-";

/// Whether `name` is made by this code: the prefix and the six letters or digits that `tempfile`
/// adds. Nothing else is ever deleted by [`cleanup_old`].
fn is_ours(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|rest| rest.len() == 6 && rest.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// How often the old program is tried to be deleted at the start (the program that ended just
/// before may not have let go of its file yet), and how long it waits in between.
const OLD_TRIES: u32 = 3;
const OLD_WAIT: Duration = Duration::from_millis(200);

/// Removes what an update left next to the program: `<program>.old`, the `.hedgerow-update-*`
/// folders of an update that did not finish and the `.hedgerow-text-*` files of a copy that did not
/// finish (only names of exactly the form this code makes, folders that are not links, files that
/// are plain). Call it at the start of the program, after the instance lock is taken. Nothing is
/// reported: a file that is still in use is tried again at the next start.
pub fn cleanup_old(current: &Path) {
    let old = old_path(current);
    for attempt in 0..OLD_TRIES {
        match fs::remove_file(&old) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(_) if attempt + 1 < OLD_TRIES => std::thread::sleep(OLD_WAIT),
            Err(_) => {}
        }
    }
    let Some(dir) = current.parent() else { return };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        // A real folder or file only: never follow a link.
        if is_ours(&name, STAGE_PREFIX) && meta.is_dir() {
            let _ = fs::remove_dir_all(entry.path());
        } else if is_ours(&name, TEXT_PREFIX) && meta.is_file() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Whether a program updates itself: not a debug build, and not the version 0.0.0.
pub fn enabled_for(debug_build: bool, version: &Version) -> bool {
    !debug_build && *version != Version::new(0, 0, 0)
}

/// What the backend needs to update the launcher: the key, the program file, and when to check.
#[derive(Debug, Clone)]
pub struct SelfUpdateDeps {
    /// The public key of the launcher's releases ([`launcher_update_key`]); `None` turns the
    /// self-update off.
    pub key: Option<String>,
    /// The file of the running program (`std::env::current_exe()`); `None` when it is not known.
    pub exe: Option<PathBuf>,
    /// How long after the start the first check is made, and how often after that. `None` makes no
    /// checks on its own (the user can still ask).
    pub schedule: Option<(Duration, Duration)>,
}

impl SelfUpdateDeps {
    /// As the program is shipped: the embedded key, this program, the first check after 4 seconds
    /// and then every 6 hours. A debug build, and a program that has the version 0.0.0 (a build
    /// from the repository that is not a release), has no key and makes no checks: it would call
    /// GitHub at every start and could replace itself in `target/`. A check that is asked for then
    /// answers `NotConfigured`. There is no way to turn it on from outside.
    pub fn production() -> SelfUpdateDeps {
        let version = env!("CARGO_PKG_VERSION")
            .parse()
            .unwrap_or(Version::new(0, 0, 0));
        let on = enabled_for(cfg!(debug_assertions), &version);
        SelfUpdateDeps {
            key: launcher_update_key().filter(|_| on).map(str::to_string),
            exe: std::env::current_exe().ok(),
            schedule: on.then_some((FIRST_CHECK_AFTER, CHECK_EVERY)),
        }
    }

    /// No self-update at all: no key, no program file, no checks.
    pub fn disabled() -> SelfUpdateDeps {
        SelfUpdateDeps {
            key: None,
            exe: None,
            schedule: None,
        }
    }
}

/// What the backend keeps about the self-update.
pub(crate) struct SelfUpdate {
    pub deps: SelfUpdateDeps,
    state: Mutex<SelfUpdateState>,
    /// Where the commands wait for their turn. One worker takes them in the order they came and
    /// does one at a time, so none is dropped and none runs beside another ([`SelfWork`]).
    queue: UnboundedSender<SelfWork>,
    queue_rx: Mutex<Option<UnboundedReceiver<SelfWork>>>,
    /// What `Command::Relaunch` starts: the program or the bundle that was put in place.
    applied: Mutex<Option<PathBuf>>,
    /// The new program has been started: `Command::Relaunch` does nothing any more.
    relaunched: AtomicBool,
}

impl SelfUpdate {
    pub(crate) fn new(deps: SelfUpdateDeps) -> SelfUpdate {
        let (queue, queue_rx) = tokio::sync::mpsc::unbounded_channel();
        SelfUpdate {
            deps,
            state: Mutex::new(SelfUpdateState::Idle),
            queue,
            queue_rx: Mutex::new(Some(queue_rx)),
            applied: Mutex::new(None),
            relaunched: AtomicBool::new(false),
        }
    }
}

/// What the window asked for, in the order it asked.
pub(crate) enum SelfWork {
    Check { manual: bool },
    Install(SelfWorkGuard),
    Relaunch(SelfWorkGuard),
}

/// What a check found.
struct Offered {
    version: Version,
    notes: String,
    asset: PlatformAsset,
    kind: ArtifactKind,
    file_name: String,
}

fn cut_notes(notes: &str) -> String {
    notes.chars().take(MAX_NOTES_CHARS).collect()
}

fn not_configured() -> OpError {
    OpError::new(
        OpErrorKind::NotAvailable,
        "this program has no key for its own updates",
    )
}

impl Ctx {
    fn set_self_state(&self, new: SelfUpdateState) {
        let mut current = self
            .self_update
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // The same state is not told twice; every step of a download is told.
        if *current == new && !matches!(new, SelfUpdateState::Downloading { .. }) {
            return;
        }
        *current = new.clone();
        self.send(Event::SelfUpdate(new));
    }

    fn self_state(&self) -> SelfUpdateState {
        self.self_update
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Sets the state and tells the window, also when it is the state that was told last: the
    /// answer to something that was asked for (the window may be showing a guess until it comes).
    pub(crate) fn announce(&self, new: SelfUpdateState) {
        let mut state = self
            .self_update
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *state = new.clone();
        self.send(Event::SelfUpdate(new));
    }

    pub(crate) fn reject_self_change(&self) {
        let state = self
            .self_update
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.send(Event::SelfUpdateRejected {
            kind: OpErrorKind::Busy,
            state: state.clone(),
        });
    }

    /// Tells the window where things stand now, whatever it was told before.
    fn announce_current(&self) {
        self.send(Event::SelfUpdate(self.self_state()));
    }

    /// Puts a command in line. The worker ([`Ctx::self_update_worker`]) does them one at a time.
    pub(crate) fn queue_self_work(&self, work: SelfWork) {
        // The worker lives as long as the backend; a failed send means it is shutting down.
        let _ = self.self_update.queue.send(work);
    }

    /// Does the commands of the self-update in the order they came, one at a time. Every command
    /// ends with an event: a check, an install or a restart that can not be done says so. A command
    /// that panics is told as a failure, and the next one is still taken.
    pub(crate) async fn self_update_worker(self: Arc<Self>) {
        let receiver = self
            .self_update
            .queue_rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut queue) = receiver else { return };
        while let Some(work) = queue.recv().await {
            let ctx = self.clone();
            let done = tokio::spawn(async move {
                match work {
                    SelfWork::Check { manual } => ctx.check_self_update(manual).await,
                    SelfWork::Install(_reservation) => ctx.install_self_update().await,
                    SelfWork::Relaunch(_reservation) => ctx.relaunch_self().await,
                }
            })
            .await;
            if done.is_err() {
                self.announce(SelfUpdateState::Failed(OpErrorKind::Other));
            }
        }
    }

    /// Asks the releases what the newest launcher is, and whether it is newer than this one.
    async fn fetch_self_offer(self: &Arc<Self>) -> Result<Option<Offered>, OpError> {
        let target = self.target.ok_or_else(|| {
            OpError::new(OpErrorKind::NotAvailable, "this system is not supported")
        })?;
        let url = self.map_url(&Url::parse(LAUNCHER_LATEST_URL).expect("the address is valid"));
        let bytes = self
            .net_releases
            .get_small(&url, MAX_LATEST_BYTES)
            .await
            .map_err(OpError::from_release_net)?;
        let manifest = parse_latest(&bytes)?;
        let version = match check_offer(
            &manifest,
            &Version::new(0, 0, 0),
            Some(&self.launcher_version),
        ) {
            Ok(Offer::Available(version)) => version,
            Ok(Offer::UpToDate) => return Ok(None),
            // An old copy of latest.json (or a release that was pulled back): never a reason to go
            // back.
            Err(ArtifactError::Downgrade { .. }) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let asset = select_asset(&manifest, target)?.clone();
        let kind = match target {
            Target::WindowsX64 => ArtifactKind::LauncherZip,
            Target::MacUniversal => ArtifactKind::AppTarGz,
        };
        // A signature that is not a signature, or that names no usable file, is no release.
        let file_name = signed_file_name_hint(&asset.signature, kind).ok_or_else(|| {
            OpError::new(
                OpErrorKind::SignatureInvalid,
                "the signature of the new version does not name a usable file",
            )
        })?;
        Ok(Some(Offered {
            version,
            notes: cut_notes(&manifest.notes),
            asset,
            kind,
            file_name,
        }))
    }

    /// `Command::CheckSelfUpdate`. A check the user asked for always ends with an answer; one the
    /// program makes on its own is quiet unless there is an update or a signature that is not one.
    async fn check_self_update(self: &Arc<Self>, manual: bool) {
        if matches!(
            self.self_state(),
            SelfUpdateState::Ready | SelfUpdateState::Relaunching
        ) {
            // The update is in place: that is the answer.
            if manual {
                self.announce_current();
            }
            return;
        }
        if self.self_update.deps.key.is_none() {
            if manual {
                self.announce(SelfUpdateState::NotConfigured);
            }
            return;
        }
        if manual {
            self.announce(SelfUpdateState::Checking);
        }
        let tell = |state: SelfUpdateState| {
            if manual {
                self.announce(state);
            } else {
                self.set_self_state(state);
            }
        };
        match self.fetch_self_offer().await {
            Ok(Some(offer)) => tell(SelfUpdateState::Available {
                version: offer.version,
                notes: offer.notes,
            }),
            Ok(None) => tell(if manual {
                SelfUpdateState::UpToDate
            } else {
                SelfUpdateState::Idle
            }),
            Err(e) => {
                // Offline, a busy server, a release without a file for this system: nobody asked,
                // so nobody is told. A signature that is not one is always told.
                if manual || e.kind == OpErrorKind::SignatureInvalid {
                    tell(SelfUpdateState::Failed(e.kind));
                } else if matches!(self.self_state(), SelfUpdateState::Checking) {
                    self.set_self_state(SelfUpdateState::Idle);
                }
            }
        }
    }

    /// `Command::InstallSelfUpdate`. Always ends with an event: the window may be showing the
    /// download as begun before it has heard anything.
    async fn install_self_update(self: &Arc<Self>) {
        if matches!(
            self.self_state(),
            SelfUpdateState::Ready | SelfUpdateState::Relaunching
        ) {
            self.announce_current();
            return;
        }
        // The window shows the install as begun at once; this is what confirms it, before anything
        // that can take long (the release is asked for again, the folder is looked at).
        self.announce(SelfUpdateState::Downloading {
            received: 0,
            total: None,
        });
        match self.install_self_inner().await {
            Ok(true) => self.announce(SelfUpdateState::Ready),
            Ok(false) => self.announce(SelfUpdateState::UpToDate),
            Err(e) => self.announce(SelfUpdateState::Failed(e.kind)),
        }
    }

    /// Gives `Ok(false)` when there is nothing newer to install.
    async fn install_self_inner(self: &Arc<Self>) -> Result<bool, OpError> {
        let key = self
            .self_update
            .deps
            .key
            .clone()
            .ok_or_else(not_configured)?;
        let target = self.target.ok_or_else(|| {
            OpError::new(OpErrorKind::NotAvailable, "this system is not supported")
        })?;
        let exe = self.self_update.deps.exe.clone().ok_or_else(|| {
            OpError::new(
                OpErrorKind::NotAvailable,
                "the place of the program is not known",
            )
        })?;
        // Before anything is downloaded: can the program replace itself where it is?
        let location = self
            .blocking(Duration::from_secs(30), move || classify_location(&exe))
            .await?;
        let place =
            match location {
                InstallLocation::Writable(place) => place,
                InstallLocation::Translocated => return Err(OpError::new(
                    OpErrorKind::NotWritable,
                    "the program runs from a temporary copy (App Translocation): move Hedgerow \
                     to the Applications folder and start it again",
                )),
                InstallLocation::ReadOnly(place) => {
                    return Err(OpError::new(
                        OpErrorKind::NotWritable,
                        format!(
                            "the program can not replace itself in {}: move Hedgerow to the \
                         Applications folder and start it again",
                            place.display()
                        ),
                    ))
                }
            };
        // A bundle that has been renamed can not be replaced by the archive, which holds
        // `Hedgerow.app`: told before the download, and checked again when it is put in place.
        if target == Target::MacUniversal
            && place.file_name().and_then(|n| n.to_str()) != Some(LAUNCHER_APP_NAME)
        {
            return Err(OpError::new(
                OpErrorKind::NotWritable,
                format!(
                    "the program has been renamed: it must be called {LAUNCHER_APP_NAME} to \
                     update itself"
                ),
            ));
        }
        if !self.lock_shared().storage_ok {
            return Err(OpError::new(
                OpErrorKind::NotWritable,
                "the folder of the program can not be used; start the program again",
            ));
        }
        // Not a reservation: an app install can start during the update. The two touch different
        // files, so that does no harm; this only keeps the update from starting in the middle of one.
        if self.lock_busy().installing.is_some() {
            return Err(OpError::new(
                OpErrorKind::Busy,
                "an app is being installed; try again when it is done",
            ));
        }
        ensure_private_dir(&self.data_dir)?;

        // What the release offers now, not what it offered when the check was made.
        let Some(offer) = self.fetch_self_offer().await? else {
            return Ok(false);
        };

        let downloads = self.downloads_dir();
        ensure_private_dir(&downloads)?;
        let op_dir = downloads.join(format!("launcher-{}", offer.version));
        let _ = fs::remove_dir_all(&op_dir);
        // Declared before anything is put in the folder, so that it is removed last of all.
        let cleanup = CleanupDir(op_dir.clone());
        ensure_private_dir(&op_dir)?;
        let path = op_dir.join(&offer.file_name);

        self.set_self_state(SelfUpdateState::Downloading {
            received: 0,
            total: None,
        });
        self.download_self(&offer.asset.url, &path).await?;

        self.set_self_state(SelfUpdateState::Installing);
        let verified = {
            let (path, signature, version, kind) = (
                path.clone(),
                offer.asset.signature.clone(),
                offer.version.clone(),
                offer.kind,
            );
            self.blocking(VERIFY_TIMEOUT, move || {
                verify_artifact_with_reserve(
                    &path,
                    &signature,
                    &key,
                    EMBEDDED_UPDATE_RESERVE.and_then(launcher_update_key_from),
                    &version,
                    kind,
                )
            })
            .await??
        };
        if verified.file_name() != offer.file_name {
            return Err(OpError::new(
                OpErrorKind::SignatureInvalid,
                "the signed file name is not the one the download was saved under",
            ));
        }

        let version = offer.version.clone();
        {
            // No time limit: this is work on the local disk, and the worker takes no other command
            // until this one is over, so a second install can not start beside one that is still
            // going.
            let place = place.clone();
            tokio::task::spawn_blocking(move || {
                // Removed after the verified file is closed (the artifact is consumed).
                let _cleanup = cleanup;
                match target {
                    Target::WindowsX64 => apply_windows(verified, &place, &version),
                    Target::MacUniversal => apply_macos(verified, &place),
                }
            })
            .await
            .map_err(|e| OpError::other(format!("a task of the program failed: {e}")))??;
        }
        *self
            .self_update
            .applied
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(place);
        Ok(true)
    }

    /// Downloads `url` to `path`, telling the window how far it is. Nothing is left under `path`
    /// unless the whole file arrived.
    async fn download_self(self: &Arc<Self>, url: &Url, path: &Path) -> Result<(), OpError> {
        let ctx = self.clone();
        let mut last = Instant::now();
        let mut sent_first = false;
        let mut progress = move |received: u64, total: Option<u64>| {
            if sent_first && last.elapsed() < PROGRESS_EVERY {
                return;
            }
            sent_first = true;
            last = Instant::now();
            ctx.set_self_state(SelfUpdateState::Downloading { received, total });
        };
        let download = self
            .net_releases
            .download_to(url, path, MAX_SELF_BYTES, &mut progress);
        let mut shutdown = self.shutdown.subscribe();
        let written = tokio::select! {
            result = tokio::time::timeout(DOWNLOAD_DEADLINE, download) => match result {
                Ok(Ok(written)) => written,
                Ok(Err(e)) => return Err(OpError::from_release_net(e)),
                Err(_) => {
                    return Err(OpError::new(OpErrorKind::Offline, "the download took too long"))
                }
            },
            _ = shutdown.wait_for(|stop| *stop) => {
                return Err(OpError::new(OpErrorKind::Cancelled, "the program is closing"));
            }
        };
        self.set_self_state(SelfUpdateState::Downloading {
            received: written,
            total: Some(written),
        });
        Ok(())
    }

    /// `Command::Relaunch`. The program is started once; a second command only says where things
    /// stand.
    async fn relaunch_self(self: &Arc<Self>) {
        if self.self_update.relaunched.load(Ordering::SeqCst) {
            self.announce_current();
            return;
        }
        let applied = self
            .self_update
            .applied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(place) = applied else {
            self.announce(SelfUpdateState::Failed(OpErrorKind::NotAvailable));
            return;
        };
        // Keep the reservation until the platform reports the result of the launch.
        match tokio::task::spawn_blocking(move || relaunch_process(&place))
            .await
            .map_err(|e| OpError::other(format!("the restart failed unexpectedly: {e}")))
            .and_then(|r| r)
        {
            Ok(()) => {
                self.lock_busy().relaunch_started = true;
                self.self_update.relaunched.store(true, Ordering::SeqCst);
                self.announce(SelfUpdateState::Relaunching);
            }
            Err(e) => self.announce(SelfUpdateState::Failed(e.kind)),
        }
    }

    /// The checks the program makes on its own: the first one soon after the start, then regularly.
    pub(crate) async fn self_update_loop(self: Arc<Self>) {
        let Some((first, every)) = self.self_update.deps.schedule else {
            return;
        };
        tokio::time::sleep(first).await;
        loop {
            self.queue_self_work(SelfWork::Check { manual: false });
            tokio::time::sleep(every).await;
        }
    }
}

/// Removes a folder when it is dropped.
struct CleanupDir(PathBuf);

impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Puts the files of a verified zip in place on Windows: unpack next to the program, swap the
/// program, copy the texts, tell the list of programs the new version.
fn apply_windows(
    mut artifact: VerifiedArtifact,
    exe: &Path,
    version: &Version,
) -> Result<(), OpError> {
    let dir = exe
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| OpError::other("the program has no folder"))?;
    // On the same volume as the program, so the swap is a rename; removed when it is dropped.
    let stage = tempfile::Builder::new()
        .prefix(STAGE_PREFIX)
        .tempdir_in(dir)
        .map_err(|e| rename_error("the update can not be unpacked next to the program", e))?;
    extract_launcher_zip(artifact.reader()?, stage.path())?;
    let new_exe = stage.path().join("hedgerow.exe");
    windows_swap(exe, &new_exe)?;
    // The program is replaced. The texts that belong to it follow; failing to copy one of them
    // does not undo the update.
    for name in ["LICENSE", "THIRD-PARTY-NOTICES"] {
        let _ = place_text(&stage.path().join(name), &dir.join(name));
    }
    // The entry of the list of programs is the installer's, and is written only when it is the
    // entry of this copy: a launcher that was not installed has none, and a copy that is started
    // from another folder must not change the version that another install shows.
    let _ = set_display_version_at(LAUNCHER_DISPLAY_KEY, version, dir);
    Ok(())
}

/// Copies a small file next to its place and renames it over the name.
fn place_text(from: &Path, to: &Path) -> io::Result<()> {
    let dir = to
        .parent()
        .ok_or_else(|| io::Error::other("the file has no folder"))?;
    let mut temp = tempfile::Builder::new()
        .prefix(TEXT_PREFIX)
        .tempfile_in(dir)?;
    let mut source = OpenOptions::new().read(true).open(from)?;
    io::copy(&mut source.by_ref().take(8 * 1024 * 1024), &mut temp)?;
    temp.persist(to).map_err(|e| e.error)?;
    Ok(())
}

/// Puts a verified `.app.tar.gz` in place of the running bundle on macOS.
fn apply_macos(artifact: VerifiedArtifact, bundle: &Path) -> Result<(), OpError> {
    if bundle.file_name().and_then(|n| n.to_str()) != Some(LAUNCHER_APP_NAME) {
        return Err(OpError::new(
            OpErrorKind::NotWritable,
            format!("the program has been renamed: it must be called {LAUNCHER_APP_NAME} to update itself"),
        ));
    }
    install_bundle(artifact, bundle, LAUNCHER_BUNDLE_ID)?;
    Ok(())
}

/// Starts the program at `place` as the next one: the exe on Windows, the bundle on macOS. It does
/// not wait for it.
fn relaunch_process(place: &Path) -> Result<(), OpError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP: the new program lives on when this one
        // closes.
        const FLAGS: u32 = 0x0000_0008 | 0x0000_0200;
        let mut command = Command::new(place);
        command
            .arg(RELAUNCHED_ARG)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(FLAGS);
        if let Some(dir) = place.parent() {
            command.current_dir(dir);
        }
        command
            .spawn()
            .map(|_| ())
            .map_err(|e| OpError::other(format!("the new program could not be started: {e}")))
    }
    #[cfg(target_os = "macos")]
    {
        // `-n`: a new instance, even though the old one is still running.
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-n")
            .arg(place)
            .arg("--args")
            .arg(RELAUNCHED_ARG)
            .status()
            .map_err(|e| OpError::other(format!("the new program could not be started: {e}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(OpError::other("the new program could not be started"))
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = place;
        Err(OpError::new(
            OpErrorKind::NotAvailable,
            "this system can not start the new program",
        ))
    }
}

#[cfg(test)]
mod tests;

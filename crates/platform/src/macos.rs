//! Apps on macOS: `.app` bundles in `/Applications` or `~/Applications`.
//!
//! Almost everything here is plain work on folders and is compiled on every system, so it is
//! tested on Linux; only the parts that need a Mac (the Trash, `open`) are behind
//! `cfg(target_os = "macos")`.
//!
//! How an install goes:
//!
//! 1. The place is chosen: where the app is already, otherwise `/Applications` if the user can
//!    write there (an administrator can), otherwise `~/Applications`, which is made.
//! 2. The verified `.app.tar.gz` is unpacked ([`hedgerow_core::extract_app_bundle`]) into a new
//!    folder next to the place, `.hedgerow-staging-<id>-<random>`, that only the user can
//!    use. It is on the same volume, so the finished bundle can be moved with one rename.
//! 3. What was unpacked must be the app that was asked for: the bundle id of its `Info.plist`
//!    is the one the catalog gives and its version is the version that was signed.
//! 4. The old bundle is moved aside, the new one is moved in and the old one is deleted; if the
//!    second move fails the old one is moved back. Nothing is changed in the place before the
//!    new bundle is complete and checked, so a failure at any point leaves the old app as it was.
//!
//! Quarantine and notarization are left to the system: the launcher sets no quarantine
//! attribute and removes none. The files it unpacks have none, and the notarization ticket of
//! the app is stapled inside the bundle itself, which is unpacked as it is.
//!
//! The launcher does not touch anything under `~/Library`: what an app keeps there is the
//! user's, and removing an app moves only the bundle to the Trash.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use hedgerow_catalog::{AppEntry, MacTarget};
use hedgerow_core::{extract_app_bundle, ArtifactKind, ExtractLimits, VerifiedArtifact};
use semver::Version;

use crate::running::processes_under;
use crate::types::{InstallKind, Installation, Managed, PlatformError};

/// The largest `Info.plist` that is read. A real one is a few kilobytes.
const MAX_PLIST_BYTES: u64 = 1 << 20;

/// What the `Info.plist` of a bundle says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInfo {
    pub bundle_id: String,
    pub version: Version,
}

/// Reads `<app>/Contents/Info.plist` (XML or binary): `CFBundleIdentifier` and the version, which
/// is `CFBundleShortVersionString` or, when that is missing, `CFBundleVersion`. A version with
/// fewer than three numbers (`1.2`) is read as `1.2.0`.
pub fn read_bundle_info(app: &Path) -> Result<BundleInfo, PlatformError> {
    let value = read_bundle_plist(app)?;
    let bad = |why: &str| PlatformError::Io(format!("{}: {why}", app.display()));
    let dict = value
        .as_dictionary()
        .ok_or_else(|| bad("it is not a dictionary"))?;
    let text = |key: &str| dict.get(key).and_then(|v| v.as_string());
    let bundle_id = text("CFBundleIdentifier")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| bad("it has no CFBundleIdentifier"))?
        .to_string();
    let version_text = text("CFBundleShortVersionString")
        .or_else(|| text("CFBundleVersion"))
        .ok_or_else(|| bad("it has no version"))?;
    let version = parse_version(version_text)
        .ok_or_else(|| bad(&format!("{version_text:?} is not a version")))?;
    Ok(BundleInfo { bundle_id, version })
}

fn read_bundle_plist(app: &Path) -> Result<plist::Value, PlatformError> {
    let path = app.join("Contents").join("Info.plist");
    // A plain file only: opening a pipe would wait for ever, and a link is not what an app has.
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() {
        return Err(PlatformError::Io(format!(
            "{} is not a plain file",
            path.display()
        )));
    }
    if meta.len() > MAX_PLIST_BYTES {
        return Err(PlatformError::Io(format!(
            "{} is too large",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)?
        .take(MAX_PLIST_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PLIST_BYTES {
        return Err(PlatformError::Io(format!(
            "{} is too large",
            path.display()
        )));
    }
    plist::Value::from_reader(std::io::Cursor::new(bytes))
        .map_err(|e| PlatformError::Io(format!("{}: {e}", path.display())))
}

/// `1.2.3`, and also `1.2` and `1` (read as `1.2.0` and `1.0.0`), with a pre-release and build
/// part as in semver.
pub(crate) fn parse_version(text: &str) -> Option<Version> {
    let text = text.trim();
    if let Ok(v) = text.parse::<Version>() {
        return Some(v);
    }
    let (numbers, rest) = match text.find(['-', '+']) {
        Some(i) => text.split_at(i),
        None => (text, ""),
    };
    let mut parts: Vec<&str> = numbers.split('.').collect();
    if parts.len() > 2 || parts.iter().any(|p| p.parse::<u64>().is_err()) {
        return None;
    }
    while parts.len() < 3 {
        parts.push("0");
    }
    format!("{}{rest}", parts.join(".")).parse().ok()
}

/// The first of `dirs` that holds `<dir>/<app_name>` with the bundle id of `t`. A bundle of that
/// name with another bundle id is not the app (and is never replaced by it).
pub fn find_bundle(dirs: &[PathBuf], t: &MacTarget) -> Option<(PathBuf, BundleInfo)> {
    dirs.iter().find_map(|dir| {
        let candidate = dir.join(&t.app_name);
        match read_bundle_info(&candidate) {
            Ok(info) if info.bundle_id == t.bundle_id => Some((candidate, info)),
            _ => None,
        }
    })
}

/// Whether files can be made in the folder (tried, since permissions are more than a mode).
fn is_writable_dir(dir: &Path) -> bool {
    fs::metadata(dir).is_ok_and(|m| m.is_dir())
        && tempfile::Builder::new()
            .prefix(".hedgerow-probe-")
            .tempfile_in(dir)
            .is_ok()
}

/// The folder to install in: the folder the app is in, if the user can write there; otherwise
/// `system` (`/Applications`) if the user can write there; otherwise `user` (`~/Applications`),
/// which the caller makes when it is not there. Nothing is made here.
pub fn choose_install_dir(existing: Option<&Path>, system: &Path, user: &Path) -> PathBuf {
    if let Some(dir) = existing.filter(|d| is_writable_dir(d)) {
        return dir.to_path_buf();
    }
    if is_writable_dir(system) {
        return system.to_path_buf();
    }
    user.to_path_buf()
}

/// Puts the bundle `staged` in place of `target` in one move.
///
/// An old bundle at `target` is moved into a folder of its own next to it first, then `staged` is
/// moved to `target`, then the old bundle is deleted. If moving `staged` fails, the old bundle is
/// moved back and the error is returned. `staged` must be on the same volume as `target`. What
/// is at `target` is moved, not followed: a link there is replaced, and what it pointed to is not
/// touched.
pub fn replace_bundle_atomically(staged: &Path, target: &Path) -> Result<(), PlatformError> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| PlatformError::Io("the place of the app has no folder".into()))?;
    let name = target
        .file_name()
        .ok_or_else(|| PlatformError::Io("the place of the app has no name".into()))?
        .to_string_lossy()
        .into_owned();

    match fs::symlink_metadata(target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::rename(staged, target)?;
            Ok(())
        }
        Err(e) => Err(e.into()),
        Ok(_) => {
            // A folder of its own for the old bundle, so that the name cannot collide.
            let holder = tempfile::Builder::new()
                .prefix(&format!(".{name}.old-"))
                .tempdir_in(parent)?;
            let parked = holder.path().join("bundle");
            fs::rename(target, &parked)?;
            match fs::rename(staged, target) {
                Ok(()) => {
                    // The new app is in place; failing to delete the old one is not an error of
                    // the install (the leftover is in a hidden folder next to the app).
                    let _ = holder.close();
                    Ok(())
                }
                Err(e) => match fs::rename(&parked, target) {
                    Ok(()) => Err(e.into()),
                    Err(back) => {
                        // Both moves failed: keep the old app where it can be found.
                        let kept = holder.keep();
                        Err(PlatformError::Io(format!(
                            "{e}; and the old app could not be put back ({back}), it is in {}",
                            kept.display()
                        )))
                    }
                },
            }
        }
    }
}

/// The part of a folder name that comes from the bundle id. The catalog checks the id already;
/// this is for callers that do not come from it.
fn safe_name_part(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect()
}

/// Whether the bundle comes from the App Store (the store updates it, not the launcher).
fn has_store_receipt(app: &Path) -> bool {
    fs::symlink_metadata(app.join("Contents").join("_MASReceipt")).is_ok()
}

/// Whether a program of the bundle runs now.
fn bundle_running(app: &Path) -> bool {
    !processes_under(&app.join("Contents").join("MacOS")).is_empty()
}

/// Nothing is installed over something that is not this app.
fn check_place(target: &Path, expected_id: &str) -> Result<(), PlatformError> {
    match fs::symlink_metadata(target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => match read_bundle_info(target) {
            // Whatever the caller believes, an App Store copy is the store's to update.
            Ok(info) if info.bundle_id == expected_id && has_store_receipt(target) => {
                Err(PlatformError::NotManagedByLauncher)
            }
            Ok(info) if info.bundle_id == expected_id => Ok(()),
            Ok(info) => Err(PlatformError::NameTaken {
                location: target.to_path_buf(),
                found: info.bundle_id,
            }),
            Err(_) => Err(PlatformError::Io(format!(
                "{} is there and is not an app",
                target.display()
            ))),
        },
    }
}

/// Unpacks the verified archive, checks that it is the app `expected_id` in the version that
/// was signed, and moves it to `target`. `target` is where the bundle goes, `<folder>/<name>.app`,
/// and the archive must hold a folder of that name. An app at `target` that has another bundle
/// id is never replaced.
///
/// The file is read from the handle that was verified ([`VerifiedArtifact::reader`]), not
/// opened again by its path. The staging folder is made next to `target`, so the last step is a
/// rename, and it is removed again whatever happens. The self-update of the launcher uses this
/// too.
pub fn install_bundle(
    artifact: VerifiedArtifact,
    target: &Path,
    expected_id: &str,
) -> Result<BundleInfo, PlatformError> {
    place_bundle(artifact, target, expected_id, replace_bundle_atomically)
}

fn place_bundle(
    mut artifact: VerifiedArtifact,
    target: &Path,
    expected_id: &str,
    place: impl FnOnce(&Path, &Path) -> Result<(), PlatformError>,
) -> Result<BundleInfo, PlatformError> {
    let app_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| PlatformError::Io("the place of the app has no name".into()))?
        .to_string();
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| PlatformError::Io("the place of the app has no folder".into()))?;

    check_place(target, expected_id)?;
    fs::create_dir_all(parent)?;
    // Private to the user (mode 0700), on the same volume as `target`, gone when it is dropped.
    let staging = tempfile::Builder::new()
        .prefix(&format!(
            ".hedgerow-staging-{}-",
            safe_name_part(expected_id)
        ))
        .tempdir_in(parent)?;

    let staged = extract_app_bundle(
        artifact.reader()?,
        staging.path(),
        &app_name,
        ExtractLimits::default(),
    )?;

    let info = read_bundle_info(&staged)?;
    if info.bundle_id != expected_id {
        return Err(PlatformError::IdentityMismatch {
            expected: expected_id.to_string(),
            found: info.bundle_id,
        });
    }
    // Build metadata makes no version newer (as everywhere else in the launcher).
    if info.version.cmp_precedence(artifact.version()) != std::cmp::Ordering::Equal {
        return Err(PlatformError::IdentityMismatch {
            expected: artifact.version().to_string(),
            found: info.version.to_string(),
        });
    }

    place(&staged, target)?;
    Ok(info)
}

/// What [`sweep_leftovers`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Staging folders of installs that did not finish, removed.
    pub staging_removed: usize,
    /// Apps that were put back in their place: an install that was cut off between moving the old
    /// app aside and moving the new one in.
    pub restored: Vec<PathBuf>,
    /// Folders of old apps that were set aside by an install that finished, removed.
    pub old_removed: usize,
}

/// Cleans up after installs that did not finish (the program was closed, or the power went).
/// Call it at the start of the program, before any install and while no other launcher runs.
/// `apps` is the `(app_name, bundle_id)` of every app the launcher manages, such as
/// `("Nimble Newt.app", "com.ferdinand99.nimblenewt")`.
///
/// It only touches folders that look exactly like what the installer makes, and leaves any other
/// folder alone, whatever its name (a user may well have a `.Nimble Newt.app.old-backup`):
///
/// - A staging folder is `.hedgerow-staging-<bundle id>-<6 letters or digits>` and holds nothing,
///   or the one folder `<app_name>` of a known app. It is removed.
/// - A holder of an old app is `.<app_name>.old-<6 letters or digits>` and holds exactly one entry,
///   `bundle`, a real folder that is an app with the bundle id of that app. If `<app_name>` is not
///   in `dir` (the install was cut off between its two moves) the old app is moved back and the
///   holder removed; if `<app_name>` is there as an app of the same bundle id, the update
///   finished and the holder is removed. In any other case the holder is left as it is.
///
/// Links are never followed, and nothing else in `dir` is touched. A folder that can not be dealt
/// with is skipped. A `dir` that is not there is not an error.
pub fn sweep_leftovers(dir: &Path, apps: &[(&str, &str)]) -> SweepReport {
    let mut report = SweepReport::default();
    let Ok(entries) = fs::read_dir(dir) else {
        return report;
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    for name in names {
        let path = dir.join(&name);
        // A real folder only (a link is never followed).
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        if apps.iter().any(|(app_name, id)| {
            is_staging_name(&name, id) && staging_holds_at_most(&path, app_name)
        }) {
            if fs::remove_dir_all(&path).is_ok() {
                report.staging_removed += 1;
            }
            continue;
        }
        let Some((app_name, bundle_id)) = apps
            .iter()
            .find(|(app_name, _)| is_holder_name(&name, app_name))
        else {
            continue;
        };
        // Exactly the one entry `bundle`, a real folder, and the app that it should be.
        let parked = path.join("bundle");
        let only_bundle = fs::read_dir(&path).is_ok_and(|rd| {
            let found: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
            found.len() == 1 && found[0] == "bundle"
        });
        let parked_ok = only_bundle
            && fs::symlink_metadata(&parked).is_ok_and(|m| m.is_dir())
            && read_bundle_info(&parked).is_ok_and(|info| info.bundle_id == *bundle_id);
        if !parked_ok {
            continue;
        }
        let target = dir.join(app_name);
        match fs::symlink_metadata(&target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if fs::rename(&parked, &target).is_ok() {
                    report.restored.push(target);
                    let _ = fs::remove_dir_all(&path);
                }
            }
            Ok(_) => {
                if read_bundle_info(&target).is_ok_and(|info| info.bundle_id == *bundle_id)
                    && fs::remove_dir_all(&path).is_ok()
                {
                    report.old_removed += 1;
                }
            }
            Err(_) => {}
        }
    }
    report
}

/// The random part that `tempfile` puts at the end of a name: 6 letters or digits.
fn has_random_suffix(text: &str) -> bool {
    text.len() == 6 && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// `.hedgerow-staging-<bundle id>-<random>`, as `install_bundle` makes it.
fn is_staging_name(folder: &str, bundle_id: &str) -> bool {
    folder
        .strip_prefix(".hedgerow-staging-")
        .and_then(|rest| rest.strip_prefix(safe_name_part(bundle_id).as_str()))
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(has_random_suffix)
}

/// A staging folder holds nothing, or the one folder `app_name`.
fn staging_holds_at_most(folder: &Path, app_name: &str) -> bool {
    let Ok(rd) = fs::read_dir(folder) else {
        return false;
    };
    let found: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    match found.as_slice() {
        [] => true,
        [one] => one == app_name,
        _ => false,
    }
}

/// `.<app_name>.old-<random>`, as `replace_bundle_atomically` makes it.
fn is_holder_name(folder: &str, app_name: &str) -> bool {
    folder
        .strip_prefix('.')
        .and_then(|rest| rest.strip_prefix(app_name))
        .and_then(|rest| rest.strip_prefix(".old-"))
        .is_some_and(has_random_suffix)
}

/// The apps in `/Applications` and `~/Applications`.
#[derive(Debug, Clone)]
pub struct MacPlatform {
    /// Where apps are looked for, the system folder first and the user's folder last. A new app
    /// goes to the first if the user can write there, otherwise to the last.
    pub search_dirs: Vec<PathBuf>,
}

impl MacPlatform {
    /// `/Applications` and `~/Applications`.
    pub fn system_default() -> MacPlatform {
        let mut search_dirs = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            search_dirs.push(PathBuf::from(home).join("Applications"));
        }
        MacPlatform { search_dirs }
    }

    fn mac_target(app: &AppEntry) -> Result<&MacTarget, PlatformError> {
        app.platforms
            .darwin_universal
            .as_ref()
            .ok_or(PlatformError::NotSupported)
    }

    pub fn detect_impl(&self, app: &AppEntry) -> Result<Option<Installation>, PlatformError> {
        let target = Self::mac_target(app)?;
        Ok(
            find_bundle(&self.search_dirs, target).map(|(location, info)| Installation {
                kind: InstallKind::MacApp,
                // An app from the App Store is updated by the store.
                managed: if location.join("Contents").join("_MASReceipt").exists() {
                    Managed::ByStore
                } else {
                    Managed::ByLauncher
                },
                version: Some(info.version),
                location,
            }),
        )
    }

    /// Whether `location` is `<search folder>/<app name>`: the only places the launcher installs
    /// in and removes from.
    fn is_search_place(&self, location: &Path, mac: &MacTarget) -> bool {
        self.search_dirs
            .iter()
            .any(|dir| location == dir.join(&mac.app_name))
    }

    pub fn is_running_impl(&self, inst: &Installation) -> bool {
        !processes_under(&inst.location.join("Contents").join("MacOS")).is_empty()
    }

    pub fn install_impl(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
        existing: Option<&Installation>,
    ) -> Result<Installation, PlatformError> {
        let mac = Self::mac_target(app)?;
        if artifact.kind() != ArtifactKind::AppTarGz {
            return Err(PlatformError::NotSupported);
        }
        if let Some(inst) = existing {
            if inst.kind != InstallKind::MacApp {
                return Err(PlatformError::NotSupported);
            }
            if inst.managed != Managed::ByLauncher {
                return Err(PlatformError::NotManagedByLauncher);
            }
        }
        // Where the app is now, looked up on the disk when the caller has not (or has an old
        // answer): an update goes where the app is, and a second copy somewhere else would
        // leave the old one to be found first.
        let present = match existing {
            Some(inst) => {
                // The same rule as for uninstall: only the places the launcher installs in.
                if !self.is_search_place(&inst.location, mac) {
                    return Err(PlatformError::NotManagedByLauncher);
                }
                Some(inst.location.clone())
            }
            None => find_bundle(&self.search_dirs, mac).map(|(path, _)| path),
        };
        let folder = match present.as_deref().and_then(Path::parent) {
            Some(folder) => {
                if !is_writable_dir(folder) {
                    return Err(PlatformError::PermissionDenied(format!(
                        "{} can not be written to",
                        folder.display()
                    )));
                }
                folder.to_path_buf()
            }
            None => {
                let system = self
                    .search_dirs
                    .first()
                    .ok_or(PlatformError::NotSupported)?;
                let user = self.search_dirs.last().ok_or(PlatformError::NotSupported)?;
                let chosen = choose_install_dir(None, system, user);
                // Nothing of ours is installed (`present` is empty), so whatever is at that
                // place is another program that has the same name: it is never replaced, and
                // the app goes to the folder of the user instead. If that place is taken too,
                // the install is refused below with `NameTaken`.
                if chosen != *user && fs::symlink_metadata(chosen.join(&mac.app_name)).is_ok() {
                    user.clone()
                } else {
                    chosen
                }
            }
        };
        let location = folder.join(&mac.app_name);
        // What is at the place now, not what the caller was told earlier.
        if has_store_receipt(&location) {
            return Err(PlatformError::NotManagedByLauncher);
        }
        if bundle_running(&location) {
            return Err(PlatformError::AppRunning);
        }
        let info = install_bundle(artifact, &location, &mac.bundle_id)?;
        Ok(Installation {
            kind: InstallKind::MacApp,
            managed: Managed::ByLauncher,
            version: Some(info.version),
            location,
        })
    }

    /// The checks of an uninstall, then `remove(bundle)` (the Trash on a Mac). Only the bundle is
    /// handed to `remove`: nothing under `~/Library` is touched.
    pub fn uninstall_impl(
        &self,
        app: &AppEntry,
        inst: &Installation,
        remove: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), PlatformError> {
        let mac = Self::mac_target(app)?;
        if inst.managed != Managed::ByLauncher {
            return Err(PlatformError::NotManagedByLauncher);
        }
        // Only the place where the launcher installs and looks: a bundle of the same id
        // somewhere else (a renamed copy on the desktop, say) is not the launcher's to remove,
        // whatever the caller says.
        if !self.is_search_place(&inst.location, mac) {
            return Err(PlatformError::NotManagedByLauncher);
        }
        // What is there now, not what was found a while ago.
        if has_store_receipt(&inst.location) {
            return Err(PlatformError::NotManagedByLauncher);
        }
        if bundle_running(&inst.location) {
            return Err(PlatformError::AppRunning);
        }
        // And it is still this app.
        let info = read_bundle_info(&inst.location)?;
        if info.bundle_id != mac.bundle_id {
            return Err(PlatformError::IdentityMismatch {
                expected: mac.bundle_id.clone(),
                found: info.bundle_id,
            });
        }
        remove(&inst.location).map_err(PlatformError::Io)
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn repair_identity(path: &Path) -> Result<(u64, u64), PlatformError> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(PlatformError::NotManagedByLauncher);
    }
    Ok((meta.dev(), meta.ino()))
}

#[cfg(any(target_os = "macos", all(test, unix)))]
mod repair_records {
    use super::*;
    use crate::{RepairDisposition, RepairNotice};
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

    const RECORD: &str = "repair.json";
    const OUTCOME: &str = "outcome.json";

    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct Record {
        pub bundle_id: String,
        pub target: String,
        pub original: (u64, u64),
        pub candidate: (u64, u64),
    }

    pub(super) fn slot(parent: &Path, id: &str) -> PathBuf {
        let digest = Sha256::digest(id.as_bytes());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        parent.join(format!(".hedgerow-repair-v2-{hex}"))
    }

    pub(super) fn reserve(path: &Path, record: &Record) -> Result<(), PlatformError> {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    PlatformError::RepairCopyPresent
                } else {
                    error.into()
                }
            })?;
        persist(path, RECORD, record)
    }

    fn persist(path: &Path, file: &str, data: &impl serde::Serialize) -> Result<(), PlatformError> {
        use std::io::Write;
        let mut pending = tempfile::NamedTempFile::new_in(path)?;
        pending.write_all(&serde_json::to_vec(data).map_err(json_error)?)?;
        pending.as_file().sync_all()?;
        pending
            .persist_noclobber(path.join(file))
            .map_err(|err| err.error)?;
        fs::File::open(path)?.sync_all()?;
        Ok(())
    }

    fn json_error(error: serde_json::Error) -> PlatformError {
        PlatformError::Io(error.to_string())
    }

    fn read<T: serde::de::DeserializeOwned>(path: &Path, name: &str) -> Result<T, PlatformError> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join(name))?;
        if !file.metadata()?.is_file() {
            return Err(PlatformError::NotSupported);
        }
        let mut data = Vec::new();
        file.take(4097).read_to_end(&mut data)?;
        if data.len() > 4096 {
            return Err(PlatformError::NotSupported);
        }
        serde_json::from_slice(&data).map_err(json_error)
    }

    pub(super) fn mark(path: &Path, outcome: RepairDisposition) -> Result<(), PlatformError> {
        use std::io::Write;
        let mut pending = tempfile::NamedTempFile::new_in(path)?;
        pending.write_all(&serde_json::to_vec(&outcome).map_err(json_error)?)?;
        pending.as_file().sync_all()?;
        // Publish only after all fallible preparatory checks. After a power loss,
        // an absent outcome is rediscovered as uncertain.
        fs::File::open(path)?.sync_all()?;
        pending
            .persist_noclobber(path.join(OUTCOME))
            .map_err(|err| err.error)?;
        Ok(())
    }

    fn present(path: &Path) -> bool {
        !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    }

    pub(super) fn discover(parent: &Path, id: &str, app_name: &str) -> Option<RepairNotice> {
        let slot = slot(parent, id);
        if !present(&slot) {
            // Early development builds kept a random private holder without a journal.
            // Recognize an intact matching bundle conservatively; never sweep these names.
            if !parent.is_absolute()
                || !fs::symlink_metadata(parent).is_ok_and(|meta| meta.is_dir())
            {
                return None;
            }
            return fs::read_dir(parent)
                .ok()?
                .filter_map(Result::ok)
                .find_map(|entry| {
                    let name = entry.file_name();
                    let suffix = name.to_str()?.strip_prefix(".hedgerow-repair-")?;
                    if suffix.len() != 6 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        return None;
                    }
                    let holder = entry.path();
                    if !fs::symlink_metadata(&holder)
                        .is_ok_and(|meta| meta.is_dir() && meta.permissions().mode() & 0o077 == 0)
                    {
                        return None;
                    }
                    let parked = holder.join("bundle");
                    (repair_identity(&parked).is_ok()
                        && read_bundle_info(&parked).is_ok_and(|info| info.bundle_id == id))
                    .then_some(RepairNotice {
                        disposition: RepairDisposition::Uncertain,
                        location: Some(holder),
                    })
                });
        }
        let uncertain = || RepairNotice {
            disposition: RepairDisposition::Uncertain,
            location: None,
        };
        if !parent.is_absolute()
            || !fs::symlink_metadata(parent).is_ok_and(|meta| meta.is_dir())
            || !fs::symlink_metadata(&slot)
                .is_ok_and(|meta| meta.is_dir() && meta.permissions().mode() & 0o077 == 0)
        {
            return Some(uncertain());
        }
        // The private directory is itself a safe Finder destination even if the
        // record is missing; without the record we do not identify its bundle.
        let unresolved = || RepairNotice {
            disposition: RepairDisposition::Uncertain,
            location: Some(slot.clone()),
        };
        let Ok(record) = read::<Record>(&slot, RECORD) else {
            return Some(unresolved());
        };
        if record.bundle_id != id
            || record.target != app_name
            || record.original == record.candidate
        {
            return Some(unresolved());
        }
        let parked = slot.join("bundle");
        let Ok(parked_identity) = repair_identity(&parked) else {
            return Some(unresolved());
        };
        if (parked_identity != record.original && parked_identity != record.candidate)
            || !read_bundle_info(&parked).is_ok_and(|info| info.bundle_id == id)
        {
            return Some(unresolved());
        }
        let live = repair_identity(&parent.join(app_name)).ok();
        let disposition = match read(&slot, OUTCOME) {
            Ok(RepairDisposition::OriginalRetained)
                if parked_identity == record.original && live == Some(record.candidate) =>
            {
                RepairDisposition::OriginalRetained
            }
            Ok(RepairDisposition::CandidateRetained)
                if parked_identity == record.candidate && live == Some(record.original) =>
            {
                RepairDisposition::CandidateRetained
            }
            Ok(RepairDisposition::OriginalRestored)
                if parked_identity == record.candidate && live == Some(record.original) =>
            {
                RepairDisposition::OriginalRestored
            }
            _ => RepairDisposition::Uncertain,
        };
        Some(RepairNotice {
            disposition,
            location: Some(slot),
        })
    }

    pub(super) fn budget(available: Option<u64>, expanded: u64) -> Result<(), PlatformError> {
        match available {
            Some(bytes) if bytes >= expanded => Ok(()),
            Some(_) => Err(PlatformError::Io(
                "not enough space on the app volume for expanded repair contents".into(),
            )),
            None => Err(PlatformError::Io(
                "could not measure space on the app volume for repair".into(),
            )),
        }
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
struct RepairTarget {
    file: fs::File,
    identity: (u64, u64),
    bundle_id: String,
}

#[cfg(any(target_os = "macos", all(test, unix)))]
impl RepairTarget {
    fn open(path: &Path, bundle_id: &str) -> Result<Self, PlatformError> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = file.metadata()?;
        let identity = (metadata.dev(), metadata.ino());
        let target = Self {
            file,
            identity,
            bundle_id: bundle_id.into(),
        };
        target.check(path)?;
        Ok(target)
    }

    fn check(&self, path: &Path) -> Result<(), PlatformError> {
        use std::os::unix::fs::MetadataExt;
        let current = self.file.metadata()?;
        if self.identity != (current.dev(), current.ino())
            || repair_identity(path)? != self.identity
        {
            return Err(PlatformError::NotManagedByLauncher);
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn verify_repair_executable(bundle: &Path) -> Result<(), PlatformError> {
    use std::os::unix::fs::PermissionsExt;
    let contents = bundle.join("Contents");
    let programs = contents.join("MacOS");
    for dir in [bundle, &contents, &programs] {
        repair_identity(dir)?;
    }
    let plist = read_bundle_plist(bundle)?;
    let name = plist
        .as_dictionary()
        .and_then(|d| d.get("CFBundleExecutable"))
        .and_then(|v| v.as_string())
        .filter(|name| {
            !name.is_empty()
                && !matches!(*name, "." | "..")
                && !name.contains(['/', '\\', ':', '\0'])
        })
        .ok_or_else(|| PlatformError::Io("bundle has no plain executable name".into()))?;
    let path = programs.join(name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return Err(PlatformError::Io(
            "bundle executable is missing or unusable".into(),
        ));
    }
    let mut magic = [0; 4];
    fs::File::open(path)?.read_exact(&mut magic)?;
    if !matches!(
        u32::from_be_bytes(magic),
        0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xcafebabf
    ) {
        return Err(PlatformError::Io(
            "bundle executable has no supported Mach-O header".into(),
        ));
    }
    Ok(())
}

/// The backup is outside the staging namespace that startup sweeps. If a process stops after
/// exchange, both the new target and the old bundle in the retained directory remain available.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn exchange_repair(
    staged: &Path,
    target: &Path,
    original: &RepairTarget,
    verify_original: impl Fn(&Path) -> Result<(), PlatformError>,
    swap: impl Fn(&Path, &Path) -> Result<(), PlatformError>,
    verify: impl Fn(&Path) -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    verify_repair_executable(staged)?;
    original.check(target)?;
    let prior = original.identity;
    let candidate = repair_identity(staged)?;
    let parent = target.parent().ok_or(PlatformError::NotSupported)?;
    let recovery = repair_records::slot(parent, &original.bundle_id);
    let target_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(PlatformError::NotSupported)?;
    repair_records::reserve(
        &recovery,
        &repair_records::Record {
            bundle_id: original.bundle_id.clone(),
            target: target_name.to_owned(),
            original: prior,
            candidate,
        },
    )?;
    let parked = recovery.join("bundle");
    fs::rename(staged, &parked)?;
    use crate::RepairDisposition;
    let matches =
        |path: &Path, expected| repair_identity(path).is_ok_and(|actual| actual == expected);
    let retained = |error: PlatformError| {
        PlatformError::Io(format!(
            "{error}; repair files retained in {}",
            recovery.display()
        ))
    };
    if let Err(error) = original
        .check(target)
        .and_then(|()| verify_original(target))
        .and_then(|()| original.check(target))
    {
        return Err(retained(error));
    }
    if !matches(&parked, candidate) {
        return Err(retained(PlatformError::NotManagedByLauncher));
    }
    if let Err(error) = swap(&parked, target) {
        if original.check(target).is_ok() && matches(&parked, candidate) {
            repair_records::mark(&recovery, RepairDisposition::CandidateRetained)
                .map_err(retained)?;
        }
        return Err(retained(error));
    }
    let result = if matches(target, candidate) && matches(&parked, prior) {
        verify(target)
    } else {
        Err(PlatformError::NotManagedByLauncher)
    };
    if let Err(error) = result {
        if matches(target, candidate)
            && original.check(&parked).is_ok()
            && verify_original(&parked).is_ok()
            && original.check(&parked).is_ok()
            && matches(target, candidate)
            && swap(&parked, target).is_ok()
            && matches(target, prior)
            && matches(&parked, candidate)
        {
            repair_records::mark(&recovery, RepairDisposition::OriginalRestored)
                .map_err(retained)?;
            return Err(retained(error));
        }
        return Err(retained(PlatformError::Io(format!(
            "{error}; rollback could not be confirmed"
        ))));
    }
    if !matches(target, candidate)
        || original.check(&parked).is_err()
        || verify_original(&parked).is_err()
        || original.check(&parked).is_err()
        || !matches(target, candidate)
    {
        return Err(retained(PlatformError::NotManagedByLauncher));
    }
    repair_records::mark(&recovery, RepairDisposition::OriginalRetained).map_err(retained)?;
    // The kernel exchange has no compare-by-identity-and-remove operation. A separate
    // updater can replace even the last verified live name, so keep the good bundle.
    eprintln!(
        "hedgerow: previous macOS app retained at {}",
        parked.display()
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_repair_signature(bundle: &Path) -> Result<(), PlatformError> {
    verify_repair_executable(bundle)?;
    let status = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--deep"])
        .arg(bundle)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(PlatformError::IdentityMismatch {
            expected: "a valid macOS bundle signature".into(),
            found: "system code verification failed".into(),
        })
    }
}

#[cfg(target_os = "macos")]
fn rename_bundle(staged: &Path, target: &Path, flag: u32) -> Result<(), PlatformError> {
    use std::ffi::{c_char, c_int, c_uint, CString};
    use std::os::unix::ffi::OsStrExt;

    extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    let path = |path: &Path| {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|error| PlatformError::Io(error.to_string()))
    };
    let staged = path(staged)?;
    let target = path(target)?;
    // Both pointers name live NUL-terminated strings for this call.
    if unsafe { renamex_np(staged.as_ptr(), target.as_ptr(), flag) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

/// Moves the bundle to the Trash, with the system's own call (`NSFileManager`), which needs no
/// permission from the user and does not ask Finder.
#[cfg(target_os = "macos")]
fn move_to_trash(path: &Path) -> Result<(), String> {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};
    let mut context = trash::TrashContext::new();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(path).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
impl crate::types::Platform for MacPlatform {
    fn detect(&self, app: &AppEntry) -> Result<Option<Installation>, PlatformError> {
        self.detect_impl(app)
    }

    fn is_running(&self, inst: &Installation) -> bool {
        self.is_running_impl(inst)
    }

    fn install(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
        existing: Option<&Installation>,
    ) -> Result<Installation, PlatformError> {
        self.install_impl(app, artifact, existing)
    }

    fn uninstall(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError> {
        self.uninstall_impl(app, inst, move_to_trash)
    }

    fn sweep_leftovers(&self, apps: &[(&str, &str)]) {
        for dir in &self.search_dirs {
            sweep_leftovers(dir, apps);
        }
    }

    /// Starts the app with `open <bundle>` (no shell; the path is absolute, so it can not be read
    /// as an option). The path is used and not `open -b <bundle id>`, which asks the system for
    /// any copy of the app and may find another one, or none while a new install has not been
    /// indexed yet.
    fn install_new(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
    ) -> Result<Installation, PlatformError> {
        let mac = Self::mac_target(app)?;
        let system = self
            .search_dirs
            .first()
            .ok_or(PlatformError::NotSupported)?;
        let user = self.search_dirs.last().ok_or(PlatformError::NotSupported)?;
        let mut folder = choose_install_dir(None, system, user);
        if folder != *user && fs::symlink_metadata(folder.join(&mac.app_name)).is_ok() {
            folder = user.clone();
        }
        let location = folder.join(&mac.app_name);
        let info = place_bundle(artifact, &location, &mac.bundle_id, |staged, target| {
            if self.detect_impl(app)?.is_some() {
                return Err(PlatformError::NotManagedByLauncher);
            }
            const RENAME_EXCL: u32 = 0x0000_0004;
            rename_bundle(staged, target, RENAME_EXCL)
        })?;
        Ok(Installation {
            kind: InstallKind::MacApp,
            managed: Managed::ByLauncher,
            version: Some(info.version),
            location,
        })
    }

    fn prepare_repair(
        &self,
        app: &AppEntry,
        _existing: &Installation,
    ) -> Result<(), PlatformError> {
        if self.repair_notice(app, None)?.is_some() {
            return Err(PlatformError::RepairCopyPresent);
        }
        Ok(())
    }

    fn repair_notice(
        &self,
        app: &AppEntry,
        _installed: Option<&Installation>,
    ) -> Result<Option<crate::RepairNotice>, PlatformError> {
        let Some(mac) = app.platforms.darwin_universal.as_ref() else {
            return Ok(None);
        };
        Ok(self
            .search_dirs
            .iter()
            .find_map(|dir| repair_records::discover(dir, &mac.bundle_id, &mac.app_name)))
    }

    fn reveal_repair(&self, app: &AppEntry) -> Result<crate::RepairNotice, PlatformError> {
        let notice = self
            .repair_notice(app, None)?
            .ok_or(PlatformError::NotSupported)?;
        let location = notice
            .location
            .as_ref()
            .ok_or(PlatformError::NotSupported)?;
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(location)
            .status()?;
        if status.success() {
            Ok(notice)
        } else {
            Err(PlatformError::Io(
                "Finder could not reveal the repair copy".into(),
            ))
        }
    }

    fn repair(
        &self,
        app: &AppEntry,
        mut artifact: VerifiedArtifact,
        existing: &Installation,
    ) -> Result<Installation, PlatformError> {
        let mac = Self::mac_target(app)?;
        if artifact.kind() != ArtifactKind::AppTarGz
            || existing.kind != InstallKind::MacApp
            || existing.managed != Managed::ByLauncher
            || !self.is_search_place(&existing.location, mac)
        {
            return Err(PlatformError::NotSupported);
        }
        self.prepare_repair(app, existing)?;
        let parent = existing
            .location
            .parent()
            .ok_or(PlatformError::NotSupported)?;
        let expanded =
            hedgerow_core::app_bundle_space(artifact.reader()?, ExtractLimits::default())?;
        repair_records::budget(crate::available_bytes(parent)?, expanded)?;
        let approved = artifact.version().clone();
        let original = RepairTarget::open(&existing.location, &mac.bundle_id)?;
        let original_info = read_bundle_info(&existing.location)?;
        let verify_original = |path: &Path| {
            if has_store_receipt(path) {
                return Err(PlatformError::NotManagedByLauncher);
            }
            check_place(path, &mac.bundle_id)?;
            let found = read_bundle_info(path)?;
            if found != original_info
                || found.bundle_id != mac.bundle_id
                || !found.version.cmp_precedence(&approved).is_eq()
            {
                return Err(PlatformError::NotManagedByLauncher);
            }
            if bundle_running(path) {
                return Err(PlatformError::AppRunning);
            }
            Ok(())
        };
        verify_original(&existing.location)?;
        original.check(&existing.location)?;
        let info = place_bundle(
            artifact,
            &existing.location,
            &mac.bundle_id,
            |staged, target| {
                // A failed or unsupported exchange leaves the original at its place. There is
                // no fallback to removing it first. Both entries are on the same volume.
                verify_repair_signature(staged)?;
                const RENAME_SWAP: u32 = 0x0000_0002;
                exchange_repair(
                    staged,
                    target,
                    &original,
                    verify_original,
                    |from, to| rename_bundle(from, to, RENAME_SWAP),
                    |placed| {
                        verify_repair_signature(placed)?;
                        let info = read_bundle_info(placed)?;
                        if info.bundle_id != mac.bundle_id
                            || !info.version.cmp_precedence(&approved).is_eq()
                        {
                            return Err(PlatformError::IdentityMismatch {
                                expected: format!("{} {}", mac.bundle_id, approved),
                                found: format!("{} {}", info.bundle_id, info.version),
                            });
                        }
                        let detected = self.detect_impl(app)?.ok_or(PlatformError::NotSupported)?;
                        if detected.location != placed || detected.managed != Managed::ByLauncher {
                            return Err(PlatformError::NotManagedByLauncher);
                        }
                        Ok(())
                    },
                )
            },
        )?;
        Ok(Installation {
            version: Some(info.version),
            ..existing.clone()
        })
    }

    fn reveal(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError> {
        let mac = Self::mac_target(app)?;
        if !inst.location.is_absolute()
            || !self.is_search_place(&inst.location, mac)
            || !fs::symlink_metadata(&inst.location)?.is_dir()
        {
            return Err(PlatformError::NotSupported);
        }
        check_place(&inst.location, &mac.bundle_id)?;
        let result = std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&inst.location)
            .status()?;
        if result.success() {
            Ok(())
        } else {
            Err(PlatformError::Io("Finder could not reveal the app".into()))
        }
    }

    fn open(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError> {
        let mac = Self::mac_target(app)?;
        if !inst.location.is_absolute() {
            return Err(PlatformError::Io(
                "the place of the app is not absolute".into(),
            ));
        }
        let info = read_bundle_info(&inst.location)?;
        if info.bundle_id != mac.bundle_id {
            return Err(PlatformError::IdentityMismatch {
                expected: mac.bundle_id.clone(),
                found: info.bundle_id,
            });
        }
        let status = std::process::Command::new("/usr/bin/open")
            .arg(&inst.location)
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(PlatformError::Io(format!(
                "open ended with the code {}",
                status.code().unwrap_or(-1)
            )))
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod native_bundle_rename_tests {
    use super::*;

    #[test]
    fn an_exclusive_install_keeps_the_existing_bundle_and_exchange_keeps_both_copies() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        let target = dir.path().join("target");
        fs::create_dir(&staged).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(staged.join("new"), b"staged").unwrap();
        fs::write(target.join("old"), b"existing").unwrap();

        assert!(rename_bundle(&staged, &target, 0x0000_0004).is_err());
        assert_eq!(fs::read(target.join("old")).unwrap(), b"existing");
        rename_bundle(&staged, &target, 0x0000_0002).unwrap();
        assert_eq!(fs::read(target.join("new")).unwrap(), b"staged");
        assert_eq!(fs::read(staged.join("old")).unwrap(), b"existing");
    }
}

#[cfg(all(test, unix))]
mod repair_tests {
    use super::*;
    use std::{cell::Cell, os::unix::fs::PermissionsExt};

    fn bundle(path: &Path, with_exec: bool) {
        fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        fs::write(
            path.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleExecutable</key><string>App</string><key>CFBundleIdentifier</key><string>fixture.app</string><key>CFBundleShortVersionString</key><string>1.2.3</string></dict></plist>"#,
        )
        .unwrap();
        if with_exec {
            let exe = path.join("Contents/MacOS/App");
            fs::write(&exe, [0xcf, 0xfa, 0xed, 0xfe]).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn one_repair_copy_blocks_repetition_and_is_discovered_from_disk() {
        use crate::RepairDisposition;
        for exchanged in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("App.app");
            let staged = dir.path().join("candidate");
            let second = dir.path().join("second");
            bundle(&target, true);
            bundle(&staged, true);
            bundle(&second, true);
            let neighbor = dir.path().join(".hedgerow-repair-not-ours");
            fs::write(&neighbor, b"neighbor").unwrap();
            let original = RepairTarget::open(&target, "fixture.app").unwrap();
            let result = exchange_repair(
                &staged,
                &target,
                &original,
                |_| Ok(()),
                |from, to| {
                    if !exchanged {
                        return Err(PlatformError::NotSupported);
                    }
                    let temporary = dir.path().join("exchange");
                    fs::rename(to, &temporary)?;
                    fs::rename(from, to)?;
                    fs::rename(temporary, from)?;
                    Ok(())
                },
                |_| Ok(()),
            );
            assert_eq!(result.is_ok(), exchanged);
            let saved = repair_records::discover(dir.path(), "fixture.app", "App.app").unwrap();
            assert_eq!(
                saved.disposition,
                if exchanged {
                    RepairDisposition::OriginalRetained
                } else {
                    RepairDisposition::CandidateRetained
                }
            );
            let holder = saved.location.unwrap();
            assert!(holder.join("bundle/Contents/MacOS/App").is_file());
            let current = RepairTarget::open(&target, "fixture.app").unwrap();
            let repeated = exchange_repair(
                &second,
                &target,
                &current,
                |_| Ok(()),
                |_, _| panic!("another copy must not be exchanged"),
                |_| Ok(()),
            );
            assert_eq!(repeated, Err(PlatformError::RepairCopyPresent));
            assert!(second.is_dir());
            fs::rename(holder, dir.path().join("reviewed-copy")).unwrap();
            assert!(repair_records::discover(dir.path(), "fixture.app", "App.app").is_none());
            let retried = Cell::new(false);
            assert!(exchange_repair(
                &second,
                &target,
                &current,
                |_| Ok(()),
                |_, _| {
                    retried.set(true);
                    Err(PlatformError::NotSupported)
                },
                |_| Ok(()),
            )
            .is_err());
            assert!(retried.get());
            assert_eq!(fs::read(neighbor).unwrap(), b"neighbor");
        }
    }

    #[test]
    fn cannot_claim_success_if_the_outcome_cannot_be_published() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("App.app");
        let staged = dir.path().join("candidate");
        bundle(&target, true);
        bundle(&staged, true);
        let original = RepairTarget::open(&target, "fixture.app").unwrap();
        let slot = repair_records::slot(dir.path(), "fixture.app");
        let result = exchange_repair(
            &staged,
            &target,
            &original,
            |_| Ok(()),
            |from, to| {
                let temporary = dir.path().join("exchange");
                fs::rename(to, &temporary)?;
                fs::rename(from, to)?;
                fs::rename(temporary, from)?;
                Ok(())
            },
            |_| {
                fs::write(slot.join("outcome.json"), b"incomplete record")?;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(
            repair_identity(&slot.join("bundle")).unwrap(),
            original.identity
        );
        let saved = repair_records::discover(dir.path(), "fixture.app", "App.app").unwrap();
        assert_eq!(saved.disposition, crate::RepairDisposition::Uncertain);
        assert_eq!(saved.location, Some(slot));
    }

    #[test]
    fn insufficient_destination_space_refuses_the_expanded_copy() {
        assert!(repair_records::budget(Some(64), 65).is_err());
        assert!(repair_records::budget(None, 65).is_err());
        assert!(repair_records::budget(Some(65), 65).is_ok());
    }

    #[test]
    fn substituted_target_after_staged_check_is_never_exchanged() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("new");
        let target = dir.path().join("old");
        let removed = dir.path().join("original");
        bundle(&staged, true);
        bundle(&target, true);
        let original = RepairTarget::open(&target, "fixture.app").unwrap();
        fs::rename(&target, &removed).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("sentinel"), b"unrelated").unwrap();
        let result = exchange_repair(
            &staged,
            &target,
            &original,
            |_| Ok(()),
            |_, _| panic!("changed target must never be exchanged"),
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(target.join("sentinel")).unwrap(), b"unrelated");
        assert!(original.check(&removed).is_ok());
    }

    #[test]
    fn independently_updated_bundle_with_the_same_root_identity_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let staged = dir.path().join("staged");
        bundle(&target, true);
        bundle(&staged, true);
        let version = target.join("release");
        fs::write(&version, "old").unwrap();
        let original = RepairTarget::open(&target, "fixture.app").unwrap();
        fs::write(&version, "newer").unwrap();
        assert!(original.check(&target).is_ok());
        let result = exchange_repair(
            &staged,
            &target,
            &original,
            |path| {
                if fs::read(path.join("release"))? != b"old" {
                    return Err(PlatformError::NotManagedByLauncher);
                }
                Ok(())
            },
            |_, _| panic!("updated bundle must not be exchanged"),
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(version).unwrap(), b"newer");
    }

    #[test]
    fn missing_executable_leaves_original_and_data_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("new");
        let target = dir.path().join("old");
        bundle(&staged, false);
        bundle(&target, true);
        fs::write(dir.path().join("data"), b"user").unwrap();
        let before = repair_identity(&target).unwrap();
        let original = RepairTarget::open(&target, "fixture.app").unwrap();
        assert!(exchange_repair(
            &staged,
            &target,
            &original,
            |_| Ok(()),
            |_, _| panic!("unexpected exchange"),
            |_| Ok(())
        )
        .is_err());
        assert_eq!(repair_identity(&target).unwrap(), before);
        assert_eq!(fs::read(dir.path().join("data")).unwrap(), b"user");
    }

    #[test]
    fn interrupted_final_check_leaves_the_original_outside_disposable_staging() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        let target = dir.path().join("target");
        bundle(&staged, true);
        bundle(&target, true);
        let before = repair_identity(&target).unwrap();
        let original = RepairTarget::open(&target, "fixture.app").unwrap();
        let swap = |from: &Path, to: &Path| {
            let temporary = dir.path().join("exchange");
            fs::rename(to, &temporary)?;
            fs::rename(from, to)?;
            fs::rename(temporary, from)?;
            Ok(())
        };
        let interrupted = std::panic::catch_unwind(|| {
            let _ = exchange_repair(
                &staged,
                &target,
                &original,
                |_| Ok(()),
                swap,
                |_| panic!("synthetic interruption"),
            );
        });
        assert!(interrupted.is_err());
        let rescue = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".hedgerow-repair-")
            })
            .unwrap();
        assert_eq!(
            repair_identity(&rescue.path().join("bundle")).unwrap(),
            before
        );
    }

    #[test]
    fn last_parked_check_cannot_discard_the_original_or_exchange_an_unrelated_target() {
        for placed_verified in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let staged = dir.path().join("staged");
            let target = dir.path().join("target");
            let moved = dir.path().join("moved");
            bundle(&staged, true);
            bundle(&target, true);
            let original = RepairTarget::open(&target, "fixture.app").unwrap();
            let exchanges = Cell::new(0);
            let result = exchange_repair(
                &staged,
                &target,
                &original,
                |path| {
                    if path != target {
                        fs::rename(&target, &moved)?;
                        fs::create_dir(&target)?;
                        fs::write(target.join("marker"), b"leave this target alone")?;
                    }
                    Ok(())
                },
                |from, to| {
                    exchanges.set(exchanges.get() + 1);
                    let temporary = dir.path().join("exchange");
                    fs::rename(to, &temporary)?;
                    fs::rename(from, to)?;
                    fs::rename(temporary, from)?;
                    Ok(())
                },
                |_| {
                    if placed_verified {
                        Ok(())
                    } else {
                        Err(PlatformError::Io(
                            "fixture final verification failure".into(),
                        ))
                    }
                },
            );
            assert!(result.is_err());
            assert_eq!(exchanges.get(), 1);
            assert_eq!(
                fs::read(target.join("marker")).unwrap(),
                b"leave this target alone"
            );
            let rescue = fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .find(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".hedgerow-repair-")
                })
                .unwrap();
            assert!(original.check(&rescue.path().join("bundle")).is_ok());
            assert!(moved.join("Contents/MacOS/App").is_file());
        }
    }

    #[test]
    fn successful_exchange_retains_the_original_for_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        let target = dir.path().join("target");
        bundle(&staged, true);
        bundle(&target, true);
        let original = RepairTarget::open(&target, "fixture.app").unwrap();
        exchange_repair(
            &staged,
            &target,
            &original,
            |_| Ok(()),
            |from, to| {
                let temporary = dir.path().join("exchange");
                fs::rename(to, &temporary)?;
                fs::rename(from, to)?;
                fs::rename(temporary, from)?;
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
        let rescue = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".hedgerow-repair-")
            })
            .unwrap();
        assert!(original.check(&rescue.path().join("bundle")).is_ok());
        assert!(target.join("Contents/MacOS/App").is_file());
    }

    #[test]
    fn final_read_failure_restores_or_retains_the_original() {
        for fail_rollback in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let staged = dir.path().join("new");
            let target = dir.path().join("old");
            bundle(&staged, true);
            bundle(&target, true);
            let before = repair_identity(&target).unwrap();
            let original = RepairTarget::open(&target, "fixture.app").unwrap();
            let exchange_count = Cell::new(0);
            let swap = |from: &Path, to: &Path| {
                if exchange_count.replace(exchange_count.get() + 1) == 1 && fail_rollback {
                    return Err(PlatformError::Io("synthetic rollback failure".into()));
                }
                let temporary = dir.path().join("exchange");
                fs::rename(to, &temporary)?;
                fs::rename(from, to)?;
                fs::rename(temporary, from)?;
                Ok(())
            };
            assert!(exchange_repair(
                &staged,
                &target,
                &original,
                |_| Ok(()),
                swap,
                |_| Err(PlatformError::Io("synthetic final read failure".into()))
            )
            .is_err());
            if fail_rollback {
                let recovery = fs::read_dir(dir.path())
                    .unwrap()
                    .flatten()
                    .find(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".hedgerow-repair-")
                    })
                    .unwrap();
                assert_eq!(
                    repair_identity(&recovery.path().join("bundle")).unwrap(),
                    before
                );
            } else {
                assert_eq!(repair_identity(&target).unwrap(), before);
                let notice = repair_records::discover(dir.path(), "fixture.app", "old").unwrap();
                assert_eq!(
                    notice.disposition,
                    crate::RepairDisposition::OriginalRestored
                );
            }
        }
    }
}

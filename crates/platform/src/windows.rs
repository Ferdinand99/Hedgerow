//! Apps on Windows: the per-user NSIS installers of the Tauri apps.
//!
//! Almost everything here is plain logic on strings and folders and is compiled on every system, so
//! it is tested on Linux. What needs Windows is in [`crate::windows_registry`] (the list of
//! installed programs), [`crate::windows_msix`] (store packages) and the few calls below that start
//! a program; those are behind `cfg(windows)`.
//!
//! What is found, and who looks after it ([`classify`]):
//!
//! | where it is registered                      | kind          | managed by    |
//! |---------------------------------------------|---------------|---------------|
//! | a store package of the app's family         | `Msix`        | `ByStore`     |
//! | any key with `WindowsInstaller = 1`         | `Msi`         | `ByApp`       |
//! | `HKLM` (the installer for all users)        | `NsisMachine` | `ByApp`       |
//! | `HKCU` (the installer for the user)         | `NsisUser`    | `ByLauncher`  |
//!
//! The launcher installs, updates and removes only the last kind, and only from what is on the
//! system now: [`WindowsPlatform::install_impl`] and [`WindowsPlatform::uninstall_impl`] read the
//! registry again and never go by the `Installation` the caller holds. The others are shown as
//! installed and can be opened; their own updater (or the store) looks after them.
//!
//! How an install goes:
//!
//! 1. The place is looked up again. Nothing is installed over a copy that something else looks
//!    after, or while the app runs (the process list is asked, nothing is closed by force).
//! 2. The verified installer is started from the path of the file that was verified, while the
//!    [`VerifiedArtifact`] is still held (on Windows its handle keeps anyone from writing to or
//!    deleting the file), with `/S` and no shell. The file must be named as the signature says
//!    (`<product>_<version>_x64-setup.exe`), so that the path that is run is the verified file and
//!    nothing else. The installer of the apps is a per-user one: it asks for no rights. The program
//!    is started with `RunAsInvoker`, so that a program whose manifest asks for administrator
//!    rights runs without them (and fails) instead of showing a prompt; a program that starts
//!    itself again with "run as" would still show one, and the setting is passed on to what the
//!    installer starts. The result is checked afterwards in any case: what must be registered is
//!    the install of the user, in the version that was signed.
//! 3. The registry is read again, and the app that is registered must have the version that was
//!    signed.
//!
//! Removing runs the uninstaller of the app, from the install folder and only when it is exactly
//! `<install folder>\uninstall.exe`, with `/S`. What an app keeps for the user (`%APPDATA%`,
//! `%LOCALAPPDATA%`) is not touched by the launcher, and the uninstaller of the apps keeps it too
//! when it runs silently.
//!
//! Nothing here follows a link: an install folder, the program of an app or its uninstaller that is
//! a symbolic link, a junction or any other reparse point is refused. The installer is not looked at
//! that way: it is the file that was verified, named as its signature says, and held open by the
//! `VerifiedArtifact` while it runs.

use std::fs;
use std::path::{Path, PathBuf};

use hedgerow_catalog::{AppEntry, WindowsTarget};
use hedgerow_core::{ArtifactKind, VerifiedArtifact};
use semver::Version;

use crate::running::processes_under;
use crate::types::{InstallKind, Installation, Managed, PlatformError};

/// The name of the uninstaller that an NSIS installer of the apps makes.
pub const UNINSTALLER_FILE: &str = "uninstall.exe";

/// `HKEY_CURRENT_USER` or `HKEY_LOCAL_MACHINE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

/// One program in the list of installed programs (a key under `...\CurrentVersion\Uninstall`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallEntry {
    pub hive: Hive,
    /// The name of the key: a product code (`{...}`) for an MSI, the product name for NSIS.
    pub key_name: String,
    pub display_name: String,
    pub display_version: Option<String>,
    pub install_location: Option<PathBuf>,
    pub uninstall_string: Option<String>,
    /// `WindowsInstaller = 1`: the program was installed by an MSI package.
    pub windows_installer: bool,
}

/// The list of installed programs.
pub trait RegistrySource: Send + Sync {
    /// Every entry of `HKCU` and `HKLM`, in the 64-bit and in the 32-bit view.
    fn uninstall_entries(&self) -> Vec<UninstallEntry>;
}

/// The store packages of the user.
pub trait MsixSource: Send + Sync {
    /// The version of the package of this family that is installed for the user.
    fn installed_version(&self, family: &str) -> Option<Version>;
}

// ---- paths as the registry writes them -------------------------------------------------------
//
// The registry holds Windows paths as text, and the logic that reads them is tested on Linux, so
// it works on the text and not on `Path` (on Linux `C:\a\b` is one name). `/` is a separator only
// where it is one for the system (so the tests of the install can use the temporary folders of
// the system they run on).

fn is_sep(c: char) -> bool {
    c == '\\' || (!cfg!(windows) && c == '/')
}

/// A folder from the registry that passed [`clean_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct WinDir {
    /// As written (without quotes and without a closing separator).
    text: String,
    /// The same with `\` and in lower case, to compare folders with.
    key: String,
}

/// An absolute folder path with plain names: a drive (`C:\...`, and on other systems than Windows
/// also `/...`), no `..` or `.`, no empty names, no names that Windows reads differently from how
/// they are written (a trailing dot or space), none of `< > : " | ? *` or a control character
/// (a `:` only after the drive letter), no `\\server` or `\\?\` paths. A `%` is an ordinary
/// character (a user name may have one): the registry reader only passes on values of type
/// `REG_SZ`, which nothing expands, and drops `REG_EXPAND_SZ` values. One pair of quotes and one
/// closing separator are allowed and removed. A drive root alone is not a folder of an app.
fn clean_dir(text: &str) -> Option<WinDir> {
    let text = match text.strip_prefix('"') {
        Some(inner) => inner.strip_suffix('"')?,
        None => text,
    };
    if text.is_empty() || text.contains('"') {
        return None;
    }
    if text
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '|' | '?' | '*'))
    {
        return None;
    }
    let bytes = text.as_bytes();
    let (root, rest) = if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && is_sep(bytes[2] as char)
    {
        (
            format!("{}:", bytes[0].to_ascii_lowercase() as char),
            &text[3..],
        )
    } else if !cfg!(windows) && text.starts_with('/') {
        (String::new(), &text[1..])
    } else {
        return None;
    };
    let rest = rest.strip_suffix(is_sep).unwrap_or(rest);
    if rest.is_empty() {
        return None;
    }
    let mut key = root;
    for name in rest.split(is_sep) {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains(':')
            || name.ends_with('.')
            || name.ends_with(' ')
        {
            return None;
        }
        key.push('\\');
        key.push_str(&name.to_lowercase());
    }
    Some(WinDir {
        text: text.strip_suffix(is_sep).unwrap_or(text).to_string(),
        key,
    })
}

/// The folder of a path from the registry as text (`None` when it is not UTF-8).
fn path_text(p: &Path) -> Option<&str> {
    p.to_str()
}

/// What an `UninstallString` says: the folder and the file name of one program, without any
/// arguments. With or without quotes; with anything after the file name it is not a plain path.
fn parse_uninstall_string(text: &str) -> Option<(WinDir, String)> {
    let inner = match text.strip_prefix('"') {
        Some(rest) => rest.strip_suffix('"')?,
        None => text,
    };
    if inner.contains('"') {
        return None;
    }
    let cut = inner.rfind(is_sep)?;
    let (dir, file) = (&inner[..cut + 1], &inner[cut + 1..]);
    if file.is_empty() {
        return None;
    }
    Some((clean_dir(dir)?, file.to_string()))
}

/// The version text of a program as a version. `1.2.3`, `1.2`, `1`, and the four parts of MSI
/// (`1.2.3.4`, read as `1.2.3`; the fourth number is dropped).
fn parse_display_version(text: &str) -> Option<Version> {
    let text = text.trim();
    if let Some(v) = crate::macos::parse_version(text) {
        return Some(v);
    }
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() == 4 && parts.iter().all(|p| p.parse::<u64>().is_ok()) {
        return crate::macos::parse_version(&parts[..3].join("."));
    }
    None
}

// ---- finding ---------------------------------------------------------------------------------

/// What [`classify`] found, with the entry of the registry it came from (when there is one).
#[derive(Debug, Clone)]
pub struct Classified {
    pub installation: Installation,
    pub entry: Option<UninstallEntry>,
}

/// The install folder an entry says in `InstallLocation` (the installer writes it in quotes).
fn install_location_dir(e: &UninstallEntry) -> Option<WinDir> {
    e.install_location
        .as_deref()
        .and_then(path_text)
        .filter(|t| !t.trim().is_empty())
        .and_then(clean_dir)
}

/// The folder of an NSIS install for all users: `InstallLocation`, otherwise the folder of the
/// uninstaller. (The install of the user is only ever located by `InstallLocation`, as removing
/// it needs, so that finding and removing agree.)
fn machine_location(e: &UninstallEntry) -> Option<WinDir> {
    if e.install_location
        .as_deref()
        .and_then(path_text)
        .is_some_and(|t| !t.trim().is_empty())
    {
        return install_location_dir(e);
    }
    parse_uninstall_string(e.uninstall_string.as_deref()?).map(|(dir, _)| dir)
}

/// [`classify`] and the entry that decided it.
pub fn classify_with_entry(
    entries: &[UninstallEntry],
    t: &WindowsTarget,
    msix: Option<Version>,
) -> Option<Classified> {
    // A store package: the store looks after it, whatever else is on the disk.
    if t.msix_family.is_some() {
        if let Some(version) = msix {
            return Some(Classified {
                installation: Installation {
                    kind: InstallKind::Msix,
                    managed: Managed::ByStore,
                    version: Some(version),
                    // The package folder is the system's; the launcher starts the package by
                    // its family and does not look inside it.
                    location: PathBuf::new(),
                },
                entry: None,
            });
        }
    }
    // The name is compared as written; "Nimble Newt Beta" is another program. The order of the
    // registry is not stable, so equals are put in the order of their key names.
    let mut found: Vec<&UninstallEntry> = entries
        .iter()
        .filter(|e| e.display_name == t.display_name)
        .collect();
    found.sort_by(|a, b| a.key_name.cmp(&b.key_name));
    let version_of =
        |e: &UninstallEntry| e.display_version.as_deref().and_then(parse_display_version);

    // An MSI install wins over an NSIS one: the package looks after itself.
    if let Some(e) = found.iter().find(|e| e.windows_installer) {
        return Some(Classified {
            installation: Installation {
                kind: InstallKind::Msi,
                managed: Managed::ByApp,
                version: version_of(e),
                // Only what the package says: the folder of "MsiExec /X{...}" is not the app's.
                location: e
                    .install_location
                    .as_deref()
                    .and_then(path_text)
                    .and_then(clean_dir)
                    .map(|d| PathBuf::from(d.text))
                    .unwrap_or_default(),
            },
            entry: Some((*e).clone()),
        });
    }
    if let Some(e) = found.iter().find(|e| e.hive == Hive::LocalMachine) {
        return Some(Classified {
            installation: Installation {
                kind: InstallKind::NsisMachine,
                managed: Managed::ByApp,
                version: version_of(e),
                location: machine_location(e)
                    .map(|d| PathBuf::from(d.text))
                    .unwrap_or_default(),
            },
            entry: Some((*e).clone()),
        });
    }
    // The user's own install: only when it says where it is, since it is the one that is
    // changed and removed.
    for e in found.iter().filter(|e| e.hive == Hive::CurrentUser) {
        if let Some(dir) = install_location_dir(e) {
            return Some(Classified {
                installation: Installation {
                    kind: InstallKind::NsisUser,
                    managed: Managed::ByLauncher,
                    version: version_of(e),
                    location: PathBuf::from(dir.text),
                },
                entry: Some((*e).clone()),
            });
        }
    }
    None
}

/// The installed app, from the list of installed programs and the store.
pub fn classify(
    entries: &[UninstallEntry],
    t: &WindowsTarget,
    msix: Option<Version>,
) -> Option<Installation> {
    classify_with_entry(entries, t, msix).map(|c| c.installation)
}

/// The arguments of an NSIS installer for a silent install.
pub fn nsis_install_args() -> &'static [&'static str] {
    &["/S"]
}

/// The arguments of an NSIS uninstaller for a silent uninstall. [`uninstall_tail`] comes after
/// them.
pub fn nsis_uninstall_args() -> &'static [&'static str] {
    &["/S"]
}

/// The last argument of an uninstall, `_?=<install folder>`.
///
/// Without it an NSIS uninstaller copies itself to a temporary folder, starts the copy and ends at
/// once, so nothing can tell when the removal is done. With it the uninstaller works in place and
/// the call returns when it is finished (the uninstaller can not delete itself then, which
/// [`WindowsPlatform::uninstall_impl`] does). NSIS reads it as the rest of the command line, so it
/// is written without quotes: the folder is a plain path (see [`clean_dir`]) without quotes.
pub fn uninstall_tail(location: &Path) -> Option<String> {
    let dir = clean_dir(path_text(location)?)?;
    Some(format!("_?={}", dir.text))
}

/// The uninstaller of an NSIS entry. It must be named exactly `uninstall.exe`, written as a plain
/// path (in quotes or not, without arguments), and be directly in the install folder of the entry.
/// Anything else (`cmd.exe /c ...`, a file somewhere else, an MSI entry) is not the launcher's to
/// run.
pub fn uninstaller_path(entry: &UninstallEntry) -> Result<PathBuf, PlatformError> {
    if entry.windows_installer {
        return Err(PlatformError::NotManagedByLauncher);
    }
    let (dir, file) = entry
        .uninstall_string
        .as_deref()
        .and_then(parse_uninstall_string)
        .ok_or(PlatformError::NotManagedByLauncher)?;
    if !file.eq_ignore_ascii_case(UNINSTALLER_FILE) {
        return Err(PlatformError::NotManagedByLauncher);
    }
    let location = entry
        .install_location
        .as_deref()
        .and_then(path_text)
        .and_then(clean_dir)
        .ok_or(PlatformError::NotManagedByLauncher)?;
    if dir.key != location.key {
        return Err(PlatformError::NotManagedByLauncher);
    }
    Ok(PathBuf::from(location.text).join(file))
}

/// Whether a file or folder is a link of any kind: a symbolic link, a junction, or any other
/// reparse point.
fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn link_error(path: &Path) -> PlatformError {
    PlatformError::Io(format!(
        "{} is a link or a junction, which the launcher does not follow",
        path.display()
    ))
}

/// A real folder, not a link or a junction.
fn check_plain_dir(path: &Path) -> Result<(), PlatformError> {
    let meta = fs::symlink_metadata(path)?;
    if is_link_or_reparse(&meta) {
        return Err(link_error(path));
    }
    if !meta.is_dir() {
        return Err(PlatformError::Io(format!(
            "{} is not a folder",
            path.display()
        )));
    }
    Ok(())
}

/// A real file, not a link.
fn check_plain_file(path: &Path) -> Result<(), PlatformError> {
    let meta = fs::symlink_metadata(path)?;
    if is_link_or_reparse(&meta) {
        return Err(link_error(path));
    }
    if !meta.is_file() {
        return Err(PlatformError::Io(format!(
            "{} is not a file",
            path.display()
        )));
    }
    Ok(())
}

/// A plain file name, as the catalog gives it (the catalog checks this too).
fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\', ':'])
        && name != "."
        && name != ".."
        && !name.ends_with(['.', ' '])
}

/// The program of an installation: `<location>\<exe_name>`. It must be there, as a plain file in
/// a folder that is not a link, and the folder must be absolute.
pub fn exe_path(inst: &Installation, t: &WindowsTarget) -> Result<PathBuf, PlatformError> {
    if !is_plain_file_name(&t.exe_name) {
        return Err(PlatformError::Io(format!(
            "{:?} is not a file name",
            t.exe_name
        )));
    }
    if inst.location.as_os_str().is_empty() {
        return Err(PlatformError::Io(
            "the place of the app is not known".into(),
        ));
    }
    if !inst.location.is_absolute() {
        return Err(PlatformError::Io(
            "the place of the app is not absolute".into(),
        ));
    }
    check_plain_dir(&inst.location)?;
    let exe = inst.location.join(&t.exe_name);
    check_plain_file(&exe)?;
    Ok(exe)
}

/// Whether `path` is the installer that was verified, as a program to start: absolute, a file name
/// that is the one the signature gave (compared without regard to case, as Windows does), ending
/// in `.exe`, and starting with `<display name>_` as the installers of the apps are named
/// (`Nimble Newt_0.5.0_x64-setup.exe`), so that the installer of another app is not run for this
/// one. Windows would otherwise start `<path>.exe` for a path without that ending when such a
/// file exists, and a script (`.bat`, `.cmd`) through the command interpreter.
fn check_installer_path(
    path: &Path,
    signed_name: &str,
    display_name: &str,
) -> Result<(), PlatformError> {
    if !path.is_absolute() {
        return Err(PlatformError::Io(
            "the installer has no absolute path".into(),
        ));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| PlatformError::Io("the name of the installer is not a plain name".into()))?;
    if !name.eq_ignore_ascii_case(signed_name)
        || !name.to_ascii_lowercase().ends_with(".exe")
        || !signed_name.to_ascii_lowercase().ends_with(".exe")
    {
        return Err(PlatformError::IdentityMismatch {
            expected: signed_name.to_string(),
            found: name.to_string(),
        });
    }
    if !signed_name.starts_with(&format!("{display_name}_")) {
        return Err(PlatformError::IdentityMismatch {
            expected: format!("{display_name}_..."),
            found: signed_name.to_string(),
        });
    }
    Ok(())
}

/// Where the launcher puts what it downloads, below `%LOCALAPPDATA%`.
pub fn downloads_dir_in(local_app_data: &Path) -> PathBuf {
    local_app_data
        .join("net.opland.hedgerow.desktop")
        .join("downloads")
}

/// `%LOCALAPPDATA%\net.opland.hedgerow.desktop\downloads`.
pub fn downloads_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(downloads_dir_in(Path::new(&base)))
}

/// Writes the version of the launcher itself into its own entry of the list of installed
/// programs (`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\<key_name>`), so the list
/// of Windows shows the new version after a self-update. The entry has to be there: this does not
/// make one.
pub fn set_display_version(key_name: &str, version: &Version) -> Result<(), PlatformError> {
    if key_name.is_empty()
        || key_name.contains(['\\', '/'])
        || key_name.chars().any(char::is_control)
    {
        return Err(PlatformError::Io(format!(
            "{key_name:?} is not the name of a key"
        )));
    }
    #[cfg(windows)]
    {
        crate::windows_registry::set_display_version(key_name, version)
    }
    #[cfg(not(windows))]
    {
        let _ = version;
        Err(PlatformError::NotSupported)
    }
}

/// Whether the text of `InstallLocation` (as the installer writes it, in quotes) is the folder
/// `dir`: the same folder, compared the way Windows does (case, separators).
pub fn install_location_is(text: &str, dir: &Path) -> bool {
    match (clean_dir(text), clean_dir(&dir.to_string_lossy())) {
        (Some(a), Some(b)) => a.key == b.key,
        _ => false,
    }
}

/// [`set_display_version`], but only when the entry is the one of the install in `install_dir`
/// (its `InstallLocation` is that folder): a copy of the program that is started from somewhere
/// else must not change the version that another install shows. Gives `Ok(false)` when the entry
/// is another install's, and an error when it is not there.
pub fn set_display_version_at(
    key_name: &str,
    version: &Version,
    install_dir: &Path,
) -> Result<bool, PlatformError> {
    if key_name.is_empty()
        || key_name.contains(['\\', '/'])
        || key_name.chars().any(char::is_control)
    {
        return Err(PlatformError::Io(format!(
            "{key_name:?} is not the name of a key"
        )));
    }
    #[cfg(windows)]
    {
        crate::windows_registry::set_display_version_at(key_name, version, install_dir)
    }
    #[cfg(not(windows))]
    {
        let _ = (version, install_dir);
        Err(PlatformError::NotSupported)
    }
}

// ---- the platform ----------------------------------------------------------------------------

/// Starts a program and waits for it to end: the program, its arguments, and a last argument that
/// is passed as it is, without quotes. Gives the exit code.
pub type Runner<'a> = &'a dyn Fn(&Path, &[&str], Option<&str>) -> Result<i32, PlatformError>;

/// What `open` starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    /// A program, started in its own folder.
    Program(PathBuf),
    /// A store app, by its application user model id (`<family>!App`).
    StoreApp(String),
}

/// The apps installed in the registry of Windows (and the store).
pub struct WindowsPlatform {
    pub registry: Box<dyn RegistrySource>,
    pub msix: Box<dyn MsixSource>,
}

impl WindowsPlatform {
    /// The registry and the store of this computer.
    #[cfg(windows)]
    pub fn system_default() -> WindowsPlatform {
        WindowsPlatform {
            registry: Box::new(crate::windows_registry::RealRegistry),
            msix: Box::new(crate::windows_msix::RealMsix),
        }
    }

    fn target(app: &AppEntry) -> Result<&WindowsTarget, PlatformError> {
        app.platforms
            .windows_x86_64
            .as_ref()
            .ok_or(PlatformError::NotSupported)
    }

    /// What is installed now, read from the system, with the keys of the user that point at a
    /// folder that is gone (deleted by hand) set aside: a key like that is left over, not an
    /// install, and a new install makes it right again. When several keys of the user have the
    /// name of the app and their folders exist, the one whose folder holds the program is
    /// preferred.
    fn current_live(&self, t: &WindowsTarget) -> Option<Classified> {
        let mut entries = self.registry.uninstall_entries();
        let is_users = |e: &UninstallEntry| {
            e.display_name == t.display_name && e.hive == Hive::CurrentUser && !e.windows_installer
        };
        let folder_of = |e: &UninstallEntry| install_location_dir(e).map(|d| PathBuf::from(d.text));
        entries.retain(|e| {
            !is_users(e) || folder_of(e).is_some_and(|dir| fs::symlink_metadata(dir).is_ok())
        });
        let holds_program = |e: &UninstallEntry| {
            folder_of(e).is_some_and(|dir| fs::symlink_metadata(dir.join(&t.exe_name)).is_ok())
        };
        if entries.iter().filter(|e| is_users(e)).count() > 1
            && entries.iter().any(|e| is_users(e) && holds_program(e))
        {
            entries.retain(|e| !is_users(e) || holds_program(e));
        }
        let msix = t
            .msix_family
            .as_deref()
            .and_then(|family| self.msix.installed_version(family));
        classify_with_entry(&entries, t, msix)
    }

    /// Whether the registry still lists an install of the user in `location`.
    fn user_install_registered(&self, t: &WindowsTarget, location: &Path) -> bool {
        self.registry.uninstall_entries().iter().any(|e| {
            e.display_name == t.display_name
                && e.hive == Hive::CurrentUser
                && !e.windows_installer
                && install_location_dir(e).is_some_and(|d| same_dir(Path::new(&d.text), location))
        })
    }

    pub fn detect_impl(&self, app: &AppEntry) -> Result<Option<Installation>, PlatformError> {
        let t = Self::target(app)?;
        Ok(self.current_live(t).map(|found| found.installation))
    }

    pub fn is_running_impl(&self, inst: &Installation) -> bool {
        // A store package has no folder that is known (the system starts it).
        if inst.location.as_os_str().is_empty() {
            return false;
        }
        !processes_under(&inst.location).is_empty()
    }

    /// The install the launcher may change: the user's own NSIS install, as it is registered now,
    /// and the same one as the caller says (when it says anything).
    fn managed_now(
        &self,
        t: &WindowsTarget,
        said: Option<&Installation>,
    ) -> Result<Option<Classified>, PlatformError> {
        if let Some(inst) = said {
            if !matches!(inst.kind, InstallKind::NsisUser) {
                return Err(match inst.kind {
                    InstallKind::MacApp => PlatformError::NotSupported,
                    _ => PlatformError::NotManagedByLauncher,
                });
            }
            if inst.managed != Managed::ByLauncher {
                return Err(PlatformError::NotManagedByLauncher);
            }
        }
        let found = self.current_live(t);
        if let Some(f) = &found {
            // An MSI, an install for all users or a store package: not ours to change.
            if f.installation.kind != InstallKind::NsisUser
                || f.installation.managed != Managed::ByLauncher
            {
                return Err(PlatformError::NotManagedByLauncher);
            }
        }
        // The registry decides. A caller that holds another place than the registry now says is
        // out of date, or is not telling the truth.
        if let (Some(inst), Some(f)) = (said, &found) {
            if !same_dir(&inst.location, &f.installation.location) {
                return Err(PlatformError::NotManagedByLauncher);
            }
        }
        Ok(found)
    }

    /// Installs the verified installer for one user.
    ///
    /// `run` starts a program and waits for it (see [`Runner`]); the system's one is in the
    /// `Platform` impl, and the tests give their own. The installer is started from the path of
    /// the file that was verified while `artifact` is held, and `artifact` is not let go before
    /// the installer has ended.
    pub fn install_impl(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
        existing: Option<&Installation>,
        run: Runner<'_>,
    ) -> Result<Installation, PlatformError> {
        self.install_checked(app, artifact, existing, run, false)
    }

    fn install_checked(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
        existing: Option<&Installation>,
        run: Runner<'_>,
        new_only: bool,
    ) -> Result<Installation, PlatformError> {
        let t = Self::target(app)?;
        if artifact.kind() != ArtifactKind::NsisSetup {
            return Err(PlatformError::NotSupported);
        }
        // What is started is the file that was verified and nothing else: the path must end in
        // `.exe` (otherwise Windows could start `<path>.exe`, or a script, instead), carry the
        // name that the signature gave it, and be the installer of this app (`<product>_...`).
        check_installer_path(artifact.path(), artifact.file_name(), &t.display_name)?;
        let present = self.managed_now(t, existing)?;
        #[cfg(windows)]
        if present
            .as_ref()
            .is_some_and(|found| crate::winrepair::native::pending(&found.installation.location))
        {
            return Err(PlatformError::Io(
                "an interrupted repair must be settled first".into(),
            ));
        }
        if new_only && present.is_some() {
            return Err(PlatformError::NotManagedByLauncher);
        }
        if let Some(found) = &present {
            let location = &found.installation.location;
            check_plain_dir(location)?;
            if !processes_under(location).is_empty() {
                return Err(PlatformError::AppRunning);
            }
        }

        // The installer runs from the file that was verified, and the handle that verified it
        // stays open until it has ended: on Windows nobody can write to or delete the file
        // meanwhile.
        let code = run(artifact.path(), nsis_install_args(), None)?;
        if code != 0 {
            return Err(PlatformError::InstallerFailed(code));
        }
        let version = artifact.version().clone();
        drop(artifact);

        // What is there now must be the app, in the version that was signed.
        let now = self
            .current_live(t)
            .ok_or_else(|| PlatformError::IdentityMismatch {
                expected: version.to_string(),
                found: "no installed app".into(),
            })?;
        if now.installation.kind != InstallKind::NsisUser {
            return Err(PlatformError::NotManagedByLauncher);
        }
        match &now.installation.version {
            Some(found) if found.cmp_precedence(&version) == std::cmp::Ordering::Equal => {}
            other => {
                return Err(PlatformError::IdentityMismatch {
                    expected: version.to_string(),
                    found: other
                        .as_ref()
                        .map_or_else(|| "an unknown version".to_string(), |v| v.to_string()),
                })
            }
        }
        exe_path(&now.installation, t)?;
        Ok(now.installation)
    }

    /// Runs the uninstaller of the app, and removes the uninstaller itself and the install folder
    /// when nothing else is in it. Only the user's own NSIS install is removed; what the app keeps
    /// for the user is not touched.
    pub fn uninstall_impl(
        &self,
        app: &AppEntry,
        inst: &Installation,
        run: Runner<'_>,
    ) -> Result<(), PlatformError> {
        let t = Self::target(app)?;
        let found = self
            .managed_now(t, Some(inst))?
            .ok_or(PlatformError::NotManagedByLauncher)?;
        let location = &found.installation.location;
        let entry = found
            .entry
            .as_ref()
            .ok_or(PlatformError::NotManagedByLauncher)?;
        let uninstaller = uninstaller_path(entry)?;
        // Only the app that was asked for: the entry says it is, and its program is there.
        check_plain_dir(location)?;
        check_plain_file(&uninstaller)?;
        exe_path(&found.installation, t)?;
        if !processes_under(location).is_empty() {
            return Err(PlatformError::AppRunning);
        }
        let tail = uninstall_tail(location).ok_or_else(|| {
            PlatformError::Io(format!(
                "{} can not be handed to an uninstaller",
                location.display()
            ))
        })?;
        let code = run(&uninstaller, nsis_uninstall_args(), Some(&tail))?;
        if code != 0 {
            return Err(PlatformError::InstallerFailed(code));
        }
        // An uninstaller that ends well has taken the app out of the list. If it has not, nothing
        // is deleted: the entry still points at the uninstaller, and the app can be removed
        // again, by the launcher or by Windows.
        if self.user_install_registered(t, location) {
            return Err(PlatformError::Io(
                "the uninstaller ended but the app is still registered".into(),
            ));
        }
        // The uninstaller could not delete itself while it ran. Only that file, then the folder if
        // it is empty (no recursion: whatever else is in there is not ours). Both only when the
        // program is gone too; a program that is still there is left with its uninstaller.
        let program_gone = fs::symlink_metadata(location.join(&t.exe_name)).is_err();
        if program_gone {
            if check_plain_file(&uninstaller).is_ok() {
                let _ = fs::remove_file(&uninstaller);
            }
            if check_plain_dir(location).is_ok() {
                let _ = fs::remove_dir(location);
            }
        }
        Ok(())
    }

    /// Finds what to start for `inst` (checked against the system now) and starts it with `start`.
    pub fn open_impl(
        &self,
        app: &AppEntry,
        inst: &Installation,
        start: impl FnOnce(OpenTarget) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let t = Self::target(app)?;
        if inst.kind == InstallKind::MacApp {
            return Err(PlatformError::NotSupported);
        }
        let now = self
            .current_live(t)
            .ok_or_else(|| PlatformError::Io("the app is not installed".into()))?
            .installation;
        if now.kind != inst.kind || !same_dir(&now.location, &inst.location) {
            return Err(PlatformError::IdentityMismatch {
                expected: now.location.display().to_string(),
                found: inst.location.display().to_string(),
            });
        }
        if now.kind == InstallKind::Msix {
            let family = t
                .msix_family
                .as_deref()
                .ok_or(PlatformError::NotSupported)?;
            return start(OpenTarget::StoreApp(format!("{family}!App")));
        }
        start(OpenTarget::Program(exe_path(&now, t)?))
    }
}

/// Whether two places are the same folder (Windows does not tell `C:\A` from `c:\a`).
fn same_dir(a: &Path, b: &Path) -> bool {
    // A store package has no folder that is known: two of them are the same.
    if a.as_os_str().is_empty() && b.as_os_str().is_empty() {
        return true;
    }
    match (
        path_text(a).and_then(clean_dir),
        path_text(b).and_then(clean_dir),
    ) {
        (Some(a), Some(b)) => a.key == b.key,
        _ => false,
    }
}

/// How long an installer or uninstaller may run before the launcher gives up on it.
#[cfg(windows)]
const PROGRAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20 * 60);

/// Starts `program` (an absolute path ending in `.exe`, no shell) and waits for it. It is started
/// with `RunAsInvoker`, so a program whose manifest asks for administrator rights runs without
/// them instead of showing a prompt (it then fails, or the result check refuses what it made). A
/// program that starts itself again with "run as" would still show a prompt, and the setting is
/// passed on to the programs it starts.
#[cfg(windows)]
fn run_and_wait(program: &Path, args: &[&str], tail: Option<&str>) -> Result<i32, PlatformError> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    // A second line of defence: for a path with another ending, `Command` could start another
    // file (`<path>.exe`) or a script.
    let is_exe = program
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !program.is_absolute() || !is_exe {
        return Err(PlatformError::Io(
            "the program has no absolute path ending in .exe".into(),
        ));
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .env("__COMPAT_LAYER", "RunAsInvoker")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(tail) = tail {
        // NSIS reads `_?=` from the command line as it is, so no quotes around it.
        command.raw_arg(tail);
    }
    let mut child = command.spawn().map_err(map_spawn_error)?;
    let started = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(-1));
        }
        if started.elapsed() > PROGRAM_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PlatformError::Io(format!(
                "{} did not end in time",
                program.display()
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// `ERROR_ELEVATION_REQUIRED` is "this program wants administrator rights". With `RunAsInvoker`
/// set (the installers) it does not come; it can for a program started without it (`open`).
#[cfg(windows)]
fn map_spawn_error(e: std::io::Error) -> PlatformError {
    if e.raw_os_error() == Some(740) {
        PlatformError::PermissionDenied("the installer asks for administrator rights".into())
    } else {
        e.into()
    }
}

/// Starts a program or a store app and does not wait for it.
#[cfg(windows)]
fn start_target(target: OpenTarget) -> Result<(), PlatformError> {
    use std::process::{Command, Stdio};
    match target {
        OpenTarget::Program(exe) => {
            let folder = exe
                .parent()
                .ok_or_else(|| PlatformError::Io("the program has no folder".into()))?;
            Command::new(&exe)
                .current_dir(folder)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(map_spawn_error)?;
            Ok(())
        }
        OpenTarget::StoreApp(aumid) => {
            // The program of the system by its full path (not looked up on PATH), and the id
            // as one argument. Explorer reports 1 on success, so the code is not looked at.
            let root = std::env::var_os("SystemRoot")
                .filter(|v| !v.is_empty())
                .ok_or_else(|| PlatformError::Io("SystemRoot is not set".into()))?;
            let explorer = Path::new(&root).join("explorer.exe");
            Command::new(explorer)
                .arg(format!("shell:AppsFolder\\{aumid}"))
                .spawn()?;
            Ok(())
        }
    }
}

#[cfg(windows)]
impl WindowsPlatform {
    fn check_repair_target(
        &self,
        target: &WindowsTarget,
        existing: &Installation,
    ) -> Result<(), PlatformError> {
        let entries = self.registry.uninstall_entries();
        if entries
            .iter()
            .filter(|entry| entry.display_name == target.display_name)
            .count()
            != 1
        {
            return Err(PlatformError::NotManagedByLauncher);
        }
        let found = self
            .managed_now(target, Some(existing))?
            .ok_or(PlatformError::NotSupported)?;
        if &found.installation != existing {
            return Err(PlatformError::NotManagedByLauncher);
        }
        if !processes_under(&existing.location).is_empty() {
            return Err(PlatformError::AppRunning);
        }
        Ok(())
    }
}

#[cfg(windows)]
impl crate::types::Platform for WindowsPlatform {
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
        self.install_impl(app, artifact, existing, &run_and_wait)
    }

    fn uninstall(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError> {
        if crate::winrepair::native::pending(&inst.location) {
            return Err(PlatformError::Io(
                "an interrupted repair must be settled first".into(),
            ));
        }
        self.uninstall_impl(app, inst, &run_and_wait)
    }

    fn install_new(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
    ) -> Result<Installation, PlatformError> {
        self.install_checked(app, artifact, None, &run_and_wait, true)
    }

    fn prepare_repair(&self, app: &AppEntry, existing: &Installation) -> Result<(), PlatformError> {
        let target = Self::target(app)?;
        self.check_repair_target(target, existing)?;
        crate::winrepair::native::prepare(app, existing)
    }

    fn repair_notice(
        &self,
        app: &AppEntry,
        installed: Option<&Installation>,
    ) -> Result<Option<crate::RepairNotice>, PlatformError> {
        match installed {
            Some(existing) => crate::winrepair::native::notice(app, existing),
            None => Ok(None),
        }
    }

    fn repair_windows(
        &self,
        app: &AppEntry,
        artifact: VerifiedArtifact,
        signature: &str,
        existing: &Installation,
    ) -> Result<Installation, PlatformError> {
        let target = Self::target(app)?;
        crate::winrepair::native::repair(app, artifact, signature, existing, || {
            self.check_repair_target(target, existing)
        })
    }

    fn recover_windows_repair(
        &self,
        app: &AppEntry,
        existing: &Installation,
    ) -> Result<(), PlatformError> {
        let target = Self::target(app)?;
        crate::winrepair::native::recover_installation(app, existing, || {
            self.check_repair_target(target, existing)
        })
    }

    fn reveal(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError> {
        let detected = self
            .detect_impl(app)?
            .filter(|current| current == inst)
            .ok_or(PlatformError::NotSupported)?;
        if detected.kind == InstallKind::Msix {
            return Err(PlatformError::NotSupported);
        }
        exe_path(&detected, Self::target(app)?)?;
        let root = std::env::var_os("SystemRoot")
            .filter(|root| Path::new(root).is_absolute())
            .ok_or_else(|| PlatformError::Io("SystemRoot is not available".into()))?;
        std::process::Command::new(Path::new(&root).join("explorer.exe"))
            .arg(&detected.location)
            .spawn()?;
        Ok(())
    }

    fn open(&self, app: &AppEntry, inst: &Installation) -> Result<(), PlatformError> {
        if inst.kind == InstallKind::NsisUser && crate::winrepair::native::pending(&inst.location) {
            return Err(PlatformError::Io(
                "an interrupted repair must be settled first".into(),
            ));
        }
        self.open_impl(app, inst, start_target)
    }
}

//! The list of installed programs, read from the registry of Windows.

use std::path::{Path, PathBuf};

use semver::Version;
use windows_registry::{Key, Type, CURRENT_USER, LOCAL_MACHINE};

use crate::types::PlatformError;
use crate::windows::{Hive, RegistrySource, UninstallEntry};

/// Where programs are listed.
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// `KEY_WOW64_64KEY` and `KEY_WOW64_32KEY`: a 32-bit program on a 64-bit Windows is listed in
/// the 32-bit view of the registry, and the launcher reads both.
const VIEWS: [u32; 2] = [0x0100, 0x0200];

/// The registry of this computer: `HKCU` and `HKLM`, in both views. Read only.
pub struct RealRegistry;

impl RegistrySource for RealRegistry {
    fn uninstall_entries(&self) -> Vec<UninstallEntry> {
        let mut entries = Vec::new();
        for (hive, root) in [
            (Hive::CurrentUser, CURRENT_USER),
            (Hive::LocalMachine, LOCAL_MACHINE),
        ] {
            for view in VIEWS {
                let Ok(base) = root.options().read().access(view).open(UNINSTALL) else {
                    continue;
                };
                let Ok(names) = base.keys() else {
                    continue;
                };
                for name in names {
                    let Ok(key) = base.options().read().access(view).open(&name) else {
                        continue;
                    };
                    // The same key shows in both views when the system does not split it (the
                    // one of the user is not split), so each entry is listed once.
                    if let Some(entry) = read_entry(hive, name, &key) {
                        if !entries.contains(&entry) {
                            entries.push(entry);
                        }
                    }
                }
            }
        }
        entries
    }
}

/// A value that is plain text (`REG_SZ`). A `REG_EXPAND_SZ` value holds names such as
/// `%LOCALAPPDATA%` that something else has to expand; the launcher does not, so it does not use
/// such a value for a place (the entry is then not an install it can look after).
fn plain_string(key: &Key, name: &str) -> Option<String> {
    match key.get_type(name) {
        Ok(Type::String) => key.get_string(name).ok(),
        _ => None,
    }
}

/// One key as an entry; a key without a name is not a program.
fn read_entry(hive: Hive, key_name: String, key: &Key) -> Option<UninstallEntry> {
    let display_name = key.get_string("DisplayName").ok()?;
    Some(UninstallEntry {
        hive,
        key_name,
        display_name,
        display_version: key.get_string("DisplayVersion").ok(),
        install_location: plain_string(key, "InstallLocation")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from),
        uninstall_string: plain_string(key, "UninstallString"),
        windows_installer: key.get_u32("WindowsInstaller").is_ok_and(|v| v == 1),
    })
}

/// Sets `DisplayVersion` in `HKCU\...\Uninstall\<key_name>`. The key has to be there.
pub fn set_display_version(key_name: &str, version: &Version) -> Result<(), PlatformError> {
    let path = format!(r"{UNINSTALL}\{key_name}");
    let key = CURRENT_USER
        .options()
        .read()
        .write()
        .open(path)
        .map_err(|e| PlatformError::Io(format!("the entry {key_name} can not be opened: {e}")))?;
    key.set_string("DisplayVersion", version.to_string())
        .map_err(|e| PlatformError::Io(format!("DisplayVersion can not be written: {e}")))
}

/// Sets `DisplayVersion` in `HKCU\...\Uninstall\<key_name>` when its `InstallLocation` is
/// `install_dir`; `Ok(false)` when it is another folder. The key has to be there.
pub fn set_display_version_at(
    key_name: &str,
    version: &Version,
    install_dir: &Path,
) -> Result<bool, PlatformError> {
    let path = format!(r"{UNINSTALL}\{key_name}");
    let key = CURRENT_USER
        .options()
        .read()
        .write()
        .open(path)
        .map_err(|e| PlatformError::Io(format!("the entry {key_name} can not be opened: {e}")))?;
    let here = plain_string(&key, "InstallLocation")
        .is_some_and(|text| crate::windows::install_location_is(&text, install_dir));
    if !here {
        return Ok(false);
    }
    key.set_string("DisplayVersion", version.to_string())
        .map_err(|e| PlatformError::Io(format!("DisplayVersion can not be written: {e}")))?;
    Ok(true)
}

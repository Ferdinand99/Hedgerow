//! Validate the executable location without requiring the installation folder to be writable.

use std::io;
use std::path::{Component, Path, PathBuf};

use plist::Value;

use super::EnableRestriction;

/// The packaged executable has a fixed bundle shape, even when the installation path has spaces.
pub(super) fn is_bundle_executable(path: &Path) -> bool {
    path.is_absolute() && path.ends_with("Hedgerow.app/Contents/MacOS/hedgerow")
}

pub(super) fn temporary_path(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::Normal(part) if part == "AppTranslocation"))
        || [
            "/tmp",
            "/private/tmp",
            "/var/tmp",
            "/private/var/tmp",
            "/var/folders",
            "/private/var/folders",
        ]
        .iter()
        .any(|root| path.starts_with(root))
}

pub(super) fn disk_image_mounts(report: &[u8]) -> io::Result<Vec<PathBuf>> {
    let report = Value::from_reader(io::Cursor::new(report)).map_err(io::Error::other)?;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "unrecognized disk image inventory",
        )
    };
    let images = report
        .as_dictionary()
        .and_then(|dict| dict.get("images"))
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    let mut mounts = Vec::new();
    for image in images {
        let dict = image.as_dictionary().ok_or_else(invalid)?;
        let Some(entities) = dict.get("system-entities") else {
            continue;
        };
        for entity in entities.as_array().ok_or_else(invalid)? {
            let entry = entity.as_dictionary().ok_or_else(invalid)?;
            if let Some(mount) = entry.get("mount-point") {
                let mount = PathBuf::from(mount.as_string().ok_or_else(invalid)?);
                if !mount.is_absolute() {
                    return Err(invalid());
                }
                mounts.push(mount);
            }
        }
    }
    Ok(mounts)
}

pub(super) fn restriction(
    executable: &Path,
    mounted_images: &[PathBuf],
) -> Option<EnableRestriction> {
    if !is_bundle_executable(executable)
        || temporary_path(executable)
        || mounted_images
            .iter()
            .any(|mount| executable.starts_with(mount))
    {
        Some(EnableRestriction::InstallMacApp)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_and_disk_image_apps_cannot_register_for_login() {
        let inventory = br#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict><key>images</key><array><dict>
          <key>system-entities</key><array>
            <dict><key>dev-entry</key><string>/dev/disk9</string></dict>
            <dict><key>mount-point</key><string>/Volumes/Hedgerow Installer</string></dict>
            <dict><key>mount-point</key><string>/Custom/Mounted Installer</string></dict>
          </array>
        </dict></array></dict></plist>"#;
        let mounts = disk_image_mounts(inventory).unwrap();
        for path in [
            "/Volumes/Hedgerow Installer/Hedgerow.app/Contents/MacOS/hedgerow",
            "/Custom/Mounted Installer/Hedgerow.app/Contents/MacOS/hedgerow",
            "/private/var/folders/xx/T/AppTranslocation/123/d/Hedgerow.app/Contents/MacOS/hedgerow",
            "/private/tmp/Hedgerow.app/Contents/MacOS/hedgerow",
            "/Users/test/hedgerow",
        ] {
            assert_eq!(
                restriction(Path::new(path), &mounts),
                Some(EnableRestriction::InstallMacApp),
                "{path}"
            );
        }
        // Eligibility depends on the installed path and image inventory, never on write access.
        for path in [
            "/Applications/Hedgerow.app/Contents/MacOS/hedgerow",
            "/Applications/Studio Tools/Hedgerow.app/Contents/MacOS/hedgerow",
            "/Volumes/Hedgerow Installer Backup/Applications/Hedgerow.app/Contents/MacOS/hedgerow",
        ] {
            assert_eq!(restriction(Path::new(path), &mounts), None, "{path}");
        }
        assert!(disk_image_mounts(b"not a property list").is_err());
    }
}

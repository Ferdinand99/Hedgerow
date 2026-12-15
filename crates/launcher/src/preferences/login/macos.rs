use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use hedgerow_backend::{read_limited, write_atomic};
use plist::{Dictionary, Value};

use super::{macos_location, EnableRestriction, Registration, Snapshot, Status};
use crate::preferences::LOGIN_ARG;

const LABEL: &str = "net.opland.hedgerow.desktop.login";
const MAX_BYTES: u64 = 16 * 1024;

pub(crate) struct Native {
    executable: Option<PathBuf>,
    restriction: Option<EnableRestriction>,
}

impl Native {
    pub(super) fn new() -> Self {
        let executable = std::env::current_exe().and_then(fs::canonicalize).ok();
        let restriction = match executable.as_deref() {
            None => Some(EnableRestriction::CheckMacInstallation),
            Some(exe)
                if !macos_location::is_bundle_executable(exe)
                    || macos_location::temporary_path(exe) =>
            {
                Some(EnableRestriction::InstallMacApp)
            }
            Some(exe) => match mounted_disk_images() {
                Ok(mounts) => macos_location::restriction(exe, &mounts),
                Err(error) => {
                    eprintln!("hedgerow: could not verify the login application location: {error}");
                    Some(EnableRestriction::CheckMacInstallation)
                }
            },
        };
        Self {
            executable,
            restriction,
        }
    }
}

fn mounted_disk_images() -> io::Result<Vec<PathBuf>> {
    // Inspect attached images, rather than treating every read-only volume as temporary.
    let inventory = Command::new("/usr/bin/hdiutil")
        .args(["info", "-plist"])
        .output()?;
    if !inventory.status.success() {
        return Err(io::Error::other("could not read the disk image inventory"));
    }
    Ok(macos_location::disk_image_mounts(&inventory.stdout)?
        .into_iter()
        .map(|mount| fs::canonicalize(&mount).unwrap_or(mount))
        .collect())
}

fn path() -> io::Result<PathBuf> {
    let directory = PathBuf::from(
        std::env::var_os("HOME").ok_or_else(|| io::Error::other("missing home folder"))?,
    )
    .join("Library/LaunchAgents");
    match fs::symlink_metadata(&directory) {
        Ok(meta) if !meta.is_dir() => {
            return Err(io::Error::other(
                "login agent directory is not a plain directory",
            ))
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(directory.join(format!("{LABEL}.plist")))
}

fn arguments(bytes: &[u8]) -> Option<(PathBuf, bool)> {
    let value = Value::from_reader(std::io::Cursor::new(bytes)).ok()?;
    let dict = value.as_dictionary()?;
    if dict.keys().any(|key| {
        !matches!(
            key.as_str(),
            "Label" | "ProgramArguments" | "RunAtLoad" | "LimitLoadToSessionType" | "Disabled"
        )
    }) || dict.get("Label")?.as_string()? != LABEL
        || !dict.get("RunAtLoad")?.as_boolean()?
        || dict.get("LimitLoadToSessionType")?.as_string()? != "Aqua"
    {
        return None;
    }
    let [exe, argument] = dict.get("ProgramArguments")?.as_array()?.as_slice() else {
        return None;
    };
    let exe = Path::new(exe.as_string()?);
    if argument.as_string()? != LOGIN_ARG || !macos_location::is_bundle_executable(exe) {
        return None;
    }
    let disabled = match dict.get("Disabled") {
        Some(value) => value.as_boolean()?,
        None => false,
    };
    Some((exe.to_path_buf(), disabled))
}

fn disabled_override() -> io::Result<Option<bool>> {
    let uid = Command::new("/usr/bin/id").arg("-u").output()?;
    if !uid.status.success() {
        return Err(io::Error::other("could not identify the current user"));
    }
    let uid = std::str::from_utf8(&uid.stdout)
        .map_err(io::Error::other)?
        .trim();
    let uid = uid.parse::<u32>().map_err(io::Error::other)?;
    let overrides = Command::new("/bin/launchctl")
        .args(["print-disabled", &format!("gui/{uid}")])
        .output()?;
    if !overrides.status.success() {
        return Err(io::Error::other("could not read launchd startup policy"));
    }
    for line in std::str::from_utf8(&overrides.stdout)
        .map_err(io::Error::other)?
        .lines()
    {
        if let Some((key, value)) = line.split_once("=>") {
            if key.trim().trim_matches('"') == LABEL {
                return match value.trim().trim_end_matches(',') {
                    "disabled" | "true" => Ok(Some(true)),
                    "enabled" | "false" => Ok(Some(false)),
                    _ => Err(io::Error::other("unrecognized launchd startup policy")),
                };
            }
        }
    }
    Ok(None)
}

impl Registration for Native {
    type Entry = Vec<u8>;

    fn read(&self) -> io::Result<Snapshot<Self::Entry>> {
        let path = path()?;
        let entry = match read_limited(&path, MAX_BYTES) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let disabled = disabled_override()?;
        let status = match entry.as_deref() {
            Some(bytes) => match arguments(bytes) {
                None => Status::Conflict,
                Some((_, from_file)) if disabled.unwrap_or(from_file) => Status::Disabled,
                Some((exe, _))
                    if self.restriction.is_none()
                        && Some(exe.as_path()) == self.executable.as_deref() =>
                {
                    Status::On
                }
                Some(_) => Status::Moved,
            },
            None if disabled == Some(true) => Status::Disabled,
            None => Status::Off,
        };
        Ok(Snapshot {
            entry,
            status,
            restriction: self.restriction,
        })
    }

    fn expected(&self) -> io::Result<Vec<u8>> {
        if self.restriction.is_some() {
            return Err(io::Error::other(
                "login registration requires a verified installed application",
            ));
        }
        let exe = self
            .executable
            .as_deref()
            .and_then(Path::to_str)
            .ok_or_else(|| io::Error::other("launcher path is not UTF-8"))?;
        let mut dict = Dictionary::new();
        dict.insert("Label".into(), Value::String(LABEL.into()));
        dict.insert(
            "ProgramArguments".into(),
            Value::Array(vec![
                Value::String(exe.into()),
                Value::String(LOGIN_ARG.into()),
            ]),
        );
        dict.insert("RunAtLoad".into(), Value::Boolean(true));
        dict.insert(
            "LimitLoadToSessionType".into(),
            Value::String("Aqua".into()),
        );
        let mut bytes = Vec::new();
        Value::Dictionary(dict)
            .to_writer_xml(&mut bytes)
            .map_err(io::Error::other)?;
        Ok(bytes)
    }

    fn write(&mut self, entry: Option<&Vec<u8>>) -> io::Result<()> {
        let path = path()?;
        if let Some(entry) = entry {
            let directory = path.parent().expect("login agent directory");
            fs::create_dir_all(directory)?;
            if !fs::symlink_metadata(directory)?.is_dir() {
                return Err(io::Error::other(
                    "login agent directory is not a plain directory",
                ));
            }
            write_atomic(&path, entry)
        } else {
            fs::remove_file(path)
        }
    }
}

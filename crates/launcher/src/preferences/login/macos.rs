use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use hedgerow_backend::{read_limited, write_atomic};
use plist::{Dictionary, Value};

use super::{Registration, Snapshot, Status};
use crate::preferences::LOGIN_ARG;

const LABEL: &str = "net.opland.hedgerow.desktop.login";
const MAX_BYTES: u64 = 16 * 1024;

pub(crate) struct Native;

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
    if argument.as_string()? != LOGIN_ARG
        || !exe.is_absolute()
        || !exe.ends_with("Hedgerow.app/Contents/MacOS/hedgerow")
    {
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
                Some((exe, _)) if exe == std::env::current_exe()? => Status::On,
                Some(_) => Status::Moved,
            },
            None if disabled == Some(true) => Status::Disabled,
            None => Status::Off,
        };
        Ok(Snapshot { entry, status })
    }

    fn expected(&self) -> io::Result<Vec<u8>> {
        let exe = std::env::current_exe()?;
        let exe = exe
            .to_str()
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
        if arguments(&bytes).is_none() {
            return Err(io::Error::other(
                "login registration requires an installed application bundle",
            ));
        }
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

use std::{io, path::Path};

use windows::core::{Error, HRESULT, HSTRING};
use windows_registry::{Type, Value, CURRENT_USER};

use super::{
    windows_approval, windows_run_command, EnableRestriction, Registration, Snapshot, Status,
};
use crate::preferences::LOGIN_ARG;

const NAME: &str = "Hedgerow";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVAL: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub(crate) struct Native;

fn registry_error(error: Error) -> io::Error {
    if error.code() == HRESULT::from_win32(2) || error.code() == HRESULT::from_win32(3) {
        io::Error::new(io::ErrorKind::NotFound, error)
    } else {
        io::Error::other(error)
    }
}

fn read_value(path: &str) -> io::Result<Option<Value>> {
    let key = CURRENT_USER.open(path).map_err(registry_error);
    let result = key.and_then(|key| key.get_value(NAME).map_err(registry_error));
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl Registration for Native {
    type Entry = Value;

    fn read(&self) -> io::Result<Snapshot<Value>> {
        let entry = read_value(RUN)?;
        if entry.as_ref().is_some_and(|value| !is_ours(value)) {
            return Ok(Snapshot {
                entry,
                status: Status::Conflict,
                restriction: None,
            });
        }
        let expected = self.command_for_current_exe()?;
        let restriction = expected
            .is_none()
            .then_some(EnableRestriction::WindowsCommandTooLong);
        let approval = read_value(APPROVAL)?;
        let disabled = match approval.as_ref() {
            Some(value) if value.ty() == Type::Bytes => windows_approval(value.as_ref()),
            Some(_) => None,
            None => Some(false),
        };
        let status = match disabled {
            Some(true) => Status::Disabled,
            Some(false) => match entry.as_ref() {
                Some(entry) if Some(command(entry)) == expected.as_deref() => Status::On,
                Some(_) => Status::Moved,
                None => Status::Off,
            },
            None => Status::Unavailable,
        };
        Ok(Snapshot {
            entry,
            status,
            restriction,
        })
    }

    fn expected(&self) -> io::Result<Value> {
        let command = self.command_for_current_exe()?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "login command exceeds the Windows Run limit",
            )
        })?;
        Ok(Value::from(&HSTRING::from_wide(&command)))
    }

    fn write(&mut self, entry: Option<&Value>) -> io::Result<()> {
        if let Some(entry) = entry {
            CURRENT_USER
                .create(RUN)
                .and_then(|key| key.set_value(NAME, entry))
                .map_err(registry_error)?;
        } else {
            let result = CURRENT_USER
                .options()
                .write()
                .open(RUN)
                .and_then(|key| key.remove_value(NAME))
                .map_err(registry_error);
            if let Err(error) = result {
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

impl Native {
    pub(super) fn new() -> Self {
        Self
    }

    fn command_for_current_exe(&self) -> io::Result<Option<Vec<u16>>> {
        use std::os::windows::ffi::OsStrExt;

        Ok(windows_run_command(
            std::env::current_exe()?.as_os_str().encode_wide(),
        ))
    }
}

fn command(entry: &Value) -> &[u16] {
    entry
        .as_wide()
        .strip_suffix(&[0])
        .unwrap_or_else(|| entry.as_wide())
}

fn is_ours(value: &Value) -> bool {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    if value.ty() != Type::String || !value.len().is_multiple_of(2) {
        return false;
    }
    let suffix = format!("\" {LOGIN_ARG}").encode_utf16().collect::<Vec<_>>();
    let Some(path) = command(value)
        .strip_prefix(&[b'"' as u16])
        .and_then(|value| value.strip_suffix(suffix.as_slice()))
    else {
        return false;
    };
    if path.contains(&0) || path.contains(&(b'"' as u16)) {
        return false;
    }
    let path = OsString::from_wide(path);
    let path = Path::new(&path);
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("hedgerow.exe"))
}

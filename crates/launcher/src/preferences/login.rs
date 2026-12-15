//! Login registration is independent of the preference file and can change outside Hedgerow.

use std::io;

// The fixtures rely on Unix absolute path semantics.
#[cfg(any(target_os = "macos", all(test, unix)))]
mod macos_location;

#[cfg(all(windows, not(test)))]
#[path = "login/windows.rs"]
mod native;
#[cfg(all(target_os = "macos", not(test)))]
#[path = "login/macos.rs"]
mod native;

#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    On,
    Moved,
    Disabled,
    Conflict,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnableRestriction {
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    InstallMacApp,
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    CheckMacInstallation,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    WindowsCommandTooLong,
}

impl EnableRestriction {
    pub fn label(self) -> &'static str {
        match self {
            Self::InstallMacApp => "preferences.login_install_mac",
            Self::CheckMacInstallation => "preferences.login_check_mac",
            Self::WindowsCommandTooLong => "preferences.login_long_command",
        }
    }
}

#[derive(Clone, Copy)]
pub struct State {
    pub status: Status,
    pub restriction: Option<EnableRestriction>,
}

pub(super) struct Snapshot<T> {
    pub entry: Option<T>,
    pub status: Status,
    pub restriction: Option<EnableRestriction>,
}

pub(super) trait Registration {
    type Entry: Clone + PartialEq;

    fn read(&self) -> io::Result<Snapshot<Self::Entry>>;
    fn expected(&self) -> io::Result<Self::Entry>;
    fn write(&mut self, entry: Option<&Self::Entry>) -> io::Result<()>;
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
mod native {
    use super::*;

    pub(super) struct Native;

    impl Native {
        pub(super) fn new() -> Self {
            Self
        }
    }

    impl Registration for Native {
        type Entry = ();

        fn read(&self) -> io::Result<Snapshot<()>> {
            Ok(Snapshot {
                entry: None,
                status: Status::Unavailable,
                restriction: None,
            })
        }

        fn expected(&self) -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "login is unavailable",
            ))
        }

        fn write(&mut self, _: Option<&()>) -> io::Result<()> {
            self.expected()
        }
    }
}

#[cfg(any(windows, test))]
fn windows_approval(raw: &[u8]) -> Option<bool> {
    let (flags, _) = <&[u8; 12]>::try_from(raw).ok()?.split_at(4);
    match flags {
        [2 | 6, 0, 0, 0] => Some(false),
        [3 | 7, 0, 0, 0] => Some(true),
        _ => None,
    }
}

#[cfg(any(windows, test))]
fn windows_run_command(executable: impl IntoIterator<Item = u16>) -> Option<Vec<u16>> {
    use crate::preferences::LOGIN_ARG;

    // The Run limit is 260 UTF-16 units in the command, before the registry NUL.
    const MAX_RUN_UNITS: usize = 260;
    let mut command = vec![u16::from(b'"')];
    command.extend(executable);
    command.extend(format!("\" {LOGIN_ARG}").encode_utf16());
    (command.len() <= MAX_RUN_UNITS).then_some(command)
}

pub(super) fn current() -> State {
    native::Native::new().read().map_or(
        State {
            status: Status::Unavailable,
            restriction: None,
        },
        |entry| State {
            status: entry.status,
            restriction: entry.restriction,
        },
    )
}

#[derive(Debug)]
pub enum ChangeError {
    Write(io::Error),
    Registration(io::Error),
    Restricted(EnableRestriction),
    Restore {
        change: Box<ChangeError>,
        restore: io::Error,
    },
}

impl ChangeError {
    pub(super) fn preference_write_failed(&self) -> bool {
        match self {
            Self::Write(_) => true,
            Self::Restore { change, .. } => change.preference_write_failed(),
            _ => false,
        }
    }
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Write(err) | Self::Registration(err) => err.fmt(f),
            Self::Restricted(restriction) => {
                write!(f, "login startup unavailable: {restriction:?}")
            }
            Self::Restore { change, restore } => {
                write!(
                    f,
                    "{change}; previous login registration could not be restored: {restore}"
                )
            }
        }
    }
}

pub(super) fn save(
    enabled: bool,
    persist: impl FnOnce() -> io::Result<()>,
) -> Result<(), ChangeError> {
    save_with(&mut native::Native::new(), enabled, persist)
}

fn save_with<R: Registration>(
    registration: &mut R,
    enabled: bool,
    persist: impl FnOnce() -> io::Result<()>,
) -> Result<(), ChangeError> {
    let previous = registration.read().map_err(ChangeError::Registration)?;
    if enabled {
        if let Some(restriction) = previous.restriction {
            return Err(ChangeError::Restricted(restriction));
        }
    }
    let next = match (enabled, previous.status) {
        (true, Status::Off | Status::Moved) => Some(Some(
            registration.expected().map_err(ChangeError::Registration)?,
        )),
        (false, Status::On | Status::Moved) if previous.entry.is_some() => Some(None),
        (false, Status::Unavailable)
        | (true, Status::Disabled | Status::Conflict | Status::Unavailable) => {
            return Err(ChangeError::Registration(io::Error::other(
                "login registration needs attention",
            )));
        }
        _ => None,
    };
    let Some(next) = next else {
        return persist().map_err(ChangeError::Write);
    };
    let latest = registration.read().map_err(ChangeError::Registration)?;
    if latest.entry != previous.entry
        || latest.status != previous.status
        || latest.restriction != previous.restriction
    {
        return Err(ChangeError::Registration(io::Error::other(
            "login registration changed",
        )));
    }

    registration
        .write(next.as_ref())
        .map_err(ChangeError::Registration)?;
    let result = (|| {
        let applied = registration.read()?;
        if applied.entry != next
            || (enabled && (applied.status != Status::On || applied.restriction.is_some()))
        {
            return Err(io::Error::other("login registration could not be verified"));
        }
        Ok(())
    })()
    .map_err(ChangeError::Registration)
    .and_then(|()| persist().map_err(ChangeError::Write));
    if let Err(change) = result {
        let restore = (|| {
            // Avoid overwriting a concurrent change even during rollback.
            if registration.read()?.entry != next {
                return Err(io::Error::other(
                    "login registration changed before restoration",
                ));
            }
            registration.write(previous.entry.as_ref())?;
            if registration.read()?.entry != previous.entry {
                return Err(io::Error::other("login restoration could not be verified"));
            }
            Ok(())
        })();
        return match restore {
            Ok(()) => Err(change),
            Err(restore) => Err(ChangeError::Restore {
                change: Box::new(change),
                restore,
            }),
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        entry: Option<String>,
        disabled: bool,
        writes: Vec<Option<String>>,
        reject_second_write: bool,
        verify_read_failed: std::cell::Cell<bool>,
        fail_verification: bool,
        restriction: Option<EnableRestriction>,
    }

    impl Registration for Fake {
        type Entry = String;

        fn read(&self) -> io::Result<Snapshot<String>> {
            if self.fail_verification
                && self.writes.len() == 1
                && !self.verify_read_failed.replace(true)
            {
                return Err(io::Error::other("test registration read-back failure"));
            }
            let status = match self.entry.as_deref() {
                Some("foreign data") => Status::Conflict,
                _ if self.disabled => Status::Disabled,
                Some("exact current entry") => Status::On,
                Some(_) => Status::Moved,
                None => Status::Off,
            };
            Ok(Snapshot {
                entry: self.entry.clone(),
                status,
                restriction: self.restriction,
            })
        }

        fn expected(&self) -> io::Result<String> {
            Ok("exact current entry".into())
        }

        fn write(&mut self, entry: Option<&String>) -> io::Result<()> {
            self.writes.push(entry.cloned());
            if self.reject_second_write && self.writes.len() == 2 {
                return Err(io::Error::other("test restoration failure"));
            }
            self.entry = entry.cloned();
            Ok(())
        }
    }

    #[test]
    fn login_repairs_drift_and_restores_exact_snapshots_on_failed_persistence() {
        let fail = || Err(io::Error::other("test write failure"));
        for initial in [None, Some("old path with original bytes")] {
            for enabled in [true, false] {
                let mut fake = Fake {
                    entry: initial.map(str::to_owned),
                    ..Fake::default()
                };
                assert!(matches!(
                    save_with(&mut fake, enabled, fail),
                    Err(ChangeError::Write(_))
                ));
                assert_eq!(fake.entry.as_deref(), initial);
                assert_eq!(
                    fake.writes.len(),
                    if initial.is_none() && !enabled { 0 } else { 2 }
                );
            }
        }
        let mut fake = Fake {
            entry: Some("old path with original bytes".into()),
            ..Fake::default()
        };
        save_with(&mut fake, true, || Ok(())).unwrap();
        assert_eq!(fake.read().unwrap().status, Status::On);
        save_with(&mut fake, false, || Ok(())).unwrap();
        assert_eq!(fake.read().unwrap().status, Status::Off);
    }

    #[test]
    fn mac_installation_restrictions_preserve_existing_registration_and_preferences() {
        let initial = "old path with original bytes";
        for restriction in [
            EnableRestriction::InstallMacApp,
            EnableRestriction::CheckMacInstallation,
        ] {
            let mut fake = Fake {
                entry: Some(initial.into()),
                restriction: Some(restriction),
                ..Fake::default()
            };
            assert!(matches!(
                save_with(&mut fake, true, || panic!("must not save")),
                Err(ChangeError::Restricted(cause)) if cause == restriction
            ));
            assert!(fake.writes.is_empty());
            assert_eq!(fake.entry.as_deref(), Some(initial));
        }
    }

    #[test]
    fn the_windows_limit_includes_quotes_and_login_argument_in_utf16_units() {
        let path = |length: usize| {
            let prefix = r"C:\Program Files\Hedgerow\";
            let suffix = r"\hedgerow.exe";
            format!(
                "{prefix}{}{suffix}",
                "a".repeat(length - prefix.len() - suffix.len())
            )
        };
        let eligible = path(244);
        let command = windows_run_command(eligible.encode_utf16()).unwrap();
        assert_eq!(command.len(), 260);
        assert_eq!(
            String::from_utf16(&command).unwrap(),
            format!("\"{eligible}\" --login-start")
        );
        let invalid = path(245);
        assert!(windows_run_command(invalid.encode_utf16()).is_none());

        let accented = eligible.replacen('a', "å", 1);
        assert_eq!(
            windows_run_command(accented.encode_utf16()).unwrap().len(),
            260
        );
        let surrogate_pair = eligible.replacen('a', "🪴", 1);
        assert_eq!(surrogate_pair.chars().count(), eligible.chars().count());
        assert!(windows_run_command(surrogate_pair.encode_utf16()).is_none());

        let mut fake = Fake {
            entry: Some("old path with original bytes".into()),
            restriction: Some(EnableRestriction::WindowsCommandTooLong),
            ..Fake::default()
        };
        assert!(matches!(
            save_with(&mut fake, true, || panic!(
                "preferences must stay unchanged"
            )),
            Err(ChangeError::Restricted(
                EnableRestriction::WindowsCommandTooLong
            ))
        ));
        assert!(fake.writes.is_empty());
        assert_eq!(fake.entry.as_deref(), Some("old path with original bytes"));
    }

    #[test]
    fn verification_and_preference_write_failures_keep_their_type_after_rollback() {
        for fail_verification in [true, false] {
            let mut fake = Fake {
                entry: Some("old path with original bytes".into()),
                fail_verification,
                ..Fake::default()
            };
            let mut persisted = 0;
            let error = save_with(&mut fake, true, || {
                persisted += 1;
                Err(io::Error::other("test preference write failure"))
            })
            .unwrap_err();
            if fail_verification {
                assert!(matches!(error, ChangeError::Registration(_)));
                assert_eq!(persisted, 0);
            } else {
                assert!(matches!(error, ChangeError::Write(_)));
                assert_eq!(persisted, 1);
            }
            assert_eq!(fake.entry.as_deref(), Some("old path with original bytes"));
            assert_eq!(fake.writes.len(), 2);
        }
    }

    #[test]
    fn unfamiliar_windows_startup_policy_does_not_count_as_enabled() {
        let mut policy = [0; 12];
        policy[0] = 2;
        assert_eq!(windows_approval(&policy), Some(false));
        assert_eq!(windows_approval(&policy[..1]), None);
        policy[0] = 3;
        assert_eq!(windows_approval(&policy), Some(true));
        policy[1] = 1;
        assert_eq!(windows_approval(&policy), None);
    }

    #[test]
    fn login_preserves_foreign_and_os_disabled_items_and_reports_failed_rollback() {
        for (entry, disabled) in [("foreign data", false), ("exact current entry", true)] {
            let mut fake = Fake {
                entry: Some(entry.into()),
                disabled,
                ..Fake::default()
            };
            assert!(matches!(
                save_with(&mut fake, true, || panic!("must not save")),
                Err(ChangeError::Registration(_))
            ));
            assert!(fake.writes.is_empty());
            assert_eq!(fake.entry.as_deref(), Some(entry));
        }
        let mut disabled = Fake {
            entry: Some("exact current entry".into()),
            disabled: true,
            ..Fake::default()
        };
        save_with(&mut disabled, false, || Ok(())).unwrap();
        assert_eq!(disabled.read().unwrap().status, Status::Disabled);
        assert!(disabled.writes.is_empty());

        let mut fake = Fake {
            reject_second_write: true,
            ..Fake::default()
        };
        assert!(matches!(
            save_with(&mut fake, true, || Err(io::Error::other(
                "test persistence failure"
            ))),
            Err(ChangeError::Restore { .. })
        ));
        assert_eq!(fake.read().unwrap().status, Status::On);
    }
}

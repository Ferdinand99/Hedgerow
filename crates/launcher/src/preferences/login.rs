//! Login registration is independent of the preference file and can change outside Hedgerow.

use std::io;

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

pub(super) struct Snapshot<T> {
    pub entry: Option<T>,
    pub status: Status,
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

    impl Registration for Native {
        type Entry = ();

        fn read(&self) -> io::Result<Snapshot<()>> {
            Ok(Snapshot {
                entry: None,
                status: Status::Unavailable,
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

pub(super) fn current() -> Status {
    native::Native
        .read()
        .map_or(Status::Unavailable, |entry| entry.status)
}

#[derive(Debug)]
pub enum ChangeError {
    Write(io::Error),
    Registration(io::Error),
    Restore {
        change: io::Error,
        restore: io::Error,
    },
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Write(err) | Self::Registration(err) => err.fmt(f),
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
    save_with(&mut native::Native, enabled, persist)
}

fn save_with<R: Registration>(
    registration: &mut R,
    enabled: bool,
    persist: impl FnOnce() -> io::Result<()>,
) -> Result<(), ChangeError> {
    let previous = registration.read().map_err(ChangeError::Registration)?;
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
    if latest.entry != previous.entry || latest.status != previous.status {
        return Err(ChangeError::Registration(io::Error::other(
            "login registration changed",
        )));
    }

    registration
        .write(next.as_ref())
        .map_err(ChangeError::Registration)?;
    let result = (|| {
        let applied = registration.read()?;
        if applied.entry != next || (enabled && applied.status != Status::On) {
            return Err(io::Error::other("login registration could not be verified"));
        }
        persist()
    })();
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
            Ok(()) => Err(ChangeError::Write(change)),
            Err(restore) => Err(ChangeError::Restore { change, restore }),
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
    }

    impl Registration for Fake {
        type Entry = String;

        fn read(&self) -> io::Result<Snapshot<String>> {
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

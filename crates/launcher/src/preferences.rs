//! Local launcher preferences. Demo and smoke never load this store.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use gpui::{App, Global, WindowAppearance};
use hedgerow_backend::{read_limited, write_atomic, CatalogInterval};
use hedgerow_ui_model::Locale;
use serde::{Deserialize, Serialize};

use crate::local_storage::{self, Problem, Store as LocalStore};
use crate::theme::{Mode, Theme};

mod login;
pub use login::{ChangeError, State as LoginState, Status as LoginStatus};

const FILE: &str = LocalStore::Preferences.file_name();
const MAX_BYTES: u64 = 16 * 1024;
pub const LOGIN_ARG: &str = "--login-start";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    English,
    Norwegian,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    schema: u8,
    pub login: bool,
    pub start_minimized: bool,
    pub notifications: bool,
    pub quick_shortcut: bool,
    pub appearance: Appearance,
    pub language: Language,
    pub interval: CatalogInterval,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema: 1,
            login: false,
            start_minimized: false,
            notifications: false,
            quick_shortcut: false,
            appearance: Appearance::System,
            language: Language::System,
            interval: CatalogInterval::default(),
        }
    }
}

impl Preferences {
    pub fn locale(self, system: Locale) -> Locale {
        match self.language {
            Language::System => system,
            Language::English => Locale::En,
            Language::Norwegian => Locale::Nb,
        }
    }
}

struct Store {
    path: PathBuf,
    current: Preferences,
    system_locale: Locale,
    login_state: LoginState,
    login_restore_failed: bool,
}

impl Global for Store {}

fn load(path: &Path) -> io::Result<Preferences> {
    let bytes = match read_limited(path, MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(error) => return Err(error),
    };
    let preferences: Preferences = serde_json::from_slice(&bytes)?;
    if preferences.schema != 1 {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "unknown preference format",
        ));
    }
    Ok(preferences)
}

pub fn setup(directory: &Path, system_locale: Locale, cx: &mut App) -> Preferences {
    let path = directory.join(FILE);
    match load(&path) {
        Ok(current) => {
            local_storage::report(LocalStore::Preferences, None, cx);
            cx.set_global(Store {
                path,
                current,
                system_locale,
                login_state: login::current(),
                login_restore_failed: false,
            });
            current
        }
        Err(error) => {
            eprintln!("hedgerow: preferences could not be read: {error}");
            local_storage::report(LocalStore::Preferences, Some(Problem::Read), cx);
            Preferences::default()
        }
    }
}

pub fn current(cx: &App) -> Option<Preferences> {
    cx.try_global::<Store>().map(|store| store.current)
}

pub fn theme(appearance: WindowAppearance, cx: &App) -> Theme {
    match current(cx).unwrap_or_default().appearance {
        Appearance::System => Theme::resolve(appearance),
        Appearance::Light => Theme::new(Mode::Light),
        Appearance::Dark => Theme::new(Mode::Dark),
    }
}

pub fn permits_login(directory: &Path) -> bool {
    load(&directory.join(FILE)).is_ok_and(|preferences| preferences.login)
}

pub fn login_status(cx: &App) -> Option<(LoginState, bool)> {
    cx.try_global::<Store>()
        .map(|store| (store.login_state, store.login_restore_failed))
}

pub fn refresh_login_status(cx: &mut App) {
    if cx.try_global::<Store>().is_some() {
        cx.global_mut::<Store>().login_state = login::current();
    }
}

pub fn change(
    cx: &mut App,
    update: impl FnOnce(&mut Preferences),
    explicit_login: bool,
) -> Result<(Preferences, Locale), ChangeError> {
    let store = cx
        .try_global::<Store>()
        .ok_or_else(|| ChangeError::Write(io::Error::other("preferences unavailable")))?;
    let mut next = store.current;
    update(&mut next);
    let bytes = serde_json::to_vec_pretty(&next).map_err(|err| ChangeError::Write(err.into()))?;
    let persist = || {
        if next == store.current {
            Ok(())
        } else {
            write_atomic(&store.path, &bytes)
        }
    };
    let result = if explicit_login {
        login::save(next.login, persist)
    } else {
        persist().map_err(ChangeError::Write)
    };
    if explicit_login {
        refresh_login_status(cx);
        cx.global_mut::<Store>().login_restore_failed =
            matches!(&result, Err(ChangeError::Restore { .. }));
    }
    match &result {
        Ok(()) => {
            local_storage::report(LocalStore::Preferences, None, cx);
        }
        Err(error) if error.preference_write_failed() => {
            local_storage::report(LocalStore::Preferences, Some(Problem::Write), cx);
        }
        Err(_) => {}
    }
    result?;
    let store = cx.global_mut::<Store>();
    store.current = next;
    Ok((next, next.locale(store.system_locale)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_and_existing_profiles_default_to_no_login_registration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let defaults = load(&path).unwrap();
        assert!(!defaults.login);
        assert!(!defaults.start_minimized);
        assert_eq!(defaults.interval, CatalogInterval::SixHours);
        std::fs::write(&path, br#"{"schema":1,"appearance":"dark"}"#).unwrap();
        let previous = load(&path).unwrap();
        assert_eq!(previous.appearance, Appearance::Dark);
        assert!(!previous.login);
    }

    #[test]
    fn only_an_explicit_saved_preference_allows_login_launch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(!permits_login(dir.path()));
        std::fs::write(&path, br#"{"schema":1,"login":true}"#).unwrap();
        assert!(permits_login(dir.path()));
        std::fs::write(&path, br#"{"schema":99,"login":true}"#).unwrap();
        assert!(!permits_login(dir.path()));
    }
}

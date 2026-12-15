//! Local launcher preferences. Demo and smoke never load this store.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use gpui::{App, Global, WindowAppearance};
use hedgerow_backend::{read_limited, write_atomic, CatalogInterval};
use hedgerow_ui_model::Locale;
use serde::{Deserialize, Serialize};

use crate::theme::{Mode, Theme};

const FILE: &str = "launcher-preferences.json";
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
            cx.set_global(Store {
                path,
                current,
                system_locale,
            });
            current
        }
        Err(error) => {
            eprintln!("hedgerow: preferences could not be read: {error}");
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

pub fn change(
    cx: &mut App,
    update: impl FnOnce(&mut Preferences),
) -> io::Result<(Preferences, Locale)> {
    let store = cx
        .try_global::<Store>()
        .ok_or_else(|| io::Error::other("preferences unavailable"))?;
    let mut next = store.current;
    update(&mut next);
    save_change(&store.path, store.current, next, register_login)?;
    let store = cx.global_mut::<Store>();
    store.current = next;
    Ok((next, next.locale(store.system_locale)))
}

fn save_change(
    path: &Path,
    previous: Preferences,
    next: Preferences,
    mut register: impl FnMut(bool) -> io::Result<()>,
) -> io::Result<()> {
    if previous == next {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&next)?;
    let login_changed = previous.login != next.login;
    if login_changed {
        register(next.login)?;
    }
    if let Err(error) = write_atomic(path, &bytes) {
        if login_changed {
            if let Err(rollback) = register(previous.login) {
                return Err(io::Error::other(format!("preferences could not be written: {error}; login setting could not be restored: {rollback}")));
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(windows)]
fn register_login(enabled: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // This handle came from the successful open or create below.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    let run = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let mut key = HKEY::default();
    // The handle is used only after successful creation or opening, in this user's hive.
    let opened = unsafe {
        if enabled {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                run,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        } else {
            RegOpenKeyExW(HKEY_CURRENT_USER, run, None, KEY_SET_VALUE, &mut key)
        }
    };
    if !enabled && opened == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if opened != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(opened.0 as i32));
    }
    let key = Key(key);
    let result = if enabled {
        let exe = std::env::current_exe()?;
        let mut value = std::ffi::OsString::from("\"");
        value.push(exe.as_os_str());
        value.push(format!("\" {LOGIN_ARG}"));
        let bytes: Vec<u8> = value
            .encode_wide()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        // REG_SZ is a null-terminated UTF-16 string.
        unsafe { RegSetValueExW(key.0, w!("Hedgerow"), None, REG_SZ, Some(&bytes)) }
    } else {
        unsafe { RegDeleteValueW(key.0, w!("Hedgerow")) }
    };
    if result == ERROR_SUCCESS || (!enabled && result == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result.0 as i32))
    }
}

#[cfg(target_os = "macos")]
fn register_login(enabled: bool) -> io::Result<()> {
    const LABEL: &str = "net.opland.hedgerow.desktop.login";
    let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("missing home folder"))?;
    let directory = PathBuf::from(home).join("Library").join("LaunchAgents");
    let path = directory.join(format!("{LABEL}.plist"));
    match read_limited(&path, MAX_BYTES) {
        Ok(bytes) => {
            if !bytes
                .windows(LABEL.len())
                .any(|part| part == LABEL.as_bytes())
            {
                return Err(io::Error::other("unexpected login agent"));
            }
            if !enabled {
                return std::fs::remove_file(path);
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound && !enabled => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .ok_or_else(|| io::Error::other("the launcher path is not UTF-8"))?;
    let exe = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{exe}</string><string>{LOGIN_ARG}</string></array>
<key>RunAtLoad</key><true/>
<key>LimitLoadToSessionType</key><string>Aqua</string>
</dict></plist>
"#
    );
    std::fs::create_dir_all(directory)?;
    write_atomic(&path, plist.as_bytes())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn register_login(_: bool) -> io::Result<()> {
    Err(io::Error::new(
        ErrorKind::Unsupported,
        "this platform has no login registration",
    ))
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
    fn login_change_is_explicit_and_rolls_back_on_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let previous = Preferences::default();
        let next = Preferences {
            login: true,
            ..previous
        };
        let mut calls = Vec::new();
        save_change(&path, previous, next, |on| {
            calls.push(on);
            Ok(())
        })
        .unwrap();
        assert_eq!(load(&path).unwrap(), next);
        assert_eq!(calls, [true]);
        save_change(&path, next, next, |_| panic!("unchanged")).unwrap();

        let unwritable = dir.path().join("missing").join(FILE);
        calls.clear();
        assert!(save_change(&unwritable, previous, next, |on| {
            calls.push(on);
            Ok(())
        })
        .is_err());
        assert_eq!(calls, [true, false]);
        assert!(save_change(&path, next, previous, |_| Err(io::Error::other("denied"))).is_err());
        assert_eq!(load(&path).unwrap(), next);
    }
}

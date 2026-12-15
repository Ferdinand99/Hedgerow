//! Optional local notifications for confirmed catalog offers.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use gpui::{App, Global, WindowHandle};
use hedgerow_backend::{read_limited, write_atomic, UpdateCheckStatus};
use hedgerow_core::AppStatus;
use hedgerow_ui_model::{t, tf, Locale};
use jiff::Timestamp;

use crate::ui::root::RootView;

#[cfg(windows)]
#[path = "notifications/windows.rs"]
mod native;
#[cfg(not(windows))]
mod native {
    use super::*;
    pub(super) struct Driver;
    impl Driver {
        pub(super) fn new(_: Arc<AtomicBool>, _: bool) -> io::Result<Self> {
            Err(io::Error::new(
                ErrorKind::Unsupported,
                "desktop notifications are unavailable",
            ))
        }
        pub(super) fn show(&mut self, _: &str, _: &str) -> io::Result<bool> {
            Ok(false)
        }
    }
}

struct Notifications {
    path: PathBuf,
    announced: BTreeSet<String>,
    activation: Arc<AtomicBool>,
    enabled: bool,
    native: Option<native::Driver>,
    checked_at: Option<Timestamp>,
}

impl Global for Notifications {}

const MAX_BYTES: u64 = 1024 * 1024;

fn read_log(path: &Path) -> io::Result<BTreeSet<String>> {
    match read_limited(path, MAX_BYTES) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(error),
    }
}

pub fn setup(directory: &Path, enabled: bool, cx: &mut App) {
    let path = directory.join("notified-releases.json");
    match read_log(&path) {
        Ok(announced) => cx.set_global(Notifications {
            path,
            announced,
            enabled: false,
            native: None,
            checked_at: None,
            activation: Arc::new(AtomicBool::new(false)),
        }),
        Err(error) => eprintln!("hedgerow: could not read notification history: {error}"),
    }
    set_enabled(enabled, false, cx);
}

pub fn supported() -> bool {
    cfg!(windows)
}

pub fn set_enabled(enabled: bool, explicit: bool, cx: &mut App) {
    if !supported() || cx.try_global::<Notifications>().is_none() {
        return;
    }
    let center = cx.global_mut::<Notifications>();
    if center.enabled == enabled {
        return;
    }
    center.enabled = enabled;
    center.activation.store(false, Ordering::Relaxed);
    center.checked_at = None;
    center.native = if enabled {
        match native::Driver::new(center.activation.clone(), explicit) {
            Ok(driver) => Some(driver),
            Err(error) => {
                eprintln!("hedgerow: notifications unavailable: {error}");
                None
            }
        }
    } else {
        None
    };
}

fn confirmed_offers(root: &RootView, cx: &App) -> (Option<Timestamp>, Vec<(String, String)>) {
    let model = root.model.read(cx);
    let Some(state) = &model.state else {
        return (None, Vec::new());
    };
    if state.update_check.status != UpdateCheckStatus::Complete {
        return (None, Vec::new());
    }
    let updates = model.app_updates();
    let offers = updates
        .apps
        .iter()
        .filter_map(|card| {
            let AppStatus::UpdateAvailable { latest, .. } = &card.view.status else {
                return None;
            };
            // A manifest can run ahead of the catalog. Only a version named by the signed
            // catalog is eligible for an unsolicited notification.
            if latest != &card.entry.latest_version {
                return None;
            }
            Some((
                format!("{}@{latest}", card.entry.id),
                tf(
                    root.locale,
                    "notifications.offer",
                    &[("app", &card.entry.name), ("version", &latest.to_string())],
                ),
            ))
        })
        .collect();
    (state.update_check.last_success, offers)
}

fn unseen(log: &BTreeSet<String>, key: &str) -> bool {
    !log.contains(key)
}

fn record(path: &Path, log: &mut BTreeSet<String>, key: String) -> io::Result<()> {
    let mut next = log.clone();
    next.insert(key);
    let bytes = serde_json::to_vec(&next)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("notification history is full"));
    }
    write_atomic(path, &bytes)?;
    *log = next;
    Ok(())
}

/// Runs as part of the existing desktop loop, only with a live production window.
pub fn poll(window: WindowHandle<RootView>, cx: &mut App) {
    let Some(center) = cx.try_global::<Notifications>() else {
        return;
    };
    if center.native.is_none() {
        return;
    }
    let activate = center.activation.swap(false, Ordering::Relaxed);
    let Ok(root) = window.read(cx) else { return };
    let title = t(root.locale, "notifications.title");
    let (checked_at, offers) = confirmed_offers(root, cx);
    let fresh = checked_at.is_some() && checked_at != center.checked_at;
    if fresh {
        let center = cx.global_mut::<Notifications>();
        center.checked_at = checked_at;
        let Some(driver) = &mut center.native else {
            return;
        };
        for (key, body) in offers {
            if !unseen(&center.announced, &key) {
                continue;
            }
            // Reserve the durable key before the OS handoff so a relaunch or write failure
            // cannot show multiple notifications for the same offer.
            if let Err(error) = record(&center.path, &mut center.announced, key.clone()) {
                eprintln!("hedgerow: could not record notification: {error}");
                break;
            }
            match driver.show(title, &body) {
                Ok(true) => {}
                result => {
                    if let Err(error) = result {
                        eprintln!("hedgerow: could not show notification: {error}");
                    }
                    center.announced.remove(&key);
                    if let Ok(bytes) = serde_json::to_vec(&center.announced) {
                        let _ = write_atomic(&center.path, &bytes);
                    }
                }
            }
        }
    }
    if activate {
        crate::background::open_updates(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_history_deduplicates_the_same_app_and_release_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notified-releases.json");
        let mut log = read_log(&path).unwrap();
        assert!(unseen(&log, "newt@1.2.3"));
        record(&path, &mut log, "newt@1.2.3".into()).unwrap();
        let log = read_log(&path).unwrap();
        assert!(!unseen(&log, "newt@1.2.3"));
        assert!(unseen(&log, "newt@1.2.4"));
        assert!(unseen(&log, "wren@1.2.3"));
    }
}

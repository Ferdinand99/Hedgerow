//! Optional local notifications for confirmed catalog offers.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use gpui::{App, Global, SystemNotification, WindowHandle};
use hedgerow_backend::{read_limited, write_atomic, UpdateCheckStatus};
use hedgerow_core::AppStatus;
use hedgerow_ui_model::{t, tf};
use jiff::Timestamp;

use crate::ui::root::RootView;

struct Notifications {
    path: PathBuf,
    announced: BTreeSet<String>,
    enabled: bool,
    shown: BTreeSet<String>,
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
            shown: BTreeSet::new(),
            checked_at: None,
        }),
        Err(error) => eprintln!("hedgerow: could not read notification history: {error}"),
    }
    set_enabled(enabled, cx);
}

pub fn supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

pub fn set_enabled(enabled: bool, cx: &mut App) {
    if !supported() || cx.try_global::<Notifications>().is_none() {
        return;
    }
    let center = cx.global_mut::<Notifications>();
    if center.enabled == enabled {
        return;
    }
    center.enabled = enabled;
    center.checked_at = None;
    if enabled {
        cx.on_system_notification_response(|response, cx| {
            if cx.try_global::<Notifications>().is_some_and(|center| {
                center.enabled && center.announced.contains(response.tag.as_str())
            }) {
                crate::background::open_updates(cx);
            }
        });
    } else {
        let shown = std::mem::take(&mut center.shown);
        for tag in shown {
            cx.dismiss_system_notification(&tag).detach();
        }
    }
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
    if !center.enabled {
        return;
    }
    let Ok(root) = window.read(cx) else { return };
    let seen = root
        .model
        .read(cx)
        .state
        .as_ref()
        .and_then(|state| state.update_check.last_success);
    if seen.is_none() || seen == center.checked_at {
        return;
    }
    let title = t(root.locale, "notifications.title");
    let (checked_at, offers) = confirmed_offers(root, cx);
    if checked_at.is_none() {
        return;
    }
    let center = cx.global_mut::<Notifications>();
    center.checked_at = checked_at;
    let mut notifications = Vec::new();
    for (key, body) in offers {
        if !unseen(&center.announced, &key) {
            continue;
        }
        // Persist before notifying: a process relaunch must not repeat a delivered offer.
        if let Err(error) = record(&center.path, &mut center.announced, key.clone()) {
            eprintln!("hedgerow: could not record notification: {error}");
            break;
        }
        center.shown.insert(key.clone());
        notifications.push(SystemNotification {
            tag: key.into(),
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
        });
    }
    for notification in notifications {
        cx.show_system_notification(notification);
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

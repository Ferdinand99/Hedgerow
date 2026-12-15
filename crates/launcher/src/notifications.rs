//! Optional local notifications for confirmed catalog offers.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use async_channel::{Receiver, Sender};
use gpui::{App, Global, WindowHandle};
use hedgerow_backend::{read_limited, write_atomic};
use hedgerow_core::AppStatus;
use hedgerow_ui_model::{t, tf, UpdatesStatus};
use jiff::Timestamp;

use crate::local_storage::{self, Problem, Store};
use crate::ui::root::RootView;

#[cfg(target_os = "macos")]
#[path = "notifications/macos.rs"]
mod native;
#[cfg(windows)]
#[path = "notifications/windows.rs"]
mod native;

#[derive(Clone, PartialEq, Eq)]
struct Ticket {
    key: String,
    number: u64,
}

struct Post {
    ticket: Ticket,
    title: String,
    body: String,
    cancelled: Arc<AtomicBool>,
}

enum Request {
    Post(Post),
    Dismiss(String),
}

enum Response {
    Accepted(Ticket),
    Failed(Ticket),
    #[cfg(windows)]
    Activated(String),
}

struct Adapter {
    requests: Sender<Request>,
    responses: Receiver<Response>,
}

impl Adapter {
    fn channel() -> (Self, Receiver<Request>, Sender<Response>) {
        let (requests, receive) = async_channel::unbounded();
        let (send, responses) = async_channel::unbounded();
        (
            Self {
                requests,
                responses,
            },
            receive,
            send,
        )
    }

    fn dismiss(&self, key: String) {
        let _ = self.requests.try_send(Request::Dismiss(key));
    }
}

struct Attempt {
    number: u64,
    cancelled: Arc<AtomicBool>,
    accepted: bool,
}

struct Notifications {
    path: PathBuf,
    announced: BTreeSet<String>,
    enabled: bool,
    attempts: BTreeMap<String, Attempt>,
    next: u64,
    checked_at: Option<Timestamp>,
    adapter: Adapter,
}

impl Global for Notifications {}

const MAX_BYTES: u64 = 1024 * 1024;
// Earlier development builds recorded an attempt before the OS had returned a result.
const LOG: &str = Store::Notifications.file_name();

fn read_log(path: &Path) -> io::Result<BTreeSet<String>> {
    match read_limited(path, MAX_BYTES) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(error),
    }
}

pub fn setup(_directory: &Path, _enabled: bool, _cx: &mut App) {
    #[cfg(any(windows, target_os = "macos"))]
    setup_adapter(_directory, _enabled, native::start(_cx), _cx);
}

fn setup_adapter(directory: &Path, enabled: bool, adapter: Adapter, cx: &mut App) {
    let path = directory.join(LOG);
    match read_log(&path) {
        Ok(announced) => {
            local_storage::report(Store::Notifications, None, cx);
            cx.set_global(Notifications {
                path,
                announced,
                enabled: false,
                attempts: BTreeMap::new(),
                next: 0,
                checked_at: None,
                adapter,
            });
        }
        Err(error) => {
            local_storage::report(Store::Notifications, Some(Problem::Read), cx);
            eprintln!("hedgerow: could not read notification history: {error}");
        }
    }
    set_enabled(enabled, cx);
}

pub fn supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

pub fn set_enabled(enabled: bool, cx: &mut App) {
    if cx.try_global::<Notifications>().is_none() {
        return;
    }
    let center = cx.global_mut::<Notifications>();
    if center.enabled == enabled {
        return;
    }
    center.enabled = enabled;
    if enabled {
        #[cfg(any(target_os = "macos", test))]
        cx.on_system_notification_response(|response, cx| activate(response.tag.as_str(), cx));
    } else {
        for (key, attempt) in &center.attempts {
            attempt.cancelled.store(true, Ordering::Release);
            center.adapter.dismiss(key.clone());
        }
    }
}

#[cfg(any(windows, target_os = "macos", test))]
fn activate(key: &str, cx: &mut App) {
    if cx.try_global::<Notifications>().is_some_and(|center| {
        center.enabled
            && (center.announced.contains(key)
                || center
                    .attempts
                    .get(key)
                    .is_some_and(|attempt| !attempt.cancelled.load(Ordering::Acquire)))
    }) {
        crate::background::open_updates(cx);
    }
}

fn confirmed_offers(root: &RootView, cx: &App) -> Option<(Timestamp, Vec<(String, String)>)> {
    let updates = root.model.read(cx).app_updates();
    if updates.status != UpdatesStatus::Available {
        return None;
    }
    let checked_at = updates.last_success?;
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
    Some((checked_at, offers))
}

fn save_log(path: &Path, log: &BTreeSet<String>) -> io::Result<()> {
    let bytes = serde_json::to_vec(log)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("notification history is full"));
    }
    write_atomic(path, &bytes)
}

impl Notifications {
    fn post(&mut self, key: String, title: &str, body: String) {
        if self.announced.contains(&key) || self.attempts.contains_key(&key) {
            return;
        }
        let number = self.next;
        self.next += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        if self
            .adapter
            .requests
            .try_send(Request::Post(Post {
                ticket: Ticket {
                    key: key.clone(),
                    number,
                },
                title: title.into(),
                body,
                cancelled: Arc::clone(&cancelled),
            }))
            .is_ok()
        {
            self.attempts.insert(
                key,
                Attempt {
                    number,
                    cancelled,
                    accepted: false,
                },
            );
        }
    }

    fn complete(&mut self, ticket: Ticket, accepted: bool) -> Option<io::Result<()>> {
        let attempt = self.attempts.get_mut(&ticket.key)?;
        if attempt.number != ticket.number {
            return None;
        }
        let changed = if !accepted {
            let was_accepted = attempt.accepted;
            self.attempts.remove(&ticket.key);
            if was_accepted {
                self.adapter.dismiss(ticket.key.clone());
            }
            was_accepted && self.announced.remove(&ticket.key)
        } else if attempt.cancelled.load(Ordering::Acquire) {
            self.adapter.dismiss(ticket.key.clone());
            self.attempts.remove(&ticket.key);
            false
        } else {
            attempt.accepted = true;
            self.announced.insert(ticket.key)
        };
        changed.then(|| save_log(&self.path, &self.announced))
    }
}

/// Runs as part of the existing desktop loop, only with a live production window.
pub fn poll(window: WindowHandle<RootView>, cx: &mut App) {
    let Some(center) = cx.try_global::<Notifications>() else {
        return;
    };
    let responses = center.adapter.responses.clone();
    while let Ok(response) = responses.try_recv() {
        let result = match response {
            Response::Accepted(ticket) => cx.global_mut::<Notifications>().complete(ticket, true),
            Response::Failed(ticket) => cx.global_mut::<Notifications>().complete(ticket, false),
            #[cfg(windows)]
            Response::Activated(key) => {
                activate(&key, cx);
                None
            }
        };
        if let Some(result) = result {
            if local_storage::report(
                Store::Notifications,
                result.as_ref().err().map(|_| Problem::Write),
                cx,
            ) {
                let _ = window.update(cx, |_, _, cx| cx.notify());
            }
            if let Err(error) = result {
                eprintln!("hedgerow: could not record notification result: {error}");
            }
        }
    }

    let center = cx.global::<Notifications>();
    if !center.enabled {
        return;
    }
    let Ok(root) = window.read(cx) else { return };
    let state = root.model.read(cx).state.as_ref();
    let seen = state.and_then(|state| state.update_check.last_success);
    if seen.is_none() || seen == center.checked_at {
        return;
    }
    // Check the backend result as well as the time-sensitive view. Active rows and
    // retained offers after an incomplete check do not qualify.
    if !state.is_some_and(|state| {
        state.update_check.status == hedgerow_backend::UpdateCheckStatus::Complete
    }) {
        return;
    }
    let title = t(root.locale, "notifications.title");
    let Some((checked_at, offers)) = confirmed_offers(root, cx) else {
        return;
    };
    let center = cx.global_mut::<Notifications>();
    center.checked_at = Some(checked_at);
    for (key, body) in offers {
        center.post(key, title, body);
    }
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Fake {
        requests: Receiver<Request>,
        responses: Sender<Response>,
        post: Option<Post>,
    }

    impl Fake {
        pub(crate) fn setup(profile: &Path, enabled: bool, cx: &mut App) -> Self {
            let (adapter, requests, responses) = Adapter::channel();
            setup_adapter(profile, enabled, adapter, cx);
            Self {
                requests,
                responses,
                post: None,
            }
        }

        pub(crate) fn take_post(&mut self, expected: &str) {
            let Request::Post(post) = self.requests.try_recv().unwrap() else {
                panic!("expected a notification request");
            };
            assert_eq!(post.ticket.key, expected);
            assert!(!post.title.is_empty() && post.body.contains("0.4.0"));
            assert!(!post.cancelled.load(Ordering::Acquire));
            self.post = Some(post);
        }

        pub(crate) fn result(&self, accepted: bool) {
            let ticket = self.post.as_ref().unwrap().ticket.clone();
            let result = if accepted {
                Response::Accepted(ticket)
            } else {
                Response::Failed(ticket)
            };
            assert!(self.responses.try_send(result).is_ok());
        }

        pub(crate) fn assert_no_post(&self) {
            while let Ok(request) = self.requests.try_recv() {
                match request {
                    Request::Post(post) => {
                        panic!("unexpected notification for {}", post.ticket.key)
                    }
                    Request::Dismiss(key) => assert!(!key.is_empty()),
                }
            }
        }

        pub(crate) fn saved(profile: &Path) -> BTreeSet<String> {
            read_log(&profile.join(LOG)).unwrap()
        }
    }
}

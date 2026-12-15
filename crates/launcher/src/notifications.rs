//! Optional local notifications for confirmed catalog offers.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

use async_channel::{Receiver, Sender};
use gpui::{App, Global, Task, WindowHandle};
use hedgerow_backend::{read_limited, write_atomic};
use hedgerow_core::AppStatus;
use hedgerow_ui_model::{t, tf, UpdatesStatus};
use jiff::Timestamp;

use crate::local_storage::{self, Problem, Store};
use crate::model::LauncherModel;
use crate::ui::root::RootView;

#[cfg(any(target_os = "macos", test))]
mod permission;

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
    #[cfg(any(target_os = "macos", test))]
    checked_at: Timestamp,
    delivery: Arc<Delivery>,
}

const OPEN: u8 = 0;
const SUBMITTED: u8 = 1;
const CANCELLED: u8 = 2;

struct Delivery {
    state: AtomicU8,
    expires_at: Timestamp,
    clock: fn() -> Timestamp,
}

impl Delivery {
    fn eligible(&self) -> bool {
        self.state.load(Ordering::Acquire) == OPEN && (self.clock)() <= self.expires_at
    }

    // Claim immediately before the native call. If cancellation follows the claim,
    // dismiss a late acceptance instead of saving the obsolete offer.
    fn claim(&self) -> bool {
        self.eligible()
            && self
                .state
                .compare_exchange(OPEN, SUBMITTED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    fn cancel(&self) {
        self.state.store(CANCELLED, Ordering::Release);
    }

    fn cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLED
    }

    fn cancel_unsubmitted(&self) {
        let _ = self
            .state
            .compare_exchange(OPEN, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }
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
    delivery: Arc<Delivery>,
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
            cx.on_app_quit(shutdown).detach();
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
            attempt.delivery.cancel();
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
                    .is_some_and(|attempt| !attempt.delivery.cancelled()))
    }) {
        crate::background::open_updates(cx);
    }
}

struct ConfirmedOffers {
    checked_at: Timestamp,
    expires_at: Timestamp,
    offers: Vec<(String, String)>,
}

fn confirmed_offers(model: &LauncherModel) -> Option<ConfirmedOffers> {
    let state = model.state.as_ref()?;
    let expires_at = state.catalog.as_ref()?.expires_at;
    let updates = model.app_updates();
    if updates.status != UpdatesStatus::Available {
        return None;
    }
    let checked_at = updates.last_success?;
    let offers = updates
        .apps
        .iter()
        .filter_map(|card| {
            if model.app_has_work(&card.entry.id) {
                return None;
            }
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
                    model.locale,
                    "notifications.offer",
                    &[("app", &card.entry.name), ("version", &latest.to_string())],
                ),
            ))
        })
        .collect();
    Some(ConfirmedOffers {
        checked_at,
        expires_at,
        offers,
    })
}

pub(crate) fn invalidate(model: &LauncherModel, cx: &App) {
    let Some(center) = cx.try_global::<Notifications>() else {
        return;
    };
    if !center
        .attempts
        .values()
        .any(|attempt| !attempt.accepted && !attempt.delivery.cancelled())
    {
        return;
    }
    let available = confirmed_offers(model)
        .into_iter()
        .flat_map(|check| check.offers.into_iter().map(|(key, _)| key))
        .collect::<BTreeSet<_>>();
    for (key, attempt) in &center.attempts {
        if !attempt.accepted && !available.contains(key) {
            attempt.delivery.cancel();
        }
    }
}

fn save_log(path: &Path, log: &BTreeSet<String>) -> io::Result<()> {
    let bytes = serde_json::to_vec(log)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("notification history is full"));
    }
    write_atomic(path, &bytes)
}

impl Notifications {
    fn post(
        &mut self,
        key: String,
        title: &str,
        body: String,
        check: &ConfirmedOffers,
        clock: fn() -> Timestamp,
    ) {
        if self.announced.contains(&key) || self.attempts.contains_key(&key) {
            return;
        }
        let number = self.next;
        self.next += 1;
        let delivery = Arc::new(Delivery {
            state: AtomicU8::new(OPEN),
            expires_at: check.expires_at,
            clock,
        });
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
                #[cfg(any(target_os = "macos", test))]
                checked_at: check.checked_at,
                delivery: Arc::clone(&delivery),
            }))
            .is_ok()
        {
            self.attempts.insert(
                key,
                Attempt {
                    number,
                    delivery,
                    accepted: false,
                },
            );
        }
    }

    fn complete(&mut self, ticket: Ticket, accepted: bool) -> bool {
        let Some(attempt) = self.attempts.get_mut(&ticket.key) else {
            return false;
        };
        if attempt.number != ticket.number {
            return false;
        }
        if !accepted {
            let was_accepted = attempt.accepted;
            self.attempts.remove(&ticket.key);
            if was_accepted {
                self.adapter.dismiss(ticket.key.clone());
            }
            was_accepted && self.announced.remove(&ticket.key)
        } else if attempt.delivery.cancelled() {
            self.adapter.dismiss(ticket.key.clone());
            self.attempts.remove(&ticket.key);
            false
        } else {
            attempt.accepted = true;
            self.announced.insert(ticket.key)
        }
    }
}

fn consume_responses(allow_activation: bool, cx: &mut App) -> bool {
    let Some(center) = cx.try_global::<Notifications>() else {
        return false;
    };
    let responses = center.adapter.responses.clone();
    // Take the completed replies already queued, without waiting for any native request.
    let mut changed = false;
    for _ in 0..responses.len() {
        let Ok(response) = responses.try_recv() else {
            break;
        };
        match response {
            Response::Accepted(ticket) => {
                changed |= cx.global_mut::<Notifications>().complete(ticket, true);
            }
            Response::Failed(ticket) => {
                changed |= cx.global_mut::<Notifications>().complete(ticket, false);
            }
            #[cfg(windows)]
            Response::Activated(key) => {
                if allow_activation {
                    activate(&key, cx);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = allow_activation;
    changed
}

fn persist_after_poll(window: WindowHandle<RootView>, cx: &mut App) {
    let center = cx.global::<Notifications>();
    let result = save_log(&center.path, &center.announced);
    let warning_changed = local_storage::report(
        Store::Notifications,
        result.as_ref().err().map(|_| Problem::Write),
        cx,
    );
    if warning_changed {
        let _ = window.update(cx, |_, _, cx| cx.notify());
    }
    if let Err(error) = result {
        eprintln!("hedgerow: could not record notification result: {error}");
    }
}

fn shutdown(cx: &mut App) -> Task<()> {
    if let Some(center) = cx.try_global::<Notifications>() {
        for attempt in center.attempts.values() {
            attempt.delivery.cancel_unsubmitted();
        }
    }
    if !consume_responses(false, cx) {
        return Task::ready(());
    }
    let center = cx.global::<Notifications>();
    let path = center.path.clone();
    let announced = center.announced.clone();
    // GPUI bounds the time available for quit tasks. Do not wait for new native replies,
    // or hold the shutdown callback on file I/O before that timeout can take effect.
    cx.background_executor().spawn(async move {
        if let Err(error) = save_log(&path, &announced) {
            eprintln!("hedgerow: could not save notification history at shutdown: {error}");
        }
    })
}

/// Runs as part of the existing desktop loop, only with a live production window.
pub fn poll(window: WindowHandle<RootView>, cx: &mut App) {
    if let Ok(root) = window.read(cx) {
        let model = root.model.clone();
        invalidate(model.read(cx), cx);
    }
    if consume_responses(true, cx) {
        persist_after_poll(window, cx);
    }

    let Some(center) = cx
        .try_global::<Notifications>()
        .filter(|center| center.enabled)
    else {
        return;
    };
    let Ok(root) = window.read(cx) else { return };
    let model = root.model.read(cx);
    let seen = model
        .state
        .as_ref()
        .and_then(|state| state.update_check.last_success);
    if seen.is_none() || seen == center.checked_at {
        return;
    }
    let title = t(root.locale, "notifications.title");
    let clock = model.notification_clock();
    let Some(mut check) = confirmed_offers(model) else {
        return;
    };
    let center = cx.global_mut::<Notifications>();
    center.checked_at = Some(check.checked_at);
    for (key, body) in std::mem::take(&mut check.offers) {
        center.post(key, title, body, &check, clock);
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
            assert!(post.delivery.eligible());
            assert!(post.checked_at < post.delivery.expires_at);
            self.post = Some(post);
        }

        pub(crate) fn can_submit(&self) -> bool {
            self.post.as_ref().unwrap().delivery.eligible()
        }

        pub(crate) fn begin_submit(&self) {
            assert!(self.post.as_ref().unwrap().delivery.claim());
        }

        pub(crate) fn result(&self, accepted: bool) {
            let ticket = self.post.as_ref().unwrap().ticket.clone();
            let result = if accepted {
                let _ = self.post.as_ref().unwrap().delivery.claim();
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

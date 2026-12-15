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

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Ticket {
    key: String,
    id: u128,
}

impl Ticket {
    #[cfg(any(windows, target_os = "macos", test))]
    fn native_tag(&self) -> String {
        format!("{:032x}", self.id)
    }

    #[cfg(any(target_os = "macos", all(test, not(windows))))]
    fn mac_identifier(&self) -> String {
        format!("{}:{}", self.native_tag(), self.key)
    }
}

struct Post {
    ticket: Ticket,
    title: String,
    body: String,
    #[cfg(any(target_os = "macos", all(test, not(windows))))]
    checked_at: Timestamp,
    delivery: Arc<Delivery>,
}

const OPEN: u8 = 0;
const SUBMITTED: u8 = 1;
const ACCEPTED: u8 = 2;
const CANCELLED_OPEN: u8 = 3;
const CANCELLED_SUBMITTED: u8 = 4;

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

    fn accept(&self) {
        // Record acceptance at the native boundary before the reply is queued.
        let _ =
            self.state
                .compare_exchange(SUBMITTED, ACCEPTED, Ordering::AcqRel, Ordering::Acquire);
    }

    fn accepted(&self) -> bool {
        self.state.load(Ordering::Acquire) == ACCEPTED
    }

    fn cancel(&self) {
        // Native acceptance and model invalidation compete in one atomic order.
        let _ = self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| match state {
                OPEN => Some(CANCELLED_OPEN),
                SUBMITTED => Some(CANCELLED_SUBMITTED),
                _ => None,
            });
    }

    fn cancelled(&self) -> bool {
        matches!(
            self.state.load(Ordering::Acquire),
            CANCELLED_OPEN | CANCELLED_SUBMITTED
        )
    }

    fn cancelled_before_submission(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLED_OPEN
    }

    fn cancel_unsubmitted(&self) {
        let _ =
            self.state
                .compare_exchange(OPEN, CANCELLED_OPEN, Ordering::AcqRel, Ordering::Acquire);
    }
}

enum Request {
    Post(Post),
    Dismiss(Ticket),
}

enum Response {
    Accepted(Ticket),
    Failed(Ticket),
    #[cfg(windows)]
    Activated(Ticket),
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

    fn dismiss(&self, ticket: Ticket) {
        let _ = self.requests.try_send(Request::Dismiss(ticket));
    }
}

struct Attempt {
    ticket: Ticket,
    delivery: Arc<Delivery>,
    check: CheckId,
}

struct Notifications {
    path: PathBuf,
    announced: BTreeSet<String>,
    enabled: bool,
    attempts: BTreeMap<String, Attempt>,
    check: Option<CheckId>,
    attempted: BTreeSet<String>,
    failed_to_post: BTreeSet<String>,
    adapter: Adapter,
    #[cfg(all(test, not(any(windows, target_os = "macos"))))]
    post_test: tests::PostTest,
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
                check: None,
                attempted: BTreeSet::new(),
                failed_to_post: BTreeSet::new(),
                adapter,
                #[cfg(all(test, not(any(windows, target_os = "macos"))))]
                post_test: tests::PostTest::default(),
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
        #[cfg(any(target_os = "macos", all(test, not(windows))))]
        cx.on_system_notification_response(|response, cx| match response.tag.split_once(':') {
            Some((tag, key)) if tag.len() == 32 => {
                if let Ok(id) = u128::from_str_radix(tag, 16) {
                    activate(key, Some(id), cx);
                }
            }
            None => activate(response.tag.as_str(), None, cx),
            _ => {}
        });
    } else {
        for attempt in center.attempts.values() {
            attempt.delivery.cancel();
            center.adapter.dismiss(attempt.ticket.clone());
        }
    }
}

#[cfg(any(windows, target_os = "macos", test))]
fn activate(key: &str, id: Option<u128>, cx: &mut App) {
    if cx.try_global::<Notifications>().is_some_and(|center| {
        center.enabled
            && center.attempts.get(key).map_or_else(
                || center.announced.contains(key),
                |attempt| Some(attempt.ticket.id) == id && attempt.delivery.accepted(),
            )
    }) {
        crate::background::open_updates(cx);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CheckId {
    generation: u64,
    checked_at: Timestamp,
}

struct ConfirmedOffers {
    id: CheckId,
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
        id: CheckId {
            generation: state.update_check.generation,
            checked_at,
        },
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
        .any(|attempt| !attempt.delivery.accepted() && !attempt.delivery.cancelled())
    {
        return;
    }
    let available = confirmed_offers(model)
        .into_iter()
        .flat_map(|check| check.offers.into_iter().map(|(key, _)| key))
        .collect::<BTreeSet<_>>();
    for (key, attempt) in &center.attempts {
        if !available.contains(key) {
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
    fn next_ticket_id(&mut self) -> io::Result<u128> {
        #[cfg(all(test, not(any(windows, target_os = "macos"))))]
        {
            self.post_test.attempts += 1;
            if self.post_test.fail_id {
                return Err(io::Error::other("simulated notification ID failure"));
            }
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        Ok(u128::from_be_bytes(bytes))
    }

    fn post(
        &mut self,
        key: String,
        title: &str,
        body: String,
        check: &ConfirmedOffers,
        clock: fn() -> Timestamp,
    ) {
        if self.announced.contains(&key) || self.failed_to_post.contains(&key) {
            return;
        }
        let previous = self.attempts.get(&key);
        if previous.is_some_and(|attempt| !attempt.delivery.cancelled()) {
            return;
        }
        let cancelled_before_submission =
            previous.is_some_and(|attempt| attempt.delivery.cancelled_before_submission());
        if self.attempted.contains(&key) && !cancelled_before_submission {
            return;
        }
        let id = match self.next_ticket_id() {
            Ok(id) => id,
            Err(error) => {
                self.failed_to_post.insert(key);
                eprintln!("hedgerow: could not identify notification: {error}");
                return;
            }
        };
        let ticket = Ticket {
            key: key.clone(),
            id,
        };
        let delivery = Arc::new(Delivery {
            state: AtomicU8::new(OPEN),
            expires_at: check.expires_at,
            clock,
        });
        if self
            .adapter
            .requests
            .try_send(Request::Post(Post {
                ticket: ticket.clone(),
                title: title.into(),
                body,
                #[cfg(any(target_os = "macos", all(test, not(windows))))]
                checked_at: check.id.checked_at,
                delivery: Arc::clone(&delivery),
            }))
            .is_ok()
        {
            self.attempted.insert(key.clone());
            if let Some(previous) = self.attempts.insert(
                key,
                Attempt {
                    ticket,
                    delivery,
                    check: check.id,
                },
            ) {
                self.adapter.dismiss(previous.ticket);
            }
        } else {
            self.failed_to_post.insert(key);
        }
    }

    fn complete(&mut self, ticket: Ticket, accepted: bool) -> bool {
        let key = &ticket.key;
        let Some(attempt) = self
            .attempts
            .get(key)
            .filter(|attempt| attempt.ticket == ticket)
        else {
            // A reply from a superseded attempt may still have left a native notification.
            self.adapter.dismiss(ticket);
            return false;
        };
        if accepted && attempt.delivery.accepted() {
            return self.announced.insert(key.clone());
        }

        let was_accepted = attempt.delivery.accepted();
        let cancelled_before_submission = attempt.delivery.cancelled_before_submission();
        if cancelled_before_submission && self.check == Some(attempt.check) {
            // Admission may have been refused without any native submission for this check.
            self.attempted.remove(key);
        }
        let changed = was_accepted && self.announced.remove(key);
        self.attempts.remove(key);
        if accepted || was_accepted {
            self.adapter.dismiss(ticket);
        }
        changed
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
            Response::Activated(ticket) => {
                if allow_activation {
                    activate(&ticket.key, Some(ticket.id), cx);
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
    let mut changed = consume_responses(false, cx);
    let Some(center) = cx.try_global::<Notifications>() else {
        return Task::ready(());
    };
    let accepted = center
        .attempts
        .values()
        .filter(|attempt| attempt.delivery.accepted())
        .map(|attempt| attempt.ticket.key.clone())
        .collect::<Vec<_>>();
    let center = cx.global_mut::<Notifications>();
    for key in accepted {
        changed |= center.announced.insert(key);
    }
    if !changed {
        return Task::ready(());
    }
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

    if !cx
        .try_global::<Notifications>()
        .is_some_and(|center| center.enabled)
    {
        return;
    }
    let Ok(root) = window.read(cx) else { return };
    let model = root.model.read(cx);
    let title = t(root.locale, "notifications.title");
    let clock = model.notification_clock();
    let Some(mut check) = confirmed_offers(model) else {
        return;
    };
    let center = cx.global_mut::<Notifications>();
    if center.check != Some(check.id) {
        center.check = Some(check.id);
        center.attempted.clear();
        center.failed_to_post.clear();
    }
    for (key, body) in std::mem::take(&mut check.offers) {
        center.post(key, title, body, &check, clock);
    }
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub(crate) mod tests {
    use super::*;

    #[derive(Default)]
    pub(super) struct PostTest {
        pub(super) attempts: usize,
        pub(super) fail_id: bool,
    }

    pub(crate) struct HeldPost(Post);

    impl HeldPost {
        pub(crate) fn can_submit(&self) -> bool {
            self.0.delivery.eligible()
        }

        pub(crate) fn identifier(&self) -> String {
            self.0.ticket.mac_identifier()
        }
    }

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

        pub(crate) fn disconnect(&self) {
            self.requests.close();
        }

        pub(crate) fn reconnect(&mut self, cx: &mut App) {
            let (adapter, requests, responses) = Adapter::channel();
            cx.global_mut::<Notifications>().adapter = adapter;
            self.requests = requests;
            self.responses = responses;
        }

        pub(crate) fn fail_id(fail: bool, cx: &mut App) {
            cx.global_mut::<Notifications>().post_test.fail_id = fail;
        }

        pub(crate) fn attempts(cx: &App) -> usize {
            cx.global::<Notifications>().post_test.attempts
        }

        pub(crate) fn can_submit(&self) -> bool {
            self.post.as_ref().unwrap().delivery.eligible()
        }

        pub(crate) fn begin_submit(&self) {
            assert!(self.post.as_ref().unwrap().delivery.claim());
        }

        pub(crate) fn identifier(&self) -> String {
            self.post.as_ref().unwrap().ticket.mac_identifier()
        }

        pub(crate) fn hold(&mut self) -> HeldPost {
            HeldPost(self.post.take().unwrap())
        }

        pub(crate) fn result(&self, accepted: bool) {
            self.respond(self.post.as_ref().unwrap(), accepted);
        }

        pub(crate) fn result_for(&self, held: &HeldPost, accepted: bool) {
            self.respond(&held.0, accepted);
        }

        fn respond(&self, post: &Post, accepted: bool) {
            let ticket = post.ticket.clone();
            let result = if accepted {
                let _ = post.delivery.claim();
                post.delivery.accept();
                Response::Accepted(ticket)
            } else {
                Response::Failed(ticket)
            };
            assert!(self.responses.try_send(result).is_ok());
        }

        pub(crate) fn dismissals(&self) -> Vec<String> {
            let mut ids = Vec::new();
            while let Ok(request) = self.requests.try_recv() {
                match request {
                    Request::Post(post) => {
                        panic!("unexpected notification for {}", post.ticket.key)
                    }
                    Request::Dismiss(ticket) => ids.push(ticket.mac_identifier()),
                }
            }
            ids
        }

        pub(crate) fn assert_no_post(&self) {
            let _ = self.dismissals();
        }

        pub(crate) fn saved(profile: &Path) -> BTreeSet<String> {
            read_log(&profile.join(LOG)).unwrap()
        }
    }
}

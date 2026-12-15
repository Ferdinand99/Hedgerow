use std::ptr::NonNull;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use async_channel::Sender;
use block2::RcBlock;
use gpui::App;
use objc2::{rc::autoreleasepool, runtime::Bool};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationRequest, UNNotificationSettings, UNUserNotificationCenter,
};

use super::permission::{Decision, Prompt};
use super::{Adapter, Post, Request, Response};

const SERVICE_WAIT: Duration = Duration::from_secs(5);
const PROMPT_WAIT: Duration = Duration::from_secs(90);

pub(super) fn start(_: &App) -> Adapter {
    let (adapter, requests, responses) = Adapter::channel();
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return adapter;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("hedgerow-notifications".into())
        .spawn(move || {
            let mut center = None;
            let mut prompt = Prompt::default();
            while let Ok(request) = requests.recv_blocking() {
                autoreleasepool(|_| match request {
                    Request::Post(post) => {
                        if !post.delivery.eligible() {
                            let _ = responses.try_send(Response::Failed(post.ticket));
                            return;
                        }
                        let center = center.get_or_insert_with(
                            UNUserNotificationCenter::currentNotificationCenter,
                        );
                        submit(center, post, &mut prompt, &responses);
                    }
                    Request::Dismiss(ticket) => {
                        if let Some(center) = &center {
                            let ids = NSArray::from_retained_slice(&[NSString::from_str(
                                &ticket.mac_identifier(),
                            )]);
                            center.removePendingNotificationRequestsWithIdentifiers(&ids);
                            center.removeDeliveredNotificationsWithIdentifiers(&ids);
                        }
                    }
                });
            }
        })
    {
        eprintln!("hedgerow: could not start the notification worker: {error}");
    }
    adapter
}

fn submit(
    center: &UNUserNotificationCenter,
    post: Post,
    prompt: &mut Prompt,
    responses: &Sender<Response>,
) {
    if !authorized(center, &post, prompt) {
        let _ = responses.try_send(Response::Failed(post.ticket));
        return;
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&post.title));
    content.setBody(&NSString::from_str(&post.body));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&post.ticket.mac_identifier()),
        &content,
        None,
    );
    let reply = responses.clone();
    let ticket = post.ticket.clone();
    let delivery = Arc::clone(&post.delivery);
    let completion = RcBlock::new(move |error: *mut NSError| {
        let result = if error.is_null() {
            delivery.accept();
            Response::Accepted(ticket.clone())
        } else {
            Response::Failed(ticket.clone())
        };
        let _ = reply.try_send(result);
    });
    if !post.delivery.claim() {
        let _ = responses.try_send(Response::Failed(post.ticket));
        return;
    }
    // The completion owns the reply. Delay alone does not tell us whether the OS accepted it.
    center.addNotificationRequest_withCompletionHandler(&request, Some(&completion));
}

fn authorized(center: &UNUserNotificationCenter, post: &Post, prompt: &mut Prompt) -> bool {
    let (send, receive) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // The framework owns the settings for the duration of this callback.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = send.try_send(status);
    });
    center.getNotificationSettingsWithCompletionHandler(&completion);
    match receive.recv_timeout(SERVICE_WAIT) {
        Ok(UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional) => true,
        Ok(UNAuthorizationStatus::NotDetermined) => {
            prompt.request(post.checked_at, &post.delivery, PROMPT_WAIT, |send| {
                let completion = RcBlock::new(move |granted: Bool, error: *mut NSError| {
                    let decision = if !error.is_null() {
                        Decision::Failed
                    } else if granted.as_bool() {
                        Decision::Granted
                    } else {
                        Decision::Denied
                    };
                    let _ = send.try_send(decision);
                });
                center.requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert,
                    &completion,
                );
            })
        }
        _ => false,
    }
}

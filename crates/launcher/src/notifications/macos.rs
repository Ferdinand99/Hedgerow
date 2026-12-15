use std::ptr::NonNull;
use std::sync::{atomic::Ordering, mpsc};
use std::time::Duration;

use block2::RcBlock;
use gpui::App;
use objc2::{rc::autoreleasepool, runtime::Bool};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationRequest, UNNotificationSettings, UNUserNotificationCenter,
};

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
            let mut prompted = false;
            while let Ok(request) = requests.recv_blocking() {
                autoreleasepool(|_| match request {
                    Request::Post(post) => {
                        let accepted = if post.cancelled.load(Ordering::Acquire) {
                            false
                        } else {
                            let center = center.get_or_insert_with(
                                UNUserNotificationCenter::currentNotificationCenter,
                            );
                            submit(center, &post, &mut prompted)
                        };
                        let result = if accepted {
                            Response::Accepted(post.ticket)
                        } else {
                            Response::Failed(post.ticket)
                        };
                        let _ = responses.try_send(result);
                    }
                    Request::Dismiss(key) => {
                        if let Some(center) = &center {
                            let ids = NSArray::from_retained_slice(&[NSString::from_str(&key)]);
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

fn submit(center: &UNUserNotificationCenter, post: &Post, prompted: &mut bool) -> bool {
    if post.cancelled.load(Ordering::Acquire)
        || !authorized(center, prompted)
        || post.cancelled.load(Ordering::Acquire)
    {
        return false;
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&post.title));
    content.setBody(&NSString::from_str(&post.body));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&post.ticket.key),
        &content,
        None,
    );
    let (send, receive) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |error: *mut NSError| {
        let _ = send.try_send(error.is_null());
    });
    center.addNotificationRequest_withCompletionHandler(&request, Some(&completion));
    receive.recv_timeout(SERVICE_WAIT).unwrap_or(false)
}

fn authorized(center: &UNUserNotificationCenter, prompted: &mut bool) -> bool {
    let (send, receive) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // The framework owns the settings for the duration of this callback.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = send.try_send(status);
    });
    center.getNotificationSettingsWithCompletionHandler(&completion);
    match receive.recv_timeout(SERVICE_WAIT) {
        Ok(UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional) => true,
        Ok(UNAuthorizationStatus::NotDetermined) if !*prompted => {
            *prompted = true;
            let (send, receive) = mpsc::sync_channel(1);
            let completion = RcBlock::new(move |granted: Bool, error: *mut NSError| {
                let _ = send.try_send(granted.as_bool() && error.is_null());
            });
            center.requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert,
                &completion,
            );
            receive.recv_timeout(PROMPT_WAIT).unwrap_or(false)
        }
        _ => false,
    }
}

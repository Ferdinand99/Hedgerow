use std::collections::BTreeMap;

use async_channel::Sender;
use gpui::App;
use windows::core::{h, IInspectable};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastFailedEventArgs, ToastNotification, ToastNotificationManager,
    ToastNotifier,
};

use super::{Adapter, Post, Request, Response, Ticket};

const APP_ID: &str = "net.opland.hedgerow.desktop";

pub(super) fn start(cx: &App) -> Adapter {
    let (adapter, requests, responses) = Adapter::channel();
    // WinRT can pump window messages while it waits. Run outside any App borrow.
    cx.foreground_executor()
        .spawn(async move {
            let mut notifier = None;
            let mut active = BTreeMap::new();
            while let Ok(request) = requests.recv().await {
                match request {
                    Request::Post(post) => {
                        let result = if !post.delivery.eligible() {
                            Ok(None)
                        } else {
                            (|| {
                                let notifier = get_notifier(&mut notifier)?;
                                if notifier.Setting()? != NotificationSetting::Enabled {
                                    return Ok(None);
                                }
                                show(notifier, &post, &responses)
                            })()
                        };
                        match result {
                            Ok(Some(toast)) => {
                                active.insert(post.ticket.clone(), toast);
                                let _ = responses.try_send(Response::Accepted(post.ticket));
                            }
                            Ok(None) => {
                                let _ = responses.try_send(Response::Failed(post.ticket));
                            }
                            Err(error) => {
                                eprintln!("hedgerow: could not submit notification: {error}");
                                let _ = responses.try_send(Response::Failed(post.ticket));
                            }
                        }
                    }
                    Request::Dismiss(ticket) => {
                        if let (Some(notifier), Some(toast)) =
                            (notifier.as_ref(), active.remove(&ticket))
                        {
                            let _ = notifier.Hide(&toast);
                        }
                    }
                }
            }
        })
        .detach();
    adapter
}

fn get_notifier(notifier: &mut Option<ToastNotifier>) -> windows::core::Result<&ToastNotifier> {
    if notifier.is_none() {
        // The unpackaged installer uses an explicit app ID, as does GPUI's original adapter.
        windows_registry::CURRENT_USER
            .create(format!("Software\\Classes\\AppUserModelId\\{APP_ID}"))?
            .set_string("DisplayName", "Hedgerow")?;
        *notifier = Some(ToastNotificationManager::CreateToastNotifierWithId(
            &APP_ID.into(),
        )?);
    }
    Ok(notifier.as_ref().expect("toast notifier was initialized"))
}

fn show(
    notifier: &ToastNotifier,
    post: &Post,
    responses: &Sender<Response>,
) -> windows::core::Result<Option<ToastNotification>> {
    let document = XmlDocument::new()?;
    document.LoadXml(h!("<toast><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual><audio silent=\"true\"/></toast>"))?;
    let text = document.GetElementsByTagName(h!("text"))?;
    text.Item(0)?.SetInnerText(&post.title.as_str().into())?;
    text.Item(1)?.SetInnerText(&post.body.as_str().into())?;

    let toast = ToastNotification::CreateToastNotification(&document)?;
    // Earlier Windows 10 builds allow only 16 characters in each field.
    // The pair retains the full attempt identity, including for Hide.
    let identity = post.ticket.native_tag();
    let (group, tag) = identity.split_at(16);
    toast.SetGroup(&group.into())?;
    toast.SetTag(&tag.into())?;

    let activation = responses.clone();
    let activated = post.ticket.clone();
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
        move |_, _| {
            let _ = activation.try_send(Response::Activated(activated.clone()));
            Ok(())
        },
    ))?;
    let failed = responses.clone();
    let ticket: Ticket = post.ticket.clone();
    toast.Failed(
        &TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |_, _| {
            let _ = failed.try_send(Response::Failed(ticket.clone()));
            Ok(())
        }),
    )?;
    if !post.delivery.claim() {
        return Ok(None);
    }
    notifier.Show(&toast)?;
    post.delivery.accept();
    Ok(Some(toast))
}

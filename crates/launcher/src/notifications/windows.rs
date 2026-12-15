//! WinRT notifications for the installed desktop launcher.

use std::collections::VecDeque;
use std::io;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use windows::core::{IInspectable, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier};

const APP_ID: &str = "net.opland.hedgerow.desktop";
const MAX_VISIBLE: usize = 16;

pub(super) struct Driver {
    notifier: ToastNotifier,
    shown: VecDeque<(ToastNotification, i64)>,
    activate: Arc<AtomicBool>,
    _apartment: Apartment,
}

struct Apartment(bool);

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // Balance our successful initialization on this same foreground thread.
            unsafe { RoUninitialize() };
        }
    }
}

fn io_error(error: windows::core::Error) -> io::Error {
    io::Error::other(error.to_string())
}

impl Driver {
    pub(super) fn new(activate: Arc<AtomicBool>, _: bool) -> io::Result<Self> {
        let apartment = match unsafe { RoInitialize(RO_INIT_SINGLETHREADED) } {
            Ok(()) => Apartment(true),
            // Another component already initialized this thread in a different apartment.
            Err(error) if error.code().0 == 0x80010106_u32 as i32 => Apartment(false),
            Err(error) => return Err(io_error(error)),
        };
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))
            .map_err(io_error)?;
        Ok(Self {
            notifier,
            activate,
            shown: VecDeque::new(),
            _apartment: apartment,
        })
    }

    pub(super) fn show(&mut self, title: &str, body: &str) -> io::Result<bool> {
        let xml = XmlDocument::new().map_err(io_error)?;
        let escape = |text: &str| {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        xml.LoadXml(&HSTRING::from(format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
            escape(title), escape(body),
        ))).map_err(io_error)?;
        let toast = ToastNotification::CreateToastNotification(&xml).map_err(io_error)?;
        let activate = self.activate.clone();
        let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
            activate.store(true, Ordering::Relaxed);
            Ok(())
        });
        let token = toast.Activated(&handler).map_err(io_error)?;
        if let Err(error) = self.notifier.Show(&toast) {
            let _ = toast.RemoveActivated(token);
            return Err(io_error(error));
        }
        self.shown.push_back((toast, token));
        if self.shown.len() > MAX_VISIBLE {
            if let Some((toast, token)) = self.shown.pop_front() {
                let _ = toast.RemoveActivated(token);
                let _ = self.notifier.Hide(&toast);
            }
        }
        Ok(true)
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        for (toast, token) in self.shown.drain(..) {
            let _ = toast.RemoveActivated(token);
            let _ = self.notifier.Hide(&toast);
        }
    }
}

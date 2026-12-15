//! The opt-in system shortcut is registered only in a real launcher session.

use std::io;

use gpui::{App, Global};

#[cfg(target_os = "macos")]
#[path = "quick_shortcut/macos.rs"]
mod native;
#[cfg(windows)]
#[path = "quick_shortcut/windows.rs"]
mod native;
#[cfg(not(any(windows, target_os = "macos")))]
mod native {
    use std::io;

    pub(super) struct Registration;
    impl Registration {
        pub(super) fn new() -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no global shortcut API",
            ))
        }

        pub(super) fn pressed(&self) -> bool {
            false
        }
    }
}

struct Shortcut(Option<native::Registration>);
impl Global for Shortcut {}

pub fn supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

pub fn label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘⌥K"
    } else {
        "Ctrl+Alt+K"
    }
}

pub fn active(cx: &App) -> bool {
    cx.try_global::<Shortcut>()
        .is_some_and(|shortcut| shortcut.0.is_some())
}

pub fn set(enabled: bool, cx: &mut App) -> io::Result<()> {
    if enabled != active(cx) {
        let registration = enabled.then(native::Registration::new).transpose()?;
        cx.set_global(Shortcut(registration));
    }
    Ok(())
}

pub fn take_press(cx: &App) -> bool {
    cx.try_global::<Shortcut>()
        .and_then(|shortcut| shortcut.0.as_ref())
        .is_some_and(native::Registration::pressed)
}

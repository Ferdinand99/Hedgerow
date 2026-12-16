//! A separate thread receives only this registration's WM_HOTKEY messages.

use std::io;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};

const ID: i32 = 1;

pub(super) struct Registration {
    press: Arc<AtomicBool>,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Registration {
    pub(super) fn new() -> io::Result<Self> {
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let (stop, stop_rx) = mpsc::channel();
        let press = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&press);
        let worker = thread::Builder::new()
            .name("hedgerow-shortcut".into())
            .spawn(move || {
                let mut message = MSG::default();
                // Initialize this worker's thread queue before registering; the window's queue
                // remains entirely under GPUI's control.
                let _ =
                    unsafe { PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) };
                // This is the one registration on this thread, with no window handle.
                let result = unsafe {
                    RegisterHotKey(None, ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'K'.into())
                };
                if let Err(error) = result {
                    let _ = ready_tx.send(Err(io::Error::other(error)));
                    return;
                }
                if ready_tx.send(Ok(())).is_ok() {
                    loop {
                        if !matches!(
                            stop_rx.recv_timeout(Duration::from_millis(25)),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        ) {
                            break;
                        }
                        while unsafe {
                            PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE)
                        }
                        .as_bool()
                        {
                            if message.wParam.0 == ID as usize {
                                signal.store(true, Ordering::Release);
                            }
                        }
                    }
                }
                let _ = unsafe { UnregisterHotKey(None, ID) };
            })?;
        ready
            .recv_timeout(Duration::from_secs(2))
            .map_err(io::Error::other)??;
        Ok(Self {
            press,
            stop: Some(stop),
            worker: Some(worker),
        })
    }

    pub(super) fn pressed(&self) -> bool {
        self.press.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

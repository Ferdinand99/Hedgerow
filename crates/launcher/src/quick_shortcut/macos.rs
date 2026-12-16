//! Register a Carbon hot key without a global keyboard monitor or accessibility permission.

use std::{
    ffi::c_void,
    io,
    ptr::{self, NonNull},
    sync::atomic::{AtomicBool, Ordering},
};

type Ref = *mut c_void;
type Status = i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

const ID: HotKeyId = HotKeyId {
    signature: u32::from_be_bytes(*b"Hdgr"),
    id: 1,
};
const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const PRESSED: u32 = 5;
const EXCLUSIVE: u32 = 1;
const NOT_HANDLED: Status = -9874;
static RECEIVED: AtomicBool = AtomicBool::new(false);

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> Ref;
    fn InstallEventHandler(
        target: Ref,
        callback: extern "C" fn(Ref, Ref, Ref) -> Status,
        count: u32,
        types: *const EventType,
        user: Ref,
        output: *mut Ref,
    ) -> Status;
    fn RemoveEventHandler(handler: Ref) -> Status;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: HotKeyId,
        target: Ref,
        flags: u32,
        output: *mut Ref,
    ) -> Status;
    fn UnregisterEventHotKey(hotkey: Ref) -> Status;
    fn GetEventParameter(
        event: Ref,
        name: u32,
        type_: u32,
        actual_type: *mut u32,
        size: usize,
        actual_size: *mut usize,
        output: Ref,
    ) -> Status;
}

extern "C" fn pressed(_: Ref, event: Ref, _: Ref) -> Status {
    let mut id = HotKeyId {
        signature: 0,
        id: 0,
    };
    // Carbon provides a live event for the duration of the callback and the buffer is
    // exactly the size of the requested EventHotKeyID.
    let status = unsafe {
        GetEventParameter(
            event,
            u32::from_be_bytes(*b"----"),
            u32::from_be_bytes(*b"hkid"),
            ptr::null_mut(),
            std::mem::size_of::<HotKeyId>(),
            ptr::null_mut(),
            (&mut id as *mut HotKeyId).cast(),
        )
    };
    if status != 0 || id != ID {
        return NOT_HANDLED;
    }
    RECEIVED.store(true, Ordering::Release);
    0
}

pub(super) struct Registration {
    handler: NonNull<c_void>,
    key: NonNull<c_void>,
}

impl Registration {
    pub(super) fn new() -> io::Result<Self> {
        let _main = objc2::MainThreadMarker::new()
            .ok_or_else(|| io::Error::other("the global shortcut requires the main thread"))?;
        let mut handler = ptr::null_mut();
        let mut key = ptr::null_mut();
        RECEIVED.store(false, Ordering::Release);
        // All resources belong to the main GPUI thread. No user pointer is passed to Carbon.
        unsafe {
            let target = GetApplicationEventTarget();
            let event = EventType {
                class: KEYBOARD,
                kind: PRESSED,
            };
            let status =
                InstallEventHandler(target, pressed, 1, &event, ptr::null_mut(), &mut handler);
            let Some(handler) = NonNull::new(handler).filter(|_| status == 0) else {
                return Err(io::Error::other(format!(
                    "shortcut event handler failed ({status})"
                )));
            };
            // ANSI K, Command + Option, using Carbon's virtual key and modifier values.
            let status =
                RegisterEventHotKey(40, (1 << 8) | (1 << 11), ID, target, EXCLUSIVE, &mut key);
            let Some(key) = NonNull::new(key).filter(|_| status == 0) else {
                RemoveEventHandler(handler.as_ptr());
                return Err(io::Error::other(format!(
                    "shortcut could not be registered ({status})"
                )));
            };
            Ok(Self { handler, key })
        }
    }

    pub(super) fn pressed(&self) -> bool {
        RECEIVED.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // These handles were installed on the GPUI thread and are still held by that App.
        unsafe {
            UnregisterEventHotKey(self.key.as_ptr());
            RemoveEventHandler(self.handler.as_ptr());
        }
        RECEIVED.store(false, Ordering::Release);
    }
}

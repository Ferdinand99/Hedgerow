//! AppKit asks its application delegate before processing an ordinary Dock Quit.

use std::cell::Cell;

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{ffi, sel, MainThreadMarker};
use objc2_app_kit::NSApplicationTerminateReply;

thread_local! {
    static ALLOWED: Cell<bool> = const { Cell::new(true) };
}

pub fn set_termination_allowed(allowed: bool) {
    ALLOWED.set(allowed);
}

extern "C-unwind" fn should_terminate(
    _: *mut AnyObject,
    _: Sel,
    _: *mut AnyObject,
) -> NSApplicationTerminateReply {
    if ALLOWED.get() {
        NSApplicationTerminateReply::TerminateNow
    } else {
        NSApplicationTerminateReply::TerminateCancel
    }
}

pub fn install(_: MainThreadMarker) -> bool {
    // GPUI 0.3.0 owns the delegate and installs it when the event loop starts.
    // Add the missing pre-termination method without replacing the delegate or its callbacks.
    let Some(delegate) = AnyClass::get(c"GPUIApplicationDelegate") else {
        return false;
    };
    let selector = sel!(applicationShouldTerminate:);
    if delegate.instance_method(selector).is_some() {
        return false;
    }

    type TerminationMethod =
        extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply;
    // SAFETY: The function has the AppKit delegate method's ABI. NSUInteger is 64-bit on
    // both supported Mac architectures, encoded as Q. The runtime copies this type encoding.
    unsafe {
        let implementation = std::mem::transmute::<TerminationMethod, Imp>(should_terminate);
        ffi::class_addMethod(
            std::ptr::from_ref(delegate).cast_mut(),
            selector,
            implementation,
            c"Q@:@".as_ptr(),
        )
        .as_bool()
    }
}

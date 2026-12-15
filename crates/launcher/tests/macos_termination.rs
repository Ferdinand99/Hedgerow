// Run in a dedicated test executable so AppKit's delegate is exercised on the main thread.
#[cfg(target_os = "macos")]
#[path = "../src/background/macos_termination.rs"]
mod termination;

#[cfg(target_os = "macos")]
fn main() {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, MainThreadMarker};
    use objc2_app_kit::NSApplicationTerminateReply;

    let main = MainThreadMarker::new().expect("the test executable runs on the main thread");
    // Link GPUI's platform implementation and its delegate class. Do not start the
    // application, load a profile, or enter the event loop.
    let _application = gpui_platform::application();
    assert!(termination::install(main));
    let class = AnyClass::get(c"GPUIApplicationDelegate").unwrap();
    // SAFETY: The real GPUI delegate inherits NSObject initialization. This test never
    // calls its other methods, which would require a live GPUI platform in its ivar.
    let delegate: Retained<AnyObject> = unsafe { msg_send![class, new] };
    let ask = || {
        // SAFETY: install registered the method with this return type and signature.
        // The method intentionally ignores its sender. No application is terminated.
        let response: NSApplicationTerminateReply = unsafe {
            msg_send![&*delegate, applicationShouldTerminate: std::ptr::null::<AnyObject>()]
        };
        response
    };
    termination::set_termination_allowed(false);
    assert_eq!(ask(), NSApplicationTerminateReply::TerminateCancel);
    termination::set_termination_allowed(true);
    assert_eq!(ask(), NSApplicationTerminateReply::TerminateNow);
}

#[cfg(not(target_os = "macos"))]
fn main() {}

//! Whether the user has asked the system for less movement. gpui does not ask the system itself
//! (`App::reduce_motion` starts as false), so the launcher does and tells gpui.

/// Whether the system is set to reduce motion (Windows: animation effects off; macOS: "Reduce
/// motion"). `HEDGEROW_REDUCE_MOTION=1` forces it, for testing.
pub fn os_reduces_motion() -> bool {
    if std::env::var("HEDGEROW_REDUCE_MOTION").as_deref() == Ok("1") {
        return true;
    }
    system_reduces_motion()
}

#[cfg(windows)]
fn system_reduces_motion() -> bool {
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut animations = BOOL(1);
    // SAFETY: the system writes one BOOL into the variable that is passed in.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut animations as *mut BOOL as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_ok() && !animations.as_bool()
}

#[cfg(target_os = "macos")]
#[allow(unused_unsafe)]
fn system_reduces_motion() -> bool {
    use objc2_app_kit::NSWorkspace;
    // SAFETY: reads a flag of the shared workspace.
    unsafe { NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_reduces_motion() -> bool {
    false
}

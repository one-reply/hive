//! Pasting into the app in front: a synthetic ⌘V, which macOS lets an app post only once
//! the user allows it under Privacy & Security → Accessibility.

use std::ffi::c_void;

const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const V_KEY: u16 = 0x09;
const COMMAND_FLAG: u64 = 0x0010_0000;
/// The keys go to the session's input stream, as if typed on the keyboard.
const HID_EVENT_TAP: u32 = 0;
const COMBINED_SESSION_STATE: i32 = 0;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn CGEventSourceCreate(state: i32) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

/// Whether macOS lets Hive post keys to other apps.
pub(crate) fn is_allowed() -> bool {
    // SAFETY: takes nothing and only reads the permission.
    unsafe { CGPreflightPostEventAccess() }
}

/// Asks macOS for the permission: the first time it lists Hive in the Accessibility pane and
/// says so; afterwards it only answers.
pub(crate) fn request_access() -> bool {
    // SAFETY: takes nothing; macOS shows its own prompt.
    unsafe { CGRequestPostEventAccess() }
}

pub(crate) fn settings_url() -> &'static str {
    SETTINGS_URL
}

/// Presses ⌘V in whatever app has the keyboard. Without the permission macOS drops it.
pub(crate) fn command_v() {
    // SAFETY: every object created here is released here; a null one is skipped.
    unsafe {
        let source = CGEventSourceCreate(COMBINED_SESSION_STATE);
        for down in [true, false] {
            let event = CGEventCreateKeyboardEvent(source, V_KEY, down);
            if event.is_null() {
                tracing::warn!("macOS gave no keyboard event to paste with");
                continue;
            }
            CGEventSetFlags(event, COMMAND_FLAG);
            CGEventPost(HID_EVENT_TAP, event);
            CFRelease(event);
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
}

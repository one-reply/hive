//! Direct text insertion into the focused field of another macOS app.

use std::{
    ffi::c_void,
    ptr, thread,
    time::{Duration, Instant},
};

use core_graphics::{
    event::{CGEvent, CGEventFlags},
    event_source::{CGEventSource, CGEventSourceStateID},
};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSNumber, NSString, ns_string};

const AX_NO_VALUE: i32 = -25212;
const AX_NOT_IMPLEMENTED: i32 = -25208;
// Chromium debounces Accessibility activation for two seconds.
const AX_ACTIVATION_TIMEOUT: Duration = Duration::from_secs(3);
const AX_RETRY: Duration = Duration::from_millis(100);
const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: &NSString,
        value: *mut *const c_void,
    ) -> i32;
    fn AXUIElementIsAttributeSettable(
        element: *const c_void,
        attribute: &NSString,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: *const c_void,
        attribute: &NSString,
        value: &NSNumber,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *const c_void, seconds: f32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
}

pub(crate) fn is_allowed() -> bool {
    // SAFETY: reads this process's Accessibility permission without prompting.
    unsafe { AXIsProcessTrusted() && CGPreflightPostEventAccess() }
}

pub(crate) fn request_access() -> bool {
    // SAFETY: macOS owns the Accessibility prompt.
    unsafe { CGRequestPostEventAccess() }
}

pub(crate) fn settings_url() -> &'static str {
    SETTINGS_URL
}

pub(crate) fn frontmost_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
}

/// Blocking. Confirm that the focused control accepts text.
pub(crate) fn has_focused_field(pid: i32) -> bool {
    // SAFETY: Create returns an owned AXUIElement, released after its last use here.
    unsafe {
        let app = AXUIElementCreateApplication(pid);
        if app.is_null() {
            return false;
        }
        AXUIElementSetMessagingTimeout(app, 1.);
        let editable = match focused_field_is_editable(app) {
            Ok(editable) => editable,
            Err(AX_NO_VALUE) => wait_for_accessibility(app, pid),
            Err(status) => {
                tracing::debug!(status, "could not query the focused dictation target");
                false
            }
        };
        CFRelease(app);
        editable
    }
}

/// Post only after the caller has confirmed a focused field and still wants to deliver.
pub(crate) fn insert(pid: i32, text: &str) -> bool {
    if frontmost_pid() != Some(pid) || !is_allowed() {
        return false;
    }
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        tracing::warn!("macOS refused a dictation event source");
        return false;
    };
    let (Ok(down), Ok(up)) = (
        CGEvent::new_keyboard_event(source.clone(), 0, true),
        CGEvent::new_keyboard_event(source, 0, false),
    ) else {
        tracing::warn!("macOS refused a dictation keyboard event");
        return false;
    };
    // Chromium can report success setting AXSelectedText without editing its DOM.
    // Send the whole Unicode string as text, addressed to the app that owns the field.
    let units: Vec<_> = text.encode_utf16().collect();
    for event in [down, up] {
        event.set_flags(CGEventFlags::empty());
        event.set_string_from_utf16_unchecked(&units);
        event.post_to_pid(pid);
    }
    true
}

fn focused_field_is_editable(app: *const c_void) -> Result<bool, i32> {
    // SAFETY: AXFocusedUIElement returns an owned AXUIElement on success. NSString is
    // toll-free bridged to CFString; the attribute check never reads the field's contents.
    unsafe {
        let mut field = ptr::null();
        let status =
            AXUIElementCopyAttributeValue(app, ns_string!("AXFocusedUIElement"), &mut field);
        if status != 0 || field.is_null() {
            return Err(status);
        }
        AXUIElementSetMessagingTimeout(field, 1.);
        let mut writable = 0;
        let status =
            AXUIElementIsAttributeSettable(field, ns_string!("AXSelectedText"), &mut writable);
        CFRelease(field);
        Ok(status == 0 && writable != 0)
    }
}

fn wait_for_accessibility(app: *const c_void, pid: i32) -> bool {
    // Chromium handles this request even when AppKit returns AXErrorNotImplemented.
    let enhanced = ns_string!("AXEnhancedUserInterface");
    // SAFETY: the caller keeps the application alive; NSNumber booleans bridge to CFBoolean.
    let set = |enabled| unsafe {
        AXUIElementSetAttributeValue(app, enhanced, &NSNumber::new_bool(enabled))
    };
    if !matches!(set(true), 0 | AX_NOT_IMPLEMENTED) {
        return false;
    }
    let deadline = Instant::now() + AX_ACTIVATION_TIMEOUT;
    let editable = loop {
        if Instant::now() >= deadline || frontmost_pid() != Some(pid) {
            break false;
        }
        match focused_field_is_editable(app) {
            Ok(editable) => break editable,
            Err(AX_NO_VALUE) => thread::sleep(AX_RETRY),
            Err(_) => break false,
        }
    };
    set(false);
    editable
}

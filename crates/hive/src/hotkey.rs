//! The global shortcut: Carbon hot keys, the one macOS API that reports a combination's
//! press and release in any app without asking the user for a permission. The event handler
//! only sends the edge down a channel; GPUI reads it on the main thread
//! (wiki/decisions/global-dictation-hotkey-and-paste.md).

use std::ffi::c_void;
use std::sync::OnceLock;

use async_channel::{Receiver, Sender};
use gpui_kit::Keystroke;

/// What happened to the registered combination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Pressed,
    Released,
}

/// A combination as Carbon registers it: a virtual key code and a modifier mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chord {
    key_code: u32,
    modifiers: u32,
}

const CMD_KEY: u32 = 1 << 8;
const SHIFT_KEY: u32 = 1 << 9;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;

/// Virtual key codes by the name GPUI gives a key.
// shortcut: codes are positions on the ANSI keyboard, so on Dvorak or AZERTY a letter
// registers the key in that letter's ANSI place; map through the layout if users ask.
const KEY_CODES: [(&str, u32); 68] = [
    ("a", 0x00),
    ("s", 0x01),
    ("d", 0x02),
    ("f", 0x03),
    ("h", 0x04),
    ("g", 0x05),
    ("z", 0x06),
    ("x", 0x07),
    ("c", 0x08),
    ("v", 0x09),
    ("b", 0x0B),
    ("q", 0x0C),
    ("w", 0x0D),
    ("e", 0x0E),
    ("r", 0x0F),
    ("y", 0x10),
    ("t", 0x11),
    ("1", 0x12),
    ("2", 0x13),
    ("3", 0x14),
    ("4", 0x15),
    ("6", 0x16),
    ("5", 0x17),
    ("=", 0x18),
    ("9", 0x19),
    ("7", 0x1A),
    ("-", 0x1B),
    ("8", 0x1C),
    ("0", 0x1D),
    ("]", 0x1E),
    ("o", 0x1F),
    ("u", 0x20),
    ("[", 0x21),
    ("i", 0x22),
    ("p", 0x23),
    ("l", 0x25),
    ("j", 0x26),
    ("'", 0x27),
    ("k", 0x28),
    (";", 0x29),
    ("\\", 0x2A),
    (",", 0x2B),
    ("/", 0x2C),
    ("n", 0x2D),
    ("m", 0x2E),
    (".", 0x2F),
    ("space", 0x31),
    ("escape", 0x35),
    ("`", 0x32),
    ("f1", 0x7A),
    ("f2", 0x78),
    ("f3", 0x63),
    ("f4", 0x76),
    ("f5", 0x60),
    ("f6", 0x61),
    ("f7", 0x62),
    ("f8", 0x64),
    ("f9", 0x65),
    ("f10", 0x6D),
    ("f11", 0x67),
    ("f12", 0x6F),
    ("f13", 0x69),
    ("f14", 0x6B),
    ("f15", 0x71),
    ("f16", 0x6A),
    ("f17", 0x40),
    ("f18", 0x4F),
    ("f19", 0x50),
];

/// The combination Carbon registers for `keystroke`, when its key has a code here.
pub(crate) fn chord(keystroke: &Keystroke) -> Option<Chord> {
    let (_, key_code) = KEY_CODES.iter().find(|(name, _)| *name == keystroke.key)?;
    let held = &keystroke.modifiers;
    let modifiers = [
        (held.platform, CMD_KEY),
        (held.shift, SHIFT_KEY),
        (held.alt, OPTION_KEY),
        (held.control, CONTROL_KEY),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(0, |mask, (_, bit)| mask | bit);
    Some(Chord {
        key_code: *key_code,
        modifiers,
    })
}

type OsStatus = i32;
type EventRef = *mut c_void;
type EventTargetRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventHandler = extern "C" fn(*mut c_void, EventRef, *mut c_void) -> OsStatus;

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

const NO_ERR: OsStatus = 0;
const EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const EVENT_HOT_KEY_PRESSED: u32 = 5;
const EVENT_HOT_KEY_RELEASED: u32 = 6;
const HOT_KEY_EXISTS: OsStatus = -9878;
const HOT_KEY_INVALID: OsStatus = -9879;
const SIGNATURE: u32 = u32::from_be_bytes(*b"hive");
const PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandler,
        type_count: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        handler_ref: *mut *mut c_void,
    ) -> OsStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: EventTargetRef,
        options: u32,
        hot_key: *mut EventHotKeyRef,
    ) -> OsStatus;
    fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OsStatus;
    fn GetEventKind(event: EventRef) -> u32;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OsStatus;
}

/// An edge of the combination registered under `id`.
pub(crate) type Event = (u32, Edge);

static EDGES: OnceLock<Sender<Event>> = OnceLock::new();

/// Starts listening for hot keys; every registered combination's edges arrive here.
/// Installs the handler once: a second call is refused.
pub(crate) fn listen() -> Result<Receiver<Event>, &'static str> {
    let (sender, receiver) = async_channel::unbounded();
    EDGES
        .set(sender)
        .map_err(|_| "The global shortcut listener is already installed")?;
    let types = [
        EventTypeSpec {
            event_class: EVENT_CLASS_KEYBOARD,
            event_kind: EVENT_HOT_KEY_PRESSED,
        },
        EventTypeSpec {
            event_class: EVENT_CLASS_KEYBOARD,
            event_kind: EVENT_HOT_KEY_RELEASED,
        },
    ];
    // SAFETY: the handler is a plain function that lives for the program; Carbon copies the
    // type list before returning. The handler ref is not needed: it is never removed.
    let status = unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            on_hot_key,
            types.len(),
            types.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if status != NO_ERR {
        tracing::error!(status, "installing the hot key handler failed");
        return Err("macOS refused the global shortcut listener");
    }
    Ok(receiver)
}

extern "C" fn on_hot_key(_: *mut c_void, event: EventRef, _: *mut c_void) -> OsStatus {
    // SAFETY: Carbon passes a live event for the duration of the call.
    let edge = match unsafe { GetEventKind(event) } {
        EVENT_HOT_KEY_PRESSED => Edge::Pressed,
        EVENT_HOT_KEY_RELEASED => Edge::Released,
        _ => return NO_ERR,
    };
    let mut id = EventHotKeyId {
        signature: 0,
        id: 0,
    };
    // SAFETY: a hot key event carries its id as the direct object; Carbon writes at most
    // the size given into `id`.
    let status = unsafe {
        GetEventParameter(
            event,
            PARAM_DIRECT_OBJECT,
            TYPE_HOT_KEY_ID,
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != NO_ERR || id.signature != SIGNATURE {
        return NO_ERR;
    }
    // A closed receiver means the application is exiting.
    if let Some(edges) = EDGES.get() {
        let _ = edges.try_send((id.id, edge));
    }
    NO_ERR
}

/// A registered combination; dropping it gives the combination back to other apps.
pub(crate) struct Registration(EventHotKeyRef);

/// Registers `chord` under `id`; its edges go to the receiver [`listen`] returned. The error
/// is for the user.
pub(crate) fn register(chord: Chord, id: u32) -> Result<Registration, &'static str> {
    let mut hot_key = std::ptr::null_mut();
    // SAFETY: Carbon writes the reference before returning; the id is copied.
    let status = unsafe {
        RegisterEventHotKey(
            chord.key_code,
            chord.modifiers,
            EventHotKeyId {
                signature: SIGNATURE,
                id,
            },
            GetApplicationEventTarget(),
            0,
            &mut hot_key,
        )
    };
    match status {
        NO_ERR => Ok(Registration(hot_key)),
        HOT_KEY_EXISTS => Err("Another app already uses this shortcut."),
        HOT_KEY_INVALID => Err("macOS does not allow this shortcut."),
        status => {
            tracing::warn!(status, "registering the global shortcut failed");
            Err("macOS refused this shortcut.")
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: the reference came from a successful registration and is dropped once.
        let status = unsafe { UnregisterEventHotKey(self.0) };
        if status != NO_ERR {
            tracing::warn!(status, "unregistering the global shortcut failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CMD_KEY, CONTROL_KEY, Chord, KEY_CODES, OPTION_KEY, SHIFT_KEY, chord};
    use gpui_kit::{Keystroke, OperatingSystem};

    fn keys(text: &str) -> Keystroke {
        Keystroke::parse_with_os(text, OperatingSystem::Mac).expect("valid keystroke")
    }

    #[test]
    fn a_combination_maps_to_its_key_code_and_every_held_modifier() {
        assert_eq!(
            chord(&keys("ctrl-space")),
            Some(Chord {
                key_code: 0x31,
                modifiers: CONTROL_KEY
            })
        );
        assert_eq!(
            chord(&keys("cmd-shift-alt-d")),
            Some(Chord {
                key_code: 0x02,
                modifiers: CMD_KEY | SHIFT_KEY | OPTION_KEY
            })
        );
        assert_eq!(chord(&keys("f5")).map(|chord| chord.modifiers), Some(0));
    }

    #[test]
    fn a_key_without_a_code_here_has_no_combination() {
        assert_eq!(chord(&keys("cmd-enter")), None);
        assert_eq!(chord(&keys("ctrl-left")), None);
    }

    #[test]
    fn every_key_and_every_code_is_listed_once() {
        for (ix, (name, code)) in KEY_CODES.iter().enumerate() {
            assert!(
                !KEY_CODES[..ix]
                    .iter()
                    .any(|(other, other_code)| other == name || other_code == code),
                "{name} or {code:#x} twice"
            );
        }
    }
}

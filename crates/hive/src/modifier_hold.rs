//! Holding one modifier key alone (Control, say) anywhere in macOS. Carbon hot keys need a
//! key besides the modifiers, so this listens to the keyboard through a listen-only event
//! tap, which macOS allows once Hive has Input Monitoring or Accessibility access.
//!
//! The tap only classifies events and `try_send`s a [`Signal`]; [`Tracker`] turns signals
//! into a dictation on the main thread, after the modifier has been held alone a moment, so
//! a quick ⌃C is never mistaken for one.

use std::ffi::c_void;
use std::time::Duration;

use async_channel::{Receiver, Sender};

/// How long the modifier is held alone before recording starts.
pub(crate) const HOLD_DELAY: Duration = Duration::from_millis(300);

const SESSION_EVENT_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const LISTEN_ONLY: u32 = 1;
const KEY_DOWN: u32 = 10;
const FLAGS_CHANGED: u32 = 12;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

const SHIFT: u64 = 0x0002_0000;
const CONTROL: u64 = 0x0004_0000;
const OPTION: u64 = 0x0008_0000;
const COMMAND: u64 = 0x0010_0000;
const FUNCTION: u64 = 0x0080_0000;
const MODIFIERS: u64 = SHIFT | CONTROL | OPTION | COMMAND | FUNCTION;

/// A modifier that can be held alone to dictate. Shift is left out: it is held for every
/// capital letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Modifier {
    Control,
    Option,
    Command,
    Function,
}

impl Modifier {
    /// The modifier GPUI names `key` when it is pressed and let go alone (`control`).
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key {
            "control" => Some(Self::Control),
            "alt" => Some(Self::Option),
            "platform" => Some(Self::Command),
            "function" => Some(Self::Function),
            _ => None,
        }
    }

    /// How macOS names the key.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Control => "⌃ Control",
            Self::Option => "⌥ Option",
            Self::Command => "⌘ Command",
            Self::Function => "fn",
        }
    }

    fn flag(self) -> u64 {
        match self {
            Self::Control => CONTROL,
            Self::Option => OPTION,
            Self::Command => COMMAND,
            Self::Function => FUNCTION,
        }
    }
}

/// What a keyboard event says about the watched modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    /// It is now held with no other modifier.
    Down,
    /// It is no longer held.
    Up,
    /// Another modifier is held with it.
    Interrupted,
    /// A regular key arrived carrying the flag. macOS also puts Fn on arrow keys.
    KeyDown,
}

fn signal(modifier: Modifier, event_type: u32, flags: u64) -> Option<Signal> {
    let held = flags & modifier.flag() != 0;
    match event_type {
        KEY_DOWN if held => Some(Signal::KeyDown),
        FLAGS_CHANGED if !held => Some(Signal::Up),
        FLAGS_CHANGED if flags & MODIFIERS == modifier.flag() => Some(Signal::Down),
        FLAGS_CHANGED => Some(Signal::Interrupted),
        _ => None,
    }
}

/// What the dictation does after a signal or after [`HOLD_DELAY`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Start the delay; nothing else.
    Wait,
    /// Held alone long enough: record.
    Start,
    /// Let go after recording started: send.
    Send,
    /// Turned into a shortcut after recording started: drop what was recorded.
    Drop,
    /// Nothing to do, and a pending delay no longer counts.
    Nothing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Hold {
    #[default]
    Idle,
    Waiting,
    Recording,
    /// Part of a shortcut until it is let go.
    Spoiled,
}

/// Follows one modifier from press to release.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    hold: Hold,
}

impl Tracker {
    pub(crate) fn on(&mut self, signal: Signal) -> Step {
        let (hold, step) = match (self.hold, signal) {
            (Hold::Idle, Signal::Down) => (Hold::Waiting, Step::Wait),
            (Hold::Waiting, Signal::Down) => (Hold::Waiting, Step::Wait),
            (Hold::Recording, Signal::Up) => (Hold::Idle, Step::Send),
            (Hold::Idle, Signal::KeyDown) => (Hold::Idle, Step::Nothing),
            (Hold::Recording, Signal::Interrupted | Signal::KeyDown) => (Hold::Spoiled, Step::Drop),
            (Hold::Recording, Signal::Down) => (Hold::Recording, Step::Nothing),
            (_, Signal::Up) => (Hold::Idle, Step::Nothing),
            (_, Signal::Interrupted | Signal::KeyDown | Signal::Down) => {
                (Hold::Spoiled, Step::Nothing)
            }
        };
        self.hold = hold;
        step
    }

    /// [`HOLD_DELAY`] has passed since the last [`Step::Wait`].
    pub(crate) fn elapsed(&mut self) -> Step {
        if self.hold != Hold::Waiting {
            return Step::Nothing;
        }
        self.hold = Hold::Recording;
        Step::Start
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void,
        user_info: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGRequestListenEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRemoveSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRelease(object: *const c_void);
}

/// What the tap's callback reads; owned by [`Watch`].
struct Context {
    modifier: Modifier,
    signals: Sender<Signal>,
    /// Set right after the tap exists, so the callback can turn it back on.
    tap: std::cell::Cell<*mut c_void>,
}

extern "C" fn on_event(
    _proxy: *mut c_void,
    event_type: u32,
    event: *mut c_void,
    user_info: *mut c_void,
) -> *mut c_void {
    // SAFETY: `user_info` is the `Context` the `Watch` owns, and the tap is invalidated
    // before the `Watch` frees it.
    let context = unsafe { &*user_info.cast::<Context>() };
    if matches!(
        event_type,
        TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER_INPUT
    ) {
        // SAFETY: the tap lives as long as the context.
        unsafe { CGEventTapEnable(context.tap.get(), true) };
        return event;
    }
    // SAFETY: a keyboard event from the tap.
    let flags = unsafe { CGEventGetFlags(event) };
    if let Some(signal) = signal(context.modifier, event_type, flags) {
        let _ = context.signals.try_send(signal);
    }
    event
}

/// Watching a modifier; dropping it stops.
pub(crate) struct Watch {
    tap: *mut c_void,
    source: *mut c_void,
    context: *mut Context,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: created in `watch` on the main thread and released once here; the
        // invalidated tap calls back no more, so the context can be freed after it.
        unsafe {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), self.source, kCFRunLoopCommonModes);
            CFMachPortInvalidate(self.tap);
            CFRelease(self.source);
            CFRelease(self.tap);
            drop(Box::from_raw(self.context));
        }
    }
}

/// Starts watching `modifier` on the main run loop. Without the permission macOS refuses
/// the tap, and the first refusal asks the user for it. The error is for the user.
pub(crate) fn watch(modifier: Modifier) -> Result<(Watch, Receiver<Signal>), &'static str> {
    let (sender, receiver) = async_channel::bounded(16);
    let context = Box::into_raw(Box::new(Context {
        modifier,
        signals: sender,
        tap: std::cell::Cell::new(std::ptr::null_mut()),
    }));
    let mask = (1 << KEY_DOWN) | (1 << FLAGS_CHANGED);
    // SAFETY: the callback only reads the context, which outlives the tap (see `Watch`).
    let tap = unsafe {
        CGEventTapCreate(
            SESSION_EVENT_TAP,
            HEAD_INSERT,
            LISTEN_ONLY,
            mask,
            on_event,
            context.cast(),
        )
    };
    if tap.is_null() {
        // SAFETY: never shared: the tap was not created.
        drop(unsafe { Box::from_raw(context) });
        // SAFETY: takes nothing; macOS shows its own prompt the first time.
        unsafe { CGRequestListenEventAccess() };
        return Err("Allow Hive under Input Monitoring in System Settings, then come back.");
    }
    // SAFETY: the tap was just created; the source is added to the main run loop, where
    // GPUI's events run, and removed in `Watch::drop`.
    unsafe {
        (*context).tap.set(tap);
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        Ok((
            Watch {
                tap,
                source,
                context,
            },
            receiver,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        COMMAND, CONTROL, FLAGS_CHANGED, FUNCTION, KEY_DOWN, Modifier, SHIFT, Signal, Step,
        Tracker, signal,
    };

    #[test]
    fn the_default_hold_records_and_sends_only_when_fn_is_held_alone() {
        let settings = hive_core::dictation::Global::default();
        let key =
            crate::state::global_dictation::lone_modifier(settings.shortcut().unwrap()).unwrap();
        assert_eq!(key, Modifier::Function);
        let mut tracker = Tracker::default();
        let press = signal(key, FLAGS_CHANGED, FUNCTION).unwrap();
        let release = signal(key, FLAGS_CHANGED, 0).unwrap();
        // Arrow and function keys carry the Fn flag even without a physical Fn press.
        // They produce no modifier release before the next real hold.
        assert_eq!(
            tracker.on(signal(key, KEY_DOWN, FUNCTION).unwrap()),
            Step::Nothing
        );
        assert_eq!(tracker.on(press), Step::Wait);
        assert_eq!(
            tracker.on(signal(key, KEY_DOWN, FUNCTION).unwrap()),
            Step::Nothing
        );
        assert_eq!(tracker.elapsed(), Step::Nothing);
        tracker.on(release);
        assert_eq!(tracker.on(press), Step::Wait);
        assert_eq!(tracker.elapsed(), Step::Start);
        assert_eq!(tracker.on(release), Step::Send);
    }

    #[test]
    fn control_alone_is_down_and_joined_by_anything_is_a_shortcut() {
        let control = Modifier::Control;
        assert_eq!(signal(control, FLAGS_CHANGED, CONTROL), Some(Signal::Down));
        assert_eq!(signal(control, FLAGS_CHANGED, 0), Some(Signal::Up));
        assert_eq!(
            signal(control, FLAGS_CHANGED, CONTROL | SHIFT),
            Some(Signal::Interrupted)
        );
        assert_eq!(signal(control, KEY_DOWN, CONTROL), Some(Signal::KeyDown));
        // Typing without Control says nothing about it.
        assert_eq!(signal(control, KEY_DOWN, 0), None);
        assert_eq!(signal(control, FLAGS_CHANGED, COMMAND), Some(Signal::Up));
    }

    #[test]
    fn a_hold_records_only_after_the_delay_and_sends_on_release() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.on(Signal::Down), Step::Wait);
        assert_eq!(tracker.elapsed(), Step::Start);
        assert_eq!(tracker.on(Signal::Up), Step::Send);
        // A delay that runs out after the release starts nothing.
        assert_eq!(tracker.elapsed(), Step::Nothing);
    }

    #[test]
    fn a_quick_tap_or_shortcut_never_records() {
        let mut tracker = Tracker::default();
        tracker.on(Signal::Down);
        assert_eq!(tracker.on(Signal::Up), Step::Nothing);
        assert_eq!(tracker.elapsed(), Step::Nothing);

        tracker.on(Signal::Down);
        assert_eq!(tracker.on(Signal::Interrupted), Step::Nothing);
        assert_eq!(tracker.elapsed(), Step::Nothing);
        // ⌃⇧ let go of ⇧ leaves Control alone again: still a shortcut until it is let go.
        assert_eq!(tracker.on(Signal::Down), Step::Nothing);
        assert_eq!(tracker.elapsed(), Step::Nothing);
        assert_eq!(tracker.on(Signal::Up), Step::Nothing);
        assert_eq!(tracker.on(Signal::Down), Step::Wait);
    }

    #[test]
    fn a_shortcut_pressed_while_recording_drops_the_dictation() {
        let mut tracker = Tracker::default();
        tracker.on(Signal::Down);
        tracker.elapsed();
        assert_eq!(tracker.on(Signal::Interrupted), Step::Drop);
        assert_eq!(tracker.on(Signal::Up), Step::Nothing);
    }

    #[test]
    fn only_modifiers_gpui_reports_alone_can_be_held() {
        assert_eq!(Modifier::from_key("control"), Some(Modifier::Control));
        assert_eq!(Modifier::from_key("platform"), Some(Modifier::Command));
        assert_eq!(Modifier::from_key("shift"), None);
        assert_eq!(Modifier::from_key("a"), None);
    }
}

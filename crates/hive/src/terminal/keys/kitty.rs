//! Key encoding of the kitty keyboard protocol, for a program that turned on "disambiguate
//! escape codes": <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>. Claude Code asks for
//! it with alternate keys (flags 5), Codex with event types as well (flags 7).
//!
//! A key goes out as `CSI number ; modifiers u`, or under its old `CSI 1 ; modifiers A` and
//! `CSI number ; modifiers ~` names, so Shift+Enter (`CSI 13 ; 2 u`) no longer looks like
//! Enter and Ctrl+I no longer looks like Tab. Text is still left to the system's text input;
//! with event types on, the key that typed it is reported when it goes up.
//!
//! What macOS and GPUI keep from this encoder: a key is named by the character its layout
//! types, or by the Latin one a layout without Latin letters uses for shortcuts, so the
//! protocol's base-layout key is never sent; Shift arrives folded into punctuation, so
//! Ctrl+Shift+1 is Ctrl+`!`; the keypad and the lock keys cannot be told apart.
//!
// shortcut: "report all keys as escape codes" (8) and "report associated text" (16) are not
// honoured, since typed text comes from the text input and not from key events: a program that
// sets them still gets text as text, Enter, Tab and Backspace as their old bytes, and no word
// of a modifier key pressed alone. Honour them when a program Hive should run well needs them.

use super::{EventType, modifier_param};
use gpui_kit::Keystroke;
use hive_core::terminal::TermMode;

pub(super) fn to_bytes(
    keystroke: &Keystroke,
    event: EventType,
    mode: TermMode,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    let report_events = mode.contains(TermMode::REPORT_EVENT_TYPES);
    let release = event == EventType::Release;
    if release && !report_events {
        return None;
    }
    let (key, modifiers, terminator) = match functional_key(&keystroke.key) {
        Some((number, terminator)) => {
            let modifiers = modifier_param(keystroke.modifiers);
            // The protocol leaves these three as they were and without a release, so that a
            // shell is still usable after a program died with the protocol on.
            let unchanged: Option<&[u8]> = match keystroke.key.as_str() {
                "enter" => Some(b"\r"),
                "tab" => Some(b"\t"),
                "backspace" => Some(b"\x7f"),
                _ => None,
            };
            match unchanged {
                Some(_) if release => return None,
                Some(bytes) if modifiers == 1 => return Some(bytes.to_vec()),
                _ => (number.to_string(), modifiers, terminator),
            }
        }
        None => {
            let (key, modifiers) = text_key(keystroke, release, mode, option_as_meta)?;
            (key, modifiers, 'u')
        }
    };
    let event = match event {
        EventType::Repeat if report_events => ":2",
        EventType::Release => ":3",
        _ => "",
    };
    // A parameter that says nothing new is left out: `CSI A`, `CSI 27 u`.
    let sequence = match (key.as_str(), modifiers, event) {
        ("1", 1, "") => format!("\x1b[{terminator}"),
        (_, 1, "") => format!("\x1b[{key}{terminator}"),
        _ => format!("\x1b[{key};{modifiers}{event}{terminator}"),
    };
    Some(sequence.into_bytes())
}

/// The number and the final byte of a key that types no text.
fn functional_key(key: &str) -> Option<(u32, char)> {
    Some(match key {
        "escape" => (27, 'u'),
        "enter" => (13, 'u'),
        "tab" => (9, 'u'),
        "backspace" => (127, 'u'),
        "insert" => (2, '~'),
        "delete" => (3, '~'),
        "pageup" => (5, '~'),
        "pagedown" => (6, '~'),
        "up" => (1, 'A'),
        "down" => (1, 'B'),
        "right" => (1, 'C'),
        "left" => (1, 'D'),
        "home" => (1, 'H'),
        "end" => (1, 'F'),
        "f1" => (1, 'P'),
        "f2" => (1, 'Q'),
        // Not xterm's `CSI R`, which is also how a terminal reports the cursor position.
        "f3" => (13, '~'),
        "f4" => (1, 'S'),
        "f5" => (15, '~'),
        "f6" => (17, '~'),
        "f7" => (18, '~'),
        "f8" => (19, '~'),
        "f9" => (20, '~'),
        "f10" => (21, '~'),
        "f11" => (23, '~'),
        "f12" => (24, '~'),
        _ => {
            // F13 to F35 have numbers in the protocol's private range.
            let number: u32 = key.strip_prefix('f')?.parse().ok()?;
            ((13..=35).contains(&number)).then_some((57376 + number - 13, 'u'))?
        }
    })
}

/// The number field and the modifiers of a key that types text. Going down, it is sent when a
/// modifier keeps it from typing: Control always does, Option only as Meta. `None` leaves the
/// key to the text input, which is where a key alone or with Shift belongs. Going up, it is
/// always named: the text it typed said nothing of the key.
fn text_key(
    keystroke: &Keystroke,
    release: bool,
    mode: TermMode,
    option_as_meta: bool,
) -> Option<(String, u8)> {
    let mut mods = keystroke.modifiers;
    mods.alt &= option_as_meta || mods.control;
    if !release && !mods.control && !mods.alt {
        return None;
    }
    let key = match keystroke.key.as_str() {
        "space" => " ",
        key => key,
    };
    let mut chars = key.chars();
    let (Some(typed), None) = (chars.next(), chars.next()) else {
        return None;
    };
    // The number is the key without Shift. macOS folds Shift into a capital outside ASCII
    // ("Ö"), so a capital here means that Shift is down.
    let base = one_char(typed.to_lowercase(), typed);
    mods.shift |= base != typed;
    let shifted = one_char(base.to_uppercase(), base);
    let alternate = mods.shift && shifted != base && mode.contains(TermMode::REPORT_ALTERNATE_KEYS);
    let number = if alternate {
        format!("{}:{}", u32::from(base), u32::from(shifted))
    } else {
        u32::from(base).to_string()
    };
    Some((number, modifier_param(mods)))
}

/// A case mapping that is one character, or `otherwise`: "ß" has no one-character capital.
fn one_char(mut mapped: impl Iterator<Item = char>, otherwise: char) -> char {
    match (mapped.next(), mapped.next()) {
        (Some(c), None) => c,
        _ => otherwise,
    }
}

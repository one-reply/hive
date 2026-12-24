//! GPUI keystrokes → the byte sequences a terminal program expects: xterm's conventions, and
//! the kitty keyboard protocol once the program has asked for it.

use gpui_kit::{Keystroke, Modifiers};
use hive_core::terminal::TermMode;

mod kitty;

/// What a key event says about its key, in the kitty protocol's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventType {
    Press,
    /// The key is held and the system repeats it.
    Repeat,
    Release,
}

/// Bytes to write for a key event, or `None` when the key is not sent from here: `cmd-…`
/// shortcuts belong to the app, and text belongs to the system's text input.
///
/// Text is every printable key, alone, with Shift, or with an Option that composes. Left
/// alone, it reaches the input method — which is what turns a dead key and a letter into
/// one accented character, and kana into kanji — and comes back to the terminal's input
/// handler as finished text. Writing the key's own character here would send the bare accent.
///
/// `option_as_meta` makes Option a modifier instead: the key itself goes out after ESC, as
/// xterm's `metaSendsEscape` does, and nothing is composed.
///
/// A program that turned on the kitty protocol's "disambiguate escape codes" gets that
/// protocol's encoding, see [`kitty`]: there a release may be reported, of a text key too, so
/// the caller passes on only the release of a key whose press it saw. Every other program gets
/// xterm's encoding, in which a repeat is one more press and a release is not reported.
pub fn to_bytes(
    keystroke: &Keystroke,
    event: EventType,
    mode: TermMode,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    if mods.platform {
        return None;
    }
    if mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) {
        return kitty::to_bytes(keystroke, event, mode, option_as_meta);
    }
    if event == EventType::Release {
        return None;
    }
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let key = keystroke.key.as_str();

    // Keys with dedicated sequences.
    let special: Option<Vec<u8>> = match key {
        "enter" => Some(if mods.alt {
            b"\x1b\r".to_vec()
        } else if mods.shift {
            // xterm sends CR here too, which leaves a program no way to tell Shift+Enter from
            // Enter. LF is what Ctrl+J sends: a new line in the prompt of Claude Code and
            // Codex, and still Enter to a shell and to a program that reads a line, which
            // `ESC CR` (what Claude Code's `/terminal-setup` binds) is not.
            b"\n".to_vec()
        } else {
            b"\r".to_vec()
        }),
        "tab" => Some(if mods.shift {
            b"\x1b[Z".to_vec()
        } else {
            b"\t".to_vec()
        }),
        "escape" => Some(b"\x1b".to_vec()),
        "backspace" => Some(match (mods.control, mods.alt) {
            (true, _) => vec![0x08],
            (false, true) => vec![0x1b, 0x7f],
            _ => vec![0x7f],
        }),
        "space" if mods.control => Some(vec![0]),
        "up" => Some(cursor_key(b'A', app_cursor, mods)),
        "down" => Some(cursor_key(b'B', app_cursor, mods)),
        "right" => Some(cursor_key(b'C', app_cursor, mods)),
        "left" => Some(cursor_key(b'D', app_cursor, mods)),
        "home" => Some(cursor_key(b'H', app_cursor, mods)),
        "end" => Some(cursor_key(b'F', app_cursor, mods)),
        "insert" => Some(tilde_key(2, mods)),
        "delete" => Some(tilde_key(3, mods)),
        "pageup" => Some(tilde_key(5, mods)),
        "pagedown" => Some(tilde_key(6, mods)),
        "f1" => Some(ss3_or_csi(b'P', mods)),
        "f2" => Some(ss3_or_csi(b'Q', mods)),
        "f3" => Some(ss3_or_csi(b'R', mods)),
        "f4" => Some(ss3_or_csi(b'S', mods)),
        "f5" => Some(tilde_key(15, mods)),
        "f6" => Some(tilde_key(17, mods)),
        "f7" => Some(tilde_key(18, mods)),
        "f8" => Some(tilde_key(19, mods)),
        "f9" => Some(tilde_key(20, mods)),
        "f10" => Some(tilde_key(21, mods)),
        "f11" => Some(tilde_key(23, mods)),
        "f12" => Some(tilde_key(24, mods)),
        _ => None,
    };
    if special.is_some() {
        return special;
    }

    // ctrl-<x>: control characters.
    if mods.control {
        let mut chars = key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        let byte = match c.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '7' | '-' | '/' => 0x1f,
            '8' | '?' => 0x7f,
            '2' | '@' => 0,
            _ => return None,
        };
        return Some(if mods.alt {
            vec![0x1b, byte]
        } else {
            vec![byte]
        });
    }

    if option_as_meta && mods.alt {
        return meta_key(key, mods.shift).map(|key| {
            let mut bytes = vec![0x1b];
            bytes.extend_from_slice(key.as_bytes());
            bytes
        });
    }
    None
}

/// What Meta sends after ESC for `key`: the key as the layout has it without Option, in
/// upper case with Shift. Named keys other than Space have their own sequences above.
fn meta_key(key: &str, shift: bool) -> Option<String> {
    if key == "space" {
        return Some(" ".to_owned());
    }
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    Some(if shift {
        c.to_uppercase().collect()
    } else {
        c.to_string()
    })
}

/// xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
fn modifier_param(mods: Modifiers) -> u8 {
    1 + (mods.shift as u8) + ((mods.alt as u8) << 1) + ((mods.control as u8) << 2)
}

fn cursor_key(final_byte: u8, app_cursor: bool, mods: Modifiers) -> Vec<u8> {
    let m = modifier_param(mods);
    if m > 1 {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', final_byte]
    } else {
        vec![0x1b, b'[', final_byte]
    }
}

fn tilde_key(code: u8, mods: Modifiers) -> Vec<u8> {
    let m = modifier_param(mods);
    if m > 1 {
        format!("\x1b[{code};{m}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn ss3_or_csi(final_byte: u8, mods: Modifiers) -> Vec<u8> {
    let m = modifier_param(mods);
    if m > 1 {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else {
        vec![0x1b, b'O', final_byte]
    }
}

#[cfg(test)]
mod tests;

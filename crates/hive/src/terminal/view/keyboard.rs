//! The keyboard's side of a terminal: the keys it writes as sequences, and telling the
//! program when the keyboard comes and goes.

use super::{TerminalView, option_as_meta};
use crate::terminal::keys::{self, EventType};
use gpui_kit::{Context, KeyDownEvent, KeyUpEvent, Keystroke, Window};

impl TerminalView {
    /// Writes the keys that have a terminal sequence. A key left unhandled here goes on to
    /// the system's text input, which is how text is typed.
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The find bar sits inside this tile: what is typed there is not the program's.
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        // A `cmd-…` chord is the app's, and macOS does not say when its key goes up.
        if !keystroke.modifiers.platform && !self.held_keys.contains(&keystroke.key) {
            self.held_keys.push(keystroke.key.clone());
        }
        let key_event = if event.is_held {
            EventType::Repeat
        } else {
            EventType::Press
        };
        if self.send_key(keystroke, key_event, cx) {
            self.restart_cursor_blink(cx);
            self.stop_selection();
            cx.stop_propagation();
        }
    }

    /// Reports a key's release to a program that asked to hear of it, if the key went down
    /// here: one that went down in a palette since closed, or as a shortcut of the app, was
    /// never the program's.
    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let Some(held) = self.held_keys.iter().position(|key| *key == keystroke.key) else {
            return;
        };
        self.held_keys.swap_remove(held);
        // The input method took this key's press, so the program never saw it go down.
        if self.marked_text.is_none() {
            self.send_key(keystroke, EventType::Release, cx);
        }
    }

    /// Whether the key event had bytes to send to a running program.
    fn send_key(
        &mut self,
        keystroke: &Keystroke,
        event: EventType,
        cx: &mut Context<Self>,
    ) -> bool {
        let option_as_meta = option_as_meta(cx);
        self.session.update(cx, |session, cx| {
            let Some(terminal) = session.terminal().filter(|_| !session.exited) else {
                return false;
            };
            let bytes = keys::to_bytes(keystroke, event, terminal.mode(), option_as_meta);
            let sent = bytes.is_some();
            if let Some(bytes) = bytes {
                session.write_input(bytes, cx);
            }
            sent
        })
    }

    /// Whether the keyboard is on this terminal: its tile is focused and its window is the
    /// one in front.
    pub(super) fn has_keyboard(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window) && window.is_window_active()
    }

    /// The keyboard came to this terminal or left it, which a program may have asked to hear.
    pub(super) fn keyboard_moved(&mut self, window: &Window, cx: &mut Context<Self>) {
        let here = self.has_keyboard(window);
        if !here {
            // Their releases go to whatever has the keyboard now.
            self.held_keys.clear();
        }
        self.session
            .update(cx, |session, _| session.set_focused(here));
    }
}

#[cfg(test)]
mod tests;

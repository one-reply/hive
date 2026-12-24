//! Keys and focus as the window delivers them, to a program that speaks the kitty keyboard
//! protocol and to one that does not.

use super::super::TerminalView;
use crate::state::terminal_session::TerminalSession;
use crate::terminal::input::TerminalInputHandler;
use alacritty_terminal::vte::ansi::Processor;
use gpui_kit as gpui;
use gpui_kit::{
    AppContext as _, Entity, InputHandler as _, KeyDownEvent, KeyUpEvent, Keystroke,
    TestAppContext, VisualTestContext,
};
use hive_core::terminal::{Terminal, TerminalSize};

/// A focused terminal in the window in front.
fn setup(cx: &mut TestAppContext) -> (Entity<TerminalView>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
    let session = cx.new(|_| TerminalSession::for_test(terminal));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = TerminalView::with_session(session, None, window, cx);
        view.focus_handle.focus(window, cx);
        view
    });
    draw(cx);
    (view, cx)
}

/// A frame of the window in front: focus changes are reported between frames, and the
/// focused terminal registers its input handler while it paints.
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// What the program prints to turn a keyboard mode on.
fn program_prints(view: &Entity<TerminalView>, output: &[u8], cx: &mut VisualTestContext) {
    cx.read(|cx| {
        let session = view.read(cx).session.read(cx);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *session.terminal().unwrap().term().lock(), output);
    });
}

/// Everything the program has been sent.
fn written(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> String {
    cx.read(|cx| String::from_utf8(view.read(cx).session.read(cx).written.clone()).unwrap())
}

fn release(keystroke: &'static str, cx: &mut VisualTestContext) {
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(keystroke).unwrap(),
    });
}

#[gpui::test]
fn shift_enter_is_a_key_of_its_own_once_the_program_turns_the_protocol_on(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(written(&view, cx), "\n");

    // What Claude Code prints once the terminal has answered `CSI ? u`.
    program_prints(&view, b"\x1b[>5u", cx);
    cx.simulate_keystrokes("shift-enter enter");
    assert_eq!(written(&view, cx), "\n\x1b[13;2u\r");
    // It did not ask for event types.
    release("enter", cx);
    release("shift-enter", cx);
    assert_eq!(written(&view, cx), "\n\x1b[13;2u\r");
}

#[gpui::test]
fn a_key_going_up_is_reported_only_if_the_program_saw_it_go_down(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    // Codex: the protocol with event types.
    program_prints(&view, b"\x1b[>7u", cx);

    // These went down in a palette that has closed since, or as a shortcut of the app.
    release("escape", cx);
    release("k", cx);
    assert_eq!(written(&view, cx), "");

    cx.simulate_keystrokes("ctrl-c");
    // Control was let go first; the second event has no press to answer.
    release("c", cx);
    release("c", cx);
    assert_eq!(written(&view, cx), "\x1b[99;5u\x1b[99;1:3u");

    // A typed letter is text going down and a key going up.
    cx.simulate_keystrokes("a");
    release("a", cx);
    assert_eq!(written(&view, cx), "\x1b[99;5u\x1b[99;1:3ua\x1b[97;1:3u");
}

#[gpui::test]
fn a_key_the_input_method_took_or_the_keyboard_left_with_is_not_reported(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    program_prints(&view, b"\x1b[>7u", cx);

    // A dead key: it starts a composition, and the program has seen nothing yet.
    cx.simulate_event(KeyDownEvent {
        keystroke: Keystroke {
            key_char: Some("´".into()),
            ..Keystroke::parse("´").unwrap()
        },
        is_held: false,
        prefer_character_input: false,
    });
    cx.update(|window, cx| {
        TerminalInputHandler::new(view.clone(), None, None).replace_and_mark_text_in_range(
            None,
            "´",
            Some(1..1),
            window,
            cx,
        )
    });
    release("´", cx);
    assert_eq!(written(&view, cx), "");
    cx.update(|window, cx| {
        TerminalInputHandler::new(view.clone(), None, None).unmark_text(window, cx)
    });

    // Escape goes down here, then another app comes to the front and gets its release.
    cx.simulate_keystrokes("escape");
    cx.deactivate_window();
    draw(cx);
    release("escape", cx);
    assert_eq!(written(&view, cx), "\x1b[27u");
}

#[gpui::test]
fn the_program_has_the_keyboard_while_its_tile_is_focused_in_the_window_in_front(
    cx: &mut TestAppContext,
) {
    let (view, cx) = setup(cx);
    let has_keyboard = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let session = view.read(cx).session.read(cx);
            session.terminal().unwrap().term().lock().is_focused
        })
    };
    assert!(has_keyboard(cx));

    // Another app comes to the front, and this one comes back.
    cx.deactivate_window();
    assert!(!has_keyboard(cx));
    draw(cx);
    assert!(has_keyboard(cx));

    // Another tile, or a palette, takes the focus.
    cx.update(|window, cx| window.blur(cx));
    draw(cx);
    assert!(!has_keyboard(cx));
}

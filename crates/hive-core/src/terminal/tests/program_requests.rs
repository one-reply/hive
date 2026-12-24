//! What a program may ask of the terminal that holds it: to hear of focus changes and to put
//! text on the clipboard. And what it must not manage: to stop the terminal.

use super::*;

/// A program on a PTY with raw input and no echo, so what the terminal sends it reaches `head`
/// and not the screen; `tr` keeps the printed reply from being parsed as an escape sequence.
fn program(script: &str) -> Terminal {
    let mut command = std::process::Command::new("/bin/sh");
    command.args([
        "-c",
        &format!("stty -echo -icanon min 1; {script}; sleep 5"),
    ]);
    Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap()
}

#[test]
fn a_focus_change_is_reported_only_to_a_program_that_asked() {
    let asked = TermMode::FOCUS_IN_OUT | TermMode::ALT_SCREEN;
    assert_eq!(focus_report(asked, false, true), Some(&b"\x1b[I"[..]));
    assert_eq!(focus_report(asked, true, false), Some(&b"\x1b[O"[..]));
    // Nothing changed, so there is nothing to tell.
    assert_eq!(focus_report(asked, true, true), None);
    assert_eq!(focus_report(asked, false, false), None);
    // The program did not ask.
    assert_eq!(focus_report(TermMode::default(), false, true), None);
    assert_eq!(focus_report(TermMode::ALT_SCREEN, true, false), None);
}

#[test]
fn a_program_hears_focus_come_and_go_once_it_turns_reporting_on() {
    let terminal = program(
        r"printf ready; head -c 1 >/dev/null; printf '\033[?1004h'; head -c 6 | tr '\033' E",
    );
    wait_for(|| screen_text(&terminal).contains("ready"));
    // Not asked for yet: were these reported, the first `head` would take the report and
    // not the `x`, and the second would never read its six bytes.
    terminal.set_focused(true);
    terminal.set_focused(false);
    terminal.write(*b"x");
    wait_for(|| terminal.mode().contains(TermMode::FOCUS_IN_OUT));
    terminal.set_focused(true);
    terminal.set_focused(true);
    terminal.set_focused(false);
    wait_for(|| screen_text(&terminal).contains("readyE[IE[O"));
}

#[test]
fn a_program_can_put_text_on_the_clipboard_but_cannot_read_it() {
    // "first" and "second" for the clipboard, "selection" for the X11 primary selection, then
    // a request to read the clipboard and a status request: only the status is answered.
    let terminal = program(
        r"printf '\033]52;c;Zmlyc3Q=\007\033]52;c;c2Vjb25k\007\033]52;p;c2VsZWN0aW9u\007\033]52;c;?\007\033[5n'; head -c 4 | tr '\033' E",
    );
    wait_for(|| screen_text(&terminal).contains("E[0n"));
    assert_eq!(terminal.take_clipboard().as_deref(), Some("second"));
    assert_eq!(terminal.take_clipboard(), None);
}

#[test]
fn a_program_that_floods_the_keyboard_mode_stack_does_not_stop_the_terminal() {
    // One push more than `alacritty_terminal` has room for, then a status request: the thread
    // that reads the PTY is still there to answer it.
    let terminal = program(
        r"i=0; while [ $i -le 4096 ]; do printf '\033[>1u'; i=$((i+1)); done; printf '\033[5n'; head -c 4 | tr '\033' E",
    );
    wait_for(|| screen_text(&terminal).contains("E[0n"));
    assert!(terminal.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
}

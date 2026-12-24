use super::{Column, Point, TermMode, Terminal};
use crate::settings::{TERMINAL_SCROLLBACK_DEFAULT, clamp_terminal_scrollback};
use alacritty_terminal::grid::{Dimensions as _, Scroll};
use std::sync::atomic::{AtomicUsize, Ordering};

/// One setting serves every terminal, also those of pipeline steps that no window shows.
static SCROLLBACK: AtomicUsize = AtomicUsize::new(TERMINAL_SCROLLBACK_DEFAULT);

/// Sets how many lines of history terminals opened from now on keep, within the bounds of the
/// setting. Terminals already running keep theirs, so lowering it drops nothing.
pub fn set_scrollback(lines: usize) {
    SCROLLBACK.store(clamp_terminal_scrollback(lines), Ordering::Relaxed);
}

pub(super) fn scrollback() -> usize {
    SCROLLBACK.load(Ordering::Relaxed)
}

/// Keyboard modifiers held during a wheel event.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollModifiers {
    /// Bypass application mouse reporting and scroll the terminal history.
    pub shift: bool,
    /// Report the Alt/Meta modifier to the application.
    pub alt: bool,
    /// Report the Control modifier to the application.
    pub control: bool,
}

impl Terminal {
    /// Press and release for an unmodified left click on the application's live screen.
    /// Both reports are delivered together once the terminal has ruled out a selection drag.
    pub fn click_input(&self, point: Point<usize>) -> Option<Vec<u8>> {
        let term = self.term.lock();
        let mode = *term.mode();
        if !mode.intersects(TermMode::MOUSE_MODE)
            || term.grid().display_offset() != 0
            || point.line >= term.screen_lines()
            || point.column.0 >= term.columns()
        {
            return None;
        }
        let mut bytes = mouse_report(mode, point, 0, false)?;
        bytes.extend(mouse_report(mode, point, 0, true)?);
        Some(bytes)
    }

    /// Wheel reports for drag autoscroll in applications that own their history.
    /// Never falls back to arrow keys, which could edit a prompt or change a menu choice.
    pub fn selection_scroll_input(&self, lines: i32, point: Point<usize>) -> Option<Vec<u8>> {
        let term = self.term.lock();
        if lines == 0 || !term.mode().intersects(TermMode::MOUSE_MODE) {
            return None;
        }
        let point = Point::new(
            point.line.min(term.screen_lines() - 1),
            Column(point.column.0.min(term.columns() - 1)),
        );
        let button = if lines > 0 { 64 } else { 65 };
        let bytes = mouse_report(*term.mode(), point, button, false)?;
        Some(bytes.repeat((lines.unsigned_abs() as usize).min(term.screen_lines())))
    }

    /// Scroll history or return wheel input for the caller's PTY input queue.
    /// Positive `lines` means up; `point` is a zero-based viewport cell.
    pub fn scroll_wheel(
        &self,
        lines: i32,
        point: Point<usize>,
        modifiers: ScrollModifiers,
    ) -> Option<Vec<u8>> {
        if lines == 0 {
            return None;
        }
        let mut term = self.term.lock();
        let mode = *term.mode();
        if modifiers.shift || !mode.intersects(TermMode::MOUSE_MODE | TermMode::ALT_SCREEN) {
            term.scroll_display(Scroll::Delta(lines));
            return None;
        }
        let bytes = if mode.intersects(TermMode::MOUSE_MODE) {
            let point = Point::new(
                point.line.min(term.screen_lines() - 1),
                Column(point.column.0.min(term.columns() - 1)),
            );
            let button = if lines > 0 { 64 } else { 65 };
            let button = button + u8::from(modifiers.alt) * 8 + u8::from(modifiers.control) * 16;
            mouse_report(mode, point, button, false)?
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            vec![
                0x1b,
                if mode.contains(TermMode::APP_CURSOR) {
                    b'O'
                } else {
                    b'['
                },
                if lines > 0 { b'A' } else { b'B' },
            ]
        } else {
            return None;
        };
        // A single gesture event must not allocate an unbounded PTY write.
        Some(bytes.repeat((lines.unsigned_abs() as usize).min(term.screen_lines())))
    }
}

fn mouse_report(
    mode: TermMode,
    point: Point<usize>,
    button: u8,
    released: bool,
) -> Option<Vec<u8>> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if released { 'm' } else { 'M' };
        return Some(
            format!(
                "\x1b[<{button};{};{}{suffix}",
                point.column.0 + 1,
                point.line + 1
            )
            .into_bytes(),
        );
    }
    let utf8 = mode.contains(TermMode::UTF8_MOUSE);
    let limit = if utf8 { 2015 } else { 223 };
    if point.column.0 >= limit || point.line >= limit {
        return None;
    }
    let button = if released { 3 } else { button };
    let mut bytes = vec![0x1b, b'[', b'M', button + 32];
    for coordinate in [point.column.0, point.line] {
        let encoded = coordinate as u32 + 33;
        if utf8 {
            let character = char::from_u32(encoded).expect("mouse coordinate is below 2048");
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            bytes.push(encoded as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::TerminalSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn terminal_with_output(output: &str) -> Terminal {
        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(300, 4)).unwrap();
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *terminal.term.lock(), output.as_bytes());
        terminal
    }

    #[test]
    fn left_clicks_use_the_requested_encoding_and_only_live_cells() {
        let point = Point::new(1, Column(4));
        let legacy = terminal_with_output("\x1b[?1000h");
        assert_eq!(
            legacy.click_input(point).as_deref(),
            Some(&b"\x1b[M %\"\x1b[M#%\""[..])
        );
        assert_eq!(legacy.click_input(Point::new(1, Column(223))), None);

        let utf8 = terminal_with_output("\x1b[?1002h\x1b[?1005h");
        assert_eq!(
            utf8.click_input(Point::new(0, Column(222))).as_deref(),
            Some("\x1b[M ÿ!\x1b[M#ÿ!".as_bytes())
        );

        let sgr = terminal_with_output("1\r\n2\r\n3\r\n4\r\n5\x1b[?1003h\x1b[?1006h");
        assert_eq!(
            sgr.click_input(point).as_deref(),
            Some(&b"\x1b[<0;5;2M\x1b[<0;5;2m"[..])
        );
        assert_eq!(sgr.click_input(Point::new(4, Column(0))), None);
        sgr.scroll(1);
        assert_eq!(sgr.click_input(point), None);
        assert_eq!(terminal_with_output("\x1b[?1006h").click_input(point), None);
    }

    #[test]
    fn wheel_reports_take_priority_over_alternate_screen_arrows() {
        for tracking in [1000, 1002, 1003] {
            let terminal =
                terminal_with_output(&format!("\x1b[?1049h\x1b[?{tracking}h\x1b[?1006h"));
            assert_eq!(
                terminal.scroll_wheel(2, Point::new(2, Column(10)), ScrollModifiers::default()),
                Some(b"\x1b[<64;11;3M\x1b[<64;11;3M".to_vec())
            );
        }
    }

    #[test]
    fn selection_autoscroll_reports_wheels_even_after_application_redraw_clears_selection() {
        let terminal = terminal_with_output("\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        let point = Point::new(2, Column(10));
        assert_eq!(terminal.selected_text(), None);
        assert_eq!(
            terminal.selection_scroll_input(2, point),
            Some(b"\x1b[<64;11;3M".repeat(2))
        );
        assert_eq!(
            terminal.selection_scroll_input(-1, point),
            Some(b"\x1b[<65;11;3M".to_vec())
        );
        assert_eq!(terminal.selection_scroll_input(0, point), None);
        assert_eq!(
            terminal.selection_scroll_input(i32::MIN, Point::new(usize::MAX, Column(usize::MAX))),
            Some(b"\x1b[<65;300;4M".repeat(4))
        );
    }

    #[test]
    fn selection_autoscroll_never_sends_arrows_or_input_to_a_shell() {
        for output in ["", "\x1b[?1049h", "\x1b[?1049h\x1b[?1000h\x1b[?1000l"] {
            let terminal = terminal_with_output(output);
            assert_eq!(
                terminal.selection_scroll_input(1, Point::new(0, Column(0))),
                None
            );
        }
    }

    #[test]
    fn normal_screen_mouse_reporting_preserves_viewport_coordinates_and_modifiers() {
        let terminal = terminal_with_output("1\r\n2\r\n3\r\n4\r\n5\x1b[?1000h\x1b[?1006h");
        terminal.scroll(1);
        assert_eq!(
            terminal.scroll_wheel(
                -1,
                Point::new(1, Column(299)),
                ScrollModifiers {
                    alt: true,
                    control: true,
                    ..Default::default()
                }
            ),
            Some(b"\x1b[<89;300;2M".to_vec())
        );
        assert_eq!(terminal.term.lock().grid().display_offset(), 1);
    }

    #[test]
    fn shift_wheel_reads_history_without_sending_application_input() {
        let terminal = terminal_with_output("1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[?1000h");
        let modifiers = ScrollModifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            terminal.scroll_wheel(2, Point::new(0, Column(0)), modifiers),
            None
        );
        assert_eq!(terminal.term.lock().grid().display_offset(), 2);
        assert_eq!(
            terminal.scroll_wheel(-1, Point::new(0, Column(0)), modifiers),
            None
        );
        assert_eq!(terminal.term.lock().grid().display_offset(), 1);
    }

    #[test]
    fn alternate_scroll_respects_application_cursor_mode_and_disable_sequence() {
        let point = Point::new(0, Column(0));
        let modifiers = ScrollModifiers::default();
        let normal = terminal_with_output("\x1b[?1049h");
        assert_eq!(
            normal.scroll_wheel(1, point, modifiers),
            Some(b"\x1b[A".to_vec())
        );
        let application = terminal_with_output("\x1b[?1049h\x1b[?1h");
        assert_eq!(
            application.scroll_wheel(-1, point, modifiers),
            Some(b"\x1bOB".to_vec())
        );
        let disabled = terminal_with_output("\x1b[?1049h\x1b[?1007l");
        assert_eq!(disabled.scroll_wheel(1, point, modifiers), None);
    }

    #[test]
    fn legacy_and_utf8_reports_respect_protocol_coordinate_limits() {
        let point = Point::new(2, Column(10));
        assert_eq!(
            mouse_report(TermMode::NONE, point, 64, false),
            Some(b"\x1b[M`+#".to_vec())
        );
        assert_eq!(
            mouse_report(TermMode::NONE, Point::new(0, Column(222)), 65, false),
            Some(b"\x1b[Ma\xff!".to_vec())
        );
        assert_eq!(
            mouse_report(TermMode::NONE, Point::new(0, Column(223)), 64, false),
            None
        );
        assert_eq!(
            mouse_report(TermMode::UTF8_MOUSE, Point::new(0, Column(222)), 64, false),
            Some("\x1b[M`ÿ!".as_bytes().to_vec())
        );
        assert_eq!(
            mouse_report(TermMode::UTF8_MOUSE, Point::new(0, Column(2014)), 64, false),
            Some("\x1b[M`\u{7ff}!".as_bytes().to_vec())
        );
        assert_eq!(
            mouse_report(TermMode::UTF8_MOUSE, Point::new(2015, Column(0)), 64, false),
            None
        );
    }

    #[test]
    fn clamps_stale_geometry_and_bounds_large_input_batches() {
        let terminal = terminal_with_output("\x1b[?1000h\x1b[?1006h");
        let point = Point::new(usize::MAX, Column(usize::MAX));
        let modifiers = ScrollModifiers::default();
        assert_eq!(
            terminal.scroll_wheel(i32::MIN, point, modifiers),
            Some(b"\x1b[<65;300;4M".repeat(4))
        );
        assert_eq!(terminal.scroll_wheel(0, point, modifiers), None);
        let shell = terminal_with_output("1\r\n2\r\n3\r\n4\r\n5");
        assert_eq!(shell.scroll_wheel(1, point, modifiers), None);
        assert_eq!(shell.term.lock().grid().display_offset(), 1);
    }

    #[test]
    fn a_new_terminal_keeps_the_configured_history_and_a_running_one_is_left_alone() {
        let lines = "x\r\n".repeat(3_000);
        let before = terminal_with_output(&lines);
        set_scrollback(1);
        let after = terminal_with_output(&lines);
        set_scrollback(TERMINAL_SCROLLBACK_DEFAULT);
        assert_eq!(after.term.lock().grid().history_size(), 1_000);
        assert_eq!(before.term.lock().grid().history_size(), 2_997);
    }
}

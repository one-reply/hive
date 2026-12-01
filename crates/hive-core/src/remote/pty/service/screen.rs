use crate::program_status::{Blocker, ProgramState, Scanner, Signal};
use rustix::termios::Winsize;
use std::{net::Shutdown, num::NonZeroU16, os::unix::net::UnixStream, sync::mpsc::SyncSender};

/// Bound the screen and replay memory even if a corrupt client reports a 65535x65535 terminal.
const MAX_ROWS: u16 = 240;
const MAX_COLS: u16 = 512;
const SCROLLBACK: usize = 1000;

pub(super) struct Screen {
    parser: vt100::Parser,
    scanner: Scanner,
    status: Option<ProgramState>,
    generation: u64,
    client: Option<Client>,
}
struct Client {
    socket: UnixStream,
    output: SyncSender<Vec<u8>>,
    drained: std::sync::mpsc::Receiver<()>,
}
impl Screen {
    pub(super) fn new() -> Self {
        Self {
            parser: vt100::Parser::new(
                vt100::Parser::DEFAULT_ROWS,
                vt100::Parser::DEFAULT_COLS,
                SCROLLBACK,
            ),
            scanner: Scanner::default(),
            status: None,
            generation: 0,
            client: None,
        }
    }

    pub(super) fn resize(&mut self, rows: u16, cols: u16) -> Winsize {
        let rows = NonZeroU16::new(rows.clamp(1, MAX_ROWS)).expect("clamped to at least one");
        let cols = NonZeroU16::new(cols.clamp(2, MAX_COLS)).expect("clamped to at least two");
        self.parser.set_size(rows, cols);
        Winsize {
            ws_row: rows.get(),
            ws_col: cols.get(),
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }

    pub(super) fn output(&mut self, bytes: &[u8]) -> bool {
        self.parser.process(bytes);
        let mut query = false;
        self.scanner.feed(bytes, |signal| match signal {
            Signal::Report(state) => self.status = Some(state),
            Signal::Query => query = true,
        });
        if let Some(client) = &self.client
            && client.output.try_send(bytes.to_vec()).is_err()
        {
            self.disconnect();
        }
        query && self.client.is_none()
    }

    fn disconnect(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = client.socket.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn finish(&mut self) -> Option<std::sync::mpsc::Receiver<()>> {
        self.client.take().map(|client| client.drained)
    }
    pub(super) fn attached(&self, generation: u64) -> bool {
        self.client.is_some() && self.generation == generation
    }
    pub(super) fn detach(&mut self, generation: u64) {
        if self.attached(generation) {
            self.disconnect();
        }
    }

    pub(super) fn attach(
        &mut self,
        socket: UnixStream,
        sender: SyncSender<Vec<u8>>,
        drained: std::sync::mpsc::Receiver<()>,
    ) -> (u64, Vec<u8>) {
        self.disconnect();
        self.generation += 1;
        self.client = Some(Client {
            socket,
            output: sender,
            drained,
        });
        (self.generation, self.snapshot())
    }

    // Reconstruct from cells, never replay old keystrokes, program queries or clipboard escapes.
    fn snapshot(&self) -> Vec<u8> {
        let mut screen = self.parser.screen().clone();
        let (height, width) = screen.size();
        let mut result = String::new();
        if screen.alternate_screen() {
            result.push_str("\x1b[?1049h");
        }
        let mut remaining = screen.scrollback_len();
        while remaining != 0 {
            screen.set_scrollback(remaining);
            let take = remaining.min(usize::from(height.get()));
            for line in screen.rows(0, width.get()).take(take) {
                result.push_str(&line);
                result.push_str("\r\n");
            }
            remaining -= take;
        }
        if screen.scrollback() != 0 {
            // Advance the replayed lines into local history before painting the live screen.
            for _ in 1..height.get() {
                result.push_str("\r\n");
            }
            screen.set_scrollback(0);
        }
        result.push_str(&screen.state_formatted());
        if let Some(state) = self.status {
            let state = match state {
                ProgramState::Idle => "idle",
                ProgramState::Working => "working",
                ProgramState::Done => "done",
                ProgramState::Clear => "clear",
                ProgramState::Error => "error",
                ProgramState::Blocked(None) => "blocked",
                ProgramState::Blocked(Some(Blocker::Permission)) => "blocked:kind=permission",
                ProgramState::Blocked(Some(Blocker::Question)) => "blocked:kind=question",
                ProgramState::Blocked(Some(Blocker::Auth)) => "blocked:kind=auth",
            };
            result.push_str("\x1b]7501;state=");
            result.push_str(state);
            result.push('\u{7}');
        }
        result.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reattach_restores_styled_tui_and_status_without_replaying_queries() {
        let mut state = Screen::new();
        assert!(state.output(b"\x1b[?1049h\x1b[31mhello \xe7\x95\x8c\x1b]7501;?\x07\x1b]7501;state=blocked:kind=question\x07"));
        let replay = state.snapshot();
        let mut restored = vt100::Parser::default();
        restored.process(&replay);
        assert!(restored.screen().alternate_screen());
        assert_eq!(restored.screen().contents(), "hello 界");
        assert_eq!(
            restored.screen().cell(0, 0).unwrap().fgcolor(),
            state.parser.screen().cell(0, 0).unwrap().fgcolor()
        );
        let replay = String::from_utf8(replay).unwrap();
        assert!(replay.contains("7501;state=blocked:kind=question"));
        assert!(!replay.contains("7501;?"));
    }
}

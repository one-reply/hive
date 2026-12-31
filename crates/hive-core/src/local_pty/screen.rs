//! What an owner on this Mac keeps of its job's screen: a terminal of the same kind the pane
//! draws with, which also answers the job's queries while no pane is attached.

use super::snapshot;
use crate::program_status::{self, ProgramState, QUERY_REPLY, Scanner, Signal};
use crate::pty_server::{Attachment, Mirror, REPLY_BATCH, Running};
use crate::terminal::{self, KeyboardStackGuard, TerminalSize};
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{CursorStyle, Processor};
use rustix::process::Pid;
use rustix::termios::{QueueSelector, Winsize, tcflush};
use std::fs::File;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard};

/// Lines an owner keeps for the pane that attaches next.
const SCROLLBACK: usize = 2000;
/// Bound the screen's memory even if a corrupt client reports a 65535x65535 terminal.
const MAX_ROWS: u16 = 500;
const MAX_COLS: u16 = 1000;

pub(super) struct Screen {
    term: Term<Replies>,
    parser: Processor,
    keyboard: KeyboardStackGuard,
    scanner: Scanner,
    status: Option<ProgramState>,
    foreground: Option<Pid>,
    replies: Replies,
    attachment: Attachment,
}

/// What the terminal said back while parsing: answers for the job and the title it set.
#[derive(Clone)]
struct Replies(Arc<Mutex<Said>>);

struct Said {
    answers: Vec<u8>,
    title: Option<String>,
    size: TerminalSize,
}

impl Said {
    fn answer(&mut self, bytes: &[u8]) {
        // Keep only whole escape sequences when a program floods us with queries.
        if bytes.len() <= REPLY_BATCH - self.answers.len() {
            self.answers.extend_from_slice(bytes);
        }
    }
}

impl Replies {
    fn lock(&self) -> MutexGuard<'_, Said> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        let mut said = self.lock();
        match event {
            Event::PtyWrite(text) => said.answer(text.as_bytes()),
            Event::ColorRequest(index, format) => {
                if let Some(color) = terminal::reported_color(index) {
                    said.answer(format(color).as_bytes());
                }
            }
            Event::TextAreaSizeRequest(format) => {
                let size = said.size;
                let reply = format(WindowSize {
                    num_lines: size.rows,
                    num_cols: size.cols,
                    cell_width: size.cell_width,
                    cell_height: size.cell_height,
                });
                said.answer(reply.as_bytes());
            }
            Event::Title(title) => said.title = Some(title),
            Event::ResetTitle => said.title = None,
            // The attached pane hears rings and takes clipboard text from the output itself.
            _ => {}
        }
    }
}

impl Screen {
    pub(super) fn new() -> Self {
        let size = TerminalSize::new(80, 24);
        let replies = Replies(Arc::new(Mutex::new(Said {
            answers: Vec::new(),
            title: None,
            size,
        })));
        Self {
            term: Term::new(config(), &size, replies.clone()),
            parser: Processor::new(),
            keyboard: KeyboardStackGuard::default(),
            scanner: Scanner::default(),
            status: None,
            foreground: None,
            replies,
            attachment: Attachment::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn term(&self) -> &Term<impl EventListener + use<>> {
        &self.term
    }

    #[cfg(test)]
    pub(super) fn title(&self) -> Option<String> {
        self.replies.lock().title.clone()
    }
}

/// What the pane's own terminal is set to, apart from how much it scrolls back.
fn config() -> Config {
    Config {
        scrolling_history: SCROLLBACK,
        default_cursor_style: CursorStyle {
            blinking: true,
            ..Default::default()
        },
        kitty_keyboard: true,
        ..Default::default()
    }
}

impl Mirror for Screen {
    const LOCAL: bool = true;

    fn attachment(&mut self) -> &mut Attachment {
        &mut self.attachment
    }

    fn foreground(&mut self, group: Option<Pid>) {
        if self.foreground != group {
            self.foreground = group;
            self.status = None;
            self.scanner = Scanner::default();
        }
    }

    fn output(&mut self, bytes: &[u8]) -> Vec<u8> {
        // Ahead of the parser's replies to the same output, the order a probing program expects.
        let (status, replies) = (&mut self.status, &self.replies);
        self.scanner.feed(bytes, |signal| match signal {
            Signal::Report(state) => *status = Some(state),
            Signal::Query => replies.lock().answer(QUERY_REPLY),
            // The attached pane reads the sequence itself in the output it is sent.
            Signal::Notify => {}
        });
        let mut parsed = bytes.to_vec();
        self.keyboard.filter(&mut parsed);
        self.parser.advance(&mut self.term, &parsed);
        let answers = std::mem::take(&mut self.replies.lock().answers);
        if self.attachment.is_attached() {
            Vec::new()
        } else {
            answers
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) -> Winsize {
        let size = TerminalSize::new(cols.min(MAX_COLS), rows.min(MAX_ROWS));
        self.term.resize(size);
        self.replies.lock().size = size;
        Winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.cols.saturating_mul(size.cell_width),
            ws_ypixel: size.rows.saturating_mul(size.cell_height),
        }
    }

    fn snapshot(&mut self) -> Vec<u8> {
        // A synchronized update holds output back from the grid until it ends.
        if self.parser.sync_bytes_count() > 0 {
            self.parser.stop_sync(&mut self.term);
        }
        let title = self.replies.lock().title.clone();
        let mut result = snapshot::draw(&mut self.term, title.as_deref());
        if let Some(state) = self.status {
            result.extend_from_slice(program_status::report_sequence(state).as_bytes());
        }
        result
    }

    fn stop(shell: Pid, master: &File) {
        terminal::terminate_session(shell);
        // Darwin can keep a killed job in tty drain while its output is not read.
        if let Err(error) = tcflush(master, QueueSelector::IOFlush) {
            tracing::warn!(%error, "failed to flush a stopped terminal");
        }
    }

    fn other(
        _screen: &Mutex<Self>,
        _op: u8,
        _socket: UnixStream,
        _master: &File,
        _running: &Running,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown terminal operation",
        ))
    }
}

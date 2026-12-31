//! A PTY-backed terminal emulator: `alacritty_terminal`'s `Term` plus its I/O `EventLoop`
//! on a std thread. UI-agnostic — the caller reads the grid through [`Terminal::term`]
//! and gets change notifications through [`Terminal::events`].

use async_channel::Receiver;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

mod colors;
mod directory;
mod events;
mod keyboard_stack;
mod link;
pub mod paste;
mod process;
pub use crate::program_status;
mod pty;
mod scroll;
mod search;
mod selection;
pub use crate::terminal_activity::Activity;
pub use colors::{Palette, indexed, set_palette};
pub(crate) use colors::{current as current_palette, reported as reported_color};
pub use directory::working_directory;
use events::Publisher;
pub use events::TerminalUpdate;
pub(crate) use keyboard_stack::KeyboardStackGuard;
pub use link::{SourceLink, TerminalLink};
pub(crate) use process::{remove_inherited_agent_env, reset_signals, spawn_waiting};
pub use program_status::ProgramStatus;
pub(crate) use pty::terminate_session;
use pty::{Completion, ManagedPty};
pub use scroll::{ScrollModifiers, set_scrollback};
pub use search::{SearchQuery, SearchStep};

use alacritty_terminal::event::{
    Event as AlacEvent, EventListener, Notify as _, OnResize as _, WindowSize,
};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{ClipboardType, Config, Osc52, Term};

pub use alacritty_terminal::index::{Column, Line, Point, Side};
pub use alacritty_terminal::selection::SelectionType;
pub use alacritty_terminal::term::cell::{Cell, Flags};
pub use alacritty_terminal::term::{RenderableContent, TermMode, point_to_viewport};
pub use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    /// The live shell's directory could not be read.
    #[error("could not read working directory of shell {pid}: {source}")]
    Directory {
        /// Shell process id.
        pid: u32,
        /// Native process query failure.
        #[source]
        source: std::io::Error,
    },
    /// A step of starting the PTY and its process failed.
    #[error("failed to {operation}: {source}")]
    Pty {
        /// What was being done, such as "open a pty" or "start the process".
        operation: &'static str,
        /// The system's answer.
        #[source]
        source: std::io::Error,
    },
    #[error("failed to start terminal event loop: {0}")]
    EventLoop(#[source] std::io::Error),
}

impl TerminalError {
    fn pty(operation: &'static str) -> impl FnOnce(std::io::Error) -> Self {
        move |source| Self::Pty { operation, source }
    }
}

/// Grid dimensions in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl TerminalSize {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(2),
            rows: rows.max(1),
            cell_width: 8,
            cell_height: 16,
        }
    }

    fn window_size(self) -> WindowSize {
        WindowSize {
            num_cols: self.cols,
            num_lines: self.rows,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }
}

impl Dimensions for TerminalSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// Alacritty's listener: forwards the events the UI cares about over a channel, and answers
/// the ones that only need a PTY write (color and size requests) right here. Text a program
/// puts on the clipboard (OSC 52) waits in [`Terminal::take_clipboard`]; a program cannot
/// read the clipboard.
#[derive(Clone)]
pub struct Listener {
    events: Publisher,
    activity: Activity,
    program_status: ProgramStatus,
    clipboard: Arc<std::sync::Mutex<Option<String>>>,
    input: Arc<Mutex<Input>>,
    size: Arc<std::sync::Mutex<WindowSize>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: AlacEvent) {
        match event {
            AlacEvent::PtyWrite(text) => {
                self.write(text.into_bytes());
            }
            AlacEvent::TextAreaSizeRequest(format) => {
                let size = *self.size.lock().unwrap_or_else(|e| e.into_inner());
                self.write(format(size).into_bytes());
            }
            AlacEvent::ColorRequest(index, format) => {
                if let Some(color) = colors::reported(index) {
                    self.write(format(color).into_bytes());
                }
            }
            // macOS has the one clipboard: the X11 selections (`p`, `s`) are not it. The wakeup
            // that ends this read is what has the app collect the text.
            AlacEvent::ClipboardStore(ClipboardType::Clipboard, text) => {
                *self.clipboard.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
            }
            // A BEL of its own: the parser does not raise one that ends a sequence.
            AlacEvent::Bell => self.program_status.ring(),
            event => {
                // The event loop wakes the UI after every PTY read.
                if matches!(event, AlacEvent::Wakeup) {
                    self.activity.record_output();
                }
                self.events.send(event)
            }
        }
    }
}

impl Listener {
    fn write(&self, bytes: impl Into<std::borrow::Cow<'static, [u8]>>) {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = bytes.into();
        if input.reserve_reply(&bytes)
            && let Some(sender) = &input.sender
        {
            Notifier(sender.clone()).notify(bytes);
        }
    }
}

// Alacritty's channel and write list are unbounded. Only a successful PTY write
// frees space, even after the event loop has taken the bytes off the channel.
const REPLY_BUDGET: usize = 4096;

#[derive(Default)]
struct Input {
    sender: Option<EventLoopSender>,
    pending: usize,
    last_reply: Vec<u8>,
}

impl Input {
    fn reserve_reply(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() > REPLY_BUDGET.saturating_sub(self.pending)
            || (self.pending >= REPLY_BUDGET / 2 && self.last_reply == bytes)
        {
            return false;
        }
        self.pending += bytes.len();
        self.last_reply.clear();
        self.last_reply.extend_from_slice(bytes);
        true
    }
}

/// One shell session. Dropping it shuts the event loop down and hangs up the PTY.
pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    pty: Arc<Notifier>,
    input: Arc<Mutex<Input>>,
    events: Option<Receiver<TerminalUpdate>>,
    size: Arc<std::sync::Mutex<WindowSize>>,
    cwd: Option<PathBuf>,
    shell_pid: u32,
    activity: Activity,
    program_status: ProgramStatus,
    clipboard: Arc<std::sync::Mutex<Option<String>>>,
    control: TerminalControl,
    url_search: link::UrlSearch,
    source_search: link::UrlSearch,
}

impl Terminal {
    /// Spawn `shell` (the user's `$SHELL` as a login shell when `None`) in `cwd`.
    pub fn spawn(
        cwd: Option<&Path>,
        shell: Option<&str>,
        size: TerminalSize,
    ) -> Result<Terminal, TerminalError> {
        let command = process::command(cwd, shell)
            .map_err(TerminalError::pty("prepare the shell command"))?;
        Self::spawn_command(command, cwd, size)
    }

    /// The command [`Terminal::spawn`] runs for the user's login shell in `cwd`, for callers
    /// that add environment before [`Terminal::spawn_command`].
    pub fn shell_command(cwd: Option<&Path>) -> Result<std::process::Command, TerminalError> {
        process::command(cwd, None).map_err(TerminalError::pty("prepare the shell command"))
    }

    /// Spawn a prepared Host command as the foreground process of a fresh PTY.
    pub fn spawn_command(
        command: std::process::Command,
        cwd: Option<&Path>,
        size: TerminalSize,
    ) -> Result<Terminal, TerminalError> {
        let (child, file) = process::spawn(command, size.window_size())?;
        Self::start(child, file, cwd, size)
    }

    /// Runs the event loop over a process already started on the PTY behind `file`.
    fn start(
        child: std::process::Child,
        file: std::fs::File,
        cwd: Option<&Path>,
        size: TerminalSize,
    ) -> Result<Terminal, TerminalError> {
        let (events, rx) = Publisher::new();
        let completion = Arc::new(Completion::default());
        let window_size = size.window_size();
        let activity = Activity::default();
        let program_status = ProgramStatus::default();
        let listener = Listener {
            events: events.clone(),
            activity: activity.clone(),
            program_status: program_status.clone(),
            clipboard: Arc::default(),
            input: Arc::default(),
            size: Arc::new(std::sync::Mutex::new(window_size)),
        };

        let config = Config {
            scrolling_history: scroll::scrollback(),
            default_cursor_style: alacritty_terminal::vte::ansi::CursorStyle {
                blinking: true,
                ..Default::default()
            },
            // Programs that ask (`CSI ? u`) learn that they may switch the keyboard to the
            // kitty protocol; the app encodes the keys for the mode they then set.
            kitty_keyboard: true,
            // A program may put text on the clipboard; reading it stays refused, so nothing
            // on screen can take what the user copied elsewhere.
            osc52: Osc52::OnlyCopy,
            ..Default::default()
        };
        let term = Term::new(config, &size, listener.clone());
        let term = Arc::new(FairMutex::new(term));

        let shell_pid = child.id();
        let pty = ManagedPty::new(
            child,
            file,
            completion.clone(),
            events,
            listener.clone(),
            program_status.clone(),
        );
        // Drain on exit: the exit note can come before the last output is read, and Darwin
        // holds an exiting shell until that output is read.
        let event_loop = EventLoop::new(term.clone(), listener.clone(), pty, true, false)
            .map_err(TerminalError::EventLoop)?;
        let sender = event_loop.channel();
        listener
            .input
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sender = Some(sender.clone());
        drop(event_loop.spawn());
        let pty = Arc::new(Notifier(sender));
        let control = TerminalControl {
            sender: Arc::downgrade(&pty),
            completion,
        };

        Ok(Terminal {
            term,
            pty,
            input: listener.input,
            events: Some(rx),
            size: listener.size,
            cwd: cwd.map(Path::to_path_buf),
            shell_pid,
            activity,
            program_status,
            clipboard: listener.clipboard,
            control,
            url_search: link::UrlSearch::default(),
            source_search: link::UrlSearch::default(),
        })
    }

    /// The shared grid. Lock briefly; the reader thread needs it too.
    pub fn term(&self) -> &Arc<FairMutex<Term<Listener>>> {
        &self.term
    }

    /// Take the event receiver. Only the first call returns `Some`.
    pub fn events(&mut self) -> Option<Receiver<TerminalUpdate>> {
        self.events.take()
    }

    /// Shutdown handle that does not keep the terminal grid alive.
    pub fn control(&self) -> TerminalControl {
        self.control.clone()
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// Process id of the shell the PTY runs; its terminal's foreground job is what runs now.
    pub fn shell_pid(&self) -> u32 {
        self.shell_pid
    }

    /// Output/input timing, for telling a busy program from an idle one.
    pub fn activity(&self) -> Activity {
        self.activity.clone()
    }

    /// What the terminal's program told it about itself: OSC 7501 reports and rings.
    pub fn program_status(&self) -> ProgramStatus {
        self.program_status.clone()
    }

    /// Send bytes to the shell's stdin.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        self.activity.record_input();
        let bytes = bytes.into();
        // Keystrokes and pastes always get through, even at the reply limit.
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.pending += bytes.len();
        self.pty.notify(bytes);
    }

    pub fn resize(&mut self, size: TerminalSize) {
        let window_size = size.window_size();
        {
            let current = *self.size.lock().unwrap_or_else(|e| e.into_inner());
            if current.num_cols == window_size.num_cols
                && current.num_lines == window_size.num_lines
            {
                return;
            }
        }
        *self.size.lock().unwrap_or_else(|e| e.into_inner()) = window_size;
        // The program redraws to the new size; that output is not work.
        self.activity.record_input();
        self.term.lock().resize(size);
        Notifier(self.pty.0.clone()).on_resize(window_size);
    }

    pub fn size(&self) -> TerminalSize {
        let s = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        TerminalSize {
            cols: s.num_cols,
            rows: s.num_lines,
            cell_width: s.cell_width,
            cell_height: s.cell_height,
        }
    }

    /// Scroll the viewport through the scrollback by `lines` (positive = up / older).
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// Whether the cursor on screen is one that blinks: the program shows it, its style
    /// blinks, and the viewport has not scrolled it out of sight.
    pub fn has_blinking_cursor(&self) -> bool {
        let term = self.term.lock();
        let content = term.renderable_content();
        content.cursor.shape != CursorShape::Hidden
            && term.cursor_style().blinking
            && point_to_viewport(content.display_offset, content.cursor.point)
                .is_some_and(|point| point.line < term.screen_lines())
    }

    /// Text the program asked to put on the clipboard (OSC 52) since the last call: the
    /// latest, when it asked more than once.
    pub fn take_clipboard(&self) -> Option<String> {
        self.clipboard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Whether the user's keyboard is on this terminal. A program that asked for focus
    /// reports hears of every change.
    pub fn set_focused(&self, focused: bool) {
        let report = {
            let mut term = self.term.lock();
            let was_focused = std::mem::replace(&mut term.is_focused, focused);
            focus_report(*term.mode(), was_focused, focused)
        };
        if let Some(report) = report {
            self.write(report);
        }
    }
}

/// What a program that turned on focus reporting (DECSET 1004) is told when focus changes.
fn focus_report(mode: TermMode, was_focused: bool, focused: bool) -> Option<&'static [u8]> {
    (focused != was_focused && mode.contains(TermMode::FOCUS_IN_OUT)).then_some(if focused {
        b"\x1b[I"
    } else {
        b"\x1b[O"
    })
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.pty.0.send(Msg::Shutdown);
    }
}

/// Shutdown control independent of views and foreground task delivery.
#[derive(Clone)]
pub struct TerminalControl {
    sender: Weak<Notifier>,
    completion: Arc<Completion>,
}
impl TerminalControl {
    /// Request asynchronous teardown of this terminal's session.
    pub fn shutdown(&self) {
        if let Some(sender) = self.sender.upgrade() {
            let _ = sender.0.send(Msg::Shutdown);
        }
    }
    /// Whether the PTY and its child have been cleaned up.
    pub fn is_closed(&self) -> bool {
        self.completion.is_closed()
    }
    /// The child's exit code once [`TerminalControl::is_closed`]; `None` before that, when a
    /// signal ended it, or when Hive closed the pane while it ran.
    pub fn exit_code(&self) -> Option<i32> {
        self.completion.exit_code()
    }
    /// Blocking wait with an absolute deadline, used only during application shutdown or tests.
    pub fn wait_until(&self, deadline: Instant) -> bool {
        self.completion.wait_until(deadline)
    }
}

#[cfg(test)]
mod tests;

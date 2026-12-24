use super::telemetry;
use crate::program_status::{Blocker, ProgramState, QUERY_REPLY, Scanner, Signal};
use crate::{
    agent::{AgentKind, AgentStatus, hooks, launch::ResumeSession},
    pty_server::{Attachment, Mirror, Running},
    remote::pty::Signals,
    terminal_activity::Activity,
};
use rustix::process::{Pid, Signal as Unix};
use rustix::termios::Winsize;
use std::{
    fs::File, io, num::NonZeroU16, os::unix::net::UnixStream, sync::Mutex, thread, time::Duration,
};

/// Bound the screen and replay memory even if a corrupt client reports a 65535x65535 terminal.
const MAX_ROWS: u16 = 240;
const MAX_COLS: u16 = 512;
const SCROLLBACK: usize = 1000;

pub(super) struct Screen {
    parser: vt100::Parser,
    scanner: Scanner,
    status: Option<ProgramState>,
    foreground: Option<rustix::process::Pid>,
    activity: Activity,
    reported: Option<AgentStatus>,
    /// Reported turns since the PTY opened; never reset, so the Mac sees a turn that started
    /// and ended between two of its polls.
    turns: u32,
    conversation: Option<ResumeSession>,
    attachment: Attachment,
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
            foreground: None,
            activity: Activity::default(),
            reported: None,
            turns: 0,
            conversation: None,
            attachment: Attachment::default(),
        }
    }

    pub(super) fn hook(&mut self, report: hooks::Event) {
        if let Some(session) = report
            .session
            .and_then(|id| ResumeSession::new(AgentKind::ClaudeCode, &id))
        {
            self.conversation = Some(session);
        }
        if let Some(status) = report.status {
            record(&mut self.reported, &mut self.turns, Some(status));
        }
    }

    pub(super) fn observation(&self) -> (Signals, Option<ResumeSession>) {
        (
            Signals {
                reported: self.reported,
                streaming: self.activity.is_streaming(std::time::Instant::now()),
                turns: self.turns,
            },
            self.conversation.clone(),
        )
    }
}

impl Mirror for Screen {
    fn attachment(&mut self) -> &mut Attachment {
        &mut self.attachment
    }

    fn resize(&mut self, rows: u16, cols: u16) -> Winsize {
        self.activity.record_input();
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

    fn output(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.activity.record_output();
        self.parser.process(bytes);
        let mut query = false;
        self.scanner.feed(bytes, |signal| match signal {
            Signal::Report(state) => {
                self.status = Some(state);
                record(
                    &mut self.reported,
                    &mut self.turns,
                    AgentStatus::from_report(state),
                );
            }
            Signal::Query => query = true,
            // The Mac reads the sequence itself in the output it attaches to.
            Signal::Notify => {}
        });
        if query && !self.attachment.is_attached() {
            QUERY_REPLY.to_vec()
        } else {
            Vec::new()
        }
    }

    fn foreground(&mut self, group: Option<rustix::process::Pid>) {
        if self.foreground != group {
            self.foreground = group;
            self.status = None;
            self.scanner = Scanner::default();
            self.reported = None;
            self.conversation = None;
            self.activity = Activity::default();
        }
    }

    fn input(&self) {
        self.activity.record_input();
    }

    // Reconstruct from cells, never replay old keystrokes, program queries or clipboard escapes.
    fn snapshot(&mut self) -> Vec<u8> {
        let visible = self.parser.screen();
        let mut copy = vt100::Parser::default();
        copy.screen_mut().clone_from(visible);
        if visible.alternate_screen() {
            // Return to the shell in the copy so exiting the TUI later reveals its original screen.
            copy.process(b"\x1b[?1049l");
        }
        let screen = copy.screen_mut();
        let (height, width) = screen.size();
        let mut result = String::new();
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
        if visible.alternate_screen() {
            result.push_str("\x1b[?1049h");
            result.push_str(&visible.state_formatted());
        }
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

    fn stop(shell: Pid, master: &File) {
        let fg = rustix::termios::tcgetpgrp(master).ok();
        if let Some(fg) = fg.filter(|id| *id != shell) {
            let _ = rustix::process::kill_process_group(fg, Unix::HUP);
        }
        let _ = rustix::process::kill_process_group(shell, Unix::HUP);
        // Bound shutdown if the foreground application traps or ignores hangup.
        thread::sleep(Duration::from_millis(500));
        if let Some(fg) = fg.filter(|id| {
            *id != shell && rustix::process::getsid(Some(*id)).is_ok_and(|sid| sid == shell)
        }) {
            let _ = rustix::process::kill_process_group(fg, Unix::KILL);
        }
        let _ = rustix::process::kill_process_group(shell, Unix::KILL);
    }

    fn other(
        screen: &Mutex<Self>,
        op: u8,
        mut socket: UnixStream,
        master: &File,
        running: &Running,
    ) -> io::Result<()> {
        match op {
            telemetry::OBSERVE => telemetry::observe(&mut socket, master, screen, running),
            telemetry::HOOK => telemetry::accept_hook(&mut socket, master, screen),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown terminal operation",
            )),
        }
    }
}

/// Records `status`; a change to `working` starts a turn.
fn record(reported: &mut Option<AgentStatus>, turns: &mut u32, status: Option<AgentStatus>) {
    if status == Some(AgentStatus::Working) && *reported != status {
        *turns = turns.wrapping_add(1);
    }
    *reported = status;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_foreground_job_starts_without_its_predecessors_reports_or_output() {
        let mut screen = Screen::new();
        screen.foreground(Some(rustix::process::getpid()));
        screen.output(b"agent output");
        assert!(screen.observation().0.streaming);
        let question = br#"{"session_id":"c0de-1234","hook_event_name":"PreToolUse","tool_name":"AskUserQuestion"}"#;
        screen.hook(hooks::read_event(question.as_slice()).unwrap());
        assert_eq!(
            screen.observation().0.reported,
            Some(AgentStatus::WaitingInput)
        );
        screen.output(b"\x1b]7501;state=done\x07");
        assert_eq!(screen.observation().0.reported, Some(AgentStatus::Done));
        screen.foreground(None);
        let (signals, conversation) = screen.observation();
        assert!(!signals.streaming);
        assert_eq!(signals.reported, None);
        assert_eq!(conversation, None);
    }

    #[test]
    fn every_reported_start_of_work_counts_a_turn_across_foreground_jobs() {
        let mut screen = Screen::new();
        screen.output(b"\x1b]7501;state=working\x07");
        screen.output(b"\x1b]7501;state=working\x07");
        screen.output(b"\x1b]7501;state=idle\x07");
        assert_eq!(
            screen.observation().0.turns,
            1,
            "a repeated report is one turn"
        );
        screen.foreground(Some(rustix::process::getpid()));
        let working = br#"{"session_id":"c0de-1234","hook_event_name":"UserPromptSubmit"}"#;
        screen.hook(hooks::read_event(working.as_slice()).unwrap());
        assert_eq!(screen.observation().0.reported, Some(AgentStatus::Working));
        assert_eq!(screen.observation().0.turns, 2);
    }

    #[test]
    fn leaving_a_restored_fullscreen_program_reveals_the_previous_shell_and_scrollback() {
        let mut owner = Screen::new();
        owner.resize(4, 40);
        for line in 0..10 {
            owner.output(format!("shell line {line}\r\n").as_bytes());
        }
        let expected = owner.parser.screen().clone();
        owner.output(b"\x1b[?1049h\x1b[Hfullscreen process");
        let mut client = vt100::Parser::new(expected.size().0, expected.size().1, SCROLLBACK);
        client.process(&owner.snapshot());
        assert_eq!(client.screen().contents(), "fullscreen process");
        client.process(b"\x1b[?1049l");
        assert_eq!(client.screen().contents(), expected.contents());
        assert_eq!(
            client.screen().cursor_position(),
            expected.cursor_position()
        );
        assert_eq!(client.screen().scrollback_len(), expected.scrollback_len());
        client
            .screen_mut()
            .set_scrollback(expected.scrollback_len());
        assert!(client.screen().contents().starts_with("shell line 0"));
    }

    #[test]
    fn reattach_restores_styled_tui_and_status_without_replaying_queries() {
        let mut state = Screen::new();
        let reply = state.output(b"\x1b[?1049h\x1b[31mhello \xe7\x95\x8c\x1b]7501;?\x07\x1b]7501;state=blocked:kind=question\x07");
        assert_eq!(
            reply, QUERY_REPLY,
            "a detached query is answered by the owner"
        );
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

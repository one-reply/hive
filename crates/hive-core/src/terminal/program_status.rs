//! The Program Status Protocol (OSC 7501): a program tells its terminal that it is working,
//! done or waiting on the user, so Hive need not guess from output timing. Claude Code, Codex
//! and OpenCode emit it; Claude Code and OpenCode only after the terminal answers the support
//! query. Spec revision 0.4: <https://www.superlogical.com/rex/docs/build/program-status>.
//!
//! alacritty's parser drops unknown OSC sequences before its handler sees them, so the PTY
//! reader runs every chunk through a scanner of its own before the parser gets it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const INTRODUCER: &[u8] = b"\x1b]7501;";
/// Reports are a few dozen bytes; a longer one is noise or abuse, never something to buffer.
const MAX_PAYLOAD: usize = 4096;
/// Reports the app has not collected yet. The app drains every tick, so this only bounds a
/// program that floods reports while nobody looks.
#[cfg(any(feature = "desktop", test))]
const BACKLOG: usize = 64;

/// The answer to the support query: Hive understands every state and blocker kind.
pub(crate) const QUERY_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

/// What a program reported about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramState {
    /// At rest, waiting for the next instruction.
    Idle,
    /// Running.
    Working,
    /// Finished a piece of work the user has not looked at yet.
    Done,
    /// Cannot continue until the user acts; `None` when the program did not say why.
    Blocked(Option<Blocker>),
    /// Failed and stopped.
    Error,
    /// The program withdrew its status.
    Clear,
}

/// Why a program is blocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocker {
    Permission,
    Question,
    Auth,
}

/// One complete OSC 7501 sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Report(ProgramState),
    /// `OSC 7501 ; ?`: the program asks whether the terminal understands reports.
    Query,
}

/// Parses the payload between `OSC 7501 ;` and the terminator. Unknown keys and blocker kinds
/// are ignored so the protocol can grow; a report without a known state is dropped whole.
/// Only the root record counts: a report with an `id` describes a sub-task, such as one of
/// Claude Code's background agents, not the program in the pane.
pub(crate) fn parse(payload: &[u8]) -> Option<Signal> {
    let text = std::str::from_utf8(payload).ok()?;
    if text == "?" || text.starts_with("?:") {
        return Some(Signal::Query);
    }
    let (mut state, mut kind) = (None, None);
    for (key, value) in text.split(':').filter_map(|pair| pair.split_once('=')) {
        // A repeated key: the last value wins.
        match key {
            "state" => state = Some(value),
            "kind" => kind = Some(value),
            "id" => return None,
            _ => {}
        }
    }
    let state = match state? {
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "error" => ProgramState::Error,
        "clear" => ProgramState::Clear,
        "blocked" => ProgramState::Blocked(match kind {
            Some("permission") => Some(Blocker::Permission),
            Some("question") => Some(Blocker::Question),
            Some("auth") => Some(Blocker::Auth),
            _ => None,
        }),
        _ => return None,
    };
    Some(Signal::Report(state))
}

/// Finds OSC 7501 sequences in PTY output without consuming it. Fed chunk by chunk, so a
/// sequence split across reads is still found.
#[derive(Debug, Default)]
pub(crate) struct Scanner {
    /// Bytes of [`INTRODUCER`] matched so far; its full length while inside a payload.
    matched: usize,
    payload: Vec<u8>,
    /// The previous payload byte was ESC: `\` ends the sequence, anything else aborts it.
    escape: bool,
}

impl Scanner {
    pub(crate) fn feed(&mut self, bytes: &[u8], mut on_signal: impl FnMut(Signal)) {
        for &byte in bytes {
            if self.matched < INTRODUCER.len() {
                self.match_introducer(byte);
            } else if let Some(signal) = self.payload_byte(byte) {
                on_signal(signal);
            }
        }
    }

    fn match_introducer(&mut self, byte: u8) {
        self.matched = if byte == INTRODUCER[self.matched] {
            self.matched + 1
        } else if byte == ESC {
            1
        } else {
            0
        };
    }

    fn payload_byte(&mut self, byte: u8) -> Option<Signal> {
        let terminated = match (self.escape, byte) {
            (false, BEL) | (true, b'\\') => true,
            (false, ESC) => {
                self.escape = true;
                return None;
            }
            (true, _) => {
                // The ESC started another sequence; it may be the next report.
                self.reset();
                self.match_introducer(ESC);
                self.match_introducer(byte);
                return None;
            }
            (false, byte) if byte < 0x20 || self.payload.len() == MAX_PAYLOAD => {
                self.reset();
                return None;
            }
            (false, _) => false,
        };
        if !terminated {
            self.payload.push(byte);
            return None;
        }
        let signal = parse(&self.payload);
        self.reset();
        signal
    }

    fn reset(&mut self) {
        self.matched = 0;
        self.payload.clear();
        self.escape = false;
    }
}

/// Reports from one terminal's program, queued by the PTY reader until the app collects them.
/// A queue rather than the latest state: a turn shorter than the app's tick must still be
/// seen as working.
#[derive(Clone, Debug, Default)]
pub struct ProgramStatus(Arc<Mutex<VecDeque<ProgramState>>>);

impl ProgramStatus {
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn push(&self, state: ProgramState) {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if queue.len() == BACKLOG {
            queue.pop_front();
        }
        queue.push_back(state);
    }

    /// Reports since the last call, oldest first.
    pub fn drain(&self) -> Vec<ProgramState> {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        queue.drain(..).collect()
    }

    /// Queues what `output`, a captured piece of a program's output, reports: the PTY reader's
    /// path without a PTY, so a test can replay a real sample.
    #[cfg(any(test, all(feature = "desktop", feature = "test-support")))]
    pub fn replay(&self, output: &[u8]) {
        Scanner::default().feed(output, |signal| {
            if let Signal::Report(state) = signal {
                self.push(state);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex 0.180.0 in a Hive pane, captured on 2026-12-24: the raw output around each of its
    /// reports, 160 bytes before and 48 after. Two turns that ran to their end, the second with
    /// the pane out of focus (hence the bell next to its `done`), then `/quit`.
    const CODEX_TURNS: &[u8] = include_bytes!("fixtures/codex-0.180-turns.bin");
    /// The same Codex asked to run a command it needs permission for: the request, the user's
    /// Esc on it, then a turn the user interrupts with Esc, then `/quit`.
    const CODEX_APPROVAL: &[u8] = include_bytes!("fixtures/codex-0.180-approval.bin");

    fn scan(chunks: &[&[u8]]) -> Vec<Signal> {
        let mut scanner = Scanner::default();
        let mut signals = Vec::new();
        for chunk in chunks {
            scanner.feed(chunk, |signal| signals.push(signal));
        }
        signals
    }

    fn report(payload: &str) -> Option<ProgramState> {
        match parse(payload.as_bytes()) {
            Some(Signal::Report(state)) => Some(state),
            _ => None,
        }
    }

    #[test]
    fn parses_every_state_and_blocker_kind() {
        assert_eq!(report("state=idle"), Some(ProgramState::Idle));
        assert_eq!(
            report("state=working:app=codex"),
            Some(ProgramState::Working)
        );
        assert_eq!(report("state=done"), Some(ProgramState::Done));
        assert_eq!(report("state=error"), Some(ProgramState::Error));
        assert_eq!(report("state=clear"), Some(ProgramState::Clear));
        assert_eq!(
            report("state=blocked:kind=permission"),
            Some(ProgramState::Blocked(Some(Blocker::Permission)))
        );
        assert_eq!(
            report("kind=question:state=blocked"),
            Some(ProgramState::Blocked(Some(Blocker::Question)))
        );
        assert_eq!(
            report("state=blocked:kind=auth"),
            Some(ProgramState::Blocked(Some(Blocker::Auth)))
        );
    }

    #[test]
    fn unknown_keys_and_kinds_are_ignored_but_unknown_states_drop_the_report() {
        assert_eq!(
            report("state=blocked:kind=dance:progress=40:x"),
            Some(ProgramState::Blocked(None))
        );
        assert_eq!(report("state=working:state=done"), Some(ProgramState::Done));
        assert_eq!(report("state=sleeping"), None);
        assert_eq!(report("app=codex"), None);
        assert_eq!(report(""), None);
        assert_eq!(parse(b"state=\xff"), None);
    }

    #[test]
    fn sub_task_records_do_not_describe_the_program() {
        assert_eq!(report("state=working:app=claude-code:id=task-1"), None);
        assert_eq!(report("state=clear:id=task-1"), None);
        assert_eq!(
            report("state=idle:app=claude-code"),
            Some(ProgramState::Idle)
        );
    }

    #[test]
    fn the_support_query_is_recognized() {
        assert_eq!(parse(b"?"), Some(Signal::Query));
        assert_eq!(scan(&[b"\x1b]7501;?\x1b\\"]), vec![Signal::Query]);
    }

    #[test]
    fn reports_end_with_bel_or_string_terminator() {
        assert_eq!(
            scan(&[b"text\x1b]7501;state=working\x07more\x1b]7501;state=idle\x1b\\"]),
            vec![
                Signal::Report(ProgramState::Working),
                Signal::Report(ProgramState::Idle)
            ]
        );
    }

    #[test]
    fn a_report_split_across_reads_is_found() {
        let bytes = b"\x1b]7501;state=blocked:kind=permission\x1b\\";
        let chunks: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(
            scan(&chunks),
            vec![Signal::Report(ProgramState::Blocked(Some(
                Blocker::Permission
            )))]
        );
    }

    #[test]
    fn other_sequences_and_plain_text_yield_nothing() {
        assert!(scan(&[b"\x1b]2;title\x07\x1b]133;A\x07\x1b]750;state=idle\x07"]).is_empty());
        assert!(scan(&[b"7501;state=idle\x07 ]7501;state=idle\x07"]).is_empty());
    }

    #[test]
    fn an_interrupted_or_oversized_payload_is_dropped_and_scanning_resumes() {
        let mut oversized = b"\x1b]7501;state=idle:".to_vec();
        oversized.extend(std::iter::repeat_n(b'a', MAX_PAYLOAD));
        oversized.extend(b"\x07\x1b]7501;state=done\x07");
        assert_eq!(
            scan(&[&oversized]),
            vec![Signal::Report(ProgramState::Done)]
        );
        assert_eq!(
            scan(&[b"\x1b]7501;state=idle\n\x1b]7501;state=working\x1bx\x1b]7501;state=done\x07"]),
            vec![Signal::Report(ProgramState::Done)]
        );
        assert_eq!(
            scan(&[b"\x1b]7501;state=idle\x1b\x1b]7501;state=working\x07"]),
            vec![Signal::Report(ProgramState::Working)]
        );
    }

    /// The reports in `sample`, read in pieces of `chunk` bytes as a PTY hands them over.
    fn replayed(sample: &[u8], chunk: usize) -> Vec<ProgramState> {
        let status = ProgramStatus::default();
        let mut scanner = Scanner::default();
        for piece in sample.chunks(chunk) {
            scanner.feed(piece, |signal| match signal {
                Signal::Report(state) => status.push(state),
                Signal::Query => panic!("Codex does not ask whether reports are understood"),
            });
        }
        status.drain()
    }

    #[test]
    fn codex_says_done_when_a_turn_runs_to_its_end() {
        use ProgramState::{Clear, Done, Idle, Working};
        // `idle` on start, on the first key of the next prompt and on `/quit`.
        let turns = [Idle, Working, Done, Idle, Working, Done, Idle, Clear];
        for chunk in [1, 7, 64, CODEX_TURNS.len()] {
            assert_eq!(replayed(CODEX_TURNS, chunk), turns, "chunks of {chunk}");
        }
        let status = ProgramStatus::default();
        status.replay(CODEX_TURNS);
        assert_eq!(status.drain(), turns);
    }

    #[test]
    fn codex_names_a_permission_request_and_goes_idle_when_the_user_stops_a_turn() {
        use ProgramState::{Blocked, Clear, Idle, Working};
        let asked = Blocked(Some(Blocker::Permission));
        // Neither the refused command nor the interrupted turn ends in `done`.
        let stopped = [Idle, Working, asked, Working, Idle, Working, Idle, Clear];
        for chunk in [1, 7, 64, CODEX_APPROVAL.len()] {
            assert_eq!(
                replayed(CODEX_APPROVAL, chunk),
                stopped,
                "chunks of {chunk}"
            );
        }
    }

    #[test]
    fn collected_reports_come_out_once_in_order_and_the_backlog_is_bounded() {
        let status = ProgramStatus::default();
        status.push(ProgramState::Working);
        status.push(ProgramState::Idle);
        assert_eq!(
            status.drain(),
            vec![ProgramState::Working, ProgramState::Idle]
        );
        assert!(status.drain().is_empty());
        for _ in 0..BACKLOG {
            status.push(ProgramState::Working);
        }
        status.push(ProgramState::Done);
        let drained = status.drain();
        assert_eq!(drained.len(), BACKLOG);
        assert_eq!(drained.last(), Some(&ProgramState::Done));
    }
}

//! What a program tells its terminal about itself. The Program Status Protocol (OSC 7501)
//! says that it is working, done or waiting on the user, so Hive need not guess from output
//! timing. Claude Code, Codex and OpenCode emit it; Claude Code and OpenCode only after the
//! terminal answers the support query. Spec revision 0.4:
//! <https://www.superlogical.com/rex/docs/build/program-status>. A program that says nothing
//! of the kind can still ring for the user: BEL, `OSC 9` or `OSC 777;notify`.
//!
//! alacritty's parser drops unknown OSC sequences before its handler sees them, so the PTY
//! reader runs every chunk through a scanner of its own before the parser gets it. A BEL is
//! left to that parser, which alone knows whether it ends another sequence.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const INTRODUCER: &[u8] = b"\x1b]";
/// Reports are a few dozen bytes and notifications a line; a longer sequence is noise, abuse
/// or one Hive does not read, never something to buffer.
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

/// One complete sequence Hive reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Report(ProgramState),
    /// `OSC 7501 ; ?`: the program asks whether the terminal understands reports.
    Query,
    /// `OSC 9 ; message` or `OSC 777 ; notify ; …`: the program rings for the user. Its text
    /// is the program's own and is not kept.
    Notify,
}

/// What the text between `OSC` and its terminator says to Hive.
fn sequence(body: &[u8]) -> Option<Signal> {
    // A program echoing our own answer must not start another query/reply cycle.
    if body == &QUERY_REPLY[INTRODUCER.len()..QUERY_REPLY.len() - b"\x1b\\".len()] {
        return None;
    }
    if let Some(payload) = body.strip_prefix(b"7501;") {
        return parse(payload);
    }
    is_notification(body).then_some(Signal::Notify)
}

fn is_notification(body: &[u8]) -> bool {
    if body.starts_with(b"777;notify;") {
        return true;
    }
    // ConEmu's numbered commands share OSC 9, such as `9;4` progress and `9;9` directory.
    body.strip_prefix(b"9;").is_some_and(|message| {
        let first = message
            .split(|&byte| byte == b';')
            .next()
            .unwrap_or_default();
        !first.is_empty() && !first.iter().all(u8::is_ascii_digit)
    })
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

/// Finds the OSC sequences Hive reads in PTY output without consuming it. Fed chunk by chunk,
/// so a sequence split across reads is still found.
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
        let signal = sequence(&self.payload);
        self.reset();
        signal
    }

    fn reset(&mut self) {
        self.matched = 0;
        self.payload.clear();
        self.escape = false;
    }
}

/// The sequence that reports `state` again, for an owner that draws its screen on attach.
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub(crate) fn report_sequence(state: ProgramState) -> String {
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
    format!("\x1b]7501;state={state}\x07")
}

/// What one terminal's program told it, kept by the PTY reader until the app collects it.
#[derive(Clone, Debug, Default)]
pub struct ProgramStatus {
    /// A queue rather than the latest state: a turn shorter than the app's tick must still be
    /// seen as working.
    reports: Arc<Mutex<VecDeque<ProgramState>>>,
    /// When the program last rang, if not collected yet.
    rang: Arc<Mutex<Option<Instant>>>,
}

impl ProgramStatus {
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn push(&self, state: ProgramState) {
        let mut queue = self.reports.lock().unwrap_or_else(|e| e.into_inner());
        if queue.len() == BACKLOG {
            queue.pop_front();
        }
        queue.push_back(state);
    }

    /// Reports since the last call, oldest first.
    pub fn drain(&self) -> Vec<ProgramState> {
        let mut queue = self.reports.lock().unwrap_or_else(|e| e.into_inner());
        queue.drain(..).collect()
    }

    /// The program rang: BEL or a notification sequence.
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn ring(&self) {
        *self.rang.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    /// When the program last rang since the last call; any number of rings are one.
    pub fn take_ring(&self) -> Option<Instant> {
        self.rang.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Keeps what `output`, a captured piece of a program's output, says in its OSC sequences:
    /// the PTY reader's path without a PTY, so a test can replay a real sample.
    #[cfg(any(test, all(feature = "desktop", feature = "test-support")))]
    pub fn replay(&self, output: &[u8]) {
        Scanner::default().feed(output, |signal| match signal {
            Signal::Report(state) => self.push(state),
            Signal::Notify => self.ring(),
            Signal::Query => {}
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
        assert!(scan(&[super::QUERY_REPLY]).is_empty());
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
                Signal::Notify => panic!("Codex in a Hive pane sends no notification sequence"),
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
    fn messages_in_osc_9_and_osc_777_ring_however_they_are_read() {
        for sequence in [
            &b"\x1b]9;Agent turn complete\x07"[..],
            b"\x1b]9;3 tests failed\x1b\\",
            "\x1b]9;\u{433}\u{43e}\u{442}\u{43e}\u{432}\u{43e}; done\x07".as_bytes(),
            b"\x1b]777;notify;title;body\x1b\\",
            b"\x1b]777;notify;title\x07",
        ] {
            for chunk in [1, 3, sequence.len()] {
                let chunks: Vec<&[u8]> = sequence.chunks(chunk).collect();
                assert_eq!(scan(&chunks), [Signal::Notify], "{sequence:?} by {chunk}");
            }
        }
    }

    #[test]
    fn progress_numbered_commands_and_other_sequences_do_not_ring() {
        for sequence in [
            &b"\x1b]9;4;1;40\x07"[..],
            b"\x1b]9;4;0\x07",
            b"\x1b]9;4\x1b\\",
            b"\x1b]9;9;/tmp\x07",
            b"\x1b]9;\x07",
            b"\x1b]9\x07",
            b"\x1b]99;;kitty\x07",
            b"\x1b]777;precmd\x07",
            b"\x1b]777;notify\x07",
            b"\x1b]2;9;not a message\x07",
            b"\x1b]8;;https://example.com\x07",
            b"9;plain text\x07",
        ] {
            assert_eq!(scan(&[sequence]), [], "{sequence:?}");
        }
    }

    #[test]
    fn a_truncated_or_broken_notification_does_not_ring() {
        assert_eq!(scan(&[b"\x1b]9;half a mess"]), []);
        assert_eq!(scan(&[b"\x1b]9;half\nand the next line\x07"]), []);
        assert_eq!(scan(&[b"\x1b]9;half\x18\x07"]), []);
        let mut oversized = b"\x1b]9;".to_vec();
        oversized.extend(std::iter::repeat_n(b'a', MAX_PAYLOAD));
        oversized.push(BEL);
        assert_eq!(scan(&[&oversized]), []);
        // Another sequence cuts it off and is read on its own.
        assert_eq!(scan(&[b"\x1b]9;half\x1b]9;4;1;5\x07"]), []);
        for cut in [
            &b"\x1b]9;half\x1b]9;whole\x07"[..],
            b"\x1b]9;half\x1b[0m\x1b]9;whole\x07",
        ] {
            assert_eq!(scan(&[cut]), [Signal::Notify], "{cut:?}");
        }
    }

    #[test]
    fn rings_are_collected_as_one() {
        let status = ProgramStatus::default();
        assert_eq!(status.take_ring(), None);
        status.replay(b"\x1b]9;one\x07\x1b]9;two\x07");
        assert!(status.take_ring().is_some());
        assert_eq!(status.take_ring(), None);
        assert!(status.drain().is_empty(), "a ring is not a status report");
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

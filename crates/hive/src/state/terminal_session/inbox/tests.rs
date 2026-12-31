use super::{
    AgentKind, AgentStatus, ErrorCode, IDLE_SETTLE, Input, Message, Queued, Recipient, Step,
    TerminalSession,
};
use gpui_kit::{self as gpui, AppContext as _};
use hive_core::terminal::{Terminal, TerminalSize};
use std::time::{Duration, Instant};

/// A moment well after the agent's last `idle` report, so the report has settled.
fn now() -> Instant {
    epoch() + IDLE_SETTLE + Duration::from_secs(1)
}

fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn step(recipient: Recipient, streaming: bool, typing: bool) -> Step {
    super::step(recipient, streaming, typing, now())
}

fn recipient(status: AgentStatus, exact: bool) -> Recipient {
    Recipient {
        status: Some(status),
        exact,
        queues_input: exact,
        idle_prompt: false,
        awaiting_report: false,
        idle_since: exact.then(epoch),
    }
}

#[test]
fn permission_prompts_are_never_answered() {
    for exact in [true, false] {
        assert!(matches!(
            step(recipient(AgentStatus::WaitingApproval, exact), false, false),
            Step::Refuse(ErrorCode::AgentBlocked, _)
        ));
    }
}

#[test]
fn claude_with_hooks_takes_messages_even_while_working() {
    assert_eq!(
        step(recipient(AgentStatus::Working, true), true, false),
        Step::Paste { verify: false }
    );
    assert_eq!(
        step(recipient(AgentStatus::Done, true), false, false),
        Step::Paste { verify: false }
    );
}

#[test]
fn estimated_agents_wait_for_a_pause_and_verify_the_paste() {
    assert!(matches!(
        step(recipient(AgentStatus::Working, false), true, false),
        Step::Retry(_)
    ));
    assert_eq!(
        step(recipient(AgentStatus::Idle, false), false, false),
        Step::Paste { verify: true }
    );
    assert_eq!(
        step(
            Recipient {
                idle_prompt: true,
                ..recipient(AgentStatus::WaitingInput, true)
            },
            false,
            false
        ),
        Step::Paste { verify: true }
    );
}

#[test]
fn exact_agents_that_do_not_queue_input_wait_for_the_turn_and_verify_the_paste() {
    let codex = |status| Recipient {
        queues_input: false,
        ..recipient(status, true)
    };
    assert!(matches!(
        step(codex(AgentStatus::Working), false, false),
        Step::Retry(_)
    ));
    assert_eq!(
        step(codex(AgentStatus::Idle), false, false),
        Step::Paste { verify: true }
    );
    // Its prompt animation keeps output flowing while it reports Idle.
    assert_eq!(
        step(codex(AgentStatus::Idle), true, false),
        Step::Paste { verify: true }
    );
    // An Idle that has just arrived may still turn back into Working.
    let fresh = Recipient {
        idle_since: Some(now() - IDLE_SETTLE / 2),
        ..codex(AgentStatus::Idle)
    };
    assert!(matches!(step(fresh, false, false), Step::Retry(_)));
    assert!(matches!(
        step(codex(AgentStatus::WaitingApproval), false, false),
        Step::Refuse(ErrorCode::AgentBlocked, _)
    ));
}

#[test]
fn startup_and_typing_users_hold_messages_back() {
    let starting = Recipient {
        awaiting_report: true,
        ..recipient(AgentStatus::Idle, false)
    };
    assert!(matches!(step(starting, false, false), Step::Retry(_)));
    assert!(matches!(
        step(recipient(AgentStatus::Idle, true), false, true),
        Step::Retry(_)
    ));
    let unseen = Recipient {
        status: None,
        exact: false,
        queues_input: false,
        idle_prompt: false,
        awaiting_report: false,
        idle_since: None,
    };
    assert!(matches!(step(unseen, false, false), Step::Retry(_)));
}

#[test]
fn a_pause_never_covers_a_dialog_or_a_turn() {
    for exact in [true, false] {
        for status in [AgentStatus::Working, AgentStatus::WaitingApproval] {
            assert!(!recipient(status, exact).has_paused(false, now()));
        }
    }
    let unseen = Recipient {
        status: None,
        ..recipient(AgentStatus::Idle, false)
    };
    assert!(!unseen.has_paused(false, now()));
}

#[test]
fn a_report_decides_the_pause_and_output_decides_without_one() {
    let codex = recipient(AgentStatus::Idle, true);
    assert!(codex.has_paused(true, now()));
    assert!(!codex.has_paused(false, epoch() + IDLE_SETTLE / 2));
    assert!(codex.has_paused(false, epoch() + IDLE_SETTLE));
    for status in [
        AgentStatus::Done,
        AgentStatus::WaitingInput,
        AgentStatus::Failed,
    ] {
        assert!(recipient(status, true).has_paused(true, epoch()));
    }
    let estimated = recipient(AgentStatus::Idle, false);
    assert!(estimated.has_paused(false, now()));
    assert!(!estimated.has_paused(true, now()));
}

const AGENT: Option<(AgentKind, u32)> = Some((AgentKind::ClaudeCode, 42));

fn queued(deadline: Instant) -> Queued {
    Queued {
        message: Message {
            agent: AgentKind::ClaudeCode,
            text: "hello".into(),
            deadline,
            done: Box::new(|_, _| {}),
        },
        pasted: None,
    }
}

fn pane(cx: &mut gpui::TestAppContext) -> gpui::Entity<TerminalSession> {
    let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
    let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
    parser.advance(&mut *terminal.term().lock(), b"\x1b[?2004h");
    cx.new(|_| {
        let mut session = TerminalSession::for_test(terminal);
        session
            .inbox
            .push_back(queued(Instant::now() + Duration::from_secs(60)));
        session
    })
}

#[gpui::test]
fn enter_requires_the_original_agent_process_prompt_and_unmodified_input(
    cx: &mut gpui::TestAppContext,
) {
    let ready = recipient(AgentStatus::Done, true);
    let agent = pane(cx);
    agent.update(cx, |session, cx| {
        let shell = session.shell_pid().unwrap();
        assert!(session.paste_message(shell, AGENT, ready, cx).unwrap());
        for changed in [
            None,
            Some((AgentKind::ClaudeCode, 43)),
            Some((AgentKind::Codex, 42)),
        ] {
            let error = session.submit_message(changed, ready, cx).unwrap_err();
            assert_eq!(error.code, ErrorCode::AgentGone);
        }
        for dialog in [AgentStatus::WaitingApproval, AgentStatus::WaitingInput] {
            let error = session
                .submit_message(AGENT, recipient(dialog, true), cx)
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::AgentBlocked);
        }
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        let grid = session.terminal().unwrap().term().clone();
        parser.advance(&mut *grid.lock(), b"\x1b[?2004l");
        assert!(session.submit_message(AGENT, ready, cx).is_err());
        parser.advance(&mut *grid.lock(), b"\x1b[?2004h");
        session.enqueue_input(Input::Bytes(b"typing".to_vec()), cx);
        assert!(session.submit_message(AGENT, ready, cx).is_err());
        assert!(!session.written.contains(&b'\r'));
    });
    let unchanged = pane(cx);
    unchanged.update(cx, |session, cx| {
        assert!(
            session
                .paste_message(session.shell_pid().unwrap(), AGENT, ready, cx)
                .unwrap()
        );
        session.submit_message(AGENT, ready, cx).unwrap();
        assert!(session.written.ends_with(b"\x1b[201~\r"));
    });
}

#[gpui::test]
fn expired_message_behind_another_cannot_be_pasted_and_late_enter_is_refused(
    cx: &mut gpui::TestAppContext,
) {
    let agent = pane(cx);
    let ready = recipient(AgentStatus::Done, true);
    agent.update(cx, |session, cx| {
        let shell = session.shell_pid().unwrap();
        session.inbox.push_back(queued(Instant::now()));
        session.inbox.pop_front();
        let error = session.paste_message(shell, AGENT, ready, cx).unwrap_err();
        assert_eq!(error.code, ErrorCode::Timeout);
        assert!(session.written.is_empty());
        session.inbox.front_mut().unwrap().message.deadline =
            Instant::now() + Duration::from_secs(60);
        assert!(session.paste_message(shell, AGENT, ready, cx).unwrap());
        let queued = session.inbox.front_mut().unwrap();
        queued.message.deadline = Instant::now();
        queued.message.done = Box::new(|result, _| {
            let error = result.unwrap_err();
            assert_eq!(error.code, ErrorCode::Timeout);
            assert!(error.message.contains("did not press Enter"));
        });
        let result = session.submit_message(AGENT, ready, cx);
        assert!(!session.written.contains(&b'\r'));
        session.inbox.pop_front().unwrap().finish(result, cx);
    });
}

#[gpui::test]
fn claude_idle_reminder_accepts_a_verified_paste_but_a_question_does_not(
    cx: &mut gpui::TestAppContext,
) {
    let agent = pane(cx);
    let question = recipient(AgentStatus::WaitingInput, true);
    let idle = Recipient {
        idle_prompt: true,
        ..question
    };
    agent.update(cx, |session, cx| {
        let shell = session.shell_pid().unwrap();
        let blocked = session
            .paste_message(shell, AGENT, question, cx)
            .unwrap_err();
        assert_eq!(blocked.code, ErrorCode::AgentBlocked);
        assert!(session.written.is_empty());
        assert!(session.paste_message(shell, AGENT, idle, cx).unwrap());
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        parser.advance(&mut *session.terminal().unwrap().term().lock(), b"hello");
        assert_eq!(
            session
                .submit_message(AGENT, question, cx)
                .unwrap_err()
                .code,
            ErrorCode::AgentBlocked
        );
        assert!(!session.written.contains(&b'\r'));
        session.submit_message(AGENT, idle, cx).unwrap();
        assert!(session.written.ends_with(b"\r"));
    });
}

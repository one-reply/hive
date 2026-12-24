//! Messages from other agents (`hive agent send`): pasted into this terminal's agent prompt and
//! submitted with Enter. Enter answers whatever the agent shows, so delivery makes sure the
//! paste lands in the prompt and not in a dialog, where it would decide for the user.
//!
//! Claude Code reports permission prompts (through hooks or OSC 7501) as it shows them and
//! queues input typed during a turn, so it gets messages at once, even while it works. Other
//! agents that report their state get a message once they stop working; agents that report
//! nothing once their output pauses. Either way the message is submitted only if the paste
//! visibly changed the screen.
use super::*;
use crate::state::agents::Agents;
use hive_core::agent::api::{ApiError, ErrorCode, WAIT_TIMEOUT};
use hive_core::agent::{AgentKind, AgentStatus, ProcessTable};
use hive_core::terminal::TermMode;
use std::time::Instant;

/// How often a message that cannot be delivered yet is retried until its deadline.
const RETRY: Duration = Duration::from_millis(250);
/// Time for the agent's prompt to draw the paste before Enter is pressed.
const ECHO_DELAY: Duration = Duration::from_millis(200);
/// Keystrokes this recent mean the user is typing into the same prompt.
const TYPING_WINDOW: Duration = Duration::from_secs(2);
/// How long a reported `idle` must hold before it counts as a pause: Codex reports `idle`,
/// `working`, `idle` within its first seconds. Matches the quiet that estimated agents need.
const IDLE_SETTLE: Duration = Duration::from_millis(1500);

/// Called once with the delivery result, outside any entity update.
pub(crate) type Delivered = Box<dyn FnOnce(Result<(), ApiError>, &mut App)>;

/// A message waiting for this terminal's agent.
pub(crate) struct Message {
    /// The agent the sender addressed; a different foreground program gets nothing.
    pub(crate) agent: AgentKind,
    /// The text as the recipient will see it, sender and reply hint included.
    pub(crate) text: String,
    pub(crate) deadline: Instant,
    pub(crate) done: Delivered,
}

/// What Hive knows about the recipient, from [`crate::state::agents::Agents::recipient`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Recipient {
    pub(crate) status: Option<AgentStatus>,
    /// Reported by the agent itself (hooks, OSC 7501) rather than estimated from output.
    pub(crate) exact: bool,
    /// The agent takes typed input during a turn and runs it next, as Claude Code does.
    pub(crate) queues_input: bool,
    /// Claude Code started by Hive that has not reported yet: it may show a trust prompt.
    pub(crate) awaiting_report: bool,
    /// When the agent last reported `idle` after another status.
    pub(crate) idle_since: Option<Instant>,
}

impl Recipient {
    /// Whether the agent stopped between turns, so pasted text lands in its prompt.
    ///
    /// The agent's own report decides when it gives one. Its terminal output does not: Codex
    /// animates its prompt for about 15 s after it starts, while it reports `idle`, and that
    /// output looks like work. Without a report, a pause in output is all Hive has.
    pub(crate) fn has_paused(&self, streaming: bool, now: Instant) -> bool {
        match self.status {
            Some(AgentStatus::Idle) if self.exact => self
                .idle_since
                .is_none_or(|since| now.saturating_duration_since(since) >= IDLE_SETTLE),
            Some(
                AgentStatus::Idle
                | AgentStatus::WaitingInput
                | AgentStatus::Done
                | AgentStatus::Failed,
            ) => self.exact || !streaming,
            Some(AgentStatus::Working | AgentStatus::WaitingApproval) | None => false,
        }
    }
}

/// The next delivery step the terminal allows.
#[derive(Debug, PartialEq)]
enum Step {
    /// Paste now; with `verify` the screen must change before Enter is pressed.
    Paste {
        verify: bool,
    },
    Retry(&'static str),
    Refuse(ErrorCode, &'static str),
}

impl TerminalSession {
    /// `hive agent interrupt`: Esc stops the agent's turn. The caller made sure it shows no
    /// dialog, where Esc would answer for the user.
    pub(crate) fn interrupt(&mut self, cx: &mut Context<Self>) {
        self.enqueue_input(Input::Bytes(vec![0x1b]), cx);
    }

    /// Submits the task the user gave a new agent in the form that started it. It goes as
    /// `hive agent start --prompt` does, without the envelope: it is the user's own message.
    /// A task that cannot be delivered stays on the pane as a draft.
    pub(crate) fn queue_task(&mut self, agent: AgentKind, task: String, cx: &mut Context<Self>) {
        let session = cx.entity().downgrade();
        let text = task.clone();
        let done: Delivered = Box::new(move |result, cx| {
            let Err(error) = result else {
                return;
            };
            let reason = format!("The task was not sent. {}", error.message);
            // A closed pane took its draft with it.
            let _ = session.update(cx, |session, cx| {
                session.keep_agent_draft(agent, task, reason, cx)
            });
        });
        let message = Message {
            agent,
            text,
            // A new worktree may first stop at a trust prompt only the user can answer.
            deadline: Instant::now() + WAIT_TIMEOUT,
            done,
        };
        self.queue_message(message, cx);
    }

    pub(crate) fn queue_message(&mut self, message: Message, cx: &mut Context<Self>) {
        self.inbox.push_back(message);
        if self.inbox_task.is_none() {
            self.deliver_inbox(cx);
        }
    }

    /// Answers every queued message: the terminal is gone.
    pub(super) fn fail_inbox(&mut self, cx: &mut Context<Self>) {
        self.inbox_task = None;
        let messages: Vec<_> = self.inbox.drain(..).collect();
        if messages.is_empty() {
            return;
        }
        // Answering may update `Agents`; never from inside this entity's update.
        cx.defer(move |cx| {
            for message in messages {
                (message.done)(
                    Err(ApiError::new(
                        ErrorCode::AgentGone,
                        "The recipient's terminal exited",
                    )),
                    cx,
                );
            }
        });
    }

    fn deliver_inbox(&mut self, cx: &mut Context<Self>) {
        self.inbox_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this, _| {
                    let next = this
                        .inbox
                        .front()
                        .map(|message| (message.agent, message.deadline));
                    if next.is_none() {
                        this.inbox_task = None;
                    }
                    next
                });
                let Ok(Some((agent, deadline))) = next else {
                    return;
                };
                let result = deliver(&this, agent, deadline, cx).await;
                let Ok(Some(message)) = this.update(cx, |this, _| this.inbox.pop_front()) else {
                    return;
                };
                if result.is_err() {
                    tracing::info!(terminal = ?this.entity_id(), "agent message not delivered");
                }
                cx.update(|cx| (message.done)(result, cx));
            }
        }));
    }

    fn message_step(&self, agent: AgentKind, cx: &Context<Self>) -> Result<(Step, u32), ApiError> {
        if let SessionStatus::Failed(error) = &self.status {
            return Err(ApiError::new(ErrorCode::AgentGone, error.clone()));
        }
        if self.exited {
            return Err(ApiError::new(ErrorCode::AgentGone, "The terminal exited"));
        }
        let Some(terminal) = self.terminal() else {
            return Ok((Step::Retry("The terminal is still starting"), 0));
        };
        let pid = terminal.shell_pid();
        if self.paste_task.is_some() || !self.pending_input.is_empty() {
            return Ok((
                Step::Retry("Another paste into this terminal is pending"),
                pid,
            ));
        }
        if !terminal.mode().contains(TermMode::BRACKETED_PASTE) {
            return Ok((Step::Retry("The agent's prompt is not open"), pid));
        }
        let recipient = AppState::get(cx).agents.read(cx).recipient(cx.entity_id());
        let now = Instant::now();
        let activity = terminal.activity();
        let step = step(
            recipient,
            activity.is_streaming(now),
            activity.had_input_within(TYPING_WINDOW, now),
            now,
        );
        tracing::trace!(?agent, ?step, "agent message readiness");
        Ok((step, pid))
    }

    /// Pastes the next message if the terminal still allows it; returns the screen before the
    /// paste when Enter must wait for it to change, `Ok(None)` to retry later.
    fn paste_message(
        &mut self,
        agent: AgentKind,
        pid: u32,
        cx: &mut Context<Self>,
    ) -> Result<Option<Option<String>>, ApiError> {
        let (step, current) = self.message_step(agent, cx)?;
        let verify = match step {
            Step::Paste { verify } if current == pid => verify,
            Step::Refuse(code, reason) => return Err(ApiError::new(code, reason)),
            _ => return Ok(None),
        };
        let terminal = self.terminal().ok_or_else(gone)?;
        let text = &self.inbox.front().ok_or_else(gone)?.text;
        let bytes = hive_core::agent::draft::paste_bytes(text, terminal.mode())
            .ok_or_else(|| ApiError::new(ErrorCode::NotReady, "The agent's prompt is not open"))?;
        let before = verify.then(|| screen(terminal));
        self.enqueue_input(Input::Bytes(bytes), cx);
        Ok(Some(before))
    }

    fn submit_message(
        &mut self,
        before: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), ApiError> {
        let terminal = self.terminal().filter(|_| !self.exited).ok_or_else(gone)?;
        let recipient = AppState::get(cx).agents.read(cx).recipient(cx.entity_id());
        if recipient.status == Some(AgentStatus::WaitingApproval) {
            return Err(ApiError::new(
                ErrorCode::AgentBlocked,
                "A permission prompt appeared after the message was pasted; it was not submitted and stays in the agent's prompt",
            ));
        }
        if before.is_some_and(|before| before == screen(terminal)) {
            return Err(ApiError::new(
                ErrorCode::NotReady,
                "The agent did not show the pasted message, so it may be displaying a dialog; nothing was submitted",
            ));
        }
        self.enqueue_input(Input::Bytes(b"\r".to_vec()), cx);
        Ok(())
    }
}

/// Retries until `deadline`; every step re-reads the terminal and the freshest hook reports.
async fn deliver(
    this: &WeakEntity<TerminalSession>,
    agent: AgentKind,
    deadline: Instant,
    cx: &mut AsyncApp,
) -> Result<(), ApiError> {
    let agents = cx.update(|cx| AppState::get(cx).agents.clone());
    let refresh = |cx: &mut AsyncApp| {
        agents.update(cx, |agents, cx| agents.refresh_reports(cx));
    };
    loop {
        refresh(cx);
        let (step, pid) = this
            .update(cx, |this, cx| this.message_step(agent, cx))
            .map_err(|_| gone())??;
        let reason = match step {
            Step::Refuse(code, reason) => return Err(ApiError::new(code, reason)),
            Step::Retry(reason) => reason,
            Step::Paste { .. } => {
                if foreground_agent(this, &agents, pid, cx).await? != Some(agent) {
                    return Err(ApiError::new(
                        ErrorCode::NoAgent,
                        format!(
                            "{} is no longer in the foreground of its pane",
                            agent.name()
                        ),
                    ));
                }
                refresh(cx);
                let pasted = this
                    .update(cx, |this, cx| this.paste_message(agent, pid, cx))
                    .map_err(|_| gone())??;
                if let Some(before) = pasted {
                    cx.background_executor().timer(ECHO_DELAY).await;
                    refresh(cx);
                    // An SSH pane's status comes from its host: a permission prompt that
                    // appeared after the paste must be seen before Enter answers it.
                    if this
                        .read_with(cx, |this, _| this.remote_pty.is_some())
                        .unwrap_or(false)
                    {
                        foreground_agent(this, &agents, pid, cx).await?;
                    }
                    return this
                        .update(cx, |this, cx| this.submit_message(before, cx))
                        .map_err(|_| gone())?;
                }
                "The agent became busy"
            }
        };
        if Instant::now() >= deadline {
            return Err(ApiError::new(ErrorCode::NotReady, reason));
        }
        cx.background_executor().timer(RETRY).await;
    }
}

/// The agent in the pane's foreground now: from this Mac's process table, or from the host of
/// an SSH pane, whose fresh signals also update the agent's status.
async fn foreground_agent(
    this: &WeakEntity<TerminalSession>,
    agents: &Entity<Agents>,
    pid: u32,
    cx: &mut AsyncApp,
) -> Result<Option<AgentKind>, ApiError> {
    let remote = this
        .read_with(cx, |this, _| {
            this.remote_pty.clone().map(|pty| (this.host.clone(), pty))
        })
        .map_err(|_| gone())?;
    if let Some((host, pty)) = remote {
        let session = this.entity_id();
        let observed = Agents::look_now(&agents.downgrade(), session, host, pty, cx).await?;
        return Ok(observed.agent);
    }
    cx.background_executor()
        .spawn(async move { ProcessTable::snapshot().map(|table| table.foreground_agent(pid)) })
        .await
        .map_err(|error| ApiError::new(ErrorCode::NotReady, error.to_string()))
}

/// Exact status lets a busy Claude Code queue the message; anything else waits until the agent
/// stops working (reported, or its output paused) and proves the paste reached a prompt.
fn step(recipient: Recipient, streaming: bool, typing: bool, now: Instant) -> Step {
    match recipient.status {
        Some(AgentStatus::WaitingApproval) => {
            return Step::Refuse(
                ErrorCode::AgentBlocked,
                "The agent waits for a permission decision; ask the user to look at its pane",
            );
        }
        None => return Step::Retry("The agent has not appeared in its pane yet"),
        Some(_) => {}
    }
    if recipient.awaiting_report {
        return Step::Retry(
            "Claude Code has not finished starting; it may be waiting for the user, such as a trust prompt",
        );
    }
    if typing {
        return Step::Retry("The user is typing in this pane");
    }
    // WaitingInput also covers Claude's question dialogs, which hooks do not tell apart.
    if recipient.exact
        && recipient.queues_input
        && recipient.status != Some(AgentStatus::WaitingInput)
    {
        return Step::Paste { verify: false };
    }
    if recipient.exact && recipient.status == Some(AgentStatus::Working) {
        return Step::Retry("The agent is working");
    }
    if !recipient.has_paused(streaming, now) {
        return Step::Retry("The agent is busy; it has not paused yet");
    }
    Step::Paste { verify: true }
}

fn screen(terminal: &Terminal) -> String {
    terminal.last_lines(usize::from(terminal.size().rows))
}

fn gone() -> ApiError {
    ApiError::new(ErrorCode::AgentGone, "The recipient's pane closed")
}

#[cfg(test)]
mod tests {
    use super::{AgentStatus, ErrorCode, IDLE_SETTLE, Recipient, Step};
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
            awaiting_report: false,
            idle_since: exact.then(epoch),
        }
    }

    #[gpui_kit::test]
    fn a_task_that_cannot_be_delivered_stays_on_the_pane_as_a_draft(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::state::terminal_session::{DraftStatus, TerminalSession};
        use gpui_kit::AppContext as _;
        use hive_core::agent::AgentKind;
        use hive_core::terminal::{Terminal, TerminalSize};

        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let session = cx.new(|_| TerminalSession::for_test(terminal));
        session.update(cx, |session, cx| {
            session.queue_task(AgentKind::ClaudeCode, "Fix it".into(), cx);
            session.fail_inbox(cx);
        });
        cx.run_until_parked();
        session.read_with(cx, |session, _| {
            let draft = session.agent_draft.as_ref().unwrap();
            assert_eq!(draft.text.as_ref(), "Fix it");
            assert!(matches!(
                &draft.status,
                DraftStatus::Waiting(reason) if reason.starts_with("The task was not sent.")
            ));
        });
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
            step(recipient(AgentStatus::WaitingInput, true), false, false),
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
}

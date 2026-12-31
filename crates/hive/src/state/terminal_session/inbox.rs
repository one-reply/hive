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
use hive_core::agent::api::{ApiError, ErrorCode};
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

pub(super) struct Queued {
    message: Message,
    pasted: Option<Pasted>,
}

struct Pasted {
    shell: u32,
    agent_pid: u32,
    typed_at: Option<Instant>,
    before: Option<String>,
}

impl Queued {
    fn finish(self, result: Result<(), ApiError>, cx: &mut App) {
        let result = result.map_err(|mut error| {
            if self.pasted.is_some() {
                error.message = format!("Hive sent the paste but did not press Enter. Check the pane before retrying. {}", error.message);
            }
            error
        });
        (self.message.done)(result, cx);
    }
}

fn check_deadline(deadline: Instant) -> Result<(), ApiError> {
    if Instant::now() >= deadline {
        return Err(ApiError::new(
            ErrorCode::Timeout,
            "The delivery deadline passed",
        ));
    }
    Ok(())
}

/// What Hive knows about the recipient, from [`crate::state::agents::Agents::recipient`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Recipient {
    pub(crate) status: Option<AgentStatus>,
    /// Reported by the agent itself (hooks, OSC 7501) rather than estimated from output.
    pub(crate) exact: bool,
    /// The agent takes typed input during a turn and runs it next, as Claude Code does.
    pub(crate) queues_input: bool,
    /// Only Claude's explicit idle reminder lets a WaitingInput prompt receive Enter.
    pub(crate) idle_prompt: bool,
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

    pub(crate) fn queue_message(&mut self, message: Message, cx: &mut Context<Self>) {
        self.inbox.push_back(Queued {
            message,
            pasted: None,
        });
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
                message.finish(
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
                        .map(|queued| (queued.message.agent, queued.message.deadline));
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
                cx.update(|cx| message.finish(result, cx));
            }
        }));
    }

    fn message_step(
        &self,
        agent: AgentKind,
        recipient: Recipient,
    ) -> Result<(Step, u32), ApiError> {
        if let SessionStatus::Failed(error) = &self.status {
            return Err(ApiError::new(ErrorCode::AgentGone, error.clone()));
        }
        if self.exited {
            return Err(ApiError::new(ErrorCode::AgentGone, "The terminal exited"));
        }
        let Some(terminal) = self.terminal() else {
            return Ok((Step::Retry("The terminal is still starting"), 0));
        };
        let pid = self.job.unwrap_or_else(|| terminal.shell_pid());
        if self.paste_task.is_some() || !self.pending_input.is_empty() {
            return Ok((
                Step::Retry("Another paste into this terminal is pending"),
                pid,
            ));
        }
        if !terminal.mode().contains(TermMode::BRACKETED_PASTE) {
            return Ok((Step::Retry("The agent's prompt is not open"), pid));
        }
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

    /// Recheck after the foreground lookup. A busy agent can be retried only before the paste.
    fn paste_message(
        &mut self,
        shell: u32,
        foreground: Option<(AgentKind, u32)>,
        recipient: Recipient,
        cx: &mut Context<Self>,
    ) -> Result<bool, ApiError> {
        let message = &self.inbox.front().ok_or_else(gone)?.message;
        check_deadline(message.deadline)?;
        let (step, current) = self.message_step(message.agent, recipient)?;
        let verify = match step {
            Step::Paste { verify } if current == shell => verify,
            Step::Refuse(code, reason) => return Err(ApiError::new(code, reason)),
            _ => return Ok(false),
        };
        let Some((_, agent_pid)) = foreground.filter(|(agent, _)| *agent == message.agent) else {
            return Err(ApiError::new(
                ErrorCode::NoAgent,
                "Could not verify the recipient process in the foreground of its pane",
            ));
        };
        let terminal = self.terminal().ok_or_else(gone)?;
        let bytes = hive_core::agent::draft::paste_bytes(&message.text, terminal.mode())
            .ok_or_else(|| ApiError::new(ErrorCode::NotReady, "The agent's prompt is not open"))?;
        let before = verify.then(|| screen(terminal));
        check_deadline(message.deadline)?;
        self.enqueue_input(Input::Bytes(bytes), cx);
        self.inbox.front_mut().ok_or_else(gone)?.pasted = Some(Pasted {
            shell,
            agent_pid,
            typed_at: self.typed_at,
            before,
        });
        Ok(true)
    }

    fn submit_message(
        &mut self,
        foreground: Option<(AgentKind, u32)>,
        recipient: Recipient,
        cx: &mut Context<Self>,
    ) -> Result<(), ApiError> {
        let queued = self.inbox.front().ok_or_else(gone)?;
        let pasted = queued.pasted.as_ref().ok_or_else(gone)?;
        let terminal = self.terminal().filter(|_| !self.exited).ok_or_else(gone)?;
        if self.shell_pid() != Some(pasted.shell)
            || foreground != Some((queued.message.agent, pasted.agent_pid))
        {
            return Err(ApiError::new(
                ErrorCode::AgentGone,
                "The foreground process changed",
            ));
        }
        if self.typed_at != pasted.typed_at
            || self.paste_task.is_some()
            || !self.pending_input.is_empty()
        {
            return Err(ApiError::new(
                ErrorCode::NotReady,
                "The pane received other input",
            ));
        }
        let now = Instant::now();
        let verify = match step(recipient, terminal.activity().is_streaming(now), false, now) {
            Step::Paste { verify } => verify,
            Step::Retry(reason) => return Err(ApiError::new(ErrorCode::NotReady, reason)),
            Step::Refuse(code, reason) => return Err(ApiError::new(code, reason)),
        };
        if !terminal.mode().contains(TermMode::BRACKETED_PASTE)
            || (verify && pasted.before.is_none())
            || pasted
                .before
                .as_ref()
                .is_some_and(|before| *before == screen(terminal))
        {
            return Err(ApiError::new(
                ErrorCode::NotReady,
                "Could not confirm the agent's prompt",
            ));
        }
        check_deadline(queued.message.deadline)?;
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
    check_deadline(deadline)?;
    let agents = cx.update(|cx| AppState::get(cx).agents.clone());
    let refresh = |cx: &mut AsyncApp| {
        agents.update(cx, |agents, cx| {
            agents.refresh_reports(cx);
            agents.recipient(this.entity_id())
        })
    };
    loop {
        check_deadline(deadline)?;
        let recipient = refresh(cx);
        let (step, pid) = this
            .read_with(cx, |this, _| this.message_step(agent, recipient))
            .map_err(|_| gone())??;
        match step {
            Step::Refuse(code, reason) => return Err(ApiError::new(code, reason)),
            Step::Retry(_) => {}
            Step::Paste { .. } => {
                let foreground = foreground_agent(this, &agents, pid, cx).await?;
                let recipient = refresh(cx);
                let pasted = this
                    .update(cx, |this, cx| {
                        this.paste_message(pid, foreground, recipient, cx)
                    })
                    .map_err(|_| gone())??;
                if pasted {
                    cx.background_executor().timer(ECHO_DELAY).await;
                    check_deadline(deadline)?;
                    let foreground = foreground_agent(this, &agents, pid, cx).await?;
                    let recipient = refresh(cx);
                    return this
                        .update(cx, |this, cx| {
                            this.submit_message(foreground, recipient, cx)
                        })
                        .map_err(|_| gone())?;
                }
            }
        }
        cx.background_executor()
            .timer(RETRY.min(deadline.saturating_duration_since(Instant::now())))
            .await;
    }
}

/// The agent in the pane's foreground now: from this Mac's process table, or from the host of
/// an SSH pane, whose fresh signals also update the agent's status.
async fn foreground_agent(
    this: &WeakEntity<TerminalSession>,
    agents: &Entity<Agents>,
    pid: u32,
    cx: &mut AsyncApp,
) -> Result<Option<(AgentKind, u32)>, ApiError> {
    let remote = this
        .read_with(cx, |this, _| {
            this.remote_pty.clone().map(|pty| (this.host.clone(), pty))
        })
        .map_err(|_| gone())?;
    if let Some((host, pty)) = remote {
        let session = this.entity_id();
        let observed = Agents::look_now(&agents.downgrade(), session, host, pty, cx).await?;
        return Ok(observed
            .agent
            .zip(observed.agent_pid.filter(|pid| *pid != 0)));
    }
    cx.background_executor()
        .spawn(async move { ProcessTable::snapshot().map(|table| table.foreground_agent_process(pid)) })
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
        Some(AgentStatus::WaitingInput) if !recipient.idle_prompt => {
            return Step::Refuse(
                ErrorCode::AgentBlocked,
                "The agent may be asking the user a question",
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
    // Even an idle reminder requires a visible echo before submission.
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
mod tests;

//! Retained agent drafts use the existing PTY, never shell commands or submit keys.
use super::*;
use hive_core::agent::{AgentKind, ProcessTable};
use hive_core::terminal::TermMode;
use std::time::Instant;

/// How long an automatic insertion keeps waiting for the agent to start or pause.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(15);
const READINESS_POLL: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub(crate) struct AgentDraft {
    pub(crate) agent: AgentKind,
    pub(crate) text: SharedString,
    pub(crate) status: DraftStatus,
}

#[derive(Clone)]
pub(crate) enum DraftStatus {
    Checking,
    Waiting(SharedString),
    Inserted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Automatic,
    Startup,
    Manual,
}

impl TerminalSession {
    pub(crate) fn prepare_agent_draft(
        &mut self,
        agent: AgentKind,
        text: String,
        starting: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .agent_draft
            .as_ref()
            .is_some_and(|draft| draft.agent == agent && draft.text.as_ref() == text)
        {
            return;
        }
        self.agent_draft = Some(AgentDraft {
            agent,
            text: text.into(),
            status: DraftStatus::Checking,
        });
        self.start_agent_draft(
            if starting {
                Delivery::Startup
            } else {
                Delivery::Automatic
            },
            cx,
        );
    }

    /// Keeps `text` for the user to insert, saying why it did not reach the agent. Nothing is
    /// typed until they ask: part of it may already sit in the prompt.
    pub(crate) fn keep_agent_draft(
        &mut self,
        agent: AgentKind,
        text: String,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        self.draft_task = None;
        self.agent_draft = Some(AgentDraft {
            agent,
            text: text.into(),
            status: DraftStatus::Waiting(reason.into()),
        });
        cx.notify();
    }

    pub(crate) fn dismiss_agent_draft(&mut self, cx: &mut Context<Self>) {
        self.draft_task = None;
        self.agent_draft = None;
        cx.notify();
    }

    pub(crate) fn insert_agent_draft(&mut self, cx: &mut Context<Self>) {
        self.start_agent_draft(Delivery::Manual, cx);
    }

    fn start_agent_draft(&mut self, delivery: Delivery, cx: &mut Context<Self>) {
        let Some(draft) = self.agent_draft.as_mut() else {
            return;
        };
        draft.status = DraftStatus::Checking;
        let agent = draft.agent;
        self.draft_task = Some(cx.spawn(async move |this, cx| {
            let deadline = Instant::now() + DELIVERY_DEADLINE;
            loop {
                let Ok((ready, failed)) = this.update(cx, |this, cx| (this.draft_ready(delivery, cx), matches!(this.status, SessionStatus::Failed(_)) || this.exited)) else { return };
                let result = match ready {
                    Ok(pid) => {
                        let foreground = cx.background_executor().spawn(async move {
                            ProcessTable::snapshot().map(|table| table.foreground_agent(pid))
                        }).await;
                        match foreground {
                            Ok(Some(kind)) if kind == agent => {
                                let Ok(result) = this.update(cx, |this, cx| {
                                    this.write_agent_draft(pid, delivery, cx)
                                }) else { return };
                                result
                            }
                            Ok(_) => Err("The selected agent is not in the foreground. Open its prompt, then choose Insert draft.".to_owned()),
                            Err(error) => {
                                tracing::warn!(%error, "could not verify draft recipient");
                                let _ = this.update(cx, |this, cx| this.finish_agent_draft(Err(error.to_string()), cx));
                                return;
                            }
                        }
                    }
                    Err(reason) => Err(reason),
                };
                let reason = match result {
                    Err(reason) if keeps_waiting(delivery, failed, Instant::now(), deadline) => reason,
                    result => {
                        let _ = this.update(cx, |this, cx| this.finish_agent_draft(result, cx));
                        return;
                    }
                };
                // The reason shows while it waits, and Insert draft stays clickable.
                let Ok(()) = this.update(cx, |this, cx| this.show_draft_wait(reason, cx)) else { return };
                cx.background_executor().timer(READINESS_POLL).await;
            }
        }));
        cx.notify();
    }

    fn draft_ready(&self, delivery: Delivery, cx: &Context<Self>) -> Result<u32, String> {
        if let SessionStatus::Failed(error) = &self.status {
            return Err(format!(
                "Could not start the agent: {error}. The draft is kept here."
            ));
        }
        let Some(terminal) = self.terminal().filter(|_| !self.exited) else {
            return Err("Waiting for the agent to start. The draft is kept here.".into());
        };
        if self.paste_task.is_some() || !self.pending_input.is_empty() {
            return Err("Another paste is pending. Try Insert draft when it finishes.".into());
        }
        if !terminal.mode().contains(TermMode::BRACKETED_PASTE) {
            return Err("Open the agent's message field, then choose Insert draft.".into());
        }
        let recipient = AppState::get(cx).agents.read(cx).recipient(cx.entity_id());
        let now = Instant::now();
        if delivery != Delivery::Manual
            && !recipient.has_paused(terminal.activity().is_streaming(now), now)
        {
            return Err("The agent may be busy or waiting for input. Open its message field, then choose Insert draft.".into());
        }
        Ok(terminal.shell_pid())
    }

    fn write_agent_draft(
        &mut self,
        pid: u32,
        delivery: Delivery,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.draft_ready(delivery, cx)? != pid {
            return Err("The terminal changed. Choose Send to agent again.".into());
        }
        let draft = self.agent_draft.as_ref().ok_or("The draft was dismissed")?;
        let terminal = self.terminal().ok_or("The terminal closed")?;
        let bytes = hive_core::agent::draft::paste_bytes(&draft.text, terminal.mode())
            .ok_or("The message field is not ready for a multiline paste")?;
        self.enqueue_input(Input::Bytes(bytes), cx);
        Ok(())
    }

    fn show_draft_wait(&mut self, reason: String, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.agent_draft {
            draft.status = DraftStatus::Waiting(reason.into());
            cx.notify();
        }
    }

    fn finish_agent_draft(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.draft_task = None;
        if let Some(draft) = &mut self.agent_draft {
            draft.status = match result {
                Ok(()) => DraftStatus::Inserted,
                Err(reason) => DraftStatus::Waiting(reason.into()),
            };
            cx.notify();
        }
    }
}

/// Whether an insertion the agent is not ready for tries again. An automatic one waits for a
/// starting agent and for a running one to pause: an agent that only just went idle (see
/// `Recipient::has_paused`) is ready a moment later. A manual one reports at once.
fn keeps_waiting(delivery: Delivery, failed: bool, now: Instant, deadline: Instant) -> bool {
    delivery != Delivery::Manual && !failed && now < deadline
}

#[cfg(test)]
mod tests {
    use super::{DELIVERY_DEADLINE, Delivery, keeps_waiting};
    use std::time::Instant;

    #[test]
    fn automatic_insertions_wait_for_a_pause_and_manual_ones_report_at_once() {
        let now = Instant::now();
        let deadline = now + DELIVERY_DEADLINE;
        assert!(keeps_waiting(Delivery::Automatic, false, now, deadline));
        assert!(keeps_waiting(Delivery::Startup, false, now, deadline));
        assert!(!keeps_waiting(Delivery::Manual, false, now, deadline));
        assert!(
            !keeps_waiting(Delivery::Automatic, true, now, deadline),
            "spawn failed"
        );
        assert!(
            !keeps_waiting(Delivery::Startup, false, deadline, deadline),
            "deadline"
        );
    }
}

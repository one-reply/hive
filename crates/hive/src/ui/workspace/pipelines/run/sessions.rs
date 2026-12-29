//! Live CLI requests belong to the current attempt, including runs without timing data.
use super::*;

pub(super) struct LiveSession {
    pub(super) ticket: Ticket,
    pub(super) stage: Stage,
    pub(super) status: Option<AgentStatus>,
}

impl LiveSession {
    pub(super) fn for_run(run: &Run, cx: &App) -> Vec<Self> {
        let app = AppState::get(cx);
        let pipelines = app.pipelines.read(cx);
        let agents = app.agents.read(cx);
        if !run.host().is_local() {
            return pipelines
                .remote_attempts(run.id())
                .filter_map(|ticket| {
                    Some(Self {
                        ticket,
                        stage: Stage::from_phase(run.ticket_phase(&ticket), ticket.lane)?,
                        status: None,
                    })
                })
                .collect();
        }
        pipelines
            .live_attempts(run.id())
            .into_iter()
            .filter_map(|(ticket, phase)| {
                let stage = Stage::from_phase(phase, ticket.lane)?;
                let status = pipelines.agent_status(&ticket, agents, cx);
                Some(Self {
                    ticket,
                    stage,
                    status,
                })
            })
            .collect()
    }

    pub(super) fn request_action(&self) -> Option<&'static str> {
        match self.status? {
            AgentStatus::WaitingApproval => Some("Review approval"),
            // A pending step whose turn ended has not reported yet: the agent waits for a reply.
            AgentStatus::WaitingInput | AgentStatus::Done => Some("Answer request"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentStatus, LiveSession, Stage, Ticket};

    #[test]
    fn only_outstanding_requests_offer_a_response() {
        use AgentStatus::*;
        let mut session = LiveSession {
            ticket: Ticket {
                run: 1,
                attempt: 3,
                lane: None,
                review: None,
            },
            stage: Stage::Review(0),
            status: None,
        };
        for (status, action) in [
            (Some(WaitingApproval), Some("Review approval")),
            (Some(Working), None),
            (Some(WaitingInput), Some("Answer request")),
            (Some(Idle), None),
            (Some(Done), Some("Answer request")),
            (Some(Failed), None),
            (None, None),
        ] {
            session.status = status;
            assert_eq!(session.request_action(), action);
        }
    }
}

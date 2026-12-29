//! Who waits for the user, in the order they are shown: agents whose news nobody has looked
//! at and pipeline runs stopped for the user. The title bar's bell, the Dock badge, the
//! attention list and "next waiting" all read this one queue, so they cannot disagree.

use std::time::Instant;

use gpui_kit::*;
use hive_core::agent::AgentStatus;

use crate::state::{agents::Agents, pipelines::Pipelines, projects::Projects};

/// Someone who waits for the user. The order among those who started waiting in the same
/// look is the order of this type, so the queue never depends on how they were found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Waiter {
    /// An agent whose news is unread, by its terminal session.
    Session(EntityId),
    /// A pipeline run stopped for the user.
    Run(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    waiter: Waiter,
    /// Asks something of the user, as opposed to a turn that only ended.
    asks: bool,
    since: Instant,
}

/// Whether an agent whose unread news is `status` asks something of the user: a question, a
/// permission prompt or a failed turn. A turn that ran to its end asks nothing.
fn asks(status: AgentStatus) -> bool {
    matches!(
        status,
        AgentStatus::WaitingInput | AgentStatus::WaitingApproval | AgentStatus::Failed
    )
}

/// Whether news of `status` breaks in on the user with a banner and the optional sound. A
/// turn that ran to its end joins the queue without a word. In a pipeline `step` the agent
/// owes a stage report, so one that stopped without it is waiting for a reply.
pub(crate) fn interrupts(status: AgentStatus, step: bool) -> bool {
    asks(status) || (step && status == AgentStatus::Done)
}

/// The queue after a look at who waits at `now`, each with whether it asks something.
/// Requests come before finished turns, and within each the one who has waited longest comes
/// first. Whoever was already waiting the same way keeps the moment they started.
fn requeue(
    queue: &[Entry],
    waiting: impl IntoIterator<Item = (Waiter, bool)>,
    now: Instant,
) -> Vec<Entry> {
    let mut next: Vec<Entry> = waiting
        .into_iter()
        .map(|(waiter, asks)| Entry {
            waiter,
            asks,
            // A finished agent that now asks something has waited for that answer from now.
            since: queue
                .iter()
                .find(|entry| entry.waiter == waiter && entry.asks == asks)
                .map_or(now, |entry| entry.since),
        })
        .collect();
    next.sort_by_key(|entry| (!entry.asks, entry.since, entry.waiter));
    next
}

/// Whom "next waiting" shows after it showed `last`: the head of the queue. An agent leaves
/// the queue once shown, but a run stays stopped while the user looks at it, so when `last`
/// still waits the one after it is next and repeating the command walks the whole queue.
fn next_after(queue: &[Entry], last: Option<Waiter>) -> Option<Waiter> {
    let next = last
        .and_then(|last| queue.iter().position(|entry| entry.waiter == last))
        .map_or(0, |position| (position + 1) % queue.len());
    queue.get(next).map(|entry| entry.waiter)
}

pub(crate) struct AttentionQueue {
    entries: Vec<Entry>,
    /// Whom "next waiting" showed last.
    last: Option<Waiter>,
    agents: Entity<Agents>,
    pipelines: Entity<Pipelines>,
    projects: Entity<Projects>,
    _subscriptions: [Subscription; 3],
}

impl AttentionQueue {
    pub(crate) fn new(
        agents: &Entity<Agents>,
        pipelines: &Entity<Pipelines>,
        projects: &Entity<Projects>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            entries: requeue(
                &[],
                waiting(agents, pipelines, projects, cx),
                Instant::now(),
            ),
            last: None,
            agents: agents.clone(),
            pipelines: pipelines.clone(),
            projects: projects.clone(),
            _subscriptions: [
                cx.observe(agents, |this, _, cx| this.look(cx)),
                cx.observe(pipelines, |this, _, cx| this.look(cx)),
                cx.observe(projects, |this, _, cx| this.look(cx)),
            ],
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let waiting = waiting(&self.agents, &self.pipelines, &self.projects, cx);
        let entries = requeue(&self.entries, waiting, Instant::now());
        if entries != self.entries {
            self.entries = entries;
            cx.notify();
        }
    }

    /// How many wait.
    pub(crate) fn count(&self) -> usize {
        self.entries.len()
    }

    /// The place of `waiter` in the queue, from zero.
    pub(crate) fn position(&self, waiter: Waiter) -> Option<usize> {
        self.entries.iter().position(|entry| entry.waiter == waiter)
    }

    /// The one "next waiting" shows now; see [`next_after`].
    pub(crate) fn advance(&mut self) -> Option<Waiter> {
        self.last = next_after(&self.entries, self.last);
        self.last
    }
}

/// Who waits right now, each with whether it asks something. A run in the attention list
/// has an error, a gate or an agent's request, all of which ask.
fn waiting(
    agents: &Entity<Agents>,
    pipelines: &Entity<Pipelines>,
    projects: &Entity<Projects>,
    cx: &App,
) -> Vec<(Waiter, bool)> {
    let projects = projects.read(cx);
    let pipelines = pipelines.read(cx);
    // Runs survive removal of their project. Like the switcher, only count destinations
    // that can be opened, using the run's owner rather than its temporary checkout.
    let sessions = agents
        .read(cx)
        .all()
        .filter(|(_, agent)| agent.unread)
        .filter(
            |((host, path), agent)| match pipelines.ticket_for_session(agent.session) {
                Some(ticket) => pipelines
                    .run(ticket.run, cx)
                    .is_ok_and(|run| projects.project(run.host(), run.owner()).is_some()),
                None => projects.owner(host, path).is_some(),
            },
        )
        .map(|(_, agent)| (Waiter::Session(agent.session), asks(agent.status)));
    let runs = pipelines
        .attention(cx)
        .into_iter()
        .filter(|(_, (host, owner), _)| projects.project(host, owner).is_some())
        .map(|(run, ..)| (Waiter::Run(run), true));
    sessions.chain(runs).collect()
}

#[cfg(test)]
mod tests {
    use super::{Entry, Waiter, interrupts, next_after, requeue};
    use gpui_kit::EntityId;
    use hive_core::agent::AgentStatus::*;
    use std::time::{Duration, Instant};

    fn session(id: u64) -> Waiter {
        Waiter::Session(EntityId::from(id))
    }

    fn order(queue: &[Entry]) -> Vec<Waiter> {
        queue.iter().map(|entry| entry.waiter).collect()
    }

    #[test]
    fn requests_come_before_finished_turns_and_the_longest_wait_first() {
        let start = Instant::now();
        let later = |seconds| start + Duration::from_secs(seconds);
        // Each look finds one more waiter, in an order that says nothing about the queue.
        let queue = requeue(&[], [(session(4), false)], start);
        let queue = requeue(&queue, [(session(3), true), (session(4), false)], later(1));
        let queue = requeue(
            &queue,
            [
                (Waiter::Run(7), true),
                (session(4), false),
                (session(3), true),
            ],
            later(2),
        );
        let found = [
            (session(2), false),
            (session(3), true),
            (Waiter::Run(7), true),
            (session(4), false),
        ];
        let queue = requeue(&queue, found, later(3));
        assert_eq!(
            order(&queue),
            [session(3), Waiter::Run(7), session(4), session(2)]
        );

        // The same people found the other way round stand where they stood.
        let mut reversed = found;
        reversed.reverse();
        assert_eq!(requeue(&queue, reversed, later(4)), queue);
        // Two found in one look stand in the order of their kind and id, however found.
        let together = requeue(&[], [(Waiter::Run(1), true), (session(9), true)], start);
        assert_eq!(order(&together), [session(9), Waiter::Run(1)]);
    }

    #[test]
    fn a_wait_starts_over_when_a_finished_agent_comes_to_ask() {
        let start = Instant::now();
        let later = start + Duration::from_secs(60);
        let queue = requeue(&[], [(session(1), false), (session(2), true)], start);
        assert_eq!(order(&queue), [session(2), session(1)]);
        // The finished agent asks for permission a minute later: behind the older request.
        let queue = requeue(&queue, [(session(1), true), (session(2), true)], later);
        assert_eq!(order(&queue), [session(2), session(1)]);
        assert_eq!(queue[1].since, later);
        // Whoever stopped waiting is gone, and the rest keep their time.
        let queue = requeue(
            &queue,
            [(session(1), true)],
            later + Duration::from_secs(60),
        );
        assert_eq!(order(&queue), [session(1)]);
        assert_eq!(queue[0].since, later);
    }

    #[test]
    fn next_waiting_starts_at_the_head_and_walks_past_whoever_stays() {
        let start = Instant::now();
        let waiting = [(Waiter::Run(7), true), (session(1), false)];
        let queue = requeue(&[], waiting, start);
        assert_eq!(next_after(&queue, None), Some(Waiter::Run(7)));
        // The run still waits after the user looked at it, so the agent is next, then the
        // run again.
        assert_eq!(next_after(&queue, Some(Waiter::Run(7))), Some(session(1)));
        assert_eq!(next_after(&queue, Some(session(1))), Some(Waiter::Run(7)));
        // An agent shown last has left the queue: back to the head.
        assert_eq!(next_after(&queue, Some(session(5))), Some(Waiter::Run(7)));
        assert_eq!(next_after(&[], Some(session(5))), None);
        assert_eq!(next_after(&[], None), None);
    }

    #[test]
    fn only_a_request_or_a_failure_breaks_in_outside_a_pipeline_step() {
        for status in [WaitingInput, WaitingApproval, Failed] {
            assert!(interrupts(status, false));
            assert!(interrupts(status, true));
        }
        assert!(!interrupts(Done, false));
        // A step's agent that stopped without a stage report waits for a reply.
        assert!(interrupts(Done, true));
        for status in [Working, Idle] {
            assert!(!interrupts(status, false));
            assert!(!interrupts(status, true));
        }
    }
}

//! What Hive holds for one run while the app is open. None of it is saved, so cancelling a run
//! drops all of it in one step instead of one cleanup per field.
use super::*;
use hive_core::pipeline::execution::Interruption;
use hive_core::pipeline::workspace::{CheckProgress, RunningCheck};
use hive_core::terminal::TerminalControl;

/// Why a run stopped and waits for the user, which decides what a retry repeats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// The step Hive scheduled: a checkout, a command or an agent's launch. A retry schedules
    /// the step again.
    Step(String),
    /// A worktree of the run is gone or on another branch. A retry finds it the same until
    /// it is restored.
    Checkout(String),
    /// The run's state did not reach disk. A retry saves again, and so does any later
    /// change: once one is saved, this failure is behind the run.
    Checkpoint(String),
    /// The check the user's Accept started. Only this one is repeated by accepting again;
    /// any other error at the acceptance gate must not accept on the user's behalf.
    Acceptance(String),
}

impl From<Interruption> for Failure {
    fn from(interruption: Interruption) -> Self {
        match interruption {
            Interruption::Checkout(reason) => Self::Checkout(reason),
            Interruption::Step(reason) => Self::Step(reason),
        }
    }
}

impl Failure {
    pub(super) fn message(&self) -> &str {
        match self {
            Self::Step(message)
            | Self::Checkout(message)
            | Self::Checkpoint(message)
            | Self::Acceptance(message) => message,
        }
    }
}

#[derive(Default)]
pub(super) struct RunRuntime {
    pub(super) reports: HashMap<Ticket, Vec<super::reports::Reply>>,
    /// Stamp of the scheduled step; results carrying an older stamp are dropped.
    pub(super) generation: u64,
    pub(super) error: Option<Failure>,
    /// Cancels the background step in flight.
    pub(super) worker: Option<Arc<Cancellation>>,
    /// The required check the step in flight is running, read by the run view as it repaints.
    pub(super) checks: Arc<CheckProgress>,
    /// Terminals of reported attempts that are still shutting down.
    pub(super) closing: Vec<TerminalControl>,
    /// The stamp of the restore of this run's worktrees in flight.
    pub(super) restoring: Option<u64>,
    /// The generation an acceptance check was started for.
    pub(super) accept_job: Option<u64>,
    /// Pull requests asked for after acceptance, by lane.
    pub(super) deliveries: HashMap<usize, super::Delivery>,
}

impl Pipelines {
    pub(super) fn runtime(&self, id: u64) -> Option<&RunRuntime> {
        self.runtime.get(&id)
    }

    pub(super) fn runtime_mut(&mut self, id: u64) -> &mut RunRuntime {
        self.runtime.entry(id).or_default()
    }

    /// A fresh stamp for a step or read; unique for the app's lifetime, so a result from
    /// before a cancellation can never match a later step.
    pub(super) fn next_job(&mut self) -> u64 {
        self.next_job = self.next_job.wrapping_add(1);
        self.next_job
    }

    /// The required check this run is executing now and what it has printed so far.
    pub(crate) fn running_check(&self, id: u64) -> Option<RunningCheck> {
        self.runtime(id)?.checks.current()
    }

    /// Stops the required check of `lane` the run is executing, so the run goes on without
    /// its result: a command that never ends, such as a test runner in watch mode, otherwise
    /// holds the run until the check times out.
    pub(crate) fn skip_check(&self, id: u64, lane: usize) {
        let skipped = self
            .runtime(id)
            .is_some_and(|runtime| runtime.checks.skip(lane));
        tracing::info!(run = id, lane, skipped, "user skipped a required check");
    }

    /// Forgets a failed save now that a later state of the run is on disk.
    pub(super) fn forget_unsaved_checkpoint(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(runtime) = self.runtime.get_mut(&id)
            && matches!(runtime.error, Some(Failure::Checkpoint(_)))
        {
            runtime.error = None;
            cx.notify();
        }
    }

    pub(super) fn clear_error(&mut self, id: u64) {
        if let Some(runtime) = self.runtime.get_mut(&id) {
            runtime.error = None;
        }
    }

    /// Forgets everything held for a run and stops its background step.
    pub(super) fn drop_runtime(&mut self, id: u64, cx: &mut App) {
        self.clear_review(id, cx);
        if let Some(worker) = self.runtime.remove(&id).and_then(|r| r.worker) {
            worker.cancel();
        }
    }
}

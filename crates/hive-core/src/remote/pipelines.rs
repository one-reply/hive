//! A remote pipeline belongs to one Linux account. Clients observe its checkpoint and issue
//! decisions against its revision. The worker and its PTYs survive the SSH client.
use crate::{
    command::Cancellation,
    git::review_notes::Note,
    host::Host,
    pipeline::{CriterionDecision, Lane, Run, Template, Ticket},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[cfg(feature = "remote-helper")]
mod journal;
#[cfg(feature = "remote-helper")]
mod worker;
#[cfg(feature = "remote-helper")]
pub use worker::dispatch;

/// The unexecuted recipe the user approved. All bindings are on the selected host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Submission {
    /// Client-generated, stable for reconciling an interrupted submission.
    pub id: u64,
    /// Host of the owner's project and every repository.
    pub host: Host,
    /// Project owning the run in Hive.
    #[serde(with = "crate::path_encoding::persisted")]
    pub owner: PathBuf,
    /// User task, including task-image references.
    pub task: String,
    /// Frozen recipe with prompt text filled in.
    pub template: Template,
    /// Lane bindings and the exact start commits reviewed by the user.
    pub lanes: Vec<Lane>,
    /// Direct-start acceptance criteria, or a request for the planning stage.
    pub direct_criteria: Option<String>,
    /// Whether this run requires a regression test.
    pub regression: bool,
    /// PNG attachments indexed by the exact task-image name.
    pub images: std::collections::BTreeMap<String, String>,
}

impl Submission {
    /// Blocking: collect just the paste images named in this task, within the wire budget.
    pub fn load_images(&mut self) -> Result<(), String> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use std::{io::Read, os::unix::fs::OpenOptionsExt};
        let directory = crate::pipeline::images::directory();
        let names = crate::pipeline::images::references(&self.task)
            .into_iter()
            .map(|(_, name)| name)
            .collect::<std::collections::BTreeSet<_>>();
        let mut images = std::collections::BTreeMap::new();
        // Keep room for JSON, base64 expansion, recipe text and bindings in the 32 MiB frame.
        let mut left = 20 * 1024 * 1024u64;
        for name in names {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(directory.join(name))
                .map_err(|e| format!("Reading attachment {name}: {e}"))?;
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() > left {
                return Err(format!(
                    "Task attachment is unavailable or too large: {name}."
                ));
            }
            let mut bytes = Vec::new();
            file.take(left + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            left = left
                .checked_sub(bytes.len() as u64)
                .ok_or("Task attachments exceed 20 MiB.")?;
            images.insert(name.to_owned(), STANDARD.encode(bytes));
        }
        self.images = images;
        Ok(())
    }
}

/// Host checkpoint sent on reconnect. PTYs are scoped to this checkpoint's host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// Monotonic revision used to reject decisions made on stale UI.
    pub revision: u64,
    /// Authoritative pipeline state.
    pub run: Run,
    /// Current failure that needs a user's decision or retry.
    pub error: Option<String>,
    /// Live or launching agent attempts with durable terminal identities.
    pub sessions: Vec<(Ticket, super::pty::Id)>,
}

impl Snapshot {
    fn valid(&self) -> bool {
        if !self.run.valid_snapshot() || self.run.pending_launch().is_some() {
            return false;
        }
        let pending = self.run.pending();
        let mut tickets = std::collections::HashSet::new();
        let mut panes = std::collections::HashSet::new();
        self.sessions.iter().all(|(ticket, pane)| {
            pending.contains(ticket) && tickets.insert(ticket) && panes.insert(pane)
        })
    }
}

/// A user action at a checkpoint. Only the server applies the transition.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Decision {
    /// Approve the current plan as shown.
    ApproveCurrent,
    /// Approve the edited plan and optional cross-repository contract.
    Approve(Vec<(String, String)>, String),
    /// Ask the planner for another plan.
    Replan(String),
    /// Ask developers to address feedback on a review.
    RequestChanges(String),
    /// Answer a repair decision: fix or dismiss each open finding, with notes.
    Resolve(crate::pipeline::Resolution),
    /// Rerun QA on the current checkout.
    Recheck,
    /// Choose a regression test result.
    ChooseRegression(String),
    /// Rerun the regression check with the approved blob, if any.
    RetryRegression(Option<String>),
    /// Ask the developer to repair the regression test.
    RepairRegression,
    /// Skip the regression check with a recorded reason.
    SkipRegression(String),
    /// Record explicit evidence at a reviewed revision.
    Criterion(usize, String, String, CriterionDecision),
    /// Return one criterion to QA.
    VerifyCriterion(usize, String, String),
    /// Add a line comment against a reviewed tree.
    AddComment(usize, String, Note),
    /// Remove an unsent line comment.
    RemoveComment(usize, String, Note),
    /// Return line feedback to one approved checkout.
    SendComments(usize, String, Vec<Note>),
    /// Accept after verifying the actual worktree revision still matches.
    Accept,
    /// Set or clear whole minutes of review effort on an already recorded decision.
    SetReviewMinutes(u64, Option<u32>),
    /// Interrupt the run and its host-owned attempts.
    Cancel,
    /// Restart interrupted work with new attempt tickets.
    Retry,
    /// Create a request for the already published reviewed branch.
    Publish(usize, crate::git::pull_request::Draft),
}

impl Decision {
    /// Apply a domain transition to the caller's staged run. Acceptance and submission of
    /// position-dependent comments require the executor to verify the current revision first.
    pub fn apply_edit(self, run: &mut Run) -> Result<(), String> {
        match self {
            Self::ApproveCurrent => run.approve()?,
            Self::Approve(assignments, contract) => {
                run.approve_with_contract(assignments, &contract)?
            }
            Self::Replan(note) => run.replan(&note)?,
            Self::RequestChanges(note) => run.request_changes(&note)?,
            Self::Resolve(resolution) => run.resolve(resolution)?,
            Self::Recheck => run.recheck()?,
            Self::ChooseRegression(line) => run.choose_regression(&line)?,
            Self::RetryRegression(blob) => run.retry_regression(blob.as_deref())?,
            Self::RepairRegression => run.repair_regression()?,
            Self::SkipRegression(reason) => run.skip_regression(&reason)?,
            Self::Criterion(lane, line, revision, decision) => {
                run.decide_criterion(lane, &line, &revision, decision)?
            }
            Self::VerifyCriterion(lane, line, revision) => {
                run.verify_criterion(lane, &line, &revision)?
            }
            Self::AddComment(lane, tree, note) => run.add_comment(lane, tree, note)?,
            Self::RemoveComment(lane, tree, note) => run.remove_comment(&(lane, tree, note)),
            Self::SendComments(lane, tree, batch) => run.submit_comments(lane, &tree, &batch)?,
            Self::Accept => run.accept()?,
            Self::SetReviewMinutes(id, minutes) => run.set_review_minutes(id, minutes)?,
            Self::Cancel => run.cancel()?,
            Self::Publish(..) | Self::Retry => {
                return Err("This action requires the pipeline executor.".into());
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub(super) enum Operation {
    Start(Box<Submission>),
    Inspect(u64),
    Delete {
        id: u64,
        revision: u64,
    },
    Models(crate::agent::AgentKind),
    Decide {
        id: u64,
        revision: u64,
        decision: Decision,
    },
    Publication {
        id: u64,
        lane: usize,
    },
    Review {
        id: u64,
        since_feedback: bool,
    },
    Patch {
        id: u64,
        since_feedback: bool,
        lane: usize,
        path: String,
    },
}

impl Operation {
    pub(super) fn mutation(&self) -> bool {
        matches!(
            self,
            Self::Start(_) | Self::Decide { .. } | Self::Delete { .. }
        )
    }
}

#[derive(Serialize, Deserialize)]
pub(super) enum Reply {
    State(Box<Snapshot>),
    Deleted(u64),
    Files(Vec<crate::pipeline::workspace::ReviewRepo>),
    Models(Vec<String>),
    Published(crate::git::pull_request::PublishedBranch),
    Patch(String),
}

fn call(host: &Host, op: Operation, cancel: &Cancellation) -> Result<Reply, super::Error> {
    let response = super::request_with(
        host,
        super::protocol::Request::Pipeline(Box::new(op)),
        cancel,
    )?;
    match response {
        super::protocol::Response::Pipeline(result) => result.map_err(super::Error::Connection),
        _ => Err(super::Error::Protocol(
            "expected a pipeline response".into(),
        )),
    }
}

fn state(host: &Host, op: Operation, cancel: &Cancellation) -> Result<Snapshot, super::Error> {
    let id = match &op {
        Operation::Start(sub) => sub.id,
        Operation::Inspect(id) | Operation::Decide { id, .. } => *id,
        _ => {
            return Err(super::Error::Protocol(
                "expected a checkpoint operation".into(),
            ));
        }
    };
    match call(host, op, cancel)? {
        Reply::State(s) if s.run.host() == host && s.run.id() == id && s.valid() => Ok(*s),
        _ => Err(super::Error::Protocol(
            "expected this host's run checkpoint".into(),
        )),
    }
}

/// Submit a new run, or reconcile the original submission after an interrupted response.
pub fn start(
    host: &Host,
    submission: Submission,
    cancel: &Cancellation,
) -> Result<Snapshot, super::Error> {
    state(host, Operation::Start(Box::new(submission)), cancel)
}
/// Fetch the server's latest checkpoint after disconnect or restart.
pub fn inspect(host: &Host, id: u64, cancel: &Cancellation) -> Result<Snapshot, super::Error> {
    state(host, Operation::Inspect(id), cancel)
}

/// Delete a confirmed, finished checkpoint on its host. The revision is read afresh
/// because the desktop does not persist the server's revision across restarts.
pub fn delete(mut expected: Run, cancel: &Cancellation) -> Result<(), super::Error> {
    let id = expected.id();
    let mut current = inspect(expected.host(), id, cancel)?;
    current.run.compact_finished();
    expected.compact_finished();
    if current.run != expected {
        return Err(super::Error::Connection(
            "The SSH run changed. Refresh before deleting it.".into(),
        ));
    }
    let operation = Operation::Delete {
        id,
        revision: current.revision,
    };
    match call(expected.host(), operation, cancel)? {
        Reply::Deleted(deleted) if deleted == id => Ok(()),
        _ => Err(super::Error::Protocol(
            "expected confirmation of this run's deletion".into(),
        )),
    }
}
/// Apply a single human action to the revision that was shown.
pub fn decide(
    host: &Host,
    id: u64,
    revision: u64,
    decision: Decision,
    cancel: &Cancellation,
) -> Result<Snapshot, super::Error> {
    state(
        host,
        Operation::Decide {
            id,
            revision,
            decision,
        },
        cancel,
    )
}
/// Read the same review representation used by the desktop UI, without fetching patches.
pub fn review_repos(
    host: &Host,
    run: &Run,
    since_feedback: bool,
    cancel: &Cancellation,
) -> Result<Vec<crate::pipeline::workspace::ReviewRepo>, super::Error> {
    match call(
        host,
        Operation::Review {
            id: run.id(),
            since_feedback,
        },
        cancel,
    )? {
        Reply::Files(repos)
            if repos.iter().all(|repo| {
                repo.lane < run.lanes().len()
                    && repo
                        .files
                        .iter()
                        .all(|f| super::protocol::relative(std::path::Path::new(&f.path)))
            }) =>
        {
            Ok(repos)
        }
        _ => Err(super::Error::Protocol(
            "invalid files for this pipeline review".into(),
        )),
    }
}
/// Read installed model choices on the host that will launch the agent.
pub fn models(
    host: &Host,
    agent: crate::agent::AgentKind,
    cancel: &Cancellation,
) -> Result<Vec<String>, super::Error> {
    match call(host, Operation::Models(agent), cancel)? {
        Reply::Models(models) => Ok(models),
        _ => Err(super::Error::Protocol(
            "expected the remote agent model list".into(),
        )),
    }
}

/// Verify the accepted tree and the branch's publication on its host.
pub fn publication(
    host: &Host,
    id: u64,
    lane: usize,
    cancel: &Cancellation,
) -> Result<crate::git::pull_request::PublishedBranch, super::Error> {
    match call(host, Operation::Publication { id, lane }, cancel)? {
        Reply::Published(published) => Ok(published),
        _ => Err(super::Error::Protocol(
            "expected the reviewed published branch".into(),
        )),
    }
}

/// Read a single patch using the reviewed trees retained on the host.
pub fn patch(
    host: &Host,
    id: u64,
    since_feedback: bool,
    lane: usize,
    path: String,
    cancel: &Cancellation,
) -> Result<String, super::Error> {
    match call(
        host,
        Operation::Patch {
            id,
            since_feedback,
            lane,
            path,
        },
        cancel,
    )? {
        Reply::Patch(patch) => Ok(patch),
        _ => Err(super::Error::Protocol("expected a reviewed patch".into())),
    }
}
#[cfg(feature = "remote-helper")]
pub(super) use worker::handle;

//! The blocking step shared by the desktop and headless Pipeline schedulers.
use super::{CommandResult, Phase, Profile, Run, workspace};
use crate::{
    agent::launch::{Launch, validate_pipeline_profile},
    command::Cancellation,
    git::GitError,
    host::Host,
};
use std::path::{Path, PathBuf};

/// Blocking: the paths the reviewed `trees` change, for a recipe with a review limited to
/// some paths. `None` when no review asks or the paths cannot be listed; every review then
/// runs, which is the safe reading of a condition nobody could judge.
fn reviewed_paths(run: &Run, trees: &[String]) -> Option<Vec<String>> {
    if !run.template().has_review_conditions() {
        return None;
    }
    workspace::reviewed_paths(run.id(), run.lanes(), trees)
        .inspect_err(|error| {
            tracing::warn!(run = run.id(), %error, "changed paths unreadable; no review is skipped");
        })
        .ok()
}

/// Result of a single blocking step of a pipeline. The owner checkpoints it before proceeding.
pub enum Work {
    /// Members of a repository and their prepared checkout.
    Prepared(Vec<usize>, PathBuf),
    /// Check outcomes and the revision when the checks left their input intact.
    Checked(Vec<CommandResult>, Option<String>),
    /// Result of a regression check.
    Regression(workspace::RegressionResult),
    /// The remaining work is launching the pending agent attempts.
    Dispatch,
    /// A previous version queued a repeat of an already completed code review.
    RetireReview(super::Ticket),
    /// The fingerprint and trees of the pass about to be reviewed, with the paths they
    /// change when a review of the recipe is limited to some and they could be listed.
    ReviewRevision(String, Vec<String>, Option<Vec<String>>),
}

/// Why a step could not be done.
#[derive(Debug, thiserror::Error)]
pub enum Interruption {
    /// A checkout of the run is gone or holds another branch; `workspace::restore` can put it
    /// back.
    #[error("{0}")]
    Checkout(String),
    /// Anything else. Doing the step again may help.
    #[error("{0}")]
    Step(String),
}

impl From<String> for Interruption {
    fn from(reason: String) -> Self {
        Self::Step(reason)
    }
}

impl From<GitError> for Interruption {
    fn from(error: GitError) -> Self {
        match error {
            GitError::LostCheckout(reason) => Self::Checkout(reason),
            error => Self::Step(error.to_string()),
        }
    }
}

/// Prepare and inspect the checkouts, run a check, or release the pending attempts to their owner.
/// The caller persists the intent before entering and the result before the next step.
/// `checks` names the required check running meanwhile, for whoever shows the run.
pub fn advance(
    run: &Run,
    cancel: &Cancellation,
    checks: &workspace::CheckProgress,
) -> Result<Work, Interruption> {
    if let Some(folder) = run.test_folder() {
        prepare_test_folder(run, folder)?;
        return Ok(Work::Dispatch);
    }
    let id = run.id();
    if let Some((index, lane)) = run
        .lanes()
        .iter()
        .enumerate()
        .find(|(_, l)| l.worktree.as_os_str().is_empty())
    {
        check_agents(run, run.lanes().iter().map(|l| &l.profile))?;
        if cancel.is_cancelled() {
            return Err("Cancelled".to_owned().into());
        }
        let (members, path) = workspace::prepare_lanes(run, index, cancel)
            .map_err(|e| format!("Preparing {} ({}): {e}", lane.name, lane.project.display()))?;
        return Ok(Work::Prepared(members, path));
    }
    for lane in run.lanes() {
        if cancel.is_cancelled() {
            return Err("Cancelled".to_owned().into());
        }
        workspace::verify(id, lane)?;
    }
    if run.needs_review_revision() {
        let (revision, trees) = workspace::reviewed_trees(id, run.lanes(), cancel)?;
        let changed = reviewed_paths(run, &trees);
        return Ok(Work::ReviewRevision(revision, trees, changed));
    }
    if let Some(ticket) = run.redundant_review() {
        return Ok(Work::RetireReview(ticket));
    }
    if matches!(run.phase(), Phase::Regression(_)) && run.has_command_work() {
        return workspace::run_regression(run, cancel)
            .map(Work::Regression)
            .map_err(|e| e.to_string().into());
    }
    if matches!(run.phase(), Phase::Commands(_)) {
        let before = workspace::revision(id, run.lanes(), cancel)?;
        let results = workspace::checks(run.lanes(), cancel, checks);
        let after = workspace::revision(id, run.lanes(), cancel)?;
        return Ok(Work::Checked(results, (before == after).then_some(after)));
    }
    Ok(Work::Dispatch)
}

/// Blocking: checks every stage's CLI before the first attempt, then creates the test run's
/// working folder. A test run has no checkout to prepare; the folder is where its testers
/// keep their evidence.
fn prepare_test_folder(run: &Run, folder: &Path) -> Result<(), String> {
    if folder != super::run_folder(run.id()) {
        return Err("The evidence folder belongs to a different profile.".into());
    }
    if !folder.is_dir() {
        check_agents(run, std::iter::empty())?;
    }
    super::testing::ensure_test_folder(run.id())
        .map_err(|e| format!("Creating the run folder {}: {e}", folder.display()))
}

/// Rejects a profile no installed CLI can run: the planner's unless the user wrote the
/// criteria, every review's, and `developers`.
fn check_agents<'a>(
    run: &'a Run,
    developers: impl Iterator<Item = &'a Profile>,
) -> Result<(), String> {
    for profile in (!run.direct_start())
        .then_some(&run.template().planner.profile)
        .into_iter()
        .chain(run.template().reviews.iter().map(|s| &s.profile))
        .chain(developers)
    {
        validate_pipeline_profile(profile).map_err(|e| e.to_string())?;
        Launch::New(profile.agent)
            .check_executable(&Host::Local)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

//! Local Git checkouts, required commands and acceptance diffs for a pipeline run.
use super::{CommandResult, Lane, test_output};
use crate::{
    command::{self, Cancellation, End, Log},
    git::{self, GitError, diff::DiffSource, status::Change},
    host::Host,
    projects::{self, Project},
    state::ProjectRef,
    worktree::{self, WorktreeError},
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod check_choices;
mod check_progress;
pub use check_progress::{CheckProgress, RunningCheck};

const CHECK_OUTPUT: usize = 64 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Last line of a check that ran out of time. Last, because the excerpt in a repair brief
/// keeps the end of the output.
const CHECK_TIMED_OUT: &str =
    "[Timed out: Hive stopped the command before it finished. Above is its last output.]";
/// Last line of a check the user skipped.
const CHECK_SKIPPED: &str =
    "[Skipped: you stopped the command before it finished. Above is its last output.]";

/// A command a repository's manifests suggest to require before acceptance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestedCheck {
    /// The shell command, run from the root of the worktree.
    pub command: String,
    /// Installs what the command needs in a new worktree, empty when it needs nothing.
    pub setup: String,
}

/// Immutable start revision and whether the selected checkout also has local changes.
#[derive(Clone, Debug)]
pub struct BasePreview {
    /// Shared checkout directory, identical when two registered projects belong to one repository.
    pub worktrees_dir: PathBuf,
    /// Full Git object ID used to create the isolated worktree.
    pub commit: String,
    /// The user's checkout has changes outside that commit.
    pub dirty: bool,
    /// Local and remote refs the user may choose in the launch sheet.
    pub branches: Vec<git::branches::Branch>,
    /// Known QA commands derived from tracked manifests at this commit, the default first.
    pub checks: Vec<SuggestedCheck>,
}

impl BasePreview {
    /// The setup command a new worktree needs before `check` can pass, empty when none is known.
    pub fn setup_for(&self, check: &str) -> &str {
        self.checks
            .iter()
            .find(|suggested| suggested.command == check)
            .map_or("", |suggested| &suggested.setup)
    }
}

/// Resolve the ref once so moving branch tips cannot change an approved start revision.
pub fn preview(project: &Path, reference: &str) -> Result<BasePreview, GitError> {
    preview_on(&Host::Local, project, reference)
}

/// Read checkout, refs and test suggestions on the host that owns all pipeline lanes.
pub fn preview_on(host: &Host, project: &Path, reference: &str) -> Result<BasePreview, GitError> {
    let commit = git::branches::resolve(host, project, reference)?;
    let branches = git::branches::list(host, project)?;
    let checkout = branches
        .iter()
        .find(|b| b.reference == reference)
        .and_then(|b| b.worktree.as_deref())
        .unwrap_or(project);
    let checks = check_choices::discover(host, project, &commit).unwrap_or_else(|error| {
        tracing::warn!(%error, "Pipeline test-command suggestions unavailable");
        Vec::new()
    });
    Ok(BasePreview {
        worktrees_dir: repository_on(host, project)?.worktrees_dir(),
        commit,
        dirty: !git::status::read(host, checkout)?.is_clean(),
        branches,
        checks,
    })
}

fn repository(path: &Path) -> Result<Project, GitError> {
    repository_on(&Host::Local, path)
}

fn repository_on(host: &Host, path: &Path) -> Result<Project, GitError> {
    let project = projects::scan(&ProjectRef::new(path.into(), host.clone()))?;
    if project.worktrees.is_empty() {
        return Err(GitError::Invalid(format!(
            "No Git repository at {}",
            path.display()
        )));
    }
    Ok(project)
}

/// The lane's chosen branch, or the generated one of runs saved before the user chose it.
pub fn branch(run: u64, lane: &Lane) -> String {
    match lane.branch.trim() {
        "" => format!("pipeline-{run:x}"),
        name => name.to_owned(),
    }
}

/// Branch names may nest with `/`; the checkout folder stays one level deep.
fn checkout_path(project: &Project, branch: &str) -> PathBuf {
    project.worktrees_dir().join(worktree::folder_name(branch))
}

/// Create a private worktree or recover the exact checkout registered under this run's branch.
/// An interrupted preparation can be retried without destroying files already created.
pub fn prepare(run: u64, lane: &Lane, stop: &Cancellation) -> Result<PathBuf, WorktreeError> {
    let project = repository(&lane.project)?;
    let name = branch(run, lane);
    let intended = checkout_path(&project, &name);
    if !lane.worktree.as_os_str().is_empty() && lane.worktree != intended {
        return Err(GitError::Invalid("Pipeline checkout path has changed.".into()).into());
    }
    let oid = git::branches::resolve(&Host::Local, &project.path, &lane.base)?;
    if oid != lane.base {
        return Err(GitError::Invalid("Pipeline base must be a pinned commit.".into()).into());
    }
    if let Some(tree) = project.worktrees.iter().find(|w| w.path == intended) {
        if tree.branch() != Some(&name) {
            return Err(GitError::Invalid(format!(
                "{} now has a different branch.",
                intended.display()
            ))
            .into());
        }
        if lane.worktree.as_os_str().is_empty() {
            confirm_unused_checkout(&intended, &oid)?;
        }
        return Ok(intended);
    }
    if !lane.worktree.as_os_str().is_empty() {
        return Err(GitError::Invalid(format!(
            "Restore the missing pipeline checkout at {}.",
            intended.display()
        ))
        .into());
    }
    let reference = format!("refs/heads/{name}");
    let branch_head = git::bytes(
        &Host::Local,
        &project.path,
        &["rev-parse", "--verify", "--quiet", &reference],
        None,
        1024,
        true,
    )?;
    if !branch_head.is_empty() {
        if branch_head.trim_ascii_end() != oid.as_bytes() {
            return Err(GitError::Invalid(format!(
                "Branch {name} has moved from the approved commit. Inspect it before retrying."
            ))
            .into());
        }
        // Git refuses an occupied branch or a nonempty destination without --force.
        let path = worktree::path_argument(&intended)?;
        git::run_stoppable(
            &Host::Local,
            &project.path,
            &["worktree", "add", "--", path, &name],
            stop,
        )?;
        confirm_unused_checkout(&intended, &oid)?;
        return Ok(intended);
    }
    // The branch keeps the user's exact name; only its folder is sanitized.
    let path = worktree::path_argument(&intended)?;
    git::run_stoppable(
        &Host::Local,
        &project.path,
        &[
            "worktree",
            "add",
            "--no-track",
            "-b",
            &name,
            "--",
            path,
            &oid,
        ],
        stop,
    )?;
    tracing::info!(path = ?intended, base = %oid, "created pipeline worktree");
    Ok(intended)
}

/// Provision the first pending checkout and identify every lane that shares it.
pub fn prepare_lanes(
    run: &super::Run,
    index: usize,
    stop: &Cancellation,
) -> Result<(Vec<usize>, PathBuf), WorktreeError> {
    let lane = run
        .lanes()
        .get(index)
        .ok_or_else(|| GitError::Invalid("Missing pipeline lane.".into()))?;
    let name = branch(run.id(), lane);
    let intended = checkout_path(&repository(&lane.project)?, &name);
    let mut members = Vec::new();
    let mut existing = None;
    for (i, other) in run.lanes().iter().enumerate() {
        if branch(run.id(), other) != name
            || (other.project != lane.project
                && checkout_path(&repository(&other.project)?, &name) != intended)
        {
            continue;
        }
        if other.base != lane.base {
            return Err(GitError::Invalid(format!(
                "Two lanes of {} require different base commits.",
                lane.project.display()
            ))
            .into());
        }
        if other.worktree.as_os_str().is_empty() {
            members.push(i);
        } else {
            verify(run.id(), other)?;
            existing = Some(other.worktree.clone());
        }
    }
    if let Some(path) = existing {
        return Ok((members, path));
    }
    let path = prepare(run.id(), lane, stop)?;
    provision(lane, &path, stop)?;
    Ok((members, path))
}

/// Blocking: makes a checkout no agent has used yet ready for work: the project's ignored
/// files named by `.worktreeinclude`, then the lane's setup command. Nothing is overwritten,
/// so it is safe to repeat after an interruption.
pub fn provision(lane: &Lane, checkout: &Path, stop: &Cancellation) -> Result<(), WorktreeError> {
    worktree::copy_included(&lane.project, checkout, stop)?;
    worktree::run_setup(&lane.setup, checkout, stop)?;
    Ok(())
}

/// No agent has used a checkout the run has not recorded, so it must equal the base commit.
/// A cancelled `git worktree add` leaves it registered with HEAD set but files missing.
fn confirm_unused_checkout(path: &Path, base: &str) -> Result<(), GitError> {
    if git::branches::resolve(&Host::Local, path, "HEAD")? != base {
        return Err(GitError::Invalid(format!(
            "The existing {} does not start at the approved commit.",
            path.display()
        )));
    }
    if !git::status::read(&Host::Local, path)?.is_clean() {
        return Err(GitError::Invalid(format!(
            "The checkout at {0} has local changes or missing files. Inspect and preserve your work, then retry with a clean checkout at the approved commit.",
            path.display()
        )));
    }
    Ok(())
}

/// Where a lane's checkout stands against what the run recorded.
enum CheckoutState {
    Ready,
    /// The recorded path is not the one this project gives the lane's branch.
    Moved,
    Missing,
    /// In place but on another branch, or on none.
    OtherBranch(Option<String>),
}

fn checkout_state(run: u64, lane: &Lane, project: &Project) -> CheckoutState {
    let name = branch(run, lane);
    if lane.worktree != checkout_path(project, &name) {
        return CheckoutState::Moved;
    }
    match project.worktrees.iter().find(|w| w.path == lane.worktree) {
        None => CheckoutState::Missing,
        Some(tree) if tree.branch() == Some(&name) => CheckoutState::Ready,
        Some(tree) => CheckoutState::OtherBranch(tree.branch().map(str::to_owned)),
    }
}

fn moved(lane: &Lane) -> GitError {
    GitError::Invalid(format!(
        "{} is not where Hive keeps the worktree of {} any more.",
        lane.worktree.display(),
        lane.name
    ))
}

/// Check checkout registration before background agents or commands operate on a recovered run.
pub fn verify(run: u64, lane: &Lane) -> Result<(), GitError> {
    let name = branch(run, lane);
    let path = lane.worktree.display();
    let problem = match checkout_state(run, lane, &repository(&lane.project)?) {
        CheckoutState::Ready => return Ok(()),
        CheckoutState::Moved => return Err(moved(lane)),
        CheckoutState::Missing => {
            format!(
                "The worktree of {} with branch {name} is missing: {path}",
                lane.name
            )
        }
        CheckoutState::OtherBranch(Some(other)) => format!(
            "The worktree of {} must be on branch {name} but is on {other}: {path}",
            lane.name
        ),
        CheckoutState::OtherBranch(None) => format!(
            "The worktree of {} must be on branch {name} but is on no branch: {path}",
            lane.name
        ),
    };
    Err(GitError::LostCheckout(problem))
}

/// Execute user-configured QA scripts in each indicated checkout. A command error is a failed
/// required check. `progress` names the check running and what it has printed meanwhile.
pub fn checks(
    lanes: &[Lane],
    cancellation: &Cancellation,
    progress: &CheckProgress,
) -> Vec<CommandResult> {
    checks_within(lanes, cancellation, CHECK_TIMEOUT, progress)
}

fn checks_within(
    lanes: &[Lane],
    cancellation: &Cancellation,
    timeout: Duration,
    progress: &CheckProgress,
) -> Vec<CommandResult> {
    let mut results = Vec::new();
    for (index, lane) in lanes
        .iter()
        .enumerate()
        .filter(|(_, lane)| lane.requires_check())
    {
        if cancellation.is_cancelled() {
            break;
        }
        let command = Host::Local.command("/bin/sh", &["-c", &lane.command], Some(&lane.worktree));
        // Test names come from the start of stdout, which the saved tail no longer holds.
        let mut stdout = Vec::new();
        let check = progress.start(index, cancellation);
        let ran = command::run_with_observed_log_tail(
            command,
            &check,
            timeout,
            CHECK_OUTPUT,
            |chunk| {
                let room = test_output::REPORT_STDOUT.saturating_sub(stdout.len());
                stdout.extend_from_slice(&chunk[..chunk.len().min(room)]);
            },
            |out, err| progress.printed(out, err),
        );
        if let Some(output) = progress.finish(cancellation) {
            results.push(skipped(index, lane, output));
            continue;
        }
        let (exit_code, output) = match ran {
            Ok(log) => check_log(&log),
            Err(error) => (None, error.to_string()),
        };
        let passed = if exit_code == Some(0) {
            test_output::passed_tests(&String::from_utf8_lossy(&stdout))
        } else {
            Vec::new()
        };
        results.push(CommandResult {
            lane: index,
            command: lane.command.clone(),
            success: exit_code == Some(0),
            skipped: false,
            exit_code,
            output,
            passed,
        });
    }
    results
}

/// The result of a check the user stopped, with the output it had printed by then.
fn skipped(index: usize, lane: &Lane, mut output: String) -> CommandResult {
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(CHECK_SKIPPED);
    CommandResult {
        lane: index,
        command: lane.command.clone(),
        success: false,
        skipped: true,
        exit_code: None,
        output,
        passed: Vec::new(),
    }
}

/// Exit code and saved output of one check. A check that ran out of time keeps its last
/// output, so the developer sees what it was stuck on rather than a bare timeout.
fn check_log(log: &Log) -> (Option<i32>, String) {
    let mut output = log.text();
    if log.stdout.len() == CHECK_OUTPUT || log.stderr.len() == CHECK_OUTPUT {
        output.insert_str(0, "[Showing the last 64 KiB per output stream]\n");
    }
    match log.end {
        End::Exited(code) => (code, output),
        End::TimedOut => {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(CHECK_TIMED_OUT);
            (None, output)
        }
    }
}

mod review;
pub use review::{ReviewFile, ReviewRepo, patch, review, review_round, reviewed_paths};

mod regression;
pub use regression::{RegressionResult, run_regression};
mod publication;
pub use publication::publication;
mod snapshot;
pub(super) use snapshot::is_object_name;
pub use snapshot::{release_trees, reviewed_trees};

mod restore;
pub(super) use restore::SavedFiles;
pub use restore::restore;

mod revision;
pub use revision::revision;

#[cfg(test)]
mod tests;

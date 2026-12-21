//! Undoing or amending the last commit while only this repository has it. A commit a remote
//! already holds would need a force push afterwards, which stays a separate, confirmed action.
use super::{GitError, READ_LIMIT, bytes_mutation, conflicts, history, run, run_mutation, status};
use crate::command::Cancellation;
use crate::host::Host;
use std::path::Path;

/// Refuses unless `head`, the commit the user chose to change, is still the tip of the
/// checked-out branch and no remote-tracking branch contains it.
fn require_unpublished(host: &Host, cwd: &Path, head: &str) -> Result<(), GitError> {
    let status = status::read(host, cwd)?;
    if status.branch.is_none() {
        return Err(GitError::Invalid("Check out a branch first.".into()));
    }
    // An agent may commit in the same worktree while the user decides.
    if status.oid.as_deref() != Some(head) {
        return Err(GitError::Invalid(
            "The last commit changed, so nothing was done.".into(),
        ));
    }
    if status.has_conflicts() {
        return Err(GitError::Invalid("Resolve conflicts first.".into()));
    }
    if conflicts::operation(host, cwd)?.is_some() || conflicts::has_sequence(host, cwd)? {
        return Err(GitError::Invalid(
            "Finish or abort the current merge, rebase or cherry-pick first.".into(),
        ));
    }
    let holder = run(
        host,
        cwd,
        &[
            "for-each-ref",
            "--contains",
            head,
            "--count=1",
            "--format=%(refname:short)",
            "refs/remotes",
        ],
    )?;
    if !holder.is_empty() {
        return Err(GitError::Invalid(format!(
            "The last commit is already on {holder}; changing it would need a force push."
        )));
    }
    Ok(())
}

/// Moves the branch back to the parent of `head`, keeping the commit's changes staged, and
/// returns the commit's message for the user to commit again.
pub(super) fn undo(host: &Host, cwd: &Path, head: &str) -> Result<String, GitError> {
    require_unpublished(host, cwd, head)?;
    let parent = match history::parents(host, cwd, head)?.as_slice() {
        [parent] => parent.clone(),
        [] => {
            return Err(GitError::Invalid(
                "This is the first commit; there is nothing to undo it to.".into(),
            ));
        }
        _ => {
            return Err(GitError::Invalid(
                "Undoing a merge commit is left to the terminal.".into(),
            ));
        }
    };
    let message = run(host, cwd, &["log", "-1", "--format=%B", head, "--"])?;
    run_mutation(host, cwd, &["reset", "--soft", &parent])?;
    Ok(message)
}

/// Replaces `head` with a commit that also holds the index, under `message`, or under the
/// old message when `message` is blank. Hooks and signing run as for any commit.
pub(super) fn amend(
    host: &Host,
    cwd: &Path,
    head: &str,
    message: &str,
    stop: &Cancellation,
) -> Result<(), GitError> {
    require_unpublished(host, cwd, head)?;
    let (args, input): (&[&str], _) = if message.trim().is_empty() {
        (&["commit", "--amend", "--no-edit"], None)
    } else {
        (&["commit", "--amend", "--file=-"], Some(message.as_bytes()))
    };
    bytes_mutation(host, cwd, args, input, READ_LIMIT, false, stop).map(drop)
}

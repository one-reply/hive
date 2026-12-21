//! Undoing a commit with a new commit, which a published branch can take without a force push.
use super::changes::Synced;
use super::{GitError, branches, conflicts, history, run_stoppable};
use crate::command::Cancellation;
use crate::host::Host;
use std::path::Path;

/// Adds a commit that undoes `commit`. `None` when the revert stopped on a conflict: it is
/// left for [`crate::git::conflicts`] to continue or abort.
pub(super) fn commit(
    host: &Host,
    cwd: &Path,
    commit: &str,
    stop: &Cancellation,
) -> Result<Option<Synced>, GitError> {
    branches::require_clean(host, cwd)?;
    let oid = branches::resolve(host, cwd, commit)?;
    if history::parents(host, cwd, &oid)?.len() > 1 {
        return Err(GitError::Invalid(
            "Reverting a merge commit is left to the terminal: Git needs to know which parent to keep."
                .into(),
        ));
    }
    let reverted = run_stoppable(host, cwd, &["revert", "--no-edit", &oid], stop);
    if conflicts::paused(host, cwd, reverted)? {
        return Ok(None);
    }
    Ok(Some(Synced::Reverted { commit: oid }))
}

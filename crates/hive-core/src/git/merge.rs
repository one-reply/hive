//! Merging another branch into the current one: the start of the operation that
//! [`conflicts`] continues and aborts.
use super::changes::Synced;
use super::{GitError, conflicts, rebase, run_stoppable, status};
use crate::command::Cancellation;
use crate::host::Host;
use std::path::Path;

/// Blocking: merges the branch `reference` names into the current branch, fetching its
/// remote first when it is a remote-tracking branch.
///
/// Refused before Git changes anything on the terms a rebase is: a clean worktree on a branch
/// with commits, and a base other than that branch. The flags pin what a merge from the panel
/// means whatever `branch.<name>.mergeOptions` says: a real commit with Git's standard
/// message, no squash, no stash. Fast-forwarding follows `merge.ff`. `None` when Git stopped on
/// a conflict, leaving the merge for [`conflicts`] to continue or abort.
pub(super) fn from_branch(
    host: &Host,
    cwd: &Path,
    reference: &str,
    stop: &Cancellation,
) -> Result<Option<Synced>, GitError> {
    let (base, before) = rebase::fetched_base(host, cwd, reference, stop)?;
    let merged = run_stoppable(
        host,
        cwd,
        &[
            "merge",
            "--commit",
            "--no-edit",
            "--no-squash",
            "--no-autostash",
            // Git names the merge after the argument; the short name it listed is unambiguous
            // (`heads/develop` next to a tag), so the message reads like a terminal merge.
            &base.name,
        ],
        stop,
    );
    if conflicts::paused(host, cwd, merged)? {
        return Ok(None);
    }
    let after = status::read(host, cwd)?;
    Ok(Some(Synced::Merged {
        from: base.name,
        changed: after.oid != before.oid,
    }))
}

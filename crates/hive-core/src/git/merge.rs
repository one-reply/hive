//! Merging another branch into the current one: the start of the operation that
//! [`conflicts`] continues and aborts.
use super::changes::{self, Synced};
use super::{GitError, conflicts, rebase, run_stoppable, status};
use crate::command::Cancellation;
use crate::host::Host;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// How a merge brings the other branch in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeMode {
    /// Fast-forward when the branch has nothing of its own, otherwise a merge commit, unless
    /// `merge.ff` in the user's configuration says otherwise.
    #[default]
    Default,
    /// Always a merge commit, even where a fast-forward would do.
    NoFastForward,
    /// Only a fast-forward; refused when the branch has commits of its own.
    FastForwardOnly,
    /// The other branch's changes as one ordinary commit on top of the branch, with no link
    /// to the commits they came from.
    Squash,
}

impl MergeMode {
    /// Whether the merge may end in a commit whose message the user can write.
    pub fn takes_message(self) -> bool {
        !matches!(self, Self::FastForwardOnly)
    }

    /// The flags that pin this mode whatever `branch.<name>.mergeOptions` says.
    fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Default => &["--commit", "--no-squash"],
            Self::NoFastForward => &["--commit", "--no-squash", "--no-ff"],
            Self::FastForwardOnly => &["--no-squash", "--ff-only"],
            // `--ff` first: Git refuses `--squash` next to a configured `--no-ff`.
            Self::Squash => &["--ff", "--squash"],
        }
    }
}

/// Blocking: merges the branch `reference` names into `branch`, the current branch the user
/// confirmed it for, fetching its remote first when it is a remote-tracking branch.
///
/// Refused before Git changes anything on the terms a rebase is: a clean worktree still on
/// `branch`, with commits, and a base other than that branch. A blank `message` keeps Git's standard
/// one ("Merge branch 'x' into y"; for a squash, the list of squashed commits). Never stashes.
/// `None` when Git stopped on a conflict: an ordinary merge is left for [`conflicts`] to
/// continue or abort, a squash for a plain commit once the conflicts are resolved.
pub(super) fn from_branch(
    host: &Host,
    cwd: &Path,
    branch: &str,
    reference: &str,
    mode: MergeMode,
    message: &str,
    stop: &Cancellation,
) -> Result<Option<Synced>, GitError> {
    let (base, before) = rebase::fetched_base(host, cwd, branch, reference, stop)?;
    let message = message.trim();
    let mut args = vec!["merge", "--no-autostash"];
    args.extend_from_slice(mode.flags());
    if message.is_empty() || mode == MergeMode::Squash {
        args.push("--no-edit");
    } else {
        args.extend(["-m", message]);
    }
    // Git names the merge after the argument; the short name it listed is unambiguous
    // (`heads/develop` next to a tag), so the message reads like a terminal merge.
    args.extend(["--", &base.name]);
    let merged = run_stoppable(host, cwd, &args, stop);
    if conflicts::paused(host, cwd, merged)? {
        return Ok(None);
    }
    if mode == MergeMode::Squash {
        commit_squash(host, cwd, message, stop)?;
    }
    let after = status::read(host, cwd)?;
    Ok(Some(Synced::Merged {
        from: base.name,
        changed: after.oid != before.oid,
    }))
}

/// `merge --squash` only stages the result; this commits it, unless the branch already held
/// every change and nothing was staged.
fn commit_squash(
    host: &Host,
    cwd: &Path,
    message: &str,
    stop: &Cancellation,
) -> Result<(), GitError> {
    if !status::read(host, cwd)?
        .files
        .iter()
        .any(|file| file.staged.is_some())
    {
        return Ok(());
    }
    if message.is_empty() {
        // Git's own message: the squashed commits, from SQUASH_MSG.
        return run_stoppable(host, cwd, &["commit", "--no-edit"], stop).map(drop);
    }
    changes::commit(host, cwd, message, None, stop)
}

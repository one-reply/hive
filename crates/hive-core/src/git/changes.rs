//! Explicit index, commit, stash, remote, rebase and merge operations. No implicit staging
//! or automatic stash; the one force push is bound to the commits the user confirmed.
use super::{
    GitError, READ_LIMIT, branches, bytes_mutation, conflicts, diff, last_commit, merge, rebase,
    revert, stash, status,
};
use crate::command::Cancellation;
use crate::host::Host;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

mod delete_remote;
mod discard;
mod remote;
pub use delete_remote::{RemoteBranchDeletion, remote_branch_for_deletion};
pub use discard::Discard;
pub use remote::{ForcePushPreview, force_push_preview, remotes, upstream_remote};
pub(super) use remote::{fetch_remote, push_destination, remote_exists, remote_tip};

/// A user-requested Git mutation, scoped by the caller to one host and worktree.
#[derive(Clone, Serialize, Deserialize)]
pub enum Action {
    /// Stage the listed literal paths, including deletions.
    Stage(Vec<String>),
    /// Restore the listed index paths to HEAD, preserving working files.
    Unstage(Vec<String>),
    /// Apply the confirmed operation to these exact working-tree paths.
    Discard {
        kind: Discard,
        paths: Vec<String>,
        #[serde(default)]
        versions: Vec<String>,
    },
    /// Commit only the index, honoring hooks and signing configuration.
    Commit(String),
    /// Commit the index, then push; a push failure leaves the local commit intact.
    CommitAndPush {
        #[serde(default)]
        branch: String,
        message: String,
        remote: String,
        publish: bool,
    },
    /// Switch to an existing local branch with a clean checkout.
    Switch(String),
    /// Create a branch from a base; tracking is explicit.
    CreateBranch {
        name: String,
        base: String,
        track: bool,
    },
    /// Delete a local branch that no worktree has checked out; `force` discards unmerged
    /// commits, which the caller must have confirmed separately.
    DeleteBranch { name: String, force: bool },
    /// Delete only the confirmed branch at its last fetched commit on its configured remote.
    DeleteRemoteBranch(RemoteBranchDeletion),
    /// Fetch an explicitly selected remote.
    Fetch(String),
    /// Bring in the configured upstream: a fast-forward, or a merge commit once the branch
    /// has commits of its own.
    Pull,
    /// Push `branch` to the configured upstream or explicitly publish it to a remote; refused
    /// once the worktree has another branch checked out.
    Push {
        remote: String,
        publish: bool,
        #[serde(default)]
        branch: String,
    },
    /// Fetch the upstream's remote, replay the local commits on top of the upstream, then
    /// push them; a conflict leaves the rebase unfinished and nothing pushed.
    Sync { remote: String },
    /// Commit the index, then sync; a failure after the commit leaves it intact.
    CommitAndSync {
        #[serde(default)]
        branch: String,
        message: String,
        remote: String,
    },
    /// Replace the remote branch of the same name with `head`, unless the remote has moved
    /// off `expected` or the local branch off `head`: the commits [`ForcePushPreview`] read,
    /// whose replacement the caller must have confirmed.
    ForcePush {
        #[serde(default)]
        branch: String,
        #[serde(default)]
        destination: String,
        remote: String,
        expected: String,
        head: String,
    },
    /// Replay `branch`, the current branch, on top of the branch `onto` names by its full
    /// ref, fetching its remote first; the caller must have confirmed rewriting `branch`, so
    /// the rebase is refused once the worktree has another branch checked out.
    Rebase {
        onto: String,
        #[serde(default)]
        branch: String,
    },
    /// Merge the branch `from` names by its full ref into `branch`, the current branch, in
    /// `mode`, fetching its remote first; a blank `message` keeps Git's. Refused once the
    /// worktree has another branch checked out. A conflict leaves the merge unfinished.
    Merge {
        from: String,
        #[serde(default)]
        mode: merge::MergeMode,
        #[serde(default)]
        message: String,
        #[serde(default)]
        branch: String,
    },
    /// Resolve one unmerged path with a whole side, replacing the working file; the caller
    /// must have confirmed the loss of its content.
    ResolveWith { path: String, side: conflicts::Side },
    /// Abandon the unfinished merge, rebase, cherry-pick or revert.
    AbortOperation,
    /// Conclude the unfinished operation once every conflict is resolved.
    ContinueOperation,
    /// Set every change aside, untracked files included, for this worktree to restore.
    Stash,
    /// Restore the changes this worktree stashed last; a conflict keeps them stashed.
    PopStash,
    /// Undo the last commit `head`, keeping its changes staged. Refused once a remote holds
    /// it, for a merge or the first commit, and once HEAD has moved off it.
    UndoCommit { head: String },
    /// Replace the last commit `head` with one that also holds the index, under `message`, or
    /// its own message when that is blank. Refused once a remote holds it or HEAD moved off it.
    Amend { message: String, head: String },
    /// Add a commit that undoes `commit`; a conflict leaves the revert unfinished.
    Revert { commit: String },
}

// Even a failed command can contain a private draft or thousands of file names.
impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stage(paths) => return write!(f, "Stage({} paths)", paths.len()),
            Self::Unstage(paths) => return write!(f, "Unstage({} paths)", paths.len()),
            Self::Discard { kind, paths, .. } => {
                return write!(f, "{kind:?}({} paths)", paths.len());
            }
            Self::Commit(_) => "Commit",
            Self::CommitAndPush { .. } => "CommitAndPush",
            Self::Switch(_) => "Switch",
            Self::CreateBranch { .. } => "CreateBranch",
            Self::DeleteBranch { .. } => "DeleteBranch",
            Self::DeleteRemoteBranch(_) => "DeleteRemoteBranch",
            Self::Fetch(_) => "Fetch",
            Self::Pull => "Pull",
            Self::Push { .. } => "Push",
            Self::Sync { .. } => "Sync",
            Self::CommitAndSync { .. } => "CommitAndSync",
            Self::ForcePush { .. } => "ForcePush",
            Self::Rebase { .. } => "Rebase",
            Self::Merge { .. } => "Merge",
            Self::ResolveWith { .. } => "ResolveWith",
            Self::AbortOperation => "AbortOperation",
            Self::ContinueOperation => "ContinueOperation",
            Self::Stash => "Stash",
            Self::PopStash => "PopStash",
            Self::UndoCommit { .. } => "UndoCommit",
            Self::Amend { .. } => "Amend",
            Self::Revert { .. } => "Revert",
        })
    }
}

impl Action {
    /// Whether [`execute`] can end this action early: it runs hooks or talks to a remote, so
    /// it may take minutes. A checkout counts: it runs `post-checkout` and content filters
    /// such as LFS, which download. The rest are local and finish at once.
    pub fn is_stoppable(&self) -> bool {
        matches!(
            self,
            Action::Commit(_)
                | Action::CommitAndPush { .. }
                | Action::Switch(_)
                | Action::CreateBranch { .. }
                | Action::DeleteRemoteBranch(_)
                | Action::AbortOperation
                | Action::Fetch(_)
                | Action::Pull
                | Action::Push { .. }
                | Action::Sync { .. }
                | Action::CommitAndSync { .. }
                | Action::ForcePush { .. }
                | Action::Rebase { .. }
                | Action::Merge { .. }
                | Action::ContinueOperation
                | Action::Amend { .. }
                | Action::Revert { .. }
        )
    }
}

/// What a commit, a remote operation, a rebase or a merge changed, for a short confirmation
/// once it finishes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Synced {
    /// Committed what was staged.
    Committed,
    /// Fetched `remote`; `incoming` counts upstream commits not yet in HEAD, known only
    /// when the current branch tracks that remote.
    Fetched {
        remote: String,
        incoming: Option<usize>,
    },
    /// Brought in this many upstream commits; zero means it was already up to date.
    Pulled { commits: usize },
    /// Sent this many commits to the branch's upstream on `remote`.
    Pushed { remote: String, commits: usize },
    /// Created the branch on `remote` and started tracking it.
    Published { remote: String },
    /// Deleted the named branch on its remote.
    DeletedRemoteBranch { remote: String, branch: String },
    /// Synced with the upstream on `remote`: `pulled` commits came in and the local ones
    /// were replayed on top of them, then `pushed` commits went out.
    PulledAndPushed {
        remote: String,
        pulled: usize,
        pushed: usize,
    },
    /// Replaced the branch on `remote` with the local one.
    ForcePushed { remote: String },
    /// Replayed the branch on top of `onto`; unchanged when it already contained it.
    Rebased {
        onto: String,
        changed: bool,
        /// The upstream still holds the commits as they were before the replay.
        needs_force_push: bool,
    },
    /// Merged `from` into the branch; unchanged when the branch already contained it.
    Merged { from: String, changed: bool },
    /// Set the worktree's changes aside.
    Stashed,
    /// Brought the worktree's stashed changes back.
    Popped,
    /// Undid the last commit, whose `message` the user may want to commit again.
    Uncommitted { message: String },
    /// Replaced the last commit.
    Amended,
    /// Added a commit that undoes `commit`.
    Reverted { commit: String },
}

impl fmt::Display for Synced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Committed => f.write_str("Committed"),
            Self::Fetched {
                remote,
                incoming: Some(0),
            } => write!(f, "Fetched {remote} · up to date"),
            Self::Fetched {
                remote,
                incoming: Some(count),
            } => write!(f, "Fetched {remote} · {} to pull", commits(*count)),
            Self::Fetched {
                remote,
                incoming: None,
            } => write!(f, "Fetched {remote}"),
            Self::Pulled { commits: 0 } => f.write_str("Already up to date"),
            Self::Pulled { commits: count } => write!(f, "Pulled {}", commits(*count)),
            Self::Pushed { remote, commits: 0 } => write!(f, "Pushed to {remote}"),
            Self::Pushed {
                remote,
                commits: count,
            } => write!(f, "Pushed {} to {remote}", commits(*count)),
            Self::Published { remote } => write!(f, "Published to {remote}"),
            Self::PulledAndPushed {
                remote,
                pulled: 0,
                pushed: 0,
            } => write!(f, "Already in sync with {remote}"),
            Self::PulledAndPushed {
                pulled, pushed: 0, ..
            } => write!(f, "Pulled {}", commits(*pulled)),
            Self::PulledAndPushed {
                remote,
                pulled: 0,
                pushed,
            } => write!(f, "Pushed {} to {remote}", commits(*pushed)),
            Self::PulledAndPushed {
                remote,
                pulled,
                pushed,
            } => write!(
                f,
                "Pulled {}, pushed {pushed} to {remote}",
                commits(*pulled)
            ),
            Self::ForcePushed { remote } => write!(f, "Force-pushed to {remote}"),
            Self::DeletedRemoteBranch { remote, branch } => {
                write!(f, "Deleted {branch} on {remote}")
            }
            Self::Rebased {
                onto,
                changed: false,
                ..
            } => write!(f, "Already up to date with {onto}"),
            Self::Rebased {
                onto,
                needs_force_push: false,
                ..
            } => write!(f, "Rebased onto {onto}"),
            Self::Rebased { onto, .. } => {
                write!(f, "Rebased onto {onto} · Force Push to update the remote")
            }
            Self::Merged {
                from,
                changed: false,
            } => write!(f, "Already up to date with {from}"),
            Self::Merged { from, .. } => write!(f, "Merged {from}"),
            Self::Stashed => f.write_str("Stashed changes"),
            Self::Popped => f.write_str("Restored stashed changes"),
            Self::Uncommitted { .. } => f.write_str("Undid the last commit"),
            Self::Amended => f.write_str("Amended the last commit"),
            Self::Reverted { commit } => {
                write!(f, "Reverted {}", commit.get(..7).unwrap_or(commit))
            }
        }
    }
}

fn commits(count: usize) -> String {
    match count {
        1 => "1 commit".into(),
        count => format!("{count} commits"),
    }
}

pub(super) fn paths(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    paths: &[String],
) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(());
    }
    for path in paths {
        diff::validate_path(path)?;
    }
    let mut command = vec!["--literal-pathspecs"];
    command.extend_from_slice(args);
    // NUL stdin avoids shell expansion and ARG_MAX for a large Stage All.
    command.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    let input: Vec<u8> = paths
        .iter()
        .flat_map(|p| p.bytes().chain(std::iter::once(0)))
        .collect();
    bytes_mutation(
        host,
        cwd,
        &command,
        Some(&input),
        READ_LIMIT,
        false,
        &Cancellation::default(),
    )
    .map(drop)
}

/// Execute one mutation synchronously. Call only on a background executor.
///
/// Remote operations and a finished rebase or merge report what they changed; local
/// mutations and a replay or merge that stopped on a conflict return `None`.
///
/// `stop` ends the commands that run hooks or talk to a remote (commit, checkout, fetch, pull,
/// push, sync, rebase, merge, and aborting or continuing an operation). A command ended midway
/// reports an unknown outcome; one the stop reached before it started reports that it changed
/// nothing. The quick local mutations ignore the stop.
pub fn execute(
    host: &Host,
    cwd: &Path,
    action: &Action,
    stop: &Cancellation,
) -> Result<Option<Synced>, GitError> {
    let local = match action {
        Action::Fetch(remote) => return remote::fetch(host, cwd, remote, stop).map(Some),
        Action::DeleteRemoteBranch(deletion) => return deletion.execute(host, cwd, stop).map(Some),
        Action::Pull => return remote::pull(host, cwd, stop),
        Action::Push {
            remote,
            publish,
            branch,
        } => {
            return remote::push_branch(host, cwd, branch, remote, *publish, stop).map(Some);
        }
        Action::Sync { remote } => return remote::sync(host, cwd, remote, None, stop),
        Action::CommitAndSync {
            message,
            remote,
            branch,
        } => {
            // Reject what the sync would refuse before creating a local commit.
            remote::upstream_route(host, cwd, remote)?;
            require_fully_staged(host, cwd)?;
            commit(host, cwd, message, Some(branch), stop)?;
            return remote::sync(host, cwd, remote, Some(branch), stop).map_err(|source| {
                GitError::SyncAfterCommit {
                    branch: branch.clone(),
                    source: Box::new(source),
                }
            });
        }
        Action::ForcePush {
            branch,
            destination,
            remote,
            expected,
            head,
        } => {
            return remote::force_push(
                host,
                cwd,
                remote,
                (branch, destination),
                expected,
                head,
                stop,
            )
            .map(Some);
        }
        Action::Rebase { onto, branch } => {
            return rebase::onto_branch(host, cwd, branch, onto, stop);
        }
        Action::Merge {
            from,
            mode,
            message,
            branch,
        } => return merge::from_branch(host, cwd, branch, from, *mode, message, stop),
        Action::Stage(selected) => paths(host, cwd, &["add", "-A"], selected),
        Action::Unstage(selected) => {
            if status::read(host, cwd)?.oid.is_some() {
                paths(host, cwd, &["restore", "--staged"], selected)
            } else {
                paths(
                    host,
                    cwd,
                    &["rm", "--cached", "--ignore-unmatch", "-r"],
                    selected,
                )
            }
        }
        Action::Discard {
            kind,
            paths,
            versions,
        } => kind.execute(host, cwd, paths, versions),
        Action::Commit(message) => {
            return commit(host, cwd, message, None, stop).map(|()| Some(Synced::Committed));
        }
        Action::CommitAndPush {
            branch,
            message,
            remote,
            publish,
        } => {
            // Reject an unavailable destination before creating a local commit.
            remote::push_route(host, cwd, remote, *publish)?;
            commit(host, cwd, message, Some(branch), stop)?;
            remote::push_branch(host, cwd, branch, remote, *publish, stop)
                .map(drop)
                .map_err(|source| GitError::PushAfterCommit {
                    branch: branch.clone(),
                    source: Box::new(source),
                })
        }
        Action::Switch(name) => branches::switch(host, cwd, name, stop),
        Action::DeleteBranch { name, force } => branches::delete(host, cwd, name, *force),
        Action::CreateBranch { name, base, track } => {
            branches::create(host, cwd, name, base, *track, stop)
        }
        Action::ResolveWith { path, side } => conflicts::resolve_with(host, cwd, path, *side),
        Action::AbortOperation => conflicts::abort(host, cwd, stop),
        Action::ContinueOperation => conflicts::continue_operation(host, cwd, stop),
        Action::Stash => return stash::push(host, cwd).map(|()| Some(Synced::Stashed)),
        Action::PopStash => {
            return stash::pop(host, cwd).map(|restored| restored.then_some(Synced::Popped));
        }
        Action::UndoCommit { head } => {
            return last_commit::undo(host, cwd, head)
                .map(|message| Some(Synced::Uncommitted { message }));
        }
        Action::Amend { message, head } => {
            return last_commit::amend(host, cwd, head, message, stop)
                .map(|()| Some(Synced::Amended));
        }
        Action::Revert { commit } => return revert::commit(host, cwd, commit, stop),
    };
    local.map(|()| None)
}

pub(super) fn commit(
    host: &Host,
    cwd: &Path,
    message: &str,
    confirmed: Option<&str>,
    stop: &Cancellation,
) -> Result<(), GitError> {
    if message.trim().is_empty() {
        return Err(GitError::Invalid("Enter a commit message.".into()));
    }
    let state = status::read(host, cwd)?;
    if let Some(branch) = confirmed {
        branches::require_current(state.branch.as_deref(), branch)?;
    }
    if state.has_conflicts() {
        return Err(GitError::Invalid(
            "Resolve conflicts before committing.".into(),
        ));
    }
    bytes_mutation(
        host,
        cwd,
        &["commit", "--file=-"],
        Some(message.as_bytes()),
        READ_LIMIT,
        false,
        stop,
    )
    .map(drop)
}

/// A sync rebases, which needs no tracked changes: every one has to be in the commit.
fn require_fully_staged(host: &Host, cwd: &Path) -> Result<(), GitError> {
    let status = status::read(host, cwd)?;
    if status
        .files
        .iter()
        .any(status::FileChange::has_unstaged_edit)
    {
        return Err(GitError::Invalid(
            "Stage or discard the remaining changes first: syncing needs a clean worktree after the commit.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

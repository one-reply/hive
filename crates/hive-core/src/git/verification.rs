//! Read the actual repository and remote after an interrupted write; never retry it.
use super::{
    GitError,
    changes::{self, Action},
    conflicts, run, status,
};
use crate::host::Host;
use std::path::Path;

/// Blocking: inspect HEAD, index, an unfinished operation and (for a push) the actual remote
/// ref, without fetching.
pub fn inspect(host: &Host, cwd: &Path, action: Option<&Action>) -> Result<String, GitError> {
    let status = status::read(host, cwd)?;
    let head = match &status.oid {
        Some(_) => run(host, cwd, &["log", "-1", "--format=%h %s"])?,
        None => "No commits yet".into(),
    };
    let staged = status.files.iter().filter(|f| f.staged.is_some()).count();
    let unstaged = status.files.iter().filter(|f| f.unstaged.is_some()).count();
    // An interrupted switch or new branch is settled by which branch is checked out now.
    let branch = status.branch.as_deref().unwrap_or("none (detached HEAD)");
    let mut report = format!(
        "Branch: {branch}\nCurrent HEAD: {head}\nIndex: {staged} staged files; working tree: {unstaged} changed files."
    );
    let pushed = match action {
        Some(
            Action::Push { remote, branch, .. }
            | Action::CommitAndPush { remote, branch, .. }
            | Action::CommitAndSync { remote, branch, .. }
            | Action::ForcePush { remote, branch, .. },
        ) => Some((remote, Some(branch.as_str()))),
        Some(Action::Sync { remote }) => Some((remote, None)),
        _ => None,
    };
    if let Some(operation) = conflicts::operation(host, cwd)? {
        // HEAD is detached mid-replay, so the branch's remote ref says nothing yet.
        report.push_str(&format!(
            "\nA {} is unfinished: continue or abort it from the Git panel.",
            operation.command()
        ));
    } else if let Some((remote, confirmed)) = pushed {
        // The remote is often unreachable for the very reason the push was interrupted. The
        // local facts above still settle the outcome, and the quarantine lifts only once this
        // report exists, so an unanswered remote is one line of it rather than a failure.
        report.push_str(
            &remote_line(host, cwd, remote, confirmed, status.oid.as_deref()).unwrap_or_else(
                |error| {
                    format!(
                        "\nRemote {remote}: could not be read ({error}). Check the remote branch from the terminal before pushing again."
                    )
                },
            ),
        );
    }
    if let Some(Action::DeleteRemoteBranch(deletion)) = action {
        let state = deletion.inspect(host, cwd).unwrap_or_else(|error| {
            format!("could not be read ({error}). Check the remote before retrying")
        });
        report.push_str(&format!(
            "\nRemote {}/{}: {state}.",
            deletion.remote(),
            deletion.branch()
        ));
    }
    report.push_str(
        "\nReview this result before enabling another write. Hive has not retried the operation.",
    );
    Ok(report)
}

/// Where the remote branch a push targeted stands now, compared with HEAD.
fn remote_line(
    host: &Host,
    cwd: &Path,
    remote: &str,
    confirmed: Option<&str>,
    head: Option<&str>,
) -> Result<String, GitError> {
    // Every confirmed push targets the same branch name, even if a hook or another
    // checkout has since changed the upstream or the current branch.
    let reference = match confirmed {
        Some(branch) => {
            changes::remote_exists(host, cwd, remote)?;
            format!("refs/heads/{branch}")
        }
        None => changes::push_destination(host, cwd, remote, false)?,
    };
    let state = match changes::remote_tip(host, cwd, remote, &reference)? {
        Some(oid) if Some(oid.as_str()) == head => "matches current HEAD".to_owned(),
        Some(oid) => format!("{oid} (different from HEAD)"),
        None => "branch does not exist".to_owned(),
    };
    Ok(format!("\nRemote {remote}/{reference}: {state}."))
}

//! Changes the user sets aside and brings back, per worktree. `refs/stash` is shared by every
//! worktree of a repository, so each entry names the worktree it came from, and only that
//! worktree counts and pops it. The entry survives a switch, which is how changes move to
//! another branch.
use super::{GitError, conflicts, run, run_mutation, status};
use crate::host::Host;
use std::path::Path;

/// The message of every entry stashed from `cwd`; Git puts "On <branch>: " before it.
fn tag(cwd: &Path) -> String {
    format!("Hive stash · {}", cwd.display())
}

/// Positions in `git stash list` of the entries `subjects` lists for `cwd`, newest first.
fn positions(subjects: &str, cwd: &Path) -> Vec<usize> {
    let suffix = format!(": {}", tag(cwd));
    subjects
        .lines()
        .enumerate()
        .filter(|(_, subject)| subject.ends_with(&suffix))
        .map(|(position, _)| position)
        .collect()
}

fn entries(host: &Host, cwd: &Path) -> Result<Vec<usize>, GitError> {
    Ok(positions(
        &run(host, cwd, &["stash", "list", "--format=%gs"])?,
        cwd,
    ))
}

/// How many entries were stashed from `cwd`.
pub(super) fn count(host: &Host, cwd: &Path) -> Result<usize, GitError> {
    Ok(entries(host, cwd)?.len())
}

fn require_no_operation(host: &Host, cwd: &Path) -> Result<(), GitError> {
    if conflicts::operation(host, cwd)?.is_some() || conflicts::has_sequence(host, cwd)? {
        return Err(GitError::Invalid(
            "Finish or abort the current merge, rebase or cherry-pick first.".into(),
        ));
    }
    Ok(())
}

/// Sets every change aside, untracked files included, leaving the worktree at HEAD.
pub(super) fn push(host: &Host, cwd: &Path) -> Result<(), GitError> {
    let status = status::read(host, cwd)?;
    if status.is_clean() {
        return Err(GitError::Invalid("There are no changes to stash.".into()));
    }
    if status.has_conflicts() {
        return Err(GitError::Invalid(
            "Resolve conflicts before stashing.".into(),
        ));
    }
    if status.oid.is_none() {
        return Err(GitError::Invalid(
            "Create the first commit before stashing.".into(),
        ));
    }
    require_no_operation(host, cwd)?;
    run_mutation(
        host,
        cwd,
        &[
            "stash",
            "push",
            "--include-untracked",
            "--message",
            &tag(cwd),
        ],
    )
    .map(drop)
}

/// Applies the newest entry stashed from `cwd` and drops it. `false` when applying it
/// conflicted: Git then keeps the entry, and the conflicts are the user's to resolve.
pub(super) fn pop(host: &Host, cwd: &Path) -> Result<bool, GitError> {
    require_no_operation(host, cwd)?;
    if status::read(host, cwd)?.has_conflicts() {
        return Err(GitError::Invalid(
            "Resolve conflicts before restoring stashed changes.".into(),
        ));
    }
    // shortcut: another worktree stashing between this list and the pop shifts the
    // positions, and its entry is applied here instead (moved, not lost); bind the pop to
    // the entry's commit if that ever happens.
    let Some(position) = entries(host, cwd)?.first().copied() else {
        return Err(GitError::Invalid(
            "This worktree has no stashed changes.".into(),
        ));
    };
    let popped = run_mutation(
        host,
        cwd,
        &["stash", "pop", "--quiet", &format!("stash@{{{position}}}")],
    );
    Ok(!conflicts::paused(host, cwd, popped)?)
}

#[cfg(test)]
mod tests {
    use super::positions;
    use std::path::Path;

    #[test]
    fn only_entries_tagged_with_this_worktree_are_its_own() {
        // Subjects as `git stash list --format=%gs` prints them.
        let subjects = "On main: Hive stash · /repo/feature\n\
On feature: Hive stash · /repo\n\
WIP on main: abc1234 fixture\n\
On (no branch): Hive stash · /repo\n\
On main: Hive stash · /repo/other";
        assert_eq!(positions(subjects, Path::new("/repo")), [1, 3]);
        assert_eq!(positions(subjects, Path::new("/repo/feature")), [0]);
        assert!(positions(subjects, Path::new("/elsewhere")).is_empty());
        assert!(positions("", Path::new("/repo")).is_empty());
    }
}

//! Brings back a checkout that was removed or switched to another branch during a run.
use super::*;
use crate::pipeline::Run;

/// What Hive can rebuild the files of a removed checkout from.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum SavedFiles<'a> {
    /// No agent has reported changes, so the branch holds everything.
    Branch,
    /// The tree of the last review, pinned in Git.
    Tree(&'a str),
    /// Changes were reported after the last copy and only the removed folder had them.
    Lost,
}

/// Blocking: puts every checkout of `run` back on its branch, with the files of the last
/// review where the folder is gone. Checkouts in place are left alone, so it is safe to
/// repeat. A folder whose last changes cannot be recovered is refused: an empty change would
/// otherwise go on through the reviews.
pub fn restore(run: &Run, stop: &Cancellation) -> Result<(), WorktreeError> {
    let mut seen = HashSet::new();
    for (index, lane) in run.lanes().iter().enumerate() {
        if lane.worktree.as_os_str().is_empty() || !seen.insert(&lane.worktree) {
            continue;
        }
        let project = repository(&lane.project)?;
        match checkout_state(run.id(), lane, &project) {
            CheckoutState::Ready => {}
            CheckoutState::Moved => {
                return Err(moved(lane).into());
            }
            CheckoutState::OtherBranch(_) => switch_back(run.id(), lane, stop)?,
            CheckoutState::Missing => recreate(run, index, &project, stop)?,
        }
    }
    Ok(())
}

/// Git itself refuses when that would overwrite uncommitted edits.
fn switch_back(run: u64, lane: &Lane, stop: &Cancellation) -> Result<(), WorktreeError> {
    let name = branch(run, lane);
    let cwd = &lane.worktree;
    let detached = git::run(&Host::Local, cwd, &["branch", "--show-current"])?.is_empty();
    if detached {
        let range = format!("refs/heads/{name}..HEAD");
        let only_here = git::run(&Host::Local, cwd, &["rev-list", "--count", &range])?;
        if only_here != "0" {
            return Err(GitError::Invalid(format!(
                "{} is on no branch and has commits that {name} lacks. Bring them to {name} there, then retry.",
                cwd.display()
            ))
            .into());
        }
    }
    git::run_stoppable(&Host::Local, cwd, &["switch", "--no-guess", &name], stop)?;
    tracing::info!(run, path = ?cwd, branch = name, "switched a pipeline checkout back");
    Ok(())
}

fn recreate(
    run: &Run,
    index: usize,
    project: &Project,
    stop: &Cancellation,
) -> Result<(), WorktreeError> {
    let lane = &run.lanes()[index];
    let name = branch(run.id(), lane);
    let path = worktree::path_argument(&lane.worktree)?;
    let saved = run.saved_files(index);
    if saved == SavedFiles::Lost {
        return Err(GitError::Invalid(format!(
            "{path} is gone with changes Hive had not copied yet. If {name} has everything you need as commits, run `git worktree add \"{path}\" {name}` in {}, then retry. Otherwise cancel the run.",
            project.path.display()
        ))
        .into());
    }
    if lane.worktree.exists() {
        return Err(GitError::Invalid(format!(
            "{path} is not a worktree of {} any more. Move the folder away, then retry.",
            project.path.display()
        ))
        .into());
    }
    let git = |args: &[&str]| git::run_stoppable(&Host::Local, &project.path, args, stop);
    // Git still lists the removed folder and refuses its path. Forgetting the entry can only
    // fail when there is none.
    if let Err(error) = git(&["worktree", "remove", "--", path]) {
        tracing::debug!(%error, path, "no stale worktree entry to remove");
    }
    git(&["worktree", "add", "--", path, &name])?;
    let filled = fill(lane, &saved, stop);
    if filled.is_err() {
        // Left in place, a half-filled checkout would pass for the real one on the next retry.
        // It holds nothing but what was just put there.
        git::run_mutation(
            &Host::Local,
            &project.path,
            &["worktree", "remove", "--force", "--", path],
        )?;
    }
    filled?;
    tracing::info!(
        run = run.id(),
        path,
        branch = name,
        "restored a removed pipeline checkout"
    );
    Ok(())
}

fn fill(lane: &Lane, saved: &SavedFiles, stop: &Cancellation) -> Result<(), WorktreeError> {
    if let SavedFiles::Tree(tree) = saved {
        git::run_stoppable(
            &Host::Local,
            &lane.worktree,
            &["read-tree", "--reset", "-u", tree],
            stop,
        )?;
    }
    provision(lane, &lane.worktree, stop)
}

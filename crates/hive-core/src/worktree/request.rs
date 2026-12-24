//! A worktree on the branch of a pull or merge request instead of a new one.

use super::{WorktreeError, folder_name, path_argument};
use crate::command::Cancellation;
use crate::git::{self, GitError, branches, pull_request::task};
use crate::projects::{Head, Project, Worktree};

/// Blocking: creates a worktree on `request`'s branch, fetched from the remote that is the
/// request's repository. `name` is the folder name; a blank or absent one takes the branch's.
///
/// An existing local branch of that name is used when it already holds the request's commit,
/// and moved forward when it only lacks commits. One checked out elsewhere, or one that has
/// diverged from the request, is left alone and refused. `stop` ends the fetch or checkout.
pub fn create_for_request(
    project: &Project,
    name: Option<&str>,
    request: &task::RequestHead,
    stop: &Cancellation,
) -> Result<Worktree, WorktreeError> {
    let remote = task::repositories(&project.host, &project.path)?
        .into_iter()
        .find(|(_, repository)| repository.eq_ignore_ascii_case(request.repository()))
        .map(|(remote, _)| remote)
        .ok_or_else(|| {
            refused(format!(
                "None of this project's remotes is {}. Open the project that has it, or add it \
                 as a remote.",
                request.repository()
            ))
        })?;
    create_from(project, name, &remote, request, stop)
}

/// [`create_for_request`] once the remote is known.
fn create_from(
    project: &Project,
    name: Option<&str>,
    remote: &str,
    request: &task::RequestHead,
    stop: &Cancellation,
) -> Result<Worktree, WorktreeError> {
    let (host, root) = (&project.host, project.path.as_path());
    let branch = request.local_branch();
    let existing = branches::list(host, root)?
        .into_iter()
        .find(|b| b.local_name() == Some(&branch));
    if let Some(path) = existing.as_ref().and_then(|b| b.worktree.as_ref()) {
        return Err(refused(format!(
            "{branch} is already checked out in {}. Work there, or switch that worktree to \
             another branch first.",
            path.display()
        )));
    }
    let upstream = fetch(project, remote, request, stop)?;
    let folder = name
        .map(folder_name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| free_folder(project, &branch));
    let path = project.worktrees_dir().join(folder);
    let path_arg = path_argument(&path)?;
    if existing.is_some() {
        bring_up(project, &branch, request.commit())?;
        git::run_stoppable(host, root, &["worktree", "add", path_arg, &branch], stop)?;
    } else {
        let args = [
            "worktree",
            "add",
            "--no-track",
            "-b",
            &branch,
            path_arg,
            request.commit(),
        ];
        git::run_stoppable(host, root, &args, stop)?;
        // The worktree is complete without it; only `git pull` needs to be told where from.
        if let Some(upstream) = upstream {
            let set = format!("--set-upstream-to={upstream}");
            if let Err(error) = git::run_mutation(host, root, &["branch", &set, &branch]) {
                tracing::warn!(%branch, %error, "could not set the request branch's upstream");
            }
        }
    }
    tracing::info!(?path, %branch, "created worktree for a request");
    Ok(Worktree {
        path,
        head: Head::Branch(branch),
    })
}

/// Brings the request's commit into the repository. Returns the remote-tracking ref the new
/// branch should follow, when the request's branch is the remote's own.
fn fetch(
    project: &Project,
    remote: &str,
    request: &task::RequestHead,
    stop: &Cancellation,
) -> Result<Option<String>, WorktreeError> {
    let (host, root) = (&project.host, project.path.as_path());
    let fetch = |refspec: &str| {
        let args = [
            "-c",
            "credential.interactive=false",
            "fetch",
            "--no-tags",
            remote,
            refspec,
        ];
        git::run_stoppable(host, root, &args, stop)
    };
    let commit = format!("{}^{{commit}}", request.commit());
    let has_commit = || git::run(host, root, &["cat-file", "-e", &commit]).is_ok();
    let mut upstream = None;
    if !request.is_fork() {
        let tracking = format!("refs/remotes/{remote}/{}", request.branch());
        match fetch(&format!("+refs/heads/{}:{tracking}", request.branch())) {
            Ok(_) => upstream = Some(tracking),
            // A merged request's branch is often deleted; the request's own ref stays.
            Err(error) => tracing::info!(%error, "could not fetch the request's branch"),
        }
    }
    if !has_commit() {
        fetch(&request.request_ref())?;
    }
    if !has_commit() {
        return Err(refused(
            "The request changed since it was loaded. Load it again.".into(),
        ));
    }
    Ok(upstream)
}

/// Makes the existing local `branch` hold `commit` without losing anything on it.
fn bring_up(project: &Project, branch: &str, commit: &str) -> Result<(), WorktreeError> {
    let (host, root) = (&project.host, project.path.as_path());
    let reference = format!("refs/heads/{branch}");
    let local = git::run(host, root, &["rev-parse", "--verify", &reference])?;
    let is_ancestor = |old: &str, new: &str| match git::run(
        host,
        root,
        &["merge-base", "--is-ancestor", old, new],
    ) {
        Ok(_) => Ok(true),
        Err(GitError::Failed { code: Some(1), .. }) => Ok(false),
        Err(error) => Err(error),
    };
    if is_ancestor(commit, &local)? {
        return Ok(());
    }
    if !is_ancestor(&local, commit)? {
        return Err(refused(format!(
            "Local branch {branch} and the request have both moved on. Rename or delete \
             {branch}, then try again."
        )));
    }
    // Naming the old value makes Git refuse if the branch moved in the meantime.
    git::run_mutation(host, root, &["update-ref", &reference, commit, &local])?;
    Ok(())
}

/// The branch as a folder name, numbered past the worktrees and folders already there.
fn free_folder(project: &Project, branch: &str) -> String {
    let base = folder_name(branch);
    let base = if base.is_empty() { "request" } else { &base };
    let taken = |name: &str| {
        project.worktrees.iter().any(|w| w.name() == name)
            || (project.host.is_local() && project.worktrees_dir().join(name).exists())
    };
    std::iter::once(base.to_owned())
        .chain((2..).map(|tier| format!("{base}-{tier}")))
        .find(|name| !taken(name))
        .expect("an endless sequence of distinct names has a free one")
}

fn refused(message: String) -> WorktreeError {
    GitError::Invalid(message).into()
}

#[cfg(test)]
mod tests;

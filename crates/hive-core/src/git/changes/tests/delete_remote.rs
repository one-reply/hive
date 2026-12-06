use super::*;
use crate::git::verification;

const TRACKED: &str = "refs/remotes/team/fork/archive/topic";

fn topic() -> (Repo, Repo) {
    let (repo, remote) = published();
    repo.git(&["remote", "rename", "origin", "team/fork"]);
    repo.git(&["branch", "archive/topic"]);
    repo.git(&["push", "team/fork", "refs/heads/archive/topic"]);
    (repo, remote)
}

fn preview(repo: &Repo, reference: &str) -> Result<RemoteBranchDeletion, GitError> {
    remote_branch_for_deletion(&Host::Local, &repo.0, reference)
}

#[test]
fn deleting_a_remote_branch_only_changes_the_selected_server_head_and_its_tracking_ref() {
    let (repo, remote) = topic();
    repo.git(&["tag", "archive/topic"]);
    repo.git(&["push", "team/fork", "refs/tags/archive/topic"]);
    repo.git(&["tag", "-a", "unsent", "-m", "never push this"]);
    repo.git(&["config", "push.followTags", "true"]);
    repo.git(&["config", "remote.team/fork.mirror", "true"]);
    repo.write("dirty", "uncommitted");
    let delete = preview(&repo, TRACKED).unwrap();
    assert_eq!(delete.remote(), "team/fork");
    assert_eq!(delete.branch(), "archive/topic");
    let action = Action::DeleteRemoteBranch(delete);
    let inspect = || verification::inspect(&Host::Local, &repo.0, Some(&action)).unwrap();
    assert!(action.is_stoppable());
    assert!(inspect().contains("Remote team/fork/archive/topic: branch exists at "));
    assert_eq!(
        repo.action(action.clone()).unwrap().unwrap().to_string(),
        "Deleted archive/topic on team/fork"
    );
    assert!(inspect().contains("Remote team/fork/archive/topic: branch does not exist"));
    assert_eq!(
        remote.git(&["branch", "--list", "--format=%(refname)"]),
        "refs/heads/main"
    );
    assert_eq!(remote.git(&["tag", "-l"]), "archive/topic");
    assert_ne!(repo.git(&["branch", "--list", "archive/topic"]), "");
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    assert_eq!(repo.git(&["status", "--porcelain"]), "?? dirty");
    assert!(preview(&repo, TRACKED).is_err());
}

#[test]
fn a_changed_remote_tip_or_server_refusal_leaves_the_branch_in_place() {
    let (repo, remote) = topic();
    let action = Action::DeleteRemoteBranch(preview(&repo, TRACKED).unwrap());
    remote.git(&["config", "receive.denyDeletes", "true"]);
    assert!(
        repo.action(action.clone())
            .unwrap_err()
            .stderr()
            .contains("deletion prohibited")
    );
    remote.git(&["config", "receive.denyDeletes", "false"]);
    repo.write("change", "someone pushed a new commit");
    repo.commit();
    repo.git(&["push", "team/fork", "HEAD:refs/heads/archive/topic"]);
    // Keep the old tracking tip, as if a different clone pushed the change.
    repo.git(&["update-ref", TRACKED, "HEAD^"]);
    let error = repo.action(action.clone()).unwrap_err();
    assert!(
        error.to_string().contains("changed since you confirmed"),
        "{error}"
    );
    assert_eq!(
        remote.git(&["rev-parse", "refs/heads/archive/topic"]),
        repo.git(&["rev-parse", "HEAD"])
    );
    remote.git(&["update-ref", "-d", "refs/heads/archive/topic"]);
    let error = repo.action(action).unwrap_err();
    assert!(error.to_string().contains("git fetch --prune"), "{error}");
    assert_eq!(
        repo.git(&["rev-parse", TRACKED]),
        repo.git(&["rev-parse", "HEAD^"])
    );
}

#[test]
fn custom_fetch_refspecs_identify_the_server_branch_and_refuse_ambiguous_destinations() {
    let (repo, remote) = topic();
    let custom = "refs/remotes/cache/display/topic";
    repo.git(&[
        "config",
        "--replace-all",
        "remote.team/fork.fetch",
        "+refs/heads/archive/*:refs/remotes/cache/display/*",
    ]);
    repo.git(&["fetch", "team/fork"]);
    let delete = preview(&repo, custom).unwrap();
    assert_eq!(delete.branch(), "archive/topic");
    assert_eq!(delete.remote(), "team/fork");
    let action = Action::DeleteRemoteBranch(delete);
    repo.git(&[
        "config",
        "--add",
        "remote.team/fork.fetch",
        "^refs/heads/archive/topic",
    ]);
    assert!(preview(&repo, custom).is_err());
    repo.git(&[
        "config",
        "--unset",
        "--fixed-value",
        "remote.team/fork.fetch",
        "^refs/heads/archive/topic",
    ]);
    repo.git(&["remote", "add", "other", remote.0.to_str().unwrap()]);
    repo.git(&[
        "config",
        "remote.other.fetch",
        "+refs/heads/main:refs/remotes/cache/display/topic",
    ]);
    assert!(repo.action(action.clone()).is_err());
    repo.git(&["config", "--unset", "remote.other.fetch"]);
    repo.action(action).unwrap();
    assert_eq!(
        remote.git(&["branch", "--list", "--format=%(refname)"]),
        "refs/heads/main"
    );
}

#[test]
fn missing_local_symbolic_and_multi_destination_refs_cannot_delete_a_remote_branch() {
    let (repo, remote) = topic();
    repo.git(&["symbolic-ref", "refs/remotes/team/fork/HEAD", TRACKED]);
    for reference in [
        "refs/remotes/team/fork/HEAD",
        "refs/remotes/team/fork/archive",
        "refs/heads/main",
        "--mirror",
        "refs/remotes/team/fork/*",
    ] {
        assert!(preview(&repo, reference).is_err(), "{reference}");
    }
    let action = Action::DeleteRemoteBranch(preview(&repo, TRACKED).unwrap());
    let other = Repo::new();
    repo.git(&[
        "remote",
        "set-url",
        "--push",
        "team/fork",
        other.0.to_str().unwrap(),
    ]);
    assert!(repo.action(action.clone()).is_err());
    repo.git(&[
        "remote",
        "set-url",
        "--push",
        "--add",
        "team/fork",
        remote.0.to_str().unwrap(),
    ]);
    assert!(repo.action(action).is_err());
    assert_eq!(
        remote.git(&["rev-parse", "refs/heads/archive/topic"]),
        repo.git(&["rev-parse", "HEAD"])
    );
}

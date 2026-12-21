use super::*;
use crate::git::conflicts::{self, Operation};

fn head(repo: &Repo) -> String {
    repo.git(&["rev-parse", "HEAD"])
}

/// Commits `path` with `message`, without pushing it.
fn commit_as(repo: &Repo, path: &str, content: &str, message: &str) -> String {
    repo.write(path, content);
    repo.git(&["add", path]);
    repo.git(&["commit", "-m", message]);
    head(repo)
}

fn undo(head: &str) -> Action {
    Action::UndoCommit { head: head.into() }
}

fn amend(message: &str, head: &str) -> Action {
    Action::Amend {
        message: message.into(),
        head: head.into(),
    }
}

fn refused(repo: &Repo, action: Action, expected: &str) {
    let before = head(repo);
    let error = repo.action(action).unwrap_err().to_string();
    assert!(error.contains(expected), "{error}");
    assert_eq!(head(repo), before);
}

/// Joins a side branch into `main` with a merge commit, and returns that commit.
fn merge_commit(repo: &Repo) -> String {
    repo.git(&["switch", "-c", "side"]);
    commit_as(repo, "side", "side\n", "side");
    repo.git(&["switch", "main"]);
    commit_as(repo, "main-only", "main\n", "main only");
    repo.git(&["merge", "--no-ff", "--no-edit", "side"]);
    head(repo)
}

#[test]
fn undo_moves_the_branch_back_keeping_the_changes_staged_and_returns_the_message() {
    let (repo, _remote) = published();
    let ours = commit_as(&repo, "ours", "ours\n", "feat: ours\n\nWhy it is needed.");

    assert_eq!(
        repo.action(undo(&ours)).unwrap(),
        Some(Synced::Uncommitted {
            message: "feat: ours\n\nWhy it is needed.".into()
        })
    );
    assert_eq!(head(&repo), repo.git(&["rev-parse", "origin/main"]));
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "ours");
    assert_eq!(
        std::fs::read_to_string(repo.0.join("ours")).unwrap(),
        "ours\n"
    );
}

#[test]
fn the_last_commit_is_not_changed_once_a_remote_has_it_or_head_moved() {
    let (repo, _remote) = published();
    let pushed = head(&repo);
    refused(&repo, undo(&pushed), "already on origin/main");
    refused(&repo, amend("new", &pushed), "already on origin/main");

    let seen = commit_as(&repo, "ours", "ours\n", "ours");
    commit_as(&repo, "agent", "agent\n", "an agent committed meanwhile");
    refused(&repo, undo(&seen), "The last commit changed");
    refused(&repo, amend("new", &seen), "The last commit changed");

    // A branch the commit was pushed to under another name holds it too.
    let tip = head(&repo);
    repo.git(&["push", "origin", "HEAD:refs/heads/elsewhere"]);
    refused(&repo, undo(&tip), "already on origin/elsewhere");
}

#[test]
fn undo_leaves_a_merge_and_the_first_commit_to_the_terminal() {
    let (repo, _remote) = published();
    let merge = merge_commit(&repo);
    refused(&repo, undo(&merge), "merge commit");

    let fresh = Repo::new();
    fresh.write("first", "first\n");
    fresh.commit();
    refused(&fresh, undo(&head(&fresh)), "first commit");
}

#[test]
fn amend_adds_the_index_and_keeps_the_message_when_none_is_given() {
    let (repo, _remote) = published();
    let first = commit_as(&repo, "ours", "ours\n", "first message");
    repo.write("forgotten", "forgotten\n");
    repo.git(&["add", "forgotten"]);

    assert_eq!(
        repo.action(amend(" \n", &first)).unwrap(),
        Some(Synced::Amended)
    );
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "first message");
    assert_eq!(
        repo.git(&["show", "--format=", "--name-only", "HEAD"]),
        "forgotten\nours"
    );
    // Still one commit on top of the remote: replaced, not added.
    assert_eq!(
        repo.git(&["rev-parse", "HEAD^"]),
        repo.git(&["rev-parse", "origin/main"])
    );

    let amended = head(&repo);
    repo.action(amend("better message", &amended)).unwrap();
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "better message");
}

#[test]
fn revert_adds_a_commit_undoing_one_and_pauses_on_a_conflict() {
    let (repo, _remote) = published();
    let changed = commit_as(&repo, "base", "two\n", "two");
    assert_eq!(
        repo.action(Action::Revert {
            commit: changed.clone()
        })
        .unwrap(),
        Some(Synced::Reverted { commit: changed })
    );
    assert_eq!(
        std::fs::read_to_string(repo.0.join("base")).unwrap(),
        "base\n"
    );
    assert!(
        repo.git(&["log", "-1", "--format=%s"])
            .starts_with("Revert")
    );

    let three = commit_as(&repo, "base", "three\n", "three");
    commit_as(&repo, "base", "four\n", "four");
    assert_eq!(repo.action(Action::Revert { commit: three }).unwrap(), None);
    assert_eq!(
        conflicts::operation(&Host::Local, &repo.0).unwrap(),
        Some(Operation::Revert)
    );
}

#[test]
fn revert_refuses_a_merge_commit_and_tracked_changes() {
    let (repo, _remote) = published();
    let merge = merge_commit(&repo);
    refused(&repo, Action::Revert { commit: merge }, "merge commit");

    let one = commit_as(&repo, "one", "one\n", "one");
    repo.write("base", "edited\n");
    refused(
        &repo,
        Action::Revert { commit: one },
        "Commit or stash your changes",
    );
}

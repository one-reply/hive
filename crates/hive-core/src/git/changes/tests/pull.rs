use super::*;
use crate::git::conflicts::{self, Operation};

/// Commits `path` in `other` and pushes it to the shared remote's `main`.
fn push_from(other: &Repo, path: &str, content: &str) {
    other.write(path, content);
    other.commit();
    other.git(&["push", "origin", "HEAD:main"]);
}

#[test]
fn pull_merges_a_diverged_branch_whatever_pull_config_says() {
    let (repo, remote) = published();
    push_from(&colleague(&remote), "theirs", "theirs\n");
    repo.write("ours", "ours\n");
    repo.commit();
    // Each of these alone would turn the pull into a refusal or a rebase.
    repo.git(&["config", "pull.ff", "only"]);
    repo.git(&["config", "pull.rebase", "true"]);
    let ours = repo.git(&["rev-parse", "HEAD"]);

    assert_eq!(
        repo.action(Action::Pull).unwrap(),
        Some(Synced::Pulled { commits: 1 })
    );
    assert!(repo.0.join("theirs").exists() && repo.0.join("ours").exists());
    // Merged, not replayed: the local commit stays and HEAD joins it with the upstream.
    assert_eq!(repo.git(&["rev-parse", "HEAD^1"]), ours);
    assert_eq!(
        repo.git(&["rev-parse", "HEAD^2"]),
        remote.git(&["rev-parse", "main"])
    );
    assert_eq!(
        repo.action(Action::Pull).unwrap(),
        Some(Synced::Pulled { commits: 0 })
    );
}

#[test]
fn pull_pauses_on_a_conflict_and_continue_finishes_the_merge() {
    let (repo, remote) = published();
    push_from(&colleague(&remote), "base", "theirs\n");
    repo.write("base", "ours\n");
    repo.commit();

    assert_eq!(repo.action(Action::Pull).unwrap(), None);
    assert_eq!(
        conflicts::operation(&Host::Local, &repo.0).unwrap(),
        Some(Operation::Merge)
    );
    assert!(status::read(&Host::Local, &repo.0).unwrap().has_conflicts());

    repo.write("base", "both\n");
    repo.git(&["add", "base"]);
    repo.action(Action::ContinueOperation).unwrap();
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);
    assert_eq!(status::read(&Host::Local, &repo.0).unwrap().behind, 0);
}

#[test]
fn pull_refuses_a_branch_rewritten_after_it_was_pushed() {
    let (repo, _remote) = published();
    repo.write("ours", "ours\n");
    repo.commit();
    repo.git(&["push", "origin", "main"]);
    repo.write("ours", "amended\n");
    repo.git(&["add", "ours"]);
    repo.git(&["commit", "--amend", "-m", "rewritten"]);
    let rewritten = repo.git(&["rev-parse", "HEAD"]);

    let error = repo.action(Action::Pull).unwrap_err().to_string();
    assert!(error.contains("rewritten after it was pushed"), "{error}");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), rewritten);
}

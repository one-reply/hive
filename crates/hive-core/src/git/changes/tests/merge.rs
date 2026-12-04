use super::rebase::{advance_main, contains, feature};
use super::*;
use crate::git::conflicts::{self, Operation};

fn merge(from: &str) -> Action {
    Action::Merge { from: from.into() }
}

fn merged(from: &str, changed: bool) -> Option<Synced> {
    Some(Synced::Merged {
        from: from.into(),
        changed,
    })
}

fn parents(repo: &Repo) -> usize {
    repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"])
        .split_whitespace()
        .count()
        - 1
}

#[test]
fn merge_fetches_the_base_remote_then_commits_with_the_standard_message() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    let published = remote.git(&["rev-parse", "main"]);

    let result = repo.action(merge("refs/remotes/origin/main")).unwrap();
    assert_eq!(result, merged("origin/main", true));
    assert_eq!(result.unwrap().to_string(), "Merged origin/main");
    // The base was fetched first, and the branch keeps its own commit under a merge.
    assert_eq!(repo.git(&["rev-parse", "origin/main"]), published);
    assert!(contains(&repo, &published));
    assert_eq!(parents(&repo), 2);
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]),
        "Merge remote-tracking branch 'origin/main' into feature"
    );

    let again = repo.action(merge("refs/remotes/origin/main")).unwrap();
    assert_eq!(again, merged("origin/main", false));
    assert_eq!(
        again.unwrap().to_string(),
        "Already up to date with origin/main"
    );
}

#[test]
fn merge_from_a_local_base_does_not_fetch() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    let known = repo.git(&["rev-parse", "origin/main"]);

    assert_eq!(
        repo.action(merge("refs/heads/main")).unwrap(),
        merged("main", false)
    );
    assert_eq!(repo.git(&["rev-parse", "origin/main"]), known);
}

#[test]
fn merge_pauses_on_a_conflict_and_abort_restores_the_branch() {
    let (repo, remote) = feature();
    let before = repo.git(&["rev-parse", "HEAD"]);
    advance_main(&remote, "feature", "theirs\n");

    assert_eq!(
        repo.action(merge("refs/remotes/origin/main")).unwrap(),
        None
    );
    assert_eq!(
        conflicts::operation(&Host::Local, &repo.0).unwrap(),
        Some(Operation::Merge)
    );
    assert!(status::read(&Host::Local, &repo.0).unwrap().has_conflicts());

    repo.action(Action::AbortOperation).unwrap();
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);
}

#[test]
fn merge_refuses_what_it_cannot_merge_before_fetching() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    let known = repo.git(&["rev-parse", "origin/main"]);
    let before = repo.git(&["rev-parse", "HEAD"]);
    let refused = |from: &str, expected: &str| {
        let error = repo.action(merge(from)).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    };

    // Only a branch Git lists is merged: never an option, a path or an arbitrary revision.
    for unknown in ["refs/heads/missing", "--squash", "HEAD~1", "origin/main"] {
        refused(unknown, "Select an existing branch");
    }
    refused("refs/heads/feature", "feature is the current branch");
    repo.write("untracked", "untracked\n");
    refused(
        "refs/remotes/origin/main",
        "Commit your staged, unstaged and untracked changes",
    );
    std::fs::remove_file(repo.0.join("untracked")).unwrap();
    repo.git(&["switch", "--detach"]);
    refused("refs/remotes/origin/main", "Check out a branch first");
    repo.git(&["switch", "feature"]);

    repo.git(&["switch", "--orphan", "unrelated"]);
    repo.write("other", "other\n");
    repo.commit();
    refused("refs/heads/main", "unrelated histories");
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);

    repo.git(&["switch", "feature"]);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
    // Nothing was fetched for a merge that was refused before it started.
    assert_eq!(repo.git(&["rev-parse", "origin/main"]), known);
}

#[test]
fn merge_commits_even_when_the_branch_config_asks_to_squash() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    repo.git(&[
        "config",
        "branch.feature.mergeOptions",
        "--squash --no-commit",
    ]);

    assert_eq!(
        repo.action(merge("refs/remotes/origin/main")).unwrap(),
        merged("origin/main", true)
    );
    assert_eq!(parents(&repo), 2);
    assert!(status::read(&Host::Local, &repo.0).unwrap().is_clean());
}

#[test]
fn merge_takes_the_branch_when_a_tag_has_the_same_name() {
    let (repo, _remote) = feature();
    // A tag `main` on the feature commit: merging it would change nothing.
    repo.git(&["tag", "main"]);
    repo.git(&["switch", "main"]);
    repo.write("ours", "ours\n");
    repo.commit();
    repo.git(&["switch", "feature"]);
    let branch = repo.git(&["rev-parse", "refs/heads/main"]);

    assert_eq!(
        repo.action(merge("refs/heads/main")).unwrap(),
        merged("heads/main", true)
    );
    assert!(contains(&repo, &branch));
}

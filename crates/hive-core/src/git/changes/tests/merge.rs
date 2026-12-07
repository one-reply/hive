use super::rebase::{advance_main, contains, feature};
use super::*;
use crate::git::conflicts::{self, Operation};
use crate::git::merge::MergeMode;

fn merge(from: &str) -> Action {
    merge_as(from, MergeMode::Default, "")
}

/// A merge into `feature`, where most of these tests start.
fn merge_as(from: &str, mode: MergeMode, message: &str) -> Action {
    Action::Merge {
        from: from.into(),
        mode,
        message: message.into(),
        branch: "feature".into(),
    }
}

/// `feature` checked out at the published `main`, with nothing of its own: a fast-forward
/// would do once the remote's `main` moves.
fn behind() -> (Repo, Repo) {
    let (repo, remote) = published();
    repo.git(&["switch", "-c", "feature"]);
    advance_main(&remote, "theirs", "theirs\n");
    (repo, remote)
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
fn merge_treats_the_selected_branch_as_an_operand_even_when_git_lists_a_leading_dash() {
    let (repo, _remote) = feature();
    repo.git(&["update-ref", "refs/heads/-odd", "main"]);
    assert_eq!(
        repo.action(merge("refs/heads/-odd")).unwrap(),
        merged("-odd", false)
    );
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
    // Confirmed for `feature`, which an agent switched away from meanwhile.
    refused(
        "refs/remotes/origin/main",
        "feature is no longer checked out",
    );
    let unrelated = Action::Merge {
        from: "refs/heads/main".into(),
        mode: MergeMode::Default,
        message: String::new(),
        branch: "unrelated".into(),
    };
    let error = repo.action(unrelated).unwrap_err().to_string();
    assert!(error.contains("unrelated histories"), "{error}");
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

#[test]
fn the_default_mode_fast_forwards_a_branch_with_nothing_of_its_own() {
    let (repo, remote) = behind();

    assert_eq!(
        repo.action(merge("refs/remotes/origin/main")).unwrap(),
        merged("origin/main", true)
    );
    assert_eq!(
        repo.git(&["rev-parse", "HEAD"]),
        remote.git(&["rev-parse", "main"])
    );
}

#[test]
fn no_fast_forward_always_commits_a_merge_with_the_given_message() {
    let (repo, _remote) = behind();

    assert_eq!(
        repo.action(merge_as(
            "refs/remotes/origin/main",
            MergeMode::NoFastForward,
            "  -Bring in main\n\nWith a body.  ",
        ))
        .unwrap(),
        merged("origin/main", true)
    );
    assert_eq!(parents(&repo), 2);
    // Trimmed, and taken as the message even though it starts with a dash.
    assert_eq!(
        repo.git(&["log", "-1", "--format=%B"]),
        "-Bring in main\n\nWith a body."
    );
}

#[test]
fn fast_forward_only_refuses_a_branch_with_commits_of_its_own() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    let before = repo.git(&["rev-parse", "HEAD"]);

    assert!(
        repo.action(merge_as(
            "refs/remotes/origin/main",
            MergeMode::FastForwardOnly,
            ""
        ))
        .is_err()
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);

    let (repo, _remote) = behind();
    assert_eq!(
        repo.action(merge_as(
            "refs/remotes/origin/main",
            MergeMode::FastForwardOnly,
            ""
        ))
        .unwrap(),
        merged("origin/main", true)
    );
    assert_eq!(parents(&repo), 1);
}

#[test]
fn squash_commits_the_changes_once_with_gits_message_or_the_given_one() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    advance_main(&remote, "more", "more\n");
    let before = repo.git(&["rev-parse", "HEAD"]);
    // A configured `--no-ff` would make Git refuse `--squash`.
    repo.git(&["config", "branch.feature.mergeOptions", "--no-ff"]);

    assert_eq!(
        repo.action(merge_as("refs/remotes/origin/main", MergeMode::Squash, ""))
            .unwrap(),
        merged("origin/main", true)
    );
    // One ordinary commit on top of the branch, holding both incoming files.
    assert_eq!(parents(&repo), 1);
    assert_eq!(repo.git(&["rev-parse", "HEAD~1"]), before);
    assert_eq!(
        repo.git(&["show", "--format=", "--name-only", "HEAD"]),
        "more\ntheirs"
    );
    assert!(
        repo.git(&["log", "-1", "--format=%B"])
            .starts_with("Squashed commit of the following")
    );
    assert!(status::read(&Host::Local, &repo.0).unwrap().is_clean());

    // From the same start again, with a message of its own.
    repo.git(&["reset", "--hard", &before]);
    assert_eq!(
        repo.action(merge_as(
            "refs/remotes/origin/main",
            MergeMode::Squash,
            "Bring in main"
        ))
        .unwrap(),
        merged("origin/main", true)
    );
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "Bring in main");
}

#[test]
fn a_squash_of_a_branch_already_contained_commits_nothing() {
    let (repo, _remote) = feature();
    let before = repo.git(&["rev-parse", "HEAD"]);

    assert_eq!(
        repo.action(merge_as("refs/heads/main", MergeMode::Squash, "unused"))
            .unwrap(),
        merged("main", false)
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
}

#[test]
fn a_squash_conflict_is_left_for_a_plain_commit() {
    let (repo, remote) = feature();
    let before = repo.git(&["rev-parse", "HEAD"]);
    advance_main(&remote, "feature", "theirs\n");

    assert_eq!(
        repo.action(merge_as("refs/remotes/origin/main", MergeMode::Squash, ""))
            .unwrap(),
        None
    );
    // A squash records no merge in progress, only the conflicted index.
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);
    assert!(status::read(&Host::Local, &repo.0).unwrap().has_conflicts());
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
}

#[test]
fn a_merge_action_saved_before_modes_existed_still_loads() {
    let action: Action = serde_json::from_str(r#"{"Merge":{"from":"refs/heads/main"}}"#).unwrap();
    let Action::Merge {
        from,
        mode,
        message,
        branch,
    } = action
    else {
        panic!("not a merge: {action:?}");
    };
    assert_eq!(
        (from.as_str(), mode, message.as_str()),
        ("refs/heads/main", MergeMode::Default, "")
    );
    // Without the branch it was confirmed for, it is refused rather than run on any branch.
    assert_eq!(branch, "");
}

//! Untracked files do not block moving the branch: Git refuses only one that is in the way.
use super::rebase::{advance_main, feature};
use super::*;
use crate::git::conflicts;
use crate::git::merge::MergeMode;

const NOTES: &str = "notes.txt";

/// Leaves an untracked file in `repo`, as an agent's scratch output would be.
fn leave_notes(repo: &Repo) {
    repo.write(NOTES, "mine\n");
}

fn notes_kept(repo: &Repo) {
    assert_eq!(
        std::fs::read_to_string(repo.0.join(NOTES)).unwrap(),
        "mine\n"
    );
    let status = status::read(&Host::Local, &repo.0).unwrap();
    assert!(!status.has_tracked_changes());
}

fn head(repo: &Repo) -> String {
    repo.git(&["rev-parse", "HEAD"])
}

#[test]
fn untracked_files_do_not_block_pull_create_branch_or_switch() {
    let (repo, remote) = published();
    advance_main(&remote, "theirs", "theirs\n");
    leave_notes(&repo);

    assert_eq!(
        repo.action(Action::Pull).unwrap(),
        Some(Synced::Pulled { commits: 1 })
    );
    repo.action(Action::CreateBranch {
        name: "topic".into(),
        base: "HEAD".into(),
        track: false,
    })
    .unwrap();
    repo.action(Action::Switch("main".into())).unwrap();
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    notes_kept(&repo);
}

#[test]
fn untracked_files_do_not_block_rebase_merge_or_sync() {
    let (repo, remote) = feature();
    advance_main(&remote, "theirs", "theirs\n");
    leave_notes(&repo);

    repo.action(Action::Rebase {
        onto: "refs/remotes/origin/main".into(),
        branch: "feature".into(),
    })
    .unwrap();
    advance_main(&remote, "later", "later\n");
    repo.action(Action::Merge {
        from: "refs/remotes/origin/main".into(),
        mode: MergeMode::Default,
        message: String::new(),
        branch: "feature".into(),
    })
    .unwrap();
    assert!(repo.0.join("theirs").exists() && repo.0.join("later").exists());
    notes_kept(&repo);

    repo.git(&["switch", "main"]);
    advance_main(&remote, "third", "third\n");
    repo.write("base", "ours\n");
    repo.git(&["add", "base"]);
    // Everything tracked is staged; the untracked file stays out of the commit.
    repo.action(Action::CommitAndSync {
        branch: "main".into(),
        message: "ours".into(),
        remote: "origin".into(),
    })
    .unwrap();
    assert_eq!(remote.git(&["show", "main:base"]), "ours");
    assert!(
        remote
            .git(&["ls-tree", "--name-only", "main"])
            .lines()
            .all(|path| path != NOTES)
    );
    notes_kept(&repo);
}

#[test]
fn pull_refuses_an_incoming_file_that_would_overwrite_an_untracked_one() {
    let (repo, remote) = published();
    advance_main(&remote, NOTES, "theirs\n");
    leave_notes(&repo);
    let before = head(&repo);

    let error = repo.action(Action::Pull).unwrap_err().to_string();
    assert!(error.contains("would be overwritten"), "{error}");
    assert_eq!(head(&repo), before);
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);
    notes_kept(&repo);
}

#[test]
fn rebase_refuses_a_base_that_would_overwrite_an_untracked_file_and_starts_nothing() {
    let (repo, remote) = feature();
    advance_main(&remote, NOTES, "theirs\n");
    leave_notes(&repo);
    let before = head(&repo);

    let error = repo
        .action(Action::Rebase {
            onto: "refs/remotes/origin/main".into(),
            branch: "feature".into(),
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("would be overwritten"), "{error}");
    assert_eq!(head(&repo), before);
    assert_eq!(repo.git(&["branch", "--show-current"]), "feature");
    assert_eq!(conflicts::operation(&Host::Local, &repo.0).unwrap(), None);
    notes_kept(&repo);
}

#[test]
fn a_changed_tracked_file_still_blocks_moving_the_branch() {
    let (repo, remote) = published();
    advance_main(&remote, "theirs", "theirs\n");
    repo.write("base", "edited\n");
    let error = repo.action(Action::Pull).unwrap_err().to_string();
    assert!(error.contains("Commit or stash your changes"), "{error}");
    repo.git(&["add", "base"]);
    let error = repo
        .action(Action::Switch("main".into()))
        .unwrap_err()
        .to_string();
    assert!(error.contains("Commit or stash your changes"), "{error}");
}

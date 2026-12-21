use super::*;

fn stashes(repo: &Path) -> usize {
    status::read_with_stats(&Host::Local, repo).unwrap().stashes
}

fn read(repo: &Repo, path: &str) -> String {
    std::fs::read_to_string(repo.0.join(path)).unwrap()
}

/// A linked worktree of `repo` on a new branch `name`, removed with the returned value.
fn linked(repo: &Repo, name: &str) -> Repo {
    let path = repo.0.with_file_name(format!(
        "{}-{name}",
        repo.0.file_name().unwrap().to_str().unwrap()
    ));
    repo.git(&["worktree", "add", "-b", name, path.to_str().unwrap()]);
    Repo(path.canonicalize().unwrap())
}

#[test]
fn stash_and_pop_bring_back_tracked_and_untracked_changes() {
    let (repo, _remote) = published();
    repo.write("base", "edited\n");
    repo.write("notes.txt", "notes\n");
    repo.write("staged", "staged\n");
    repo.git(&["add", "staged"]);

    assert_eq!(repo.action(Action::Stash).unwrap(), Some(Synced::Stashed));
    assert!(status::read(&Host::Local, &repo.0).unwrap().is_clean());
    assert_eq!(read(&repo, "base"), "base\n");
    assert_eq!(stashes(&repo.0), 1);

    assert_eq!(repo.action(Action::PopStash).unwrap(), Some(Synced::Popped));
    assert_eq!(read(&repo, "base"), "edited\n");
    assert_eq!(read(&repo, "notes.txt"), "notes\n");
    assert_eq!(read(&repo, "staged"), "staged\n");
    assert_eq!(stashes(&repo.0), 0);
}

#[test]
fn a_worktree_neither_counts_nor_pops_another_worktrees_stash() {
    let (repo, _remote) = published();
    let other = linked(&repo, "other");
    repo.write("base", "from main\n");
    repo.action(Action::Stash).unwrap();
    // The repository has a stash, but none of it came from the other worktree.
    assert_eq!(stashes(&other.0), 0);
    let error = other.action(Action::PopStash).unwrap_err().to_string();
    assert!(error.contains("no stashed changes"), "{error}");

    other.write("base", "from other\n");
    other.action(Action::Stash).unwrap();
    assert_eq!((stashes(&repo.0), stashes(&other.0)), (1, 1));
    // The newest entry is the other worktree's; this one still gets its own back.
    repo.action(Action::PopStash).unwrap();
    assert_eq!(read(&repo, "base"), "from main\n");
    assert_eq!((stashes(&repo.0), stashes(&other.0)), (0, 1));
}

#[test]
fn stashed_changes_move_to_another_branch_of_the_same_worktree() {
    let (repo, _remote) = published();
    repo.write("base", "for topic\n");
    repo.action(Action::Stash).unwrap();
    repo.action(Action::CreateBranch {
        name: "topic".into(),
        base: "HEAD".into(),
        track: false,
    })
    .unwrap();
    repo.action(Action::PopStash).unwrap();
    assert_eq!(repo.git(&["branch", "--show-current"]), "topic");
    assert_eq!(read(&repo, "base"), "for topic\n");
}

#[test]
fn a_conflicting_pop_shows_the_conflict_and_keeps_the_entry() {
    let (repo, _remote) = published();
    repo.write("base", "stashed\n");
    repo.action(Action::Stash).unwrap();
    repo.write("base", "committed\n");
    repo.commit();

    assert_eq!(repo.action(Action::PopStash).unwrap(), None);
    assert!(status::read(&Host::Local, &repo.0).unwrap().has_conflicts());
    assert_eq!(stashes(&repo.0), 1);
    let error = repo.action(Action::PopStash).unwrap_err().to_string();
    assert!(error.contains("Resolve conflicts"), "{error}");
}

#[test]
fn stash_refuses_a_clean_tree_and_a_repository_without_commits() {
    let (repo, _remote) = published();
    let error = repo.action(Action::Stash).unwrap_err().to_string();
    assert!(error.contains("no changes to stash"), "{error}");

    let unborn = Repo::new();
    unborn.write("first", "first\n");
    let error = unborn.action(Action::Stash).unwrap_err().to_string();
    assert!(error.contains("first commit"), "{error}");
    assert!(unborn.0.join("first").exists());
}

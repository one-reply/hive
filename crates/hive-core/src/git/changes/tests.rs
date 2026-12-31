use super::*;
use crate::git::{
    diff::{self, DiffSource},
    history, run, testing,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
mod commit_and_push;
#[cfg(feature = "desktop")]
mod commit_messages;
mod conflicts;
mod delete_remote;
mod discard;
mod force_push;
mod last_commit;
mod line_stats;
mod merge;
mod pull;
mod rebase;
mod stash;
mod stop;
mod sync;
mod untracked;

struct Repo(PathBuf);
impl Repo {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hive-git-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        let repo = Self(path.canonicalize().unwrap());
        testing::init(&repo.0);
        repo
    }
    fn git(&self, args: &[&str]) -> String {
        testing::run(&self.0, args)
    }
    fn write(&self, path: &str, value: &str) {
        std::fs::write(self.0.join(path), value).unwrap();
    }
    fn action(&self, action: Action) -> Result<Option<Synced>, GitError> {
        execute(&Host::Local, &self.0, &action, &Cancellation::default())
    }
    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", "fixture"]);
    }
    /// Commits with a fixed committer date, so branch ordering is deterministic.
    fn commit_at(&self, date: &str) {
        self.git(&["add", "-A"]);
        let status = testing::git(&self.0, &["commit", "--allow-empty", "-m", "fixture"])
            .env("GIT_COMMITTER_DATE", date)
            .env("GIT_AUTHOR_DATE", date)
            .status()
            .unwrap();
        assert!(status.success());
    }
}

#[test]
fn delete_branch_refuses_checked_out_and_unmerged_unless_forced() {
    let repo = Repo::new();
    repo.write("a", "1");
    repo.commit();
    repo.git(&["branch", "merged"]);
    repo.git(&["checkout", "-b", "unmerged"]);
    repo.write("a", "2");
    repo.commit();
    repo.git(&["checkout", "main"]);
    assert!(branches::is_merged(&Host::Local, &repo.0, "merged").unwrap());
    assert!(!branches::is_merged(&Host::Local, &repo.0, "unmerged").unwrap());
    let delete = |name: &str, force| {
        repo.action(Action::DeleteBranch {
            name: name.into(),
            force,
        })
    };
    assert!(delete("main", true).is_err());
    assert!(delete("unmerged", false).is_err());
    assert!(delete("missing", false).is_err());
    delete("merged", false).unwrap();
    delete("unmerged", true).unwrap();
    let names: Vec<_> = branches::list(&Host::Local, &repo.0)
        .unwrap()
        .into_iter()
        .map(|b| b.name)
        .collect();
    assert_eq!(names, ["main"]);
}

#[test]
fn a_branch_beside_a_tag_of_the_same_name_switches_checks_and_deletes_by_its_ref() {
    let repo = Repo::new();
    repo.write("a", "1");
    repo.commit();
    repo.git(&["branch", "develop"]);
    repo.git(&["switch", "-c", "older"]);
    repo.write("a", "2");
    repo.commit();
    repo.git(&["switch", "main"]);
    // The tag points at a commit main lacks, the branch at one it has.
    repo.git(&["tag", "develop", "older"]);
    repo.git(&["branch", "-D", "older"]);

    let branches = branches::list(&Host::Local, &repo.0).unwrap();
    let develop = branches
        .iter()
        .find(|b| b.reference == "refs/heads/develop")
        .unwrap();
    assert_eq!(develop.name, "heads/develop");
    assert_eq!(develop.local_name(), Some("develop"));
    assert!(branches::is_merged(&Host::Local, &repo.0, "develop").unwrap());

    repo.action(Action::Switch("develop".into())).unwrap();
    assert_eq!(repo.git(&["branch", "--show-current"]), "develop");
    repo.git(&["switch", "main"]);
    repo.action(Action::DeleteBranch {
        name: "develop".into(),
        force: false,
    })
    .unwrap();
    assert_eq!(repo.git(&["tag", "--list", "develop"]), "develop");
    assert!(
        branches::list(&Host::Local, &repo.0)
            .unwrap()
            .iter()
            .all(|b| b.reference != "refs/heads/develop")
    );
}

#[test]
fn names_and_messages_that_are_not_utf8_never_fail_status_history_or_branches() {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;
    let repo = Repo::new();
    repo.write("ok.txt", "ok\n");
    repo.commit();
    let blob = repo.git(&["hash-object", "-w", "ok.txt"]);
    // APFS refuses such names on disk; Git stores whatever bytes the index and refs hold,
    // as a repository from a Linux host does.
    let mut cacheinfo = OsString::from(format!("100644,{blob},"));
    cacheinfo.push(OsStr::from_bytes(b"caf\xe9.txt"));
    let git = |args: &[&OsStr], env: &[(&str, &OsStr)]| {
        let output = testing::git(&repo.0, &[])
            .args(args)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(
        &[
            OsStr::new("update-index"),
            OsStr::new("--add"),
            OsStr::new("--cacheinfo"),
            &cacheinfo,
        ],
        &[],
    );
    // `git commit` would re-encode a Latin-1 message; an old commit keeps its raw bytes.
    let tree = repo.git(&["write-tree"]);
    let parent = repo.git(&["rev-parse", "HEAD"]);
    let mut object = format!("tree {tree}\nparent {parent}\nauthor Jos").into_bytes();
    object.extend_from_slice(b"\xe9 <old@example.invalid> 1700000000 +0000\n");
    object.extend_from_slice(b"committer Old <old@example.invalid> 1700000000 +0000\n\n");
    object.extend_from_slice(b"caf\xe9 subject\n");
    let object_path = repo.0.join("raw-commit");
    std::fs::write(&object_path, object).unwrap();
    let head = repo.git(&[
        "hash-object",
        "-t",
        "commit",
        "-w",
        object_path.to_str().unwrap(),
    ]);
    std::fs::remove_file(object_path).unwrap();
    repo.git(&["update-ref", "refs/heads/main", &head]);
    let mut packed = std::fs::read(repo.0.join(".git/packed-refs")).unwrap_or_default();
    packed.extend_from_slice(format!("{head} refs/heads/caf").as_bytes());
    packed.extend_from_slice(b"\xe9\n");
    std::fs::write(repo.0.join(".git/packed-refs"), packed).unwrap();

    let page = history::read(&Host::Local, &repo.0, "HEAD", 0).unwrap();
    assert_eq!(page[0].subject, "caf\u{fffd} subject");
    assert_eq!(page[0].author, "Jos\u{fffd}");
    assert!(
        history::commit_files(&Host::Local, &repo.0, "HEAD")
            .unwrap()
            .is_empty()
    );
    // The file exists only in the index, so the work tree shows it deleted.
    let status = status::read(&Host::Local, &repo.0).unwrap();
    assert!(status.files.is_empty(), "{status:?}");
    assert_eq!(status.unreadable_paths, 1);
    assert!(!status.is_clean());
    let names: Vec<_> = branches::list(&Host::Local, &repo.0)
        .unwrap()
        .into_iter()
        .map(|b| b.name)
        .collect();
    assert_eq!(names, ["main"]);
}

#[test]
fn branches_list_newest_commit_first() {
    let repo = Repo::new();
    repo.write("a", "1");
    repo.commit_at("2020-01-01T00:00:00Z");
    repo.git(&["branch", "old"]);
    repo.git(&["checkout", "-b", "fresh"]);
    repo.write("a", "2");
    repo.commit_at("2024-06-01T00:00:00Z");
    let names: Vec<_> = branches::list(&Host::Local, &repo.0)
        .unwrap()
        .into_iter()
        .map(|b| b.name)
        .collect();
    assert_eq!(names, ["fresh", "main", "old"]);
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A bare repository added to `repo` as `origin`.
fn remote_for(repo: &Repo) -> Repo {
    let remote = Repo::new();
    remote.git(&["config", "core.bare", "true"]);
    repo.git(&["remote", "add", "origin", remote.0.to_str().unwrap()]);
    remote
}

/// A repository whose `main` holds one commit and is published to the returned bare remote.
fn published() -> (Repo, Repo) {
    let repo = Repo::new();
    let remote = remote_for(&repo);
    repo.write("base", "base\n");
    repo.commit();
    repo.git(&["push", "--set-upstream", "origin", "main"]);
    (repo, remote)
}

/// Another checkout of `remote`'s `main`, for the commits somebody else pushes.
fn colleague(remote: &Repo) -> Repo {
    let other = Repo::new();
    other.git(&["remote", "add", "origin", remote.0.to_str().unwrap()]);
    other.git(&["fetch", "origin"]);
    other.git(&["reset", "--hard", "origin/main"]);
    other.git(&["branch", "--set-upstream-to=origin/main"]);
    other
}

/// Makes the hook `name` of `repo` fail with a recognizable message.
fn reject_hook(repo: &Repo, name: &str) {
    testing::hook(&repo.0, name, "echo rejected-by-fixture >&2\nexit 1\n");
}

#[test]
fn hunk_staging_preserves_worktree_and_rejects_stale_review() {
    let repo = Repo::new();
    let original = (1..=30)
        .map(|n| format!("line {n}\r\n"))
        .collect::<String>();
    repo.write("файл [1].txt", &original);
    repo.commit();
    let changed = original
        .replace("line 2\r", "second\r")
        .replace("line 28\r", "last\r");
    repo.write("файл [1].txt", &changed);
    let reviewed = diff::read(
        &Host::Local,
        &repo.0,
        "файл [1].txt",
        &DiffSource::WorkingTree,
        None,
    )
    .unwrap();
    assert_eq!(reviewed.hunks().len(), 2);
    diff::apply_hunk(
        &Host::Local,
        &repo.0,
        "файл [1].txt",
        &DiffSource::WorkingTree,
        &reviewed,
        0,
    )
    .unwrap();
    let indexed = repo.git(&["show", ":файл [1].txt"]);
    assert!(indexed.contains("second"));
    assert!(!indexed.contains("last"));
    assert_eq!(
        std::fs::read_to_string(repo.0.join("файл [1].txt")).unwrap(),
        changed
    );
    assert!(
        diff::apply_hunk(
            &Host::Local,
            &repo.0,
            "файл [1].txt",
            &DiffSource::WorkingTree,
            &reviewed,
            1
        )
        .is_err()
    );
    let staged = diff::read(
        &Host::Local,
        &repo.0,
        "файл [1].txt",
        &DiffSource::Staged,
        None,
    )
    .unwrap();
    diff::apply_hunk(
        &Host::Local,
        &repo.0,
        "файл [1].txt",
        &DiffSource::Staged,
        &staged,
        0,
    )
    .unwrap();
    assert!(repo.git(&["diff", "--cached"]).is_empty());
}

#[test]
fn literal_paths_unborn_unstage_discard_and_index_only_commit() {
    let repo = Repo::new();
    let path = "-[x] проба\n.txt";
    repo.write(path, "one");
    repo.action(Action::Stage(vec![path.into()])).unwrap();
    repo.action(Action::Unstage(vec![path.into()])).unwrap();
    assert!(repo.0.join(path).exists());
    repo.action(Action::Stage(vec![path.into()])).unwrap();
    assert_eq!(
        repo.action(Action::Commit("initial".into())).unwrap(),
        Some(Synced::Committed),
        "a commit confirms itself like a remote operation"
    );
    repo.write(path, "two");
    repo.action(Action::Stage(vec![path.into()])).unwrap();
    repo.write(path, "three");
    repo.action(
        Discard::Restore
            .preview(&Host::Local, &repo.0, vec![path.into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(repo.0.join(path)).unwrap(), "two");
    repo.write(path, "three");
    repo.action(Action::Commit("index only".into())).unwrap();
    assert_eq!(repo.git(&["show", &format!("HEAD:{path}")]), "two");
    assert_eq!(std::fs::read_to_string(repo.0.join(path)).unwrap(), "three");
    let untracked = "dir/-[y] нове.txt";
    std::fs::create_dir(repo.0.join("dir")).unwrap();
    repo.write(untracked, "gone");
    repo.write("dir/keep", "keep");
    repo.action(
        Discard::Delete
            .preview(&Host::Local, &repo.0, vec![untracked.into()])
            .unwrap(),
    )
    .unwrap();
    assert!(!repo.0.join(untracked).exists());
    assert!(repo.0.join("dir/keep").exists());
}

#[test]
fn history_compare_and_branch_guards() {
    let repo = Repo::new();
    repo.write("a", "base\n");
    repo.commit();
    let root = repo.git(&["rev-parse", "HEAD"]);
    assert_eq!(
        history::commit_files(&Host::Local, &repo.0, &root)
            .unwrap()
            .len(),
        1
    );
    repo.action(Action::CreateBranch {
        name: "feature".into(),
        base: "HEAD".into(),
        track: false,
    })
    .unwrap();
    repo.write("a", "feature\n");
    repo.commit();
    assert_eq!(
        history::compare_files(&Host::Local, &repo.0, "main")
            .unwrap()
            .len(),
        1
    );
    let log = history::read(&Host::Local, &repo.0, "HEAD", 0).unwrap();
    assert_eq!(log.len(), 2);
    repo.write("a", "dirty\n");
    assert!(repo.action(Action::Switch("main".into())).is_err());
    repo.git(&["checkout", "--", "a"]);
    let other = repo.0.join("other");
    repo.git(&["worktree", "add", other.to_str().unwrap(), "main"]);
    let branches = branches::list(&Host::Local, &repo.0).unwrap();
    assert_eq!(
        branches.iter().find(|b| b.name == "main").unwrap().worktree,
        Some(other)
    );
    assert!(repo.action(Action::Switch("main".into())).is_err());
    repo.git(&["checkout", "--detach"]);
    assert!(
        status::read(&Host::Local, &repo.0)
            .unwrap()
            .branch
            .is_none()
    );
}

#[test]
fn binary_rename_deletion_and_missing_newline() {
    let repo = Repo::new();
    repo.write("a", "no newline");
    repo.write("b", "binary\0one");
    repo.commit();
    repo.write("a", "changed");
    repo.write("b", "binary\0two");
    let patch = diff::read(&Host::Local, &repo.0, "a", &DiffSource::WorkingTree, None).unwrap();
    assert!(patch.patch().contains("No newline at end of file"));
    diff::apply_hunk(
        &Host::Local,
        &repo.0,
        "a",
        &DiffSource::WorkingTree,
        &patch,
        0,
    )
    .unwrap();
    assert_eq!(repo.git(&["show", ":a"]), "changed");
    assert!(
        diff::read(&Host::Local, &repo.0, "b", &DiffSource::WorkingTree, None)
            .unwrap()
            .hunks()
            .is_empty()
    );
    repo.git(&["commit", "-m", "text change"]);
    repo.git(&["mv", "a", "renamed"]);
    let rename = diff::read(
        &Host::Local,
        &repo.0,
        "renamed",
        &DiffSource::Staged,
        Some("a"),
    )
    .unwrap();
    assert!(rename.patch().contains("rename from a"));
    assert!(rename.patch().contains("rename to renamed"));
    assert!(!rename.can_stage_hunks());
    let status = status::read(&Host::Local, &repo.0).unwrap();
    assert!(
        status
            .files
            .iter()
            .any(|f| f.old_path.as_deref() == Some("a"))
    );
    std::fs::remove_file(repo.0.join("b")).unwrap();
    assert!(
        status::read(&Host::Local, &repo.0)
            .unwrap()
            .files
            .iter()
            .any(|f| f.unstaged == Some(status::Change::Deleted))
    );
}

#[test]
fn added_and_deleted_text_hunks_preserve_working_files() {
    let repo = Repo::new();
    repo.write("new", "new text\n");
    repo.git(&["add", "new"]);
    let patch = diff::read(&Host::Local, &repo.0, "new", &DiffSource::Staged, None).unwrap();
    diff::apply_hunk(&Host::Local, &repo.0, "new", &DiffSource::Staged, &patch, 0).unwrap();
    assert_eq!(repo.git(&["ls-files"]), "");
    assert!(repo.0.join("new").exists());
    repo.commit();
    std::fs::remove_file(repo.0.join("new")).unwrap();
    let patch = diff::read(&Host::Local, &repo.0, "new", &DiffSource::WorkingTree, None).unwrap();
    diff::apply_hunk(
        &Host::Local,
        &repo.0,
        "new",
        &DiffSource::WorkingTree,
        &patch,
        0,
    )
    .unwrap();
    assert_eq!(repo.git(&["ls-files"]), "");
    assert!(!repo.0.join("new").exists());
}

#[test]
fn unrelated_history_reports_no_common_ancestor() {
    let repo = Repo::new();
    repo.write("first", "first\n");
    repo.commit();
    repo.git(&["switch", "--orphan", "unrelated"]);
    repo.write("other", "other\n");
    repo.commit();
    let error = history::compare_files(&Host::Local, &repo.0, "main").unwrap_err();
    assert!(error.to_string().contains("no available common ancestor"));
}

#[test]
fn remote_publish_fetch_pull_and_divergence() {
    let repo = Repo::new();
    repo.write("a", "base");
    repo.commit();
    let remote = Repo::new();
    remote.git(&["config", "core.bare", "true"]);
    repo.git(&["remote", "add", "origin", remote.0.to_str().unwrap()]);
    let published = repo
        .action(Action::Push {
            remote: "origin".into(),
            publish: true,
            branch: "main".into(),
        })
        .unwrap();
    assert_eq!(
        published,
        Some(Synced::Published {
            remote: "origin".into()
        })
    );
    assert_eq!(
        status::read(&Host::Local, &repo.0)
            .unwrap()
            .upstream
            .as_deref(),
        Some("origin/main")
    );
    let second = Repo::new();
    second.git(&["remote", "add", "origin", remote.0.to_str().unwrap()]);
    // Without an upstream there is nothing to compare the fetched remote with.
    assert_eq!(
        second.action(Action::Fetch("origin".into())).unwrap(),
        Some(Synced::Fetched {
            remote: "origin".into(),
            incoming: None
        })
    );
    second.git(&["reset", "--hard", "origin/main"]);
    second.git(&["branch", "--set-upstream-to=origin/main"]);
    second.write("remote", "new");
    second.commit();
    assert_eq!(
        second
            .action(Action::Push {
                remote: "origin".into(),
                publish: false,
                branch: "main".into(),
            })
            .unwrap(),
        Some(Synced::Pushed {
            remote: "origin".into(),
            commits: 1
        })
    );
    assert_eq!(
        repo.action(Action::Pull).unwrap(),
        Some(Synced::Pulled { commits: 1 })
    );
    assert!(repo.0.join("remote").exists());
    assert_eq!(
        repo.action(Action::Pull).unwrap(),
        Some(Synced::Pulled { commits: 0 })
    );
    repo.write("local", "local");
    repo.commit();
    second.write("remote", "again");
    second.commit();
    second
        .action(Action::Push {
            remote: "origin".into(),
            publish: false,
            branch: "main".into(),
        })
        .unwrap();
    assert_eq!(
        repo.action(Action::Fetch("origin".into())).unwrap(),
        Some(Synced::Fetched {
            remote: "origin".into(),
            incoming: Some(1)
        })
    );
    let push = || Action::Push {
        remote: "origin".into(),
        publish: false,
        branch: "main".into(),
    };
    assert!(repo.action(push()).is_err());
    assert_eq!(
        repo.action(Action::Pull).unwrap(),
        Some(Synced::Pulled { commits: 1 })
    );
    assert!(repo.action(push()).is_ok());
}

#[test]
fn failed_hook_keeps_index_and_reports_both_output_streams() {
    let repo = Repo::new();
    repo.write("a", "staged");
    repo.action(Action::Stage(vec!["a".into()])).unwrap();
    let hooks = repo.0.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho hook-stdout\necho hook-stderr >&2\nexit 1\n",
    )
    .unwrap();
    assert!(
        Host::Local
            .command("chmod", &["+x", hook.to_str().unwrap()], None)
            .status()
            .unwrap()
            .success()
    );
    repo.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let error = repo
        .action(Action::Commit("keep this draft".into()))
        .unwrap_err()
        .to_string();
    assert!(error.contains("hook-stdout") && error.contains("hook-stderr"));
    let status = status::read(&Host::Local, &repo.0).unwrap();
    assert!(status.oid.is_none());
    assert_eq!(status.files[0].staged, Some(status::Change::Added));
}

#[test]
fn merge_conflicts_and_first_parent_review() {
    let repo = Repo::new();
    repo.write("a", "base\n");
    repo.commit();
    repo.git(&["checkout", "-b", "feature"]);
    repo.write("a", "feature\n");
    repo.commit();
    repo.git(&["checkout", "main"]);
    repo.write("a", "main\n");
    repo.commit();
    assert!(run(&Host::Local, &repo.0, &["merge", "feature"]).is_err());
    assert!(status::read(&Host::Local, &repo.0).unwrap().has_conflicts());
    assert!(repo.action(Action::Switch("feature".into())).is_err());
    assert!(repo.action(Action::Commit("blocked".into())).is_err());
    repo.write("a", "resolved\n");
    repo.action(Action::Stage(vec!["a".into()])).unwrap();
    // Even a clean index after resolving cannot switch away from an unfinished merge.
    repo.action(Action::Commit("merge".into())).unwrap();
    let files = history::commit_files(&Host::Local, &repo.0, "HEAD").unwrap();
    assert_eq!(files.len(), 1);
    let patch = diff::read(
        &Host::Local,
        &repo.0,
        "a",
        &DiffSource::Commit("HEAD".into()),
        None,
    )
    .unwrap();
    assert!(patch.patch().contains("-main") && patch.patch().contains("+resolved"));
}

#[test]
fn clean_checkout_still_rejects_unfinished_rebase_and_large_preview() {
    let repo = Repo::new();
    repo.write("a", "base\n");
    repo.commit();
    let marker = repo.0.join(".git/rebase-merge");
    std::fs::create_dir(&marker).unwrap();
    assert!(branches::require_clean(&Host::Local, &repo.0).is_err());
    std::fs::remove_dir(&marker).unwrap();
    repo.write("large", &"x".repeat(diff::PREVIEW_LIMIT + 1));
    assert!(matches!(
        diff::read(&Host::Local, &repo.0, "large", &DiffSource::Untracked, None),
        Err(GitError::TooLarge(_))
    ));
    assert!(
        diff::read(
            &Host::Local,
            &repo.0,
            "../outside",
            &DiffSource::WorkingTree,
            None
        )
        .is_err()
    );
}

#[test]
fn every_action_that_runs_hooks_or_asks_a_remote_can_be_stopped() {
    let origin = || "origin".to_string();
    let slow = [
        Action::Sync { remote: origin() },
        Action::CommitAndSync {
            branch: "main".into(),
            message: "message".into(),
            remote: origin(),
        },
        Action::ForcePush {
            branch: "main".into(),
            destination: "refs/heads/main".into(),
            remote: origin(),
            expected: "0123abcd".into(),
            head: "4567ef01".into(),
        },
        Action::Rebase {
            onto: "refs/remotes/origin/main".into(),
            branch: "main".into(),
        },
        Action::Push {
            remote: origin(),
            publish: false,
            branch: "main".into(),
        },
    ];
    for action in slow {
        assert!(action.is_stoppable(), "{action:?}");
    }
    // A checkout runs `post-checkout` and long-running filters such as LFS.
    let checkouts = [
        Action::Switch("main".into()),
        Action::CreateBranch {
            name: "feature".into(),
            base: "main".into(),
            track: false,
        },
        Action::AbortOperation,
    ];
    for action in checkouts {
        assert!(action.is_stoppable(), "{action:?}");
    }
    assert!(!Action::Stage(vec![]).is_stoppable());
    assert!(
        !Action::DeleteBranch {
            name: "feature".into(),
            force: false
        }
        .is_stoppable()
    );
}

#[test]
fn synced_summaries_read_naturally() {
    let origin = || "origin".to_string();
    let cases = [
        (Synced::Committed, "Committed"),
        (
            Synced::Fetched {
                remote: origin(),
                incoming: Some(0),
            },
            "Fetched origin · up to date",
        ),
        (
            Synced::Fetched {
                remote: origin(),
                incoming: Some(3),
            },
            "Fetched origin · 3 commits to pull",
        ),
        (
            Synced::Fetched {
                remote: origin(),
                incoming: None,
            },
            "Fetched origin",
        ),
        (Synced::Pulled { commits: 0 }, "Already up to date"),
        (Synced::Pulled { commits: 1 }, "Pulled 1 commit"),
        (
            Synced::Pushed {
                remote: origin(),
                commits: 2,
            },
            "Pushed 2 commits to origin",
        ),
        (
            Synced::Pushed {
                remote: origin(),
                commits: 0,
            },
            "Pushed to origin",
        ),
        (
            Synced::Published { remote: origin() },
            "Published to origin",
        ),
        (
            Synced::PulledAndPushed {
                remote: origin(),
                pulled: 0,
                pushed: 0,
            },
            "Already in sync with origin",
        ),
        (
            Synced::PulledAndPushed {
                remote: origin(),
                pulled: 2,
                pushed: 0,
            },
            "Pulled 2 commits",
        ),
        (
            Synced::PulledAndPushed {
                remote: origin(),
                pulled: 0,
                pushed: 1,
            },
            "Pushed 1 commit to origin",
        ),
        (
            Synced::PulledAndPushed {
                remote: origin(),
                pulled: 1,
                pushed: 3,
            },
            "Pulled 1 commit, pushed 3 to origin",
        ),
        (
            Synced::ForcePushed { remote: origin() },
            "Force-pushed to origin",
        ),
        (
            Synced::Rebased {
                onto: "origin/develop".into(),
                changed: false,
                needs_force_push: false,
            },
            "Already up to date with origin/develop",
        ),
        (
            Synced::Rebased {
                onto: "origin/develop".into(),
                changed: true,
                needs_force_push: false,
            },
            "Rebased onto origin/develop",
        ),
        (
            Synced::Rebased {
                onto: "origin/develop".into(),
                changed: true,
                needs_force_push: true,
            },
            "Rebased onto origin/develop · Force Push to update the remote",
        ),
    ];
    for (synced, text) in cases {
        assert_eq!(synced.to_string(), text);
    }
}

#[test]
fn discarding_one_hunk_keeps_the_other_and_the_index() {
    let repo = Repo::new();
    let original: String = (1..=30).map(|line| format!("line {line}\n")).collect();
    repo.write("file", &original);
    repo.commit();
    let changed = original
        .replace("line 2\n", "second\n")
        .replace("line 28\n", "last\n");
    repo.write("file", &changed);
    let review = || {
        diff::read(
            &Host::Local,
            &repo.0,
            "file",
            &DiffSource::WorkingTree,
            None,
        )
    };
    let reviewed = review().unwrap();
    assert_eq!(reviewed.hunks().len(), 2);
    diff::apply_hunk(
        &Host::Local,
        &repo.0,
        "file",
        &DiffSource::WorkingTree,
        &reviewed,
        1,
    )
    .unwrap();

    // The staged hunk leaves the working diff; the one left is the first.
    let reviewed = review().unwrap();
    assert_eq!(reviewed.hunks().len(), 1);
    repo.write(
        "file",
        &changed.replace("line 15\n", "edited after review\n"),
    );
    let stale = diff::discard_hunk(&Host::Local, &repo.0, "file", &reviewed, 0);
    assert!(
        stale
            .unwrap_err()
            .to_string()
            .contains("changed since review")
    );
    repo.write("file", &changed);

    diff::discard_hunk(&Host::Local, &repo.0, "file", &reviewed, 0).unwrap();
    let on_disk = std::fs::read_to_string(repo.0.join("file")).unwrap();
    assert!(on_disk.contains("line 2\n") && on_disk.contains("last\n"));
    assert!(repo.git(&["show", ":file"]).contains("last"));
    assert!(repo.git(&["diff"]).is_empty());
}

#[test]
fn action_logs_omit_drafts_and_file_names_even_for_large_groups() {
    let secret = "private-marker";
    let paths = vec![secret.to_string(); 10_000];
    assert_eq!(
        format!("{:?}", Action::Stage(paths.clone())),
        "Stage(10000 paths)"
    );
    for action in [
        Action::Commit(secret.into()),
        Action::CommitAndPush {
            message: secret.into(),
            remote: secret.into(),
            branch: secret.into(),
            publish: true,
        },
        Action::Unstage(paths.clone()),
        Action::Discard {
            kind: Discard::Delete,
            paths,
            versions: vec![secret.into(); 10_000],
        },
    ] {
        let logged = format!("{:?}", Some(action));
        assert!(logged.len() < 64);
        assert!(!logged.contains(secret));
    }
}

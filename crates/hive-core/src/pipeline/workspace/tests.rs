use super::*;
use crate::pipeline::{Assignment, Phase, Report, Run, Template};
use std::fs;

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("hive-pipeline-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn lane(&self, name: &str) -> Lane {
        let path = self.0.join(name);
        fs::create_dir(&path).unwrap();
        crate::git::testing::init(&path);
        fs::write(path.join("contract"), "original\n").unwrap();
        git(&path, &["add", "contract"]);
        git(&path, &["commit", "-qm", "base"]);
        let preview = preview(&path, "main").unwrap();
        assert!(!preview.dirty);
        Lane {
            name: name.into(),
            project: path,
            base: preview.commit,
            ..Lane::default()
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn git(path: &Path, args: &[&str]) {
    crate::git::testing::run(path, args);
}

#[test]
fn qa_gets_fresh_trees_when_code_review_was_completed_before_a_repair() {
    use crate::pipeline::execution::{Work, advance};

    let dir = Scratch::new("repair-snapshot");
    let mut lane = dir.lane("api");
    let cancel = Cancellation::default();
    lane.worktree = prepare(1, &lane, &cancel).unwrap();
    let file = lane.worktree.join("contract");
    let mut run = Run::new(
        1,
        lane.project.clone(),
        "Update API".into(),
        Template::in_turn(),
        vec![lane],
    )
    .unwrap();
    run.start_direct("Contract matches").unwrap();
    let snapshot = |run: &mut Run, expected| {
        run.report(
            &run.pending()[0],
            Report::Developed {
                summary: "Done".into(),
            },
        )
        .unwrap();
        assert_eq!(run.phase(), Phase::Review(expected));
        let Work::ReviewRevision(hash, trees, paths) =
            advance(run, &cancel, &CheckProgress::default()).unwrap()
        else {
            panic!("The first active reviewer needs a fresh snapshot");
        };
        run.record_review_trees(hash, trees, paths.as_deref())
            .unwrap();
        assert!(matches!(
            advance(run, &cancel, &CheckProgress::default()).unwrap(),
            Work::Dispatch
        ));
        run.review_trees()[0].clone()
    };
    fs::write(&file, "first").unwrap();
    let first = snapshot(&mut run, 0);
    let wrong_name = crate::pipeline::Finding {
        lane: 0,
        severity: crate::pipeline::Severity::Major,
        description: "The field name differs from the contract".into(),
    };
    for findings in [vec![], vec![wrong_name]] {
        run.report(
            &run.pending()[0],
            Report::Review {
                summary: "Checked".into(),
                evidence: vec![],
                findings,
            },
        )
        .unwrap();
    }
    fs::write(file, "fixed").unwrap();
    assert_ne!(first, snapshot(&mut run, 1));

    // The same checkpoint saved by an older Hive would still have Code queued ahead of QA.
    let mut saved = serde_json::to_value(&run).unwrap();
    saved["phase"] = serde_json::json!({"review": 0});
    saved["outstanding"][0]["review"] = 0.into();
    let mut legacy: Run = serde_json::from_value(saved).unwrap();
    assert!(legacy.valid_snapshot());
    let Work::RetireReview(ticket) = advance(&legacy, &cancel, &CheckProgress::default()).unwrap()
    else {
        panic!("An older checkpoint must not restart code review");
    };
    assert!(legacy.prompt(&ticket).is_err());
    assert!(matches!(
        legacy.report(&ticket, legacy.reports()[1].2.clone()),
        Err(crate::pipeline::Error::InactiveAttempt)
    ));
    legacy.retire_review(ticket).unwrap();
    assert_eq!(legacy.phase(), Phase::Review(1));
    assert_eq!(legacy.reports(), run.reports());
    assert!(legacy.retire_review(ticket).is_err());
    assert!(matches!(
        advance(&legacy, &cancel, &CheckProgress::default()).unwrap(),
        Work::Dispatch
    ));
}

#[test]
fn multi_repo_checks_and_acceptance_use_task_worktrees_and_report_new_files() {
    let dir = Scratch::new("end-to-end");
    let mut api = dir.lane("api");
    let mut web = dir.lane("web");
    fs::write(api.project.join("local-change"), "keep").unwrap();
    assert!(preview(&api.project, "main").unwrap().dirty);
    api.worktree = prepare(1, &api, &Cancellation::default()).unwrap();
    web.worktree = prepare(1, &web, &Cancellation::default()).unwrap();
    assert_eq!(
        prepare(1, &api, &Cancellation::default()).unwrap(),
        api.worktree
    );
    assert!(!api.worktree.join("local-change").exists());
    api.command = "test -f contract".into();
    web.command = "test -f new-file".into();
    let template = Template {
        reviews: vec![crate::pipeline::Step::new("QA", "Check contract")],
        ..Template::default()
    };
    let mut run = Run::new(
        1,
        api.project.clone(),
        "Change contract".into(),
        template,
        vec![api.clone(), web.clone()],
    )
    .unwrap();
    let plan = run.pending()[0];
    run.report(
        &plan,
        Report::Plan {
            contract: String::new(),
            assignments: (0..2)
                .map(|lane| Assignment {
                    lane,
                    task: "Change".into(),
                    criteria: "Tests pass".into(),
                })
                .collect(),
        },
    )
    .unwrap();
    run.approve().unwrap();
    let dev = run.pending();
    assert_eq!(dev.len(), 2);
    fs::write(api.worktree.join("contract"), "changed\n").unwrap();
    git(&api.worktree, &["commit", "-qam", "updated contract"]);
    for ticket in dev {
        run.report(
            &ticket,
            Report::Developed {
                summary: "Done".into(),
            },
        )
        .unwrap();
    }
    // The checks run before any reviewer: the red one returns only its own lane.
    assert_eq!(run.phase, Phase::Commands(0));
    let first = checks(
        &run.lanes,
        &Cancellation::default(),
        &CheckProgress::default(),
    );
    assert!(first[0].success);
    assert_eq!(first[1].exit_code, Some(1));
    run.command_results(first).unwrap();
    assert_eq!(run.pending().len(), 1);
    assert_eq!(run.pending()[0].lane, Some(1));
    fs::write(web.worktree.join("new-file"), "new contract\n").unwrap();
    run.report(
        &run.pending()[0],
        Report::Developed {
            summary: "Updated".into(),
        },
    )
    .unwrap();
    run.command_results(checks(
        &run.lanes,
        &Cancellation::default(),
        &CheckProgress::default(),
    ))
    .unwrap();
    assert_eq!(run.phase, Phase::Review(0));
    run.report(
        &run.pending()[0],
        Report::Review {
            evidence: vec![],
            summary: "Contracts agree".into(),
            findings: vec![],
        },
    )
    .unwrap();
    assert_eq!(run.phase, Phase::Acceptance);
    let repos = review(1, &run.lanes).unwrap();
    assert_eq!(repos.len(), 2);
    let change = &repos[0].files[0];
    assert_eq!(change.path, "contract");
    assert_eq!(change.added, Some(1));
    assert_eq!(change.removed, Some(1));
    assert!(
        patch(1, &run.lanes[repos[0].lane], change)
            .unwrap()
            .contains("+changed")
    );
    let added = &repos[1].files[0];
    assert_eq!(added.change, Change::Untracked);
    assert_eq!(added.added, Some(1));
    assert!(
        patch(1, &run.lanes[repos[1].lane], added)
            .unwrap()
            .contains("+new contract")
    );
    assert_eq!(
        fs::read_to_string(api.project.join("contract")).unwrap(),
        "original\n"
    );
    assert!(!web.project.join("new-file").exists());
}

#[test]
fn published_branch_must_match_the_review_and_round_diff_only_shows_the_repair() {
    let dir = Scratch::new("published-round");
    let stop = Cancellation::default();
    let mut lane = dir.lane("web");
    lane.branch = "fix/login".into();
    lane.worktree = prepare(52, &lane, &stop).unwrap();
    let cwd = lane.worktree.clone();
    let mut run = Run::new(
        52,
        lane.project.clone(),
        "Login".into(),
        Template::default(),
        vec![lane],
    )
    .unwrap();
    run.start_direct("Returns 401").unwrap();
    for i in 0..30 {
        fs::write(cwd.join(format!("file{i}")), "first\n").unwrap();
    }
    let staged = git::run(&Host::Local, &cwd, &["write-tree"]).unwrap();
    let (_, old) = reviewed_trees(52, run.lanes(), &stop).unwrap();
    assert_eq!(
        git::run(&Host::Local, &cwd, &["write-tree"]).unwrap(),
        staged
    );
    fs::write(cwd.join("file13"), "corrected\n").unwrap();
    let (revision, new) = reviewed_trees(52, run.lanes(), &stop).unwrap();
    run.review_revision = Some(revision);
    run.review_trees = new;
    run.feedback_trees = old;
    run.phase = Phase::Accepted;
    let all = review_round(&run, false).unwrap();
    let round = review_round(&run, true).unwrap();
    assert_eq!(all[0].files.len(), 30);
    assert_eq!(round[0].files.len(), 1);
    assert_eq!(round[0].files[0].path, "file13");
    let diff = patch(52, &run.lanes[0], &round[0].files[0]).unwrap();
    assert!(diff.contains("-first") && diff.contains("+corrected"));
    assert!(
        publication::published_remote(&run, 0)
            .unwrap_err()
            .to_string()
            .contains("Commit")
    );
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-qm", "accepted work"]);
    let remote = dir.0.join("origin.git");
    git(&dir.0, &["init", "--bare", "-q", remote.to_str().unwrap()]);
    git(&cwd, &["remote", "add", "origin", remote.to_str().unwrap()]);
    assert!(
        publication::published_remote(&run, 0)
            .unwrap_err()
            .to_string()
            .contains("Push")
    );
    git(&cwd, &["push", "-qu", "origin", "fix/login"]);
    assert_eq!(
        publication::published_remote(&run, 0).unwrap().1,
        "fix/login"
    );
    git(&cwd, &["switch", "-qc", "unrelated"]);
    assert!(
        publication::published_remote(&run, 0)
            .unwrap_err()
            .to_string()
            .contains("but is on unrelated")
    );
    git(&cwd, &["switch", "-q", "fix/login"]);
    fs::write(cwd.join("contract"), "different").unwrap();
    git(&cwd, &["commit", "-qam", "later"]);
    assert!(
        publication::published_remote(&run, 0)
            .unwrap_err()
            .to_string()
            .contains("differ")
    );
    release_trees(52, run.lanes()).unwrap();
    assert!(
        git::run(
            &Host::Local,
            &cwd,
            &["for-each-ref", "refs/hive/pipelines/52"]
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn shared_lanes_provision_once_even_when_setup_creates_local_files() {
    let dir = Scratch::new("shared-setup");
    let mut one = dir.lane("repo");
    one.setup = "echo one >> marker".into();
    let two = Lane {
        name: "Web".into(),
        setup: "echo two >> marker".into(),
        ..one.clone()
    };
    let mut run = Run::new(
        44,
        one.project.clone(),
        "Both".into(),
        Template::default(),
        vec![one, two],
    )
    .unwrap();
    let (members, path) = prepare_lanes(&run, 0, &Cancellation::default()).unwrap();
    assert_eq!(members, [0, 1]);
    for i in members {
        run.record_worktree(i, path.clone());
    }
    assert_eq!(fs::read_to_string(path.join("marker")).unwrap(), "one\n");
    for lane in &mut run.lanes {
        lane.assignment = "Assigned".into();
    }
    assert_eq!(run.delivery_lanes(), [0]);
}

#[test]
fn preparation_recovers_only_the_registered_checkout_and_never_recreates_missing_work() {
    let dir = Scratch::new("recovery");
    let mut lane = dir.lane("repo");
    let path = prepare(13, &lane, &Cancellation::default()).unwrap();
    // A crash after Git succeeded but before the checkpoint saved.
    assert_eq!(prepare(13, &lane, &Cancellation::default()).unwrap(), path);
    lane.worktree = path;
    git(&lane.worktree, &["switch", "-qc", "unrelated"]);
    assert!(verify(13, &lane).is_err());
    assert!(prepare(13, &lane, &Cancellation::default()).is_err());
    lane.worktree = dir.0.join("unrelated");
    assert!(verify(13, &lane).is_err());
    assert!(prepare(13, &lane, &Cancellation::default()).is_err());
    assert!(!lane.worktree.exists());
}

#[test]
fn preparation_rejects_a_checkout_that_an_interrupted_add_left_incomplete() {
    let dir = Scratch::new("partial-checkout");
    let lane = dir.lane("repo");
    let path = prepare(14, &lane, &Cancellation::default()).unwrap();
    // A killed `git worktree add` keeps the registration and HEAD but not every file.
    fs::remove_file(path.join("contract")).unwrap();
    let error = prepare(14, &lane, &Cancellation::default()).unwrap_err();
    assert!(error.to_string().contains("missing files"), "{error}");
    let user_file = path.join("manual-edit");
    fs::write(&user_file, "keep me").unwrap();
    assert!(prepare(14, &lane, &Cancellation::default()).is_err());
    assert_eq!(fs::read_to_string(&user_file).unwrap(), "keep me");
    fs::remove_file(user_file).unwrap();
    git(&path, &["checkout", "--", "contract"]);
    assert_eq!(prepare(14, &lane, &Cancellation::default()).unwrap(), path);
}

#[test]
fn unassigned_scripts_and_cancelled_commands_do_not_run() {
    let dir = Scratch::new("commands");
    let lane = Lane {
        name: "unused".into(),
        worktree: dir.0.clone(),
        command: "touch marker".into(),
        ..Lane::default()
    };
    let progress = CheckProgress::default();
    assert!(
        checks(
            std::slice::from_ref(&lane),
            &Cancellation::default(),
            &progress
        )
        .is_empty()
    );
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(
        checks(
            &[Lane {
                assignment: "run".into(),
                ..lane
            }],
            &cancel,
            &progress
        )
        .is_empty()
    );
    assert!(!dir.0.join("marker").exists());
    assert_eq!(progress.current(), None);
}

#[test]
fn revision_changes_after_manual_edits_new_files_binary_changes_and_permission_changes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("revision");
    let mut lane = dir.lane("binary");
    fs::write(lane.project.join("image"), b"\x00zero").unwrap();
    git(&lane.project, &["add", "image"]);
    git(&lane.project, &["commit", "-qm", "binary"]);
    lane.base = preview(&lane.project, "HEAD").unwrap().commit;
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    let key = || revision(1, std::slice::from_ref(&lane), &Cancellation::default()).unwrap();
    let original = key();
    let file = lane.worktree.join("contract");
    fs::write(&file, b"Edited during QA").unwrap();
    let modified = key();
    assert_ne!(original, modified);
    fs::write(&file, b"original\n").unwrap();
    assert_eq!(original, key());
    let binary = lane.worktree.join("image");
    fs::write(&binary, b"\x00one").unwrap();
    let binary1 = key();
    fs::write(&binary, b"\x00two").unwrap();
    let binary2 = key();
    assert_ne!(binary1, binary2);
    let added = lane.worktree.join("new");
    fs::write(&added, b"\x00A").unwrap();
    let added1 = key();
    fs::write(&added, b"\x00B").unwrap();
    let added2 = key();
    assert_ne!(added1, added2);
    assert_ne!(binary2, added2);
    fs::set_permissions(&added, fs::Permissions::from_mode(0o755)).unwrap();
    let executable = key();
    assert_ne!(added2, executable);
    let link = lane.worktree.join("link");
    std::os::unix::fs::symlink("new", &link).unwrap();
    let linked = key();
    assert_ne!(executable, linked);
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("contract", &link).unwrap();
    assert_ne!(linked, key());
}

#[test]
fn large_text_changes_are_fingerprinted_beyond_the_display_budget() {
    let dir = Scratch::new("large");
    let mut lane = dir.lane("repo");
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    let path = lane.worktree.join("contract");
    let mut text = vec![b'x'; git::diff::PREVIEW_LIMIT + 1];
    fs::write(&path, &text).unwrap();
    let lanes = std::slice::from_ref(&lane);
    let reviews = review(1, lanes).unwrap();
    assert!(patch(1, &lane, &reviews[0].files[0]).is_err());
    let a = revision(1, lanes, &Cancellation::default()).unwrap();
    *text.last_mut().unwrap() = b'y';
    fs::write(&path, &text).unwrap();
    assert_ne!(revision(1, lanes, &Cancellation::default()).unwrap(), a);
}

#[test]
fn reviewed_paths_list_committed_uncommitted_new_and_renamed_files() {
    let dir = Scratch::new("reviewed-paths");
    let mut lane = dir.lane("repo");
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    let write = |path: &str| {
        let file = lane.worktree.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "text\n").unwrap();
    };
    write("crates/auth/token.rs");
    git(&lane.worktree, &["add", "."]);
    git(&lane.worktree, &["commit", "-qm", "add the token"]);
    git(&lane.worktree, &["mv", "contract", "agreement"]);
    write("src/unstaged.rs");
    git(&lane.worktree, &["add", "src/unstaged.rs"]);
    write("notes/with\nnewline\t.md");
    let lanes = [lane.clone(), lane];
    let (_, trees) = reviewed_trees(1, &lanes, &Cancellation::default()).unwrap();
    let mut paths = reviewed_paths(1, &lanes, &trees).unwrap();
    paths.sort();
    assert_eq!(
        paths,
        [
            "agreement",
            "contract",
            "crates/auth/token.rs",
            "notes/with\nnewline\t.md",
            "src/unstaged.rs",
        ]
    );
    assert!(reviewed_paths(1, &lanes, &[]).is_err());
}

#[test]
fn review_conditions_read_tree_names_without_blobs_and_require_every_name_to_be_utf8() {
    let dir = Scratch::new("reviewed-byte-path");
    let mut lane = dir.lane("repo");
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    // A missing blob catches content diffs. Writing the tree directly also allows byte paths on APFS.
    let paths = |name: &[u8]| {
        let absent_blob = "9".repeat(lane.base.len());
        let mut entry = format!("100644 blob {absent_blob}\t").into_bytes();
        entry.extend_from_slice(name);
        entry.push(0);
        let tree = git::bytes(
            &Host::Local,
            &lane.project,
            &["mktree", "--missing", "-z"],
            Some(&entry),
            128,
            false,
        )
        .unwrap();
        let tree = std::str::from_utf8(&tree).unwrap().trim().to_owned();
        reviewed_paths(1, std::slice::from_ref(&lane), &[tree])
    };
    assert_eq!(paths(b"new").unwrap(), ["contract", "new"]);
    assert!(matches!(
        paths(b"bad-\xff"),
        Err(GitError::Invalid(message)) if message.contains("UTF-8")
    ));
}

#[test]
fn file_review_uses_both_rename_paths_and_preserves_untracked_replacements() {
    let dir = Scratch::new("file-review");
    let mut lane = dir.lane("repo");
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    git(&lane.worktree, &["mv", "contract", "new-name"]);
    let listings = review(1, std::slice::from_ref(&lane)).unwrap();
    let renamed = &listings[0].files[0];
    assert_eq!(renamed.change, Change::Renamed);
    assert_eq!(renamed.path, "new-name");
    let renamed_patch = patch(1, &lane, renamed).unwrap();
    assert!(renamed_patch.contains("rename from contract"));
    assert!(renamed_patch.contains("rename to new-name"));

    git(&lane.worktree, &["mv", "new-name", "contract"]);
    git(&lane.worktree, &["rm", "--cached", "contract"]);
    fs::write(lane.worktree.join("contract"), "replacement\n").unwrap();
    let listings = review(1, std::slice::from_ref(&lane)).unwrap();
    let files = &listings[0].files;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].added, Some(1));
    assert_eq!(files[0].removed, Some(1));
    let actual = patch(1, &lane, &files[0]).unwrap();
    assert!(actual.contains("-original"));
    assert!(actual.contains("+replacement"));
}

#[test]
fn cancelled_preparation_does_not_create_a_branch_or_checkout() {
    let dir = Scratch::new("cancel-prepare");
    let lane = dir.lane("repo");
    let stop = Cancellation::default();
    stop.cancel();
    assert!(prepare(23, &lane, &stop).is_err());
    let project = repository(&lane.project).unwrap();
    assert_eq!(project.worktrees.len(), 1);
    assert!(git::branches::resolve(&Host::Local, &lane.project, &branch(23, &lane)).is_err());
}

#[test]
fn distinct_dirty_edits_inside_the_same_gitlink_change_acceptance_identity() {
    let dir = Scratch::new("submodule");
    let mut lane = dir.lane("parent");
    let nested = dir.lane("library");
    git(
        &lane.project,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},library", nested.base),
        ],
    );
    git(&lane.project, &["commit", "-qm", "pin library"]);
    lane.base = preview(&lane.project, "HEAD").unwrap().commit;
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    git(
        &lane.worktree,
        &[
            "clone",
            "--quiet",
            "--local",
            nested.project.to_str().unwrap(),
            "library",
        ],
    );
    let key = || revision(1, std::slice::from_ref(&lane), &Cancellation::default()).unwrap();
    let clean = key();
    let file = lane.worktree.join("library/contract");
    fs::write(&file, "first").unwrap();
    let first = key();
    fs::write(&file, "second").unwrap();
    let second = key();
    assert_ne!(clean, first);
    assert_ne!(first, second);
    fs::write(lane.worktree.join("library/new-file"), "untracked").unwrap();
    assert_ne!(second, key());
    assert!(
        reviewed_trees(1, std::slice::from_ref(&lane), &Cancellation::default())
            .unwrap_err()
            .to_string()
            .contains("nested checkouts")
    );
}

#[test]
fn launch_check_menu_reads_manifests_from_the_selected_commit() {
    let scratch = Scratch::new("launch-choices");
    let lane = scratch.lane("project");
    fs::write(
        lane.project.join("package.json"),
        r#"{"scripts":{"test":"vitest"}}"#,
    )
    .unwrap();
    fs::write(lane.project.join("pnpm-lock.yaml"), "").unwrap();
    git(&lane.project, &["add", "."]);
    git(&lane.project, &["commit", "-qm", "Add package tests"]);
    fs::write(lane.project.join("Cargo.toml"), "").unwrap();
    fs::write(
        lane.project.join("package.json"),
        r#"{"scripts":{"lint":"eslint"}}"#,
    )
    .unwrap();
    let preview = preview(&lane.project, "refs/heads/main").unwrap();
    let suggested = |setup: &str| SuggestedCheck {
        command: "pnpm run test".into(),
        setup: setup.into(),
    };
    assert_eq!(
        preview.checks,
        [suggested("pnpm install --frozen-lockfile")]
    );
    assert_eq!(
        preview.setup_for("pnpm run test"),
        "pnpm install --frozen-lockfile"
    );
    assert_eq!(preview.setup_for("make check"), "");
    assert!(preview.dirty);
    assert!(
        preview
            .branches
            .iter()
            .any(|b| b.reference == "refs/heads/main")
    );
    assert!(
        super::preview(&lane.project, &lane.base)
            .unwrap()
            .checks
            .is_empty()
    );
}

#[test]
fn checks_of_sources_kept_in_one_folder_run_and_install_inside_it() {
    let scratch = Scratch::new("nested-manifest");
    let lane = scratch.lane("project");
    let add = |path: &str, content: &str| {
        let path = lane.project.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    let test = r#"{"scripts":{"test":"node --test","lint":"eslint ."}}"#;
    add("source/package.json", test);
    add("source/package-lock.json", "{}");
    add("source/deep/package.json", test);
    // Neither a hidden folder nor one a shell would split into words is offered.
    add(".tools/package.json", test);
    add("old copy/package.json", test);
    add("docs/readme.md", "");
    git(&lane.project, &["add", "."]);
    git(&lane.project, &["commit", "-qm", "Sources in a folder"]);
    let checks = |project: &Path| {
        let found = super::preview(project, "refs/heads/main").unwrap().checks;
        found
            .into_iter()
            .map(|check| (check.command, check.setup))
            .collect::<Vec<_>>()
    };
    let inside = |command: &str| {
        (
            format!("cd source && {command}"),
            "cd source && npm ci".to_owned(),
        )
    };
    assert_eq!(
        checks(&lane.project),
        [inside("npm run test"), inside("npm run lint")]
    );
    // A manifest at the root speaks for the repository.
    add("go.mod", "module fixture");
    git(&lane.project, &["add", "."]);
    git(&lane.project, &["commit", "-qm", "Root module"]);
    let root: Vec<_> = checks(&lane.project).into_iter().map(|c| c.0).collect();
    assert_eq!(root, ["go test -v ./...", "go test ./..."]);
}

/// A run over one repository whose only developer has reported and whose files are pinned for
/// the review about to start.
fn run_in_review(dir: &Scratch) -> Run {
    use crate::pipeline::execution::{Work, advance};
    let mut lane = dir.lane("api");
    lane.setup = "touch .installed".into();
    lane.worktree = prepare(1, &lane, &Cancellation::default()).unwrap();
    let file = lane.worktree.join("contract");
    let mut run = Run::new(
        1,
        lane.project.clone(),
        "Update API".into(),
        Template::in_turn(),
        vec![lane],
    )
    .unwrap();
    run.start_direct("Contract matches").unwrap();
    fs::write(&file, "changed").unwrap();
    fs::write(file.with_file_name("new-file"), "untracked").unwrap();
    developed(&mut run);
    let Ok(Work::ReviewRevision(hash, trees, paths)) =
        advance(&run, &Cancellation::default(), &CheckProgress::default())
    else {
        panic!("The first reviewer needs a snapshot");
    };
    run.record_review_trees(hash, trees, paths.as_deref())
        .unwrap();
    run
}

fn developed(run: &mut Run) {
    let done = Report::Developed {
        summary: "Done".into(),
    };
    run.report(&run.pending()[0], done).unwrap();
}

#[test]
fn a_removed_checkout_comes_back_with_the_files_of_the_last_review() {
    use crate::pipeline::execution::{Interruption, advance};
    let dir = Scratch::new("restore-removed");
    let run = run_in_review(&dir);
    let stop = Cancellation::default();
    let checkout = run.lanes()[0].worktree.clone();
    let before = revision(1, run.lanes(), &stop).unwrap();
    fs::remove_dir_all(&checkout).unwrap();
    let Err(Interruption::Checkout(reason)) = advance(&run, &stop, &CheckProgress::default())
    else {
        panic!("A missing checkout is reported as one");
    };
    assert!(reason.contains("is missing") && reason.contains("pipeline-1"));

    restore(&run, &stop).unwrap();
    verify(1, &run.lanes()[0]).unwrap();
    let read = |name: &str| fs::read_to_string(checkout.join(name)).unwrap();
    assert_eq!(
        (read("contract").as_str(), read("new-file").as_str()),
        ("changed", "untracked")
    );
    assert!(checkout.join(".installed").exists(), "setup runs again");
    fs::remove_file(checkout.join(".installed")).unwrap();
    let (_, trees) = reviewed_trees(1, run.lanes(), &stop).unwrap();
    assert_eq!(trees, run.review_trees());
    assert!(!before.is_empty());
    // Nothing is done to a checkout in place.
    fs::write(checkout.join("contract"), "edited since").unwrap();
    restore(&run, &stop).unwrap();
    assert_eq!(read("contract"), "edited since");
}

#[test]
fn a_removed_checkout_with_unsaved_work_is_not_replaced_by_an_older_state() {
    let dir = Scratch::new("restore-unsaved");
    let mut run = run_in_review(&dir);
    let stop = Cancellation::default();
    let checkout = run.lanes()[0].worktree.clone();
    let finding = crate::pipeline::Finding {
        lane: 0,
        severity: crate::pipeline::Severity::Major,
        description: "The field name differs".into(),
    };
    run.report(
        &run.pending()[0],
        Report::Review {
            summary: "Checked".into(),
            evidence: vec![],
            findings: vec![finding],
        },
    )
    .unwrap();
    // The developer has not finished the repair, so it starts over from what was reviewed.
    let mut repairing = run.clone();
    fs::remove_dir_all(&checkout).unwrap();
    restore(&repairing, &stop).unwrap();
    assert_eq!(
        fs::read_to_string(checkout.join("contract")).unwrap(),
        "changed"
    );

    developed(&mut repairing);
    fs::remove_dir_all(&checkout).unwrap();
    let error = restore(&repairing, &stop).unwrap_err().to_string();
    assert!(error.contains("git worktree add"), "{error}");
    assert!(!checkout.exists());
}

#[test]
fn a_failed_restore_leaves_no_checkout_that_would_pass_for_the_real_one() {
    let dir = Scratch::new("restore-failed");
    let run = run_in_review(&dir);
    let checkout = run.lanes()[0].worktree.clone();
    let mut saved = serde_json::to_value(&run).unwrap();
    saved["lanes"][0]["setup"] = "exit 3".into();
    let run: Run = serde_json::from_value(saved).unwrap();
    fs::remove_dir_all(&checkout).unwrap();
    restore(&run, &Cancellation::default()).unwrap_err();
    assert!(!checkout.exists());
    // Something else took the folder: it is the user's, so it stays.
    fs::create_dir(&checkout).unwrap();
    fs::write(checkout.join("notes"), "mine").unwrap();
    restore(&run, &Cancellation::default()).unwrap_err();
    assert_eq!(fs::read_to_string(checkout.join("notes")).unwrap(), "mine");
}

#[test]
fn a_checkout_on_another_branch_is_named_and_switched_back_without_losing_edits() {
    let dir = Scratch::new("restore-branch");
    let run = run_in_review(&dir);
    let stop = Cancellation::default();
    let lane = &run.lanes()[0];
    git(&lane.worktree, &["switch", "-qc", "unrelated"]);
    let GitError::LostCheckout(reason) = verify(1, lane).unwrap_err() else {
        panic!("Another branch is a lost checkout");
    };
    assert!(
        reason.contains("branch pipeline-1 but is on unrelated"),
        "{reason}"
    );
    restore(&run, &stop).unwrap();
    verify(1, lane).unwrap();
    assert_eq!(
        fs::read_to_string(lane.worktree.join("contract")).unwrap(),
        "changed"
    );

    // Commits no branch holds would be left behind by a switch.
    git(&lane.worktree, &["switch", "-q", "--detach"]);
    git(&lane.worktree, &["commit", "-qam", "Detached work"]);
    let error = restore(&run, &stop).unwrap_err().to_string();
    assert!(
        error.contains("has commits that pipeline-1 lacks"),
        "{error}"
    );
}

#[test]
fn interrupted_preparation_reattaches_only_an_unoccupied_branch_at_the_approved_commit() {
    let dir = Scratch::new("reattach");
    let lane = dir.lane("repo");
    let stop = Cancellation::default();
    let checkout = prepare(42, &lane, &stop).unwrap();
    let path = checkout.to_str().unwrap();
    let name = branch(42, &lane);
    git(&lane.project, &["worktree", "remove", path]);
    git(&lane.project, &["switch", &name]);
    assert!(prepare(42, &lane, &stop).is_err());
    assert!(!checkout.exists());
    git(&lane.project, &["switch", "main"]);
    assert_eq!(prepare(42, &lane, &stop).unwrap(), checkout);
    git(&checkout, &["commit", "--allow-empty", "-m", "preserve"]);
    let moved = preview(&checkout, "HEAD").unwrap().commit;
    git(&lane.project, &["worktree", "remove", path]);
    assert!(
        prepare(42, &lane, &stop)
            .unwrap_err()
            .to_string()
            .contains("moved")
    );
    assert_eq!(preview(&lane.project, &name).unwrap().commit, moved);
    assert!(!checkout.exists());
}

#[test]
fn detached_preview_uses_the_selected_checkout_for_head_and_local_changes() {
    let dir = Scratch::new("detached-preview");
    let lane = dir.lane("repo");
    let detached = dir.0.join("detached");
    git(
        &lane.project,
        &[
            "worktree",
            "add",
            "--detach",
            detached.to_str().unwrap(),
            "HEAD",
        ],
    );
    git(
        &lane.project,
        &["commit", "--allow-empty", "-m", "move main"],
    );
    fs::write(detached.join("local"), "keep").unwrap();
    let selected = preview(&detached, "HEAD").unwrap();
    let primary = preview(&lane.project, "HEAD").unwrap();
    assert_eq!(selected.commit, lane.base);
    assert_ne!(primary.commit, selected.commit);
    assert!(selected.dirty && !primary.dirty);
    assert_eq!(selected.worktrees_dir, primary.worktrees_dir);
}

#[test]
fn preparation_commits_to_a_chosen_existing_branch() {
    let dir = Scratch::new("existing-branch");
    let mut lane = dir.lane("repo");
    git(&lane.project, &["branch", "feature"]);
    lane.branch = "feature".into();
    lane.worktree = prepare(5, &lane, &Cancellation::default()).unwrap();
    let project = repository(&lane.project).unwrap();
    let checkout = project
        .worktrees
        .iter()
        .find(|w| w.path == lane.worktree)
        .unwrap();
    assert_eq!(checkout.branch(), Some("feature"));
    verify(5, &lane).unwrap();
}

#[test]
fn a_new_nested_branch_keeps_its_name_and_gets_a_flat_folder() {
    let dir = Scratch::new("nested-branch");
    let mut lane = dir.lane("repo");
    lane.branch = "feature/login".into();
    lane.worktree = prepare(6, &lane, &Cancellation::default()).unwrap();
    assert_eq!(lane.worktree.file_name().unwrap(), "feature-login");
    assert_eq!(
        preview(&lane.project, "refs/heads/feature/login")
            .unwrap()
            .commit,
        lane.base
    );
    verify(6, &lane).unwrap();
}

#[test]
fn a_chosen_branch_that_moved_after_launch_is_not_taken_over() {
    let dir = Scratch::new("moved-branch");
    let mut lane = dir.lane("repo");
    git(&lane.project, &["branch", "feature"]);
    git(&lane.project, &["switch", "-q", "feature"]);
    git(
        &lane.project,
        &["commit", "-q", "--allow-empty", "-m", "later"],
    );
    git(&lane.project, &["switch", "-q", "main"]);
    lane.branch = "feature".into();
    let error = prepare(8, &lane, &Cancellation::default()).unwrap_err();
    assert!(error.to_string().contains("moved"), "{error}");
}

#[test]
fn lanes_saved_before_branches_were_chosen_keep_the_generated_branch() {
    let lane: Lane = serde_json::from_str(r#"{"name":"api","project":"/api","base":"abc"}"#)
        .expect("a lane without a branch still loads");
    assert!(lane.branch.is_empty());
    assert_eq!(branch(0x2a, &lane), "pipeline-2a");
}

#[test]
fn a_new_checkout_gets_the_projects_ignored_files_and_setup_and_a_retry_repeats_them() {
    let dir = Scratch::new("provision");
    let mut lane = dir.lane("api");
    fs::write(lane.project.join(".gitignore"), ".env\n.installed\n").unwrap();
    git(&lane.project, &["add", ".gitignore"]);
    git(&lane.project, &["commit", "-qm", "ignore local files"]);
    lane.base = preview(&lane.project, "main").unwrap().commit;
    fs::write(lane.project.join(".env"), "TOKEN=1").unwrap();
    fs::write(lane.project.join(".worktreeinclude"), ".env\n").unwrap();
    let stop = Cancellation::default();

    lane.setup = "echo installing >&2; exit 7".into();
    let checkout = prepare(1, &lane, &stop).unwrap();
    let error = provision(&lane, &checkout, &stop).unwrap_err().to_string();
    assert!(error.contains("exited with 7"), "{error}");
    assert!(error.contains("installing"), "{error}");
    assert_eq!(
        fs::read_to_string(checkout.join(".env")).unwrap(),
        "TOKEN=1"
    );

    // The run has not recorded the checkout yet, so a retry prepares the same one again.
    lane.setup = "test -f .env && echo done > .installed".into();
    assert_eq!(prepare(1, &lane, &stop).unwrap(), checkout);
    provision(&lane, &checkout, &stop).unwrap();
    assert!(checkout.join(".installed").exists());
    // Ignored files are not changes: the reviewers and the fingerprint never see them.
    assert!(
        review(
            1,
            &[Lane {
                worktree: checkout,
                ..lane
            }]
        )
        .unwrap()[0]
            .files
            .is_empty()
    );
}

#[test]
fn independent_cargo_test_checks_the_base_and_pinned_candidate_without_touching_the_main_checkout()
{
    use crate::pipeline::{RegressionStep, RegressionTest, TestRunner};
    let temp = Scratch::new("independent-regression");
    let mut lane = temp.lane("api");
    let project = &lane.project;
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname='counter'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::create_dir(project.join("src")).unwrap();
    fs::write(project.join("src/lib.rs"), "pub fn count() -> u8 { 1 }\n").unwrap();
    fs::write(project.join(".gitignore"), "/target\n/Cargo.lock\n").unwrap();
    fs::create_dir(project.join(".cargo")).unwrap();
    // One build directory for every checkout, as a developer's shared cache would give: the
    // base and the candidate must still never see each other's build.
    let shared = temp.0.join("shared-target");
    fs::write(
        project.join(".cargo/config.toml"),
        format!(
            "[net]\noffline = true\n[build]\ntarget-dir = {:?}\n",
            shared.to_str().unwrap()
        ),
    )
    .unwrap();
    git(project, &["add", "."]);
    git(project, &["commit", "-qm", "counter fixture"]);
    lane.base = preview(project, "main").unwrap().commit;
    let stop = Cancellation::default();
    lane.worktree = prepare(89, &lane, &stop).unwrap();
    let mut run = Run::new(
        89,
        project.clone(),
        "Fix count".into(),
        Template::default(),
        vec![lane.clone()],
    )
    .unwrap();
    run.enable_regression().unwrap();
    run.start_direct("Returns two").unwrap();
    let path = "tests/counter.rs";
    fs::create_dir(lane.worktree.join("tests")).unwrap();
    let test = "#[test] fn returns_two() {assert_eq!(counter::count(), 2, \"expected two\");}";
    fs::write(lane.worktree.join(path), test).unwrap();
    run.report(
        &run.pending()[0],
        Report::Regression {
            test: RegressionTest {
                runner: TestRunner::Cargo,
                path: path.into(),
                name: "returns_two".into(),
                expected: "expected two".into(),
            },
        },
    )
    .unwrap();
    let execute = |r: &mut Run| {
        let result = run_regression(r, &stop).unwrap();
        r.record_regression(result).unwrap();
    };
    execute(&mut run);
    assert_eq!(
        run.phase(),
        Phase::Development,
        "{}",
        run.regression().unwrap().description()
    );
    fs::write(
        lane.worktree.join("src/lib.rs"),
        "pub fn count() -> u8 { 2 }\n",
    )
    .unwrap();
    fs::write(lane.worktree.join(path), format!("{test}\n")).unwrap();
    run.report(
        &run.pending()[0],
        Report::Developed {
            summary: "Fixed count".into(),
        },
    )
    .unwrap();
    execute(&mut run);
    assert_eq!(run.phase(), Phase::Regression(RegressionStep::Decision));
    let replacement = run.regression().unwrap().changed_blob().unwrap().to_owned();
    run.retry_regression(Some(&replacement)).unwrap();
    execute(&mut run);
    assert_eq!(run.phase(), Phase::Regression(RegressionStep::Candidate));
    execute(&mut run);
    assert_eq!(
        run.phase(),
        Phase::Review(0),
        "{}",
        run.regression().unwrap().description()
    );
    assert_eq!(
        fs::read_to_string(project.join("src/lib.rs")).unwrap(),
        "pub fn count() -> u8 { 1 }\n"
    );
    assert!(!project.join(path).exists());
}

#[test]
fn passing_test_names_survive_a_log_longer_than_the_saved_tail() {
    let dir = Scratch::new("long-check-log");
    let name = "suite::a_descriptively_named_case_that_fills_the_log";
    let harness = format!(
        r#"echo "running 1500 tests"; i=0; while [ $i -lt 1500 ]; do echo "test {name}_$i ... ok"; i=$((i+1)); done; echo "test result: ok. 1500 passed; 0 failed; 0 ignored;""#
    );
    let lane = |command: String| Lane {
        name: "api".into(),
        assignment: "Fix".into(),
        worktree: dir.0.clone(),
        command,
        ..Lane::default()
    };
    let lanes = [lane(harness.clone()), lane(format!("{harness}; exit 1"))];
    let results = checks(&lanes, &Cancellation::default(), &CheckProgress::default());
    let [passed, failed] = results.as_slice() else {
        panic!("one result per lane: {results:?}");
    };
    assert!(passed.output.starts_with("[Showing the last 64 KiB"));
    // The saved tail has lost the harness header, so it names nothing on its own.
    assert!(test_output::passed_tests(&passed.output).is_empty());
    assert_eq!(passed.passed.len(), 1500);
    assert!(passed.passed_test(&format!("{name}_0")));
    assert!(passed.passed_test(&format!("{name}_1499")));
    assert!(!passed.passed_test(&format!("{name}_1500")));
    // A command that failed proves no test, whatever it printed.
    assert!(!failed.success);
    assert!(failed.passed.is_empty());
}

fn release(gate: &Path, ended: impl Fn() -> bool) -> std::io::Result<fs::File> {
    use std::io::{Error, ErrorKind, Write as _};
    use std::os::unix::fs::OpenOptionsExt as _;
    while !ended() {
        let writer = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(gate);
        match writer {
            Ok(mut writer) => {
                writer.write_all(b"\n")?;
                return Ok(writer);
            }
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) => std::thread::yield_now(),
            Err(error) => return Err(error),
        }
    }
    Err(Error::new(
        ErrorKind::BrokenPipe,
        "check ended before opening the gate",
    ))
}

#[test]
fn a_running_check_is_shown_with_its_lane_and_output_until_it_ends() {
    let dir = Scratch::new("live-check");
    let check = |command: &str| Lane {
        name: "api".into(),
        assignment: "Fix".into(),
        worktree: dir.0.clone(),
        command: command.into(),
        ..Lane::default()
    };
    // The first lane has no work, so the check that runs is the second lane's. It waits on a
    // FIFO that the test releases once it has seen the output, so nothing depends on timing:
    // the test waits for the output or for the check to end, never for a clock.
    let gate = dir.0.join("gate");
    let made = std::process::Command::new("mkfifo").arg(&gate).status();
    assert!(made.is_ok_and(|status| status.success()));
    let lanes = [
        Lane {
            assignment: String::new(),
            ..check("true")
        },
        check("printf 'Watch Usage' && read -r line < gate"),
    ];
    let progress = CheckProgress::default();
    let cancel = Cancellation::default();
    let (seen, results) = std::thread::scope(|scope| {
        let running = scope.spawn(|| checks(&lanes, &cancel, &progress));
        let seen = loop {
            let current = progress.current();
            if current.as_ref().is_some_and(|c| !c.output.is_empty()) || running.is_finished() {
                break current;
            }
            std::thread::yield_now();
        };
        // Keep the FIFO connected until the shell has read the signal and exited.
        let writer = release(&gate, || running.is_finished());
        if writer.is_err() {
            cancel.cancel();
        }
        let results = running.join().unwrap();
        writer.unwrap();
        (seen, results)
    });
    assert_eq!(
        seen,
        Some(RunningCheck {
            lane: 1,
            output: "Watch Usage".into()
        })
    );
    assert_eq!(results.len(), 1);
    assert!(results[0].success);
    assert_eq!(progress.current(), None);
}

#[test]
fn a_check_that_never_finishes_keeps_its_last_output() {
    let dir = Scratch::new("hung-check");
    let lane = Lane {
        name: "api".into(),
        assignment: "Fix".into(),
        worktree: dir.0.clone(),
        command: "echo 'test result: ok. 1 passed'; echo 'test suite::waits_for_a_lock has been running for over 60 seconds'; echo 'still holding the lock' >&2; exec sleep 600".into(),
        ..Lane::default()
    };
    let results = checks_within(
        &[lane],
        &Cancellation::default(),
        Duration::from_secs(3),
        &CheckProgress::default(),
    );
    let [hung] = results.as_slice() else {
        panic!("one result: {results:?}");
    };
    assert!(!hung.success);
    assert_eq!(hung.exit_code, None);
    assert!(
        hung.passed.is_empty(),
        "a check that never ended proves nothing"
    );
    assert!(
        hung.output
            .contains("suite::waits_for_a_lock has been running"),
        "{}",
        hung.output
    );
    assert!(hung.output.contains("still holding the lock"));
    // The repair brief quotes the end of the output, so the reason comes last.
    assert!(hung.output.ends_with(CHECK_TIMED_OUT), "{}", hung.output);
}

#[test]
fn a_regression_test_that_never_finishes_reports_its_last_output() {
    use crate::pipeline::{RegressionTest, TestRunner};
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("hung-regression");
    let root = &dir.0;
    fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
    let runner = root.join("node_modules/.bin/jest");
    fs::write(
        &runner,
        "#!/bin/sh\necho 'RUNS src/sum.test.ts'\necho 'waiting for the dev server' >&2\nexec sleep 600\n",
    )
    .unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/sum.test.ts"), "").unwrap();
    let test = RegressionTest {
        runner: TestRunner::Jest,
        path: "src/sum.test.ts".into(),
        name: "adds".into(),
        expected: "expected 2".into(),
    };
    let detail = regression::execute(
        &test,
        root,
        root,
        true,
        &Cancellation::default(),
        Duration::from_secs(3),
    )
    .unwrap_err();
    assert!(detail.starts_with("adds timed out"), "{detail}");
    assert!(detail.contains("RUNS src/sum.test.ts"), "{detail}");
    assert!(detail.contains("waiting for the dev server"), "{detail}");
}

#[test]
fn cargo_regression_builds_never_use_a_shared_build_directory() {
    use crate::pipeline::{RegressionTest, TestRunner};
    let test = RegressionTest {
        runner: TestRunner::Cargo,
        path: "crates/counter/tests/counter.rs".into(),
        name: "returns_two".into(),
        expected: "expected two".into(),
    };
    let args = |command: &std::process::Command| -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    };
    let removed = |command: &std::process::Command| -> Vec<String> {
        command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect()
    };
    let base = regression::cargo_command(
        &test,
        Path::new("/scratch/base"),
        Some(Path::new("/scratch/target")),
    )
    .unwrap();
    let base_args = args(&base);
    assert!(
        base_args
            .windows(2)
            .any(|pair| pair == ["--target-dir", "/scratch/target"]),
        "{base_args:?}"
    );
    // Cargo options, not arguments for the test binary.
    let separator = base_args.iter().position(|arg| arg == "--").unwrap();
    assert!(
        base_args
            .iter()
            .position(|arg| arg == "--target-dir")
            .unwrap()
            < separator
    );

    let candidate = regression::cargo_command(&test, Path::new("/worktree"), None).unwrap();
    assert!(!args(&candidate).contains(&"--target-dir".to_owned()));
    for command in [&base, &candidate] {
        let removed = removed(command);
        for name in [
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            "CARGO_BUILD_BUILD_DIR",
        ] {
            assert!(removed.contains(&name.to_owned()), "{name}: {removed:?}");
        }
    }
}

#[test]
fn js_runners_start_in_the_nearest_folder_that_configures_them() {
    use crate::pipeline::{RegressionTest, TestRunner};
    let dir = Scratch::new("js-runner-root");
    let root = &dir.0;
    let touch = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    let command = |runner, path: &str| {
        let test = RegressionTest {
            runner,
            path: path.into(),
            name: "adds (1 + 1)".into(),
            expected: "expected 2".into(),
        };
        regression::js_command(&test, root, &root.join("result.json"))
    };
    let args = |command: &std::process::Command| -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    };
    let web = "packages/web/src/sum.test.ts";
    touch(web, "");
    assert!(
        command(TestRunner::Jest, web).is_err(),
        "no runner installed"
    );

    // A hoisted runner and no configuration of its own: the checkout root, like a single package.
    touch("node_modules/.bin/jest", "");
    touch("node_modules/.bin/vitest", "");
    let jest = command(TestRunner::Jest, web).unwrap();
    assert_eq!(jest.get_current_dir(), Some(root.as_path()));
    assert_eq!(jest.get_program(), root.join("node_modules/.bin/jest"));
    assert!(args(&jest).contains(&web.to_owned()));

    // The package's own configuration moves the working directory, not the hoisted runner.
    touch("packages/web/jest.config.ts", "");
    let jest = command(TestRunner::Jest, web).unwrap();
    assert_eq!(jest.get_current_dir(), Some(&*root.join("packages/web")));
    assert_eq!(jest.get_program(), root.join("node_modules/.bin/jest"));
    let passed = args(&jest);
    assert!(
        passed
            .windows(2)
            .any(|pair| pair == ["--runTestsByPath", "src/sum.test.ts"]),
        "{passed:?}"
    );
    assert!(passed.contains(&r"^adds \(1 \+ 1\)$".to_owned()));

    // A `jest` section in package.json configures its folder; a manifest without one, or an
    // unreadable one, does not.
    let api = "packages/api/lib/deep/sum.spec.js";
    touch(api, "");
    touch("packages/api/package.json", r#"{"name":"api","jest":{}}"#);
    touch("packages/api/lib/package.json", r#"{"name":"lib"}"#);
    touch("packages/api/lib/deep/package.json", "{");
    let jest = command(TestRunner::Jest, api).unwrap();
    assert_eq!(jest.get_current_dir(), Some(&*root.join("packages/api")));
    assert!(args(&jest).contains(&"lib/deep/sum.spec.js".to_owned()));

    // Vitest reads Vite's configuration too, and the nearest installed runner wins.
    let vitest = command(TestRunner::Vitest, web).unwrap();
    assert_eq!(vitest.get_current_dir(), Some(root.as_path()));
    touch("packages/web/vite.config.mts", "");
    touch("packages/web/node_modules/.bin/vitest", "");
    let vitest = command(TestRunner::Vitest, web).unwrap();
    assert_eq!(vitest.get_current_dir(), Some(&*root.join("packages/web")));
    assert_eq!(
        vitest.get_program(),
        root.join("packages/web/node_modules/.bin/vitest")
    );
    assert_eq!(args(&vitest)[..2], ["run", "src/sum.test.ts"]);
}

#[test]
fn a_skipped_check_keeps_its_output_and_the_next_check_still_runs() {
    let dir = Scratch::new("skipped-check");
    let check = |command: &str| Lane {
        name: "api".into(),
        assignment: "Fix".into(),
        worktree: dir.0.clone(),
        command: command.into(),
        ..Lane::default()
    };
    let lanes = [
        check("printf 'Watch Usage'; exec sleep 600"),
        check("touch after"),
    ];
    let progress = CheckProgress::default();
    let cancel = Cancellation::default();
    let results = std::thread::scope(|scope| {
        let running = scope.spawn(|| checks(&lanes, &cancel, &progress));
        // Skip once the watcher has printed, as a user reading its output would.
        while !progress
            .current()
            .is_some_and(|c| c.lane == 0 && !c.output.is_empty())
        {
            assert!(!running.is_finished(), "the watcher ended on its own");
            std::thread::yield_now();
        }
        assert!(progress.skip(0));
        running.join().unwrap()
    });
    let [skipped, next] = results.as_slice() else {
        panic!("two results: {results:?}");
    };
    assert!(skipped.skipped && !skipped.success && !skipped.failed());
    assert_eq!(skipped.exit_code, None);
    assert!(
        skipped.output.starts_with("Watch Usage\n"),
        "{}",
        skipped.output
    );
    assert!(
        skipped.output.ends_with(CHECK_SKIPPED),
        "{}",
        skipped.output
    );
    assert!(next.success, "{next:?}");
    assert!(dir.0.join("after").exists());
    assert!(!cancel.is_cancelled());
}

//! What Hive does in a run's real worktree: bringing a lost one back, and taking accepted
//! changes to the remote.
use super::*;
use crate::state::git::tests::{repository, source_control};
use crate::state::pipelines::Delivery;
use gpui_kit as gpui;
use hive_core::command::Cancellation;
use hive_core::git::testing;
use hive_core::pipeline::workspace;

/// A run over a real repository with a bare `origin`, whose worktree holds an edit and a new
/// file that were reviewed and accepted.
struct Accepted {
    pipelines: Entity<Pipelines>,
    project: PathBuf,
    worktree: PathBuf,
}

impl Drop for Accepted {
    fn drop(&mut self) {
        for path in [
            &self.project,
            &self.project.with_extension("origin"),
            &worktrees(&self.project),
        ] {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn worktrees(project: &Path) -> PathBuf {
    let mut name = project.file_name().unwrap().to_os_string();
    name.push("-worktrees");
    project.with_file_name(name)
}

impl Accepted {
    fn new(name: &str, cx: &mut TestAppContext) -> Self {
        let project = repository(name);
        let _ = std::fs::remove_dir_all(worktrees(&project));
        std::fs::write(project.join("a.txt"), "one\n").unwrap();
        testing::run(&project, &["add", "."]);
        testing::run(&project, &["commit", "-qm", "base"]);
        let origin = project.with_extension("origin");
        let _ = std::fs::remove_dir_all(&origin);
        testing::run(
            &project,
            &["init", "--bare", "-q", origin.to_str().unwrap()],
        );
        testing::run(
            &project,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        let pipelines = recovering(cx);
        let worktree = pipelines.update(cx, |p, cx| {
            p.suspended.clear();
            p.store.update(cx, |s, _| {
                let mut lane = Lane {
                    name: "Web".into(),
                    project: project.clone(),
                    base: testing::run(&project, &["rev-parse", "HEAD"]),
                    branch: "login".into(),
                    ..Lane::default()
                };
                let stop = Cancellation::default();
                let worktree = workspace::prepare(42, &lane, &stop).unwrap();
                lane.worktree = worktree.clone();
                std::fs::write(worktree.join("a.txt"), "two\n").unwrap();
                std::fs::write(worktree.join("new.txt"), "new\n").unwrap();
                let (_, trees) =
                    workspace::reviewed_trees(42, std::slice::from_ref(&lane), &stop).unwrap();
                let run = Run::new(
                    42,
                    project.clone(),
                    "Task".into(),
                    Template::default(),
                    vec![lane],
                )
                .unwrap();
                let mut saved =
                    serde_json::to_value(reviewed(&run, Phase::Accepted, &trees[0])).unwrap();
                saved["lanes"][0]["worktree"] = worktree.to_str().unwrap().into();
                let run: Run = serde_json::from_value(saved).unwrap();
                s.state.pipelines.runs[0] = run.into();
                s.state.projects[0] = ProjectRef::new(project.clone(), Host::Local);
                worktree
            })
        });
        Self {
            pipelines,
            project,
            worktree,
        }
    }

    /// Publishes lane 0 as the delivery card's button does and returns where that ended.
    fn publish(&self, cx: &mut TestAppContext) -> Option<Delivery> {
        let (_, git) = source_control(cx);
        self.pipelines
            .update(cx, |p, cx| p.refresh_delivery(42, cx));
        cx.run_until_parked();
        self.pipelines.update(cx, |p, cx| {
            p.publish_changes(42, 0, "Add login".into(), git, cx);
            assert_eq!(p.delivery(42, 0), Some(&Delivery::Publishing));
        });
        cx.run_until_parked();
        self.pipelines
            .read_with(cx, |p, _| p.delivery(42, 0).cloned())
    }

    fn pushed(&self) -> String {
        testing::run(
            &self.project.with_extension("origin"),
            &["for-each-ref", "--format=%(refname)"],
        )
    }

    fn commits(&self) -> String {
        testing::run(&self.worktree, &["log", "--format=%s"])
    }
}

#[gpui::test]
fn accepted_changes_are_committed_with_new_files_and_pushed(cx: &mut TestAppContext) {
    let run = Accepted::new("hive-pipeline-publish", cx);
    let delivery = run.publish(cx);
    assert_eq!(run.commits(), "Add login\nbase", "{delivery:?}");
    assert_eq!(run.pushed(), "refs/heads/login");
    assert_eq!(
        testing::run(&run.worktree, &["show", "origin/login:new.txt"]),
        "new"
    );
    // Nothing is left to publish; what remains is the hosting service, which a folder is not.
    let step = delivery.as_ref().and_then(Delivery::next_step);
    assert_eq!(step, None, "{delivery:?}");
}

#[gpui::test]
fn files_edited_after_acceptance_are_not_committed(cx: &mut TestAppContext) {
    let run = Accepted::new("hive-pipeline-publish-edited", cx);
    std::fs::write(run.worktree.join("a.txt"), "edited since\n").unwrap();
    let delivery = run.publish(cx);
    assert!(
        matches!(&delivery, Some(Delivery::Failed(reason)) if reason.contains("after you accepted")),
        "{delivery:?}"
    );
    assert_eq!(run.commits(), "base");
    assert_eq!(run.pushed(), "");
}

#[gpui::test]
fn a_commit_a_hook_rewrote_is_not_pushed(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let run = Accepted::new("hive-pipeline-publish-hook", cx);
    let hook = run.project.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho formatted > a.txt\ngit add a.txt\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let delivery = run.publish(cx);
    assert!(
        matches!(&delivery, Some(Delivery::Failed(reason)) if reason.contains("differ from the accepted")),
        "{delivery:?}"
    );
    assert_eq!(run.commits(), "Add login\nbase");
    assert_eq!(run.pushed(), "");
}

/// The accepted run back at the acceptance gate, with its worktree deleted from disk.
fn without_worktree(name: &str, cx: &mut TestAppContext) -> Accepted {
    let run = Accepted::new(name, cx);
    std::fs::remove_dir_all(&run.worktree).unwrap();
    run.pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, _| {
            let mut saved = serde_json::to_value(&*s.state.pipelines.runs[0]).unwrap();
            saved["phase"] = serde_json::to_value(Phase::Acceptance).unwrap();
            let waiting: Run = serde_json::from_value(saved).unwrap();
            s.state.pipelines.runs[0] = waiting.into();
        });
    });
    run
}

#[gpui::test]
fn a_removed_worktree_is_offered_back_as_soon_as_its_changes_cannot_be_read(
    cx: &mut TestAppContext,
) {
    let run = without_worktree("hive-pipeline-restore-read", cx);
    let review = run.pipelines.update(cx, |p, cx| {
        let review = p.open_review(42, cx);
        p.load_review(42, false, cx);
        review
    });
    cx.run_until_parked();
    run.pipelines.update(cx, |p, cx| {
        assert!(p.lost_worktree(42), "{:?}", p.error(42));
        p.restore_worktrees(42, cx);
    });
    cx.run_until_parked();
    run.pipelines.read_with(cx, |p, _| {
        assert!(!p.lost_worktree(42), "{:?}", p.error(42))
    });
    review.read_with(cx, |review, _| {
        let files = &review.repos().unwrap().as_ref().unwrap()[0].files;
        assert_eq!(files.len(), 2, "the changes are read again");
    });
}

#[gpui::test]
fn a_finished_run_does_not_ask_for_its_removed_worktree(cx: &mut TestAppContext) {
    let run = Accepted::new("hive-pipeline-restore-finished", cx);
    std::fs::remove_dir_all(&run.worktree).unwrap();
    let _review = run.pipelines.update(cx, |p, cx| {
        let review = p.open_review(42, cx);
        p.load_review(42, false, cx);
        review
    });
    cx.run_until_parked();
    run.pipelines
        .read_with(cx, |p, _| assert!(!p.lost_worktree(42)));
}

#[gpui::test]
fn restoring_a_worktree_accepts_nothing_on_the_users_behalf(cx: &mut TestAppContext) {
    let run = without_worktree("hive-pipeline-restore", cx);
    run.pipelines.update(cx, |p, cx| p.accept(42, cx).unwrap());
    cx.run_until_parked();
    run.pipelines.update(cx, |p, cx| {
        assert!(p.lost_worktree(42), "{:?}", p.error(42));
        assert!(p.error(42).unwrap().contains("branch login is missing"));
        p.restore_worktrees(42, cx);
        assert!(p.is_restoring(42));
    });
    cx.run_until_parked();
    let read = |name: &str| std::fs::read_to_string(run.worktree.join(name)).unwrap();
    assert_eq!(
        (read("a.txt"), read("new.txt")),
        ("two\n".into(), "new\n".into())
    );
    run.pipelines.read_with(cx, |p, cx| {
        assert!(!p.lost_worktree(42) && !p.is_restoring(42));
        // The files are back; accepting them stays the user's decision.
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);
        assert!(!p.accepting(42));
    });
}

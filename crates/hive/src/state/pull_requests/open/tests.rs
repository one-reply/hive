use super::{Opened, PullRequestEvent, PullRequests, creation_failure, key};
use crate::state::{git::Git, projects::Projects, store::Store};
use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use hive_core::git::{changes::Action, pull_request::Draft};
use hive_core::{host::Host, projects::Target, state::StateError};
use std::sync::{Arc, Mutex};

/// Source control and the request state over a project list that never touches the disk.
pub(in crate::state::pull_requests) fn states(
    cx: &mut TestAppContext,
) -> (Entity<Git>, Entity<PullRequests>) {
    let store = cx.new(|cx| {
        Store::new(
            Err(StateError::Io {
                operation: "test",
                path: "/unused".into(),
                source: std::io::Error::other("persistence disabled for test"),
            }),
            hive_core::state::Access::Held,
            cx,
        )
    });
    let projects = cx.new(|cx| Projects::new(&store, cx));
    let git = cx.new(|cx| Git::new(projects.clone(), cx));
    let requests = cx.new(|cx| PullRequests::new(projects, git.clone(), cx));
    (git, requests)
}

pub(in crate::state::pull_requests) fn worktree(path: &str) -> Target {
    Target {
        host: Host::Local,
        project: path.into(),
        path: path.into(),
    }
}

fn draft(title: &str) -> Draft {
    Draft {
        title: title.into(),
        ..Draft::default()
    }
}

/// The titles of the requests a fake hosting service was asked to open.
type Asked = Arc<Mutex<Vec<String>>>;

/// A hosting service that records what it was asked to open and answers `answer`.
fn hosting(
    answer: Result<&'static str, &'static str>,
) -> (
    Asked,
    impl Fn(&Target, &str, &Draft) -> Result<Opened, String> + Send + 'static,
) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let record = asked.clone();
    let request = move |_: &Target, _: &str, draft: &Draft| {
        record.lock().unwrap().push(draft.title.clone());
        answer
            .map(|url| Opened {
                branch: "feature".into(),
                url: url.into(),
            })
            .map_err(String::from)
    };
    (asked, request)
}

/// The events `requests` emits from now on.
pub(in crate::state::pull_requests) fn events(
    requests: &Entity<PullRequests>,
    cx: &mut TestAppContext,
) -> Arc<Mutex<Vec<PullRequestEvent>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    cx.update(|cx| {
        cx.subscribe(requests, move |_, event: &PullRequestEvent, _| {
            record.lock().unwrap().push(event.clone());
        })
        .detach();
    });
    seen
}

#[gpui::test]
fn completed_requests_release_their_tasks_across_worktrees(cx: &mut TestAppContext) {
    let (git, requests) = states(cx);
    requests.update(cx, |requests, cx| {
        for i in 0..128 {
            let (_, hosting) = hosting(Ok("https://example.invalid/pull/1"));
            requests.open_with(
                git.clone(),
                (worktree(&format!("/unused/{i}")), "feature".into()),
                draft("Title"),
                None,
                hosting,
                cx,
            );
        }
        assert_eq!(requests.requests.len(), 128);
    });
    cx.run_until_parked();
    requests.read_with(cx, |requests, _| assert_eq!(requests.requests.len(), 0));
}

#[gpui::test]
fn an_opened_request_is_announced_and_its_draft_is_spent(cx: &mut TestAppContext) {
    let (git, requests) = states(cx);
    let target = worktree("/unused/worktree");
    let (asked, hosting) = hosting(Ok("https://example.invalid/pull/1"));
    let seen = events(&requests, cx);

    requests.update(cx, |requests, cx| {
        requests.open_with(
            git.clone(),
            (target.clone(), "feature".into()),
            draft("Add menu"),
            None,
            hosting,
            cx,
        );
        assert!(requests.is_opening(&target));
        // A second click while the first request is on its way opens nothing more.
        let (_, again) = super::tests::hosting(Ok("https://example.invalid/pull/2"));
        requests.open_with(
            git.clone(),
            (target.clone(), "feature".into()),
            draft("Again"),
            None,
            again,
            cx,
        );
    });
    cx.run_until_parked();

    assert_eq!(*asked.lock().unwrap(), ["Add menu"]);
    assert_eq!(
        *seen.lock().unwrap(),
        [PullRequestEvent::Opened {
            branch: "feature".into(),
            url: "https://example.invalid/pull/1".into(),
        }]
    );
    requests.read_with(cx, |requests, _| {
        assert!(!requests.is_opening(&target));
        assert!(
            !requests
                .drafts
                .contains_key(&(key(&target), "feature".into()))
        );
        // The card is read again at once instead of at the next minute.
        assert!(requests.retry.contains(&key(&target)));
    });
}

#[gpui::test]
async fn a_failed_request_keeps_the_draft_and_lands_in_its_worktrees_error(
    cx: &mut TestAppContext,
) {
    let (git, requests) = states(cx);
    let target = worktree("/unused/worktree");
    let (_, hosting) = hosting(Err("gh: HTTP 422 a request already exists"));
    let seen = events(&requests, cx);
    // The empty project list settles first; its notification would clear the target.
    cx.run_until_parked();
    git.update(cx, |git, _| git.target = Some(target.clone()));

    requests.update(cx, |requests, cx| {
        requests.open_with(
            git.clone(),
            (target.clone(), "feature".into()),
            draft("Add menu"),
            None,
            hosting,
            cx,
        );
    });
    cx.run_until_parked();

    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(
        git.read_with(cx, |git, _| git.error.clone()).as_deref(),
        Some("gh: HTTP 422 a request already exists")
    );
    let kept = requests.read_with(cx, |requests, cx| {
        assert!(!requests.is_opening(&target));
        requests.prefill(&target, "feature", "develop".into(), cx)
    });
    // The next dialog starts from what the user wrote, not from the commit subject.
    assert_eq!(kept.await, draft("Add menu"));
}

#[gpui::test]
fn a_push_that_cannot_start_opens_nothing(cx: &mut TestAppContext) {
    let (git, requests) = states(cx);
    let target = worktree("/unused/worktree");
    let (asked, hosting) = hosting(Ok("https://example.invalid/pull/1"));
    let push = Action::Push {
        remote: "origin".into(),
        publish: false,
        branch: "feature".into(),
    };
    // Staging nothing runs no process, and the worktree is busy until the task is polled.
    git.update(cx, |git, cx| {
        git.perform_at(target.clone(), Action::Stage(vec![]), cx);
        assert!(git.is_busy_at(&target));
    });

    requests.update(cx, |requests, cx| {
        requests.open_with(
            git.clone(),
            (target.clone(), "feature".into()),
            draft("Add menu"),
            Some(push),
            hosting,
            cx,
        );
        assert!(!requests.is_opening(&target));
        // Neither does a request without a push, while another mutation is running.
        let (_, direct) = super::tests::hosting(Ok("https://example.invalid/pull/2"));
        requests.open_with(
            git.clone(),
            (target.clone(), "feature".into()),
            draft("Add menu"),
            None,
            direct,
            cx,
        );
        assert!(!requests.is_opening(&target));
    });
    assert!(asked.lock().unwrap().is_empty());
}

#[gpui::test]
fn a_request_waits_for_its_push_and_is_dropped_when_the_push_fails(cx: &mut TestAppContext) {
    let (git, requests) = states(cx);
    // Git cannot start in a folder that does not exist, so the push fails without a remote.
    let missing = std::env::temp_dir().join(format!("hive-request-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&missing);
    let target = Target {
        host: Host::Local,
        project: missing.clone(),
        path: missing,
    };
    let (asked, hosting) = hosting(Ok("https://example.invalid/pull/1"));
    let seen = events(&requests, cx);
    let push = Action::Push {
        remote: "origin".into(),
        publish: false,
        branch: "feature".into(),
    };

    requests.update(cx, |requests, cx| {
        requests.open_with(
            git.clone(),
            (target.clone(), "feature".into()),
            draft("Add menu"),
            Some(push),
            hosting,
            cx,
        );
        assert!(requests.is_opening(&target));
    });
    // The hosting service is not asked while the push is still running.
    assert!(asked.lock().unwrap().is_empty());
    cx.run_until_parked();

    assert!(asked.lock().unwrap().is_empty());
    assert!(seen.lock().unwrap().is_empty());
    requests.read_with(cx, |requests, _| {
        assert!(!requests.is_opening(&target));
        // What the user wrote survives the failed push.
        assert!(
            requests
                .drafts
                .contains_key(&(key(&target), "feature".into()))
        );
    });
}

#[test]
fn only_a_cli_that_ran_may_have_opened_the_request_anyway() {
    use hive_core::command;
    use hive_core::git::pull_request::Error;

    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    for never_started in [
        command::Error::Spawn(missing),
        command::Error::CancelledBeforeStart,
    ] {
        let message = creation_failure(&Error::Command(never_started));
        assert!(!message.contains("may have been created"), "{message}");
        assert!(message.contains("no request was created"), "{message}");
    }
    for cut_short in [
        command::Error::TimedOut,
        command::Error::Io(std::io::Error::from(std::io::ErrorKind::BrokenPipe)),
        command::Error::TooLarge(1),
    ] {
        let message = creation_failure(&Error::Command(cut_short));
        assert!(
            message.contains("may have been created anyway"),
            "{message}"
        );
    }
    // The service answered: what it said is the whole message.
    let refused = Error::Response("gh: a pull request already exists".into());
    assert_eq!(
        creation_failure(&refused),
        "gh: a pull request already exists"
    );
}

#[gpui::test]
async fn a_failed_pr_draft_belongs_to_its_source_branch(cx: &mut TestAppContext) {
    let (git, requests) = states(cx);
    let target = worktree("/unused/worktree");
    for (branch, title) in [("branch-a", "Draft A"), ("branch-b", "Draft B")] {
        let (_, hosting) = hosting(Err("cancelled"));
        requests.update(cx, |r, cx| {
            assert!(!r.drafts.contains_key(&(key(&target), branch.into())));
            r.open_with(
                git.clone(),
                (target.clone(), branch.into()),
                draft(title),
                None,
                hosting,
                cx,
            )
        });
        cx.run_until_parked();
    }
    for (branch, title) in [("branch-b", "Draft B"), ("branch-a", "Draft A")] {
        let form = requests
            .read_with(cx, |r, cx| r.prefill(&target, branch, "develop".into(), cx))
            .await;
        assert_eq!(form, draft(title));
    }
    requests.update(cx, |r, _| {
        r.forget(&worktree("/unused/other"));
        assert_eq!(r.drafts.len(), 2);
        r.forget(&target);
        assert!(r.drafts.is_empty());
    });
}

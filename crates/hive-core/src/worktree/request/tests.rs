use super::super::tests::Fixture;
use super::*;
use crate::git::testing;
use std::path::PathBuf;

const NUMBER: u64 = 7;

/// A project whose `origin` is a second repository standing in for the hosting service.
struct Hosted {
    local: Fixture,
    service: PathBuf,
}

impl Hosted {
    fn new(name: &str) -> Self {
        let local = Fixture::new(name);
        let service = local.root.join("service");
        testing::init(&service);
        testing::run(&service, &["commit", "-q", "--allow-empty", "-m", "base"]);
        let url = service.to_str().unwrap().to_owned();
        testing::run(&local.repo, &["remote", "add", "origin", &url]);
        Self { local, service }
    }

    /// Adds a commit to `topic` on the service and points the request's ref at it.
    fn push_request(&self) -> String {
        let has_topic = !testing::run(&self.service, &["branch", "--list", "topic"]).is_empty();
        let switch: &[&str] = if has_topic {
            &["switch", "-q", "topic"]
        } else {
            &["switch", "-q", "-c", "topic"]
        };
        testing::run(&self.service, switch);
        testing::run(
            &self.service,
            &["commit", "-q", "--allow-empty", "-m", "work"],
        );
        let commit = testing::run(&self.service, &["rev-parse", "HEAD"]);
        testing::run(&self.service, &["update-ref", "refs/pull/7/head", &commit]);
        testing::run(&self.service, &["switch", "-q", "main"]);
        commit
    }

    fn create(&self, commit: &str, fork: bool) -> Result<Worktree, WorktreeError> {
        create_from(
            &self.local.project(),
            None,
            "origin",
            &head(commit, fork),
            &Cancellation::default(),
        )
    }

    fn git(&self, args: &[&str]) -> String {
        testing::run(&self.local.repo, args)
    }
}

fn head(commit: &str, fork: bool) -> task::RequestHead {
    let link = task::Link::parse("https://github.com/owner/repo/pull/7").unwrap();
    let reply = serde_json::json!({
        "number": NUMBER, "title": "T", "headRefName": "topic", "headRefOid": commit,
        "isCrossRepository": fork,
    });
    task::parse(&link, reply.to_string().as_bytes())
        .unwrap()
        .head()
        .unwrap()
        .clone()
}

#[test]
fn a_requests_branch_is_checked_out_and_follows_the_remote() {
    let hosted = Hosted::new("request-own");
    let commit = hosted.push_request();
    let worktree = hosted.create(&commit, false).unwrap();
    assert_eq!(worktree.branch(), Some("topic"));
    assert_eq!(worktree.name(), "topic");
    assert_eq!(testing::run(&worktree.path, &["rev-parse", "HEAD"]), commit);
    assert_eq!(
        testing::run(
            &worktree.path,
            &["rev-parse", "--abbrev-ref", "@{upstream}"]
        ),
        "origin/topic"
    );
}

#[test]
fn a_forks_request_is_fetched_by_its_own_ref_onto_a_numbered_branch() {
    let hosted = Hosted::new("request-fork");
    let commit = hosted.push_request();
    // The fork's branch is not in this repository; only the request's ref is.
    testing::run(&hosted.service, &["branch", "-q", "-D", "topic"]);
    let worktree = hosted.create(&commit, true).unwrap();
    assert_eq!(worktree.branch(), Some("pr-7-topic"));
    assert_eq!(testing::run(&worktree.path, &["rev-parse", "HEAD"]), commit);
    assert_eq!(
        hosted.git(&["config", "--default", "", "branch.pr-7-topic.remote"]),
        ""
    );
}

#[test]
fn a_merged_request_whose_branch_was_deleted_still_checks_out() {
    let hosted = Hosted::new("request-deleted");
    let commit = hosted.push_request();
    testing::run(&hosted.service, &["branch", "-q", "-D", "topic"]);
    let worktree = hosted.create(&commit, false).unwrap();
    assert_eq!(worktree.branch(), Some("topic"));
    assert_eq!(testing::run(&worktree.path, &["rev-parse", "HEAD"]), commit);
}

#[test]
fn an_existing_branch_is_moved_forward_or_kept_but_never_rewritten() {
    let hosted = Hosted::new("request-existing");
    let old = hosted.push_request();
    hosted.git(&["fetch", "-q", "origin"]);
    hosted.git(&["branch", "-q", "--no-track", "topic", &old]);
    let new = hosted.push_request();

    let remove = |worktree: Worktree| {
        hosted.git(&["worktree", "remove", worktree.path.to_str().unwrap()]);
    };
    // Behind the request: moved forward.
    remove(hosted.create(&new, false).unwrap());
    assert_eq!(hosted.git(&["rev-parse", "topic"]), new);
    // Ahead of it: the local commits stay.
    remove(hosted.create(&old, false).unwrap());
    assert_eq!(hosted.git(&["rev-parse", "topic"]), new);
    // Diverged: refused, and the branch is untouched.
    let other = hosted.local.commit("elsewhere");
    hosted.git(&["branch", "-q", "-f", "topic", &other]);
    let error = hosted.create(&new, false).unwrap_err().to_string();
    assert!(error.contains("both moved on"), "{error}");
    assert_eq!(hosted.git(&["rev-parse", "topic"]), other);
}

#[test]
fn a_branch_checked_out_elsewhere_is_refused_before_anything_changes() {
    let hosted = Hosted::new("request-occupied");
    let commit = hosted.push_request();
    hosted.git(&["switch", "-q", "-c", "topic"]);
    let error = hosted.create(&commit, false).unwrap_err().to_string();
    assert!(error.contains("already checked out in"), "{error}");
    assert!(
        error.contains(hosted.local.repo.to_str().unwrap()),
        "{error}"
    );
    assert_eq!(hosted.git(&["for-each-ref", "refs/remotes"]), "");
}

#[test]
fn a_request_that_moved_or_a_remote_that_is_gone_is_an_error_without_a_worktree() {
    let hosted = Hosted::new("request-gone");
    hosted.push_request();
    let error = hosted
        .create(&"a".repeat(40), false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Load it again"), "{error}");
    std::fs::remove_dir_all(&hosted.service).unwrap();
    assert!(hosted.create(&"a".repeat(40), true).is_err());
    assert_eq!(hosted.local.project().worktrees.len(), 1);
}

#[test]
fn a_project_without_the_requests_repository_is_told_so() {
    let hosted = Hosted::new("request-foreign");
    let error = create_for_request(
        &hosted.local.project(),
        None,
        &head(&"a".repeat(40), false),
        &Cancellation::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("github.com/owner/repo"), "{error}");
}

#[test]
fn the_folder_is_numbered_past_one_that_is_taken() {
    let local = Fixture::new("request-folder");
    let project = local.project();
    assert_eq!(free_folder(&project, "fix/login"), "fix-login");
    std::fs::create_dir_all(project.worktrees_dir().join("fix-login")).unwrap();
    assert_eq!(free_folder(&project, "fix/login"), "fix-login-2");
}

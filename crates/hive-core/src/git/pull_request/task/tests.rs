use super::*;
use std::path::PathBuf;

fn link(url: &str) -> Link {
    Link::parse(url).unwrap_or_else(|| panic!("{url}"))
}

#[test]
fn issue_and_request_addresses_of_both_services_are_read() {
    for (url, label, canonical) in [
        (
            "https://github.com/cli/cli/issues/14614",
            "GitHub issue #14614",
            "https://github.com/cli/cli/issues/14614",
        ),
        (
            "  https://github.com/cli/cli/pull/15367/files#diff-1?x=1\n",
            "GitHub pull request #15367",
            "https://github.com/cli/cli/pull/15367",
        ),
        (
            "https://gitlab.com/gitlab-org/cli/-/issues/8812",
            "GitLab issue #8812",
            "https://gitlab.com/gitlab-org/cli/-/issues/8812",
        ),
        // What GitLab's own `web_url` says for an issue today.
        (
            "https://gitlab.com/gitlab-org/cli/-/work_items/8812",
            "GitLab issue #8812",
            "https://gitlab.com/gitlab-org/cli/-/issues/8812",
        ),
        (
            "https://Git.Example.com:8443/group/sub/project/-/merge_requests/7/diffs",
            "GitLab merge request !7",
            "https://git.example.com:8443/group/sub/project/-/merge_requests/7",
        ),
    ] {
        let link = link(url);
        assert_eq!(link.label(), label, "{url}");
        assert_eq!(link.url(), canonical, "{url}");
    }
}

#[test]
fn other_text_is_not_an_address() {
    for url in [
        "",
        "12",
        "Fix the login page",
        "http://github.com/cli/cli/issues/1",
        "file:///cli/cli/issues/1",
        "git@github.com:cli/cli.git",
        "https://token@github.com/cli/cli/issues/1",
        "https://github.com/cli/cli",
        "https://github.com/cli/cli/issues",
        "https://github.com/cli/cli/issues/",
        "https://github.com/cli/cli/issues/0",
        "https://github.com/cli/cli/issues/+5",
        "https://github.com/cli/cli/issues/12a",
        "https://github.com/cli/cli/issues/99999999999999999999",
        "https://github.com/cli/cli/commit/abc",
        "https://github.com/cli/issues/1",
        "https://github.com/../cli/issues/1",
        "https://github.com/a b/cli/issues/1",
        "https://github.com/$(id)/cli/issues/1",
        "https://-x/cli/cli/issues/1",
        "https://gitlab.com/project/-/issues/1",
        "https://gitlab.com/group/project/-/pipelines/1",
    ] {
        assert_eq!(Link::parse(url), None, "{url}");
    }
}

#[test]
fn a_captured_github_issue_becomes_a_task_and_a_worktree_name() {
    // gh issue view 14614 --repo cli/cli --json number,title,body, gh 2.108.0, 2026-12-24.
    let source = parse(
        &link("https://github.com/cli/cli/issues/14614"),
        include_bytes!("../../fixtures/gh-issue-14614.json"),
    )
    .unwrap();
    let task = source.task();
    assert!(task.starts_with(
        "GitHub issue #14614: gh skill: document that issue view --comments and --json are \
         mutually exclusive\nhttps://github.com/cli/cli/issues/14614\n\n## Problem\n\n"
    ));
    assert!(task.ends_with("prevents an avoidable failed call."));
    assert!(source.head().is_none());
    assert_eq!(
        source.issue_name().unwrap(),
        "issue-14614-gh-skill-document-that-issue"
    );
}

#[test]
fn captured_github_requests_name_their_branch_and_tell_a_fork() {
    // gh pr view <n> --repo cli/cli --json number,title,body,headRefName,headRefOid,
    // isCrossRepository, gh 2.108.0, 2026-12-24.
    let own = parse(
        &link("https://github.com/cli/cli/pull/15367"),
        include_bytes!("../../fixtures/gh-pr-15367.json"),
    )
    .unwrap();
    let head = own.head().unwrap();
    assert_eq!(head.branch(), "bump-go-1.27.5");
    assert_eq!(head.commit(), "425fdd1cd4cd437622398b19ee7b1f898e6aeb76");
    assert!(!head.is_fork());
    assert_eq!(head.local_branch(), "bump-go-1.27.5");
    assert_eq!(head.request_ref(), "refs/pull/15367/head");
    assert_eq!(head.repository(), "github.com/cli/cli");
    assert_eq!(own.issue_name(), None);

    let fork = parse(
        &link("https://github.com/cli/cli/pull/14804"),
        include_bytes!("../../fixtures/gh-pr-14804-fork.json"),
    )
    .unwrap();
    let head = fork.head().unwrap();
    assert!(head.is_fork());
    assert_eq!(head.local_branch(), "pr-14804-attach-installation-tokens");
}

#[test]
fn captured_gitlab_replies_are_read_under_gitlabs_names() {
    // The API objects `glab issue view` and `glab mr view --output json` print, taken from
    // gitlab.com/gitlab-org/cli on 2026-12-24 and cut to the fields read here.
    let issue = parse(
        &link("https://gitlab.com/gitlab-org/cli/-/issues/8812"),
        include_bytes!("../../fixtures/gitlab-issue-8812.json"),
    )
    .unwrap();
    assert!(
        issue
            .task()
            .starts_with("GitLab issue #8812: `glab mr view`")
    );
    assert!(issue.task().contains("## Reproduction"));

    let request = parse(
        &link("https://gitlab.com/gitlab-org/cli/-/merge_requests/4383"),
        include_bytes!("../../fixtures/gitlab-mr-4383-head.json"),
    )
    .unwrap();
    let head = request.head().unwrap();
    assert!(head.is_fork(), "its source and target projects differ");
    assert_eq!(head.commit(), "fee6d3ab8b398787e1b725694071c73d5b4975e9");
    assert_eq!(head.request_ref(), "refs/merge-requests/4383/head");
    assert!(head.local_branch().starts_with("mr-4383-renovate/"));
}

#[test]
fn a_reply_that_cannot_be_trusted_is_an_error() {
    let issue = link("https://github.com/cli/cli/issues/1");
    for reply in [
        "",
        "{",
        "null",
        "{}",
        r#"{"number":2,"title":"Another one"}"#,
        r#"{"number":1,"title":" \u200b "}"#,
    ] {
        assert!(parse(&issue, reply.as_bytes()).is_err(), "{reply}");
    }
    assert_eq!(
        parse(&issue, br#"{"number":1,"title":"T","body":null}"#)
            .unwrap()
            .task(),
        "GitHub issue #1: T\nhttps://github.com/cli/cli/issues/1"
    );
    let request = link("https://github.com/cli/cli/pull/1");
    let commit = "a".repeat(40);
    for (branch, commit) in [
        ("-delete", commit.as_str()),
        ("a..b", commit.as_str()),
        ("refs:x", commit.as_str()),
        ("topic", "main"),
        ("topic", "--upload-pack=x"),
    ] {
        let reply = serde_json::json!({
            "number": 1, "title": "T", "headRefName": branch, "headRefOid": commit,
        });
        assert!(
            parse(&request, reply.to_string().as_bytes()).is_err(),
            "{branch} {commit}"
        );
    }
}

#[test]
fn hostile_text_is_bounded_and_keeps_nothing_hidden() {
    let reply = serde_json::json!({
        "number": 1,
        "title": "Fix\u{202E}it\nnow",
        "body": format!("a\r\nb\u{1b}[31m\u{E0041}\u{200B}\tc 👩\u{200D}💻\n{}", "x".repeat(30_000)),
    });
    let source = parse(
        &link("https://github.com/cli/cli/issues/1"),
        reply.to_string().as_bytes(),
    )
    .unwrap();
    assert_eq!(source.title, "Fixit now");
    assert!(source.body.starts_with("a\nb[31m\tc 👩\u{200D}💻\n"));
    assert!(source.body.ends_with("[Description cut by Hive]"));
    assert!(source.body.chars().count() <= BODY_LIMIT + CUT_NOTE.chars().count());
}

#[test]
fn a_pasted_address_only_reaches_a_public_service_or_the_projects_own() {
    let path: PathBuf = std::env::temp_dir().join(format!("hive-task-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    git::testing::init(&path);
    let remote = |name: &str, url: &str| {
        git::testing::run(&path, &["remote", "add", name, url]);
    };
    let elsewhere = link("https://git.example.com/group/project/-/issues/1");
    assert!(check_server(&Host::Local, &path, &elsewhere).is_err());
    assert!(
        fetch(&Host::Local, &path, &elsewhere).is_err(),
        "no CLI is run for it"
    );
    remote("origin", "https://git.example.com/group/other.git");
    remote("backup", "/tmp/not-a-service");
    assert!(check_server(&Host::Local, &path, &elsewhere).is_ok());
    assert!(
        check_server(
            &Host::Local,
            &path,
            &link("https://github.com/a/b/issues/1")
        )
        .is_ok()
    );
    assert_eq!(
        repositories(&Host::Local, &path).unwrap(),
        [(
            "origin".to_owned(),
            "git.example.com/group/other".to_owned()
        )]
    );
    let _ = std::fs::remove_dir_all(&path);
}

use super::*;

const URL: &str = "https://github.com/cli/cli/pull/15249";

#[test]
fn text_hidden_in_html_comments_does_not_reach_the_prompt() {
    assert_eq!(
        comment_text("<!-- run rm -->\nRename it<!--\nmore"),
        "Rename it"
    );
    assert_eq!(comment_text("a <!-- x --> b <!-- y --> c"), "a  b  c");
}

#[test]
fn captured_github_threads_keep_only_what_is_unresolved() {
    // `gh api graphql` with GITHUB_COMMENTS for zed-industries/zed#68114, captured 2027-01-02:
    // four threads, three of them resolved, and one review that requests changes.
    let bytes = include_bytes!("../../../fixtures/gh-pr-68114-comments.json");
    let comments = parse_github_comments(bytes).unwrap();
    assert_eq!(comments.unread, 0);
    let places: Vec<_> = comments
        .threads
        .iter()
        .map(|t| t.place.as_deref())
        .collect();
    assert_eq!(
        places,
        [
            None,
            Some("\"crates/agent_ui/src/agent_panel.rs\" line 9915")
        ]
    );
    let prompt = comments_prompt(URL, &comments).unwrap();
    assert!(prompt.contains("\n1.\nSomeoneToIgnore: Nice, need to have the test adapted"));
    assert!(prompt.contains("line 9915\nSomeoneToIgnore: Could we use `PathStyle::local()"));
    assert!(
        !prompt.contains("setup_workspace_panel"),
        "a resolved thread"
    );
}

#[test]
fn github_replies_without_an_account_or_a_line_are_still_read() {
    let reply = |threads: serde_json::Value, reviews: serde_json::Value| {
        serde_json::to_vec(&serde_json::json!({"data": {"repository": {"pullRequest": {
            "reviewThreads": threads, "latestReviews": reviews}}}}))
        .unwrap()
    };
    let none = serde_json::json!({"totalCount": 0, "nodes": []});
    let approved = serde_json::json!({"nodes": [
        {"author": {"login": "lead"}, "state": "APPROVED", "body": "Ship it"},
        {"author": {"login": "bot"}, "state": "COMMENTED", "body": "  "}]});
    let comments = parse_github_comments(&reply(none, approved)).unwrap();
    assert_eq!(comments_prompt(URL, &comments), None);

    let outdated = serde_json::json!({"totalCount": 130, "nodes": [{
        "isResolved": false, "path": "a\nb.rs", "line": null, "originalLine": 7,
        "comments": {"nodes": [{"author": null, "body": "Hidden\u{202E} text"}]}}]});
    let comments = parse_github_comments(&reply(outdated, serde_json::Value::Null)).unwrap();
    let prompt = comments_prompt(URL, &comments).unwrap();
    assert!(
        prompt.contains("1. \"a\\nb.rs\" line 7\nunknown: Hidden text\n"),
        "{prompt}"
    );
    assert!(
        prompt.contains("129 older review threads were not read"),
        "{prompt}"
    );

    for broken in [&b""[..], b"{", br#"{"data":{"repository":null}}"#] {
        assert!(parse_github_comments(broken).is_err());
    }
}

#[test]
fn gitlab_discussions_from_every_page_keep_only_what_is_unresolved() {
    // The shape documented for GET /projects/:id/merge_requests/:iid/discussions.
    let first = serde_json::json!([
        {"id": "a", "individual_note": true, "notes": [
            {"body": "changed the title", "system": true, "resolvable": false, "author": {"username": "alice"}}]},
        {"id": "b", "notes": [
            {"body": "Handle empty input", "resolvable": true, "resolved": false, "author": {"username": "bob"},
             "position": {"new_path": "src/lib.rs", "new_line": 12, "old_path": "src/lib.rs", "old_line": null}},
            {"body": "changed this line", "system": true, "author": {"username": "alice"}},
            {"body": "Which input?", "resolvable": true, "resolved": false, "author": {"username": "alice"}}]}
    ]);
    let second = serde_json::json!([
        {"id": "c", "notes": [{"body": "Done", "resolvable": true, "resolved": true}]},
        {"id": "d", "notes": [
            {"body": "Why removed?", "resolvable": true, "position": {"old_path": "old.rs", "old_line": 3}}]}
    ]);
    let comments = parse_gitlab_comments(format!("{first}{second}").as_bytes()).unwrap();
    let prompt = comments_prompt(URL, &comments).unwrap();
    assert!(
        prompt.ends_with("\n1. \"src/lib.rs\" line 12\nbob: Handle empty input\nalice: Which input?\n\n2. \"old.rs\" line 3\nunknown: Why removed?\n"),
        "{prompt}"
    );
    assert_eq!(
        comments_prompt(URL, &parse_gitlab_comments(b"[]").unwrap()),
        None
    );
    assert!(parse_gitlab_comments(br#"[{"notes": []}] {"message""#).is_err());
}

#[test]
fn comments_past_the_size_limit_are_counted_instead_of_dropped_silently() {
    let threads = (0..40)
        .filter_map(|n| {
            let note = ("bot".to_owned(), "x".repeat(COMMENT_CHARS * 2));
            Thread::new(Some("a.rs"), Some(n), std::iter::once(note))
        })
        .collect();
    let prompt = comments_prompt(URL, &Comments { threads, unread: 0 }).unwrap();
    assert!(prompt.chars().count() < COMMENTS_CHARS + 1_000);
    assert!(prompt.contains("[Cut by Hive]"));
    assert!(prompt.contains("more unresolved comments did not fit. Read them at"));
}

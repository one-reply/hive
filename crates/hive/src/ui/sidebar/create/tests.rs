use super::launch_options::{CLI_DEFAULT, launch_for};
use super::link_field::merged_task;
use super::{CreateWorktree, Host, LINK_FIRST, Origin, Projects, Store, show_form};
use crate::ui::destructive::testing::{is_open, press, settle, window};
use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use hive_core::agent::{AgentKind, launch::Launch};
use hive_core::git::pull_request::task::{self, Link};
use hive_core::pipeline::PermissionMode;

fn open_form(cx: &mut TestAppContext) -> (Entity<CreateWorktree>, &mut VisualTestContext) {
    let cx = window(cx);
    let form = cx.update(|window, cx| {
        let store = cx.new(Store::with_held_recovery);
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let form =
            cx.new(|cx| CreateWorktree::new(projects, "/removed".into(), Host::Local, window, cx));
        show_form("New worktree".into(), form.clone(), window, cx);
        form
    });
    settle(cx);
    (form, cx)
}

fn source(url: &str, reply: &str) -> task::Source {
    task::parse(&Link::parse(url).unwrap(), reply.as_bytes()).unwrap()
}

#[gpui::test]
fn enter_from_the_task_field_runs_creation_and_keeps_a_failed_form_open(cx: &mut TestAppContext) {
    let (form, cx) = open_form(cx);
    cx.update(|window, cx| {
        assert!(form.read(cx).name.focus_handle(cx).is_focused(window));
        // Clear the earlier base-branch lookup error to distinguish a new submission.
        form.update(cx, |form, _| form.error = None);
    });
    cx.simulate_input("feature");
    press("enter", cx);
    assert!(is_open(cx));
    cx.update(|window, cx| {
        let form = form.read(cx);
        assert_eq!(
            form.error.as_deref(),
            Some("Project is no longer available")
        );
        assert_eq!(form.name.read(cx).value().as_str(), "feature");
        window.focus(&form.cancel.clone(), cx);
    });
    settle(cx);
    press("enter", cx);
    assert!(!is_open(cx));
}

#[gpui::test]
fn a_link_that_was_not_loaded_stops_creation(cx: &mut TestAppContext) {
    let (form, cx) = open_form(cx);
    cx.update(|window, cx| {
        let link = form.read(cx).link.clone();
        link.update(cx, |link, cx| {
            link.set_value("https://github.com/o/r/issues/1", window, cx)
        });
        form.update(cx, |form, cx| form.submit(window, cx));
        assert_eq!(form.read(cx).error.as_deref(), Some(LINK_FIRST));
        assert!(!form.read(cx).busy);
    });
}

#[gpui::test]
fn a_loaded_issue_fills_the_task_and_a_name_the_user_did_not_type(cx: &mut TestAppContext) {
    let (form, cx) = open_form(cx);
    let issue = source(
        "https://github.com/o/r/issues/7",
        r#"{"number":7,"title":"Fix login","body":"Steps"}"#,
    );
    cx.update(|window, cx| {
        form.update(cx, |form, cx| form.fill_from(issue.clone(), window, cx));
        let form = form.read(cx);
        assert_eq!(form.name.read(cx).value().as_str(), "issue-7-fix-login");
        assert_eq!(form.task.read(cx).value().as_str(), issue.task());
        assert!(matches!(form.origin(cx), Origin::Base(base) if base.is_empty()));
    });
}

#[gpui::test]
fn a_loaded_request_keeps_typed_text_and_starts_on_its_branch(cx: &mut TestAppContext) {
    let (form, cx) = open_form(cx);
    let request = source(
        "https://github.com/o/r/pull/8",
        &format!(
            r#"{{"number":8,"title":"Topic","headRefName":"topic","headRefOid":"{}"}}"#,
            "a".repeat(40)
        ),
    );
    cx.update(|window, cx| {
        let (name, task) = (form.read(cx).name.clone(), form.read(cx).task.clone());
        name.update(cx, |name, cx| name.set_value("mine", window, cx));
        task.update(cx, |task, cx| task.set_value("Review it.", window, cx));
        form.update(cx, |form, cx| form.fill_from(request.clone(), window, cx));
        assert_eq!(name.read(cx).value().as_str(), "mine");
        assert_eq!(
            task.read(cx).value().as_str(),
            format!("Review it.\n\n{}", request.task())
        );
        assert!(
            matches!(form.read(cx).origin(cx), Origin::Request(head) if head.branch() == "topic")
        );
    });
}

#[test]
fn a_newer_link_replaces_what_hive_filled_and_nothing_the_user_wrote() {
    assert_eq!(merged_task("", "", "new"), "new");
    assert_eq!(merged_task("  \n", "", "new"), "new");
    assert_eq!(merged_task("old", "old", "new"), "new");
    assert_eq!(
        merged_task("old, edited", "old", "new"),
        "old, edited\n\nnew"
    );
    assert_eq!(merged_task("note\n\nnew", "new", "new"), "note\n\nnew");
}

#[test]
fn only_a_task_or_a_changed_default_configures_the_launch() {
    let default = Some(CLI_DEFAULT.to_owned());
    assert_eq!(PermissionMode::CliDefault.label(), CLI_DEFAULT);
    let none = String::new;
    assert!(matches!(
        launch_for(
            AgentKind::ClaudeCode,
            default.clone(),
            default.clone(),
            none()
        ),
        Launch::New(AgentKind::ClaudeCode)
    ));
    let Launch::Configured { profile, task, .. } = launch_for(
        AgentKind::Codex,
        Some("gpt-6-codex".into()),
        Some(PermissionMode::Plan.label().into()),
        none(),
    ) else {
        panic!("a chosen model and mode configure the launch");
    };
    assert_eq!(profile.agent, AgentKind::Codex);
    assert_eq!(profile.model, "gpt-6-codex");
    assert_eq!(profile.mode, Some(PermissionMode::Plan));
    assert_eq!(task, "");
    // OpenCode's full screen takes neither, whatever a stale list still says.
    assert!(matches!(
        launch_for(AgentKind::OpenCode, Some("a/b".into()), None, none()),
        Launch::New(AgentKind::OpenCode)
    ));
    let Launch::Configured { profile, task, .. } = launch_for(
        AgentKind::OpenCode,
        Some("a/b".into()),
        None,
        "Fix it".into(),
    ) else {
        panic!("a task configures the launch");
    };
    assert_eq!((profile.model.as_str(), task.as_str()), ("", "Fix it"));
}

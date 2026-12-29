use super::{AgentActivity, TouchSource, Transition, activity, changed_files};
use crate::state::agents::AgentSession;
use gpui_kit::EntityId;
use hive_core::agent::{AgentKind, AgentStatus};
use hive_core::files::decorations::Decoration;
use hive_core::git::status::Change;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn badges(entries: &[(&str, Option<Change>)]) -> BTreeMap<PathBuf, Decoration> {
    entries
        .iter()
        .map(|(path, unstaged)| {
            let decoration = Decoration {
                unstaged: *unstaged,
                descendants: unstaged.is_none(),
                ..Default::default()
            };
            (PathBuf::from(path), decoration)
        })
        .collect()
}

fn session(id: u64, kind: AgentKind, status: AgentStatus, reported: bool) -> AgentSession {
    AgentSession {
        session: EntityId::from(id),
        kind,
        status,
        reported,
        unread: false,
        title: None,
        name: None,
    }
}

#[test]
fn changed_files_are_new_or_differently_changed_files_not_folders() {
    let before = badges(&[("a.rs", Some(Change::Modified)), ("src", None)]);
    let after = badges(&[
        ("a.rs", Some(Change::Modified)),
        ("b.rs", Some(Change::Untracked)),
        ("c.rs", Some(Change::Deleted)),
        ("src", None),
        ("src/d.rs", Some(Change::Modified)),
    ]);
    assert_eq!(
        changed_files(&before, &after),
        ["b.rs", "c.rs", "src/d.rs"].map(PathBuf::from)
    );
    let restaged = badges(&[("a.rs", Some(Change::Added))]);
    assert_eq!(changed_files(&before, &restaged), [PathBuf::from("a.rs")]);
}

#[test]
fn only_claude_reporting_through_hooks_names_its_files() {
    use AgentStatus::{Done, Working};
    assert_eq!(activity(&[]), (false, false));
    let hooked = session(1, AgentKind::ClaudeCode, Working, true);
    assert_eq!(activity(std::slice::from_ref(&hooked)), (true, false));
    let unhooked = session(2, AgentKind::ClaudeCode, Working, false);
    assert_eq!(activity(&[hooked.clone(), unhooked]), (true, true));
    let codex_done = session(3, AgentKind::Codex, Done, false);
    assert_eq!(activity(&[hooked, codex_done]), (true, false));
}

#[test]
fn joining_a_running_gemini_turn_follows_only_changes_after_the_first_git_snapshot() {
    let sessions = [session(1, AgentKind::GeminiCli, AgentStatus::Working, true)];
    let old = badges(&[("old.rs", Some(Change::Modified))]);
    let next = badges(&[
        ("old.rs", Some(Change::Modified)),
        ("new.rs", Some(Change::Untracked)),
    ]);
    let mut pending = AgentActivity::for_sessions(&sessions, None);
    // Unrelated agent notifications must not turn an unknown status into a clean one.
    assert_eq!(
        pending.agents(true, true, &BTreeMap::new()),
        Transition::None
    );
    assert!(pending.git_answered(&old).is_empty());
    assert_eq!(pending.git_answered(&next), [PathBuf::from("new.rs")]);
    assert!(!pending.touched.contains_key(Path::new("old.rs")));
    assert_eq!(pending.touched[Path::new("new.rs")], TouchSource::Git);

    let mut known = AgentActivity::for_sessions(&sessions, Some(&old));
    assert_eq!(known.git_answered(&next), [PathBuf::from("new.rs")]);
    let mut clean = AgentActivity::for_sessions(&sessions, Some(&BTreeMap::new()));
    assert_eq!(clean.git_answered(&old), [PathBuf::from("old.rs")]);
}

#[test]
fn a_turn_without_hook_paths_marks_what_git_shows_changed_after_it() {
    let mut activity = AgentActivity::default();
    let start = badges(&[("old.rs", Some(Change::Modified))]);
    assert_eq!(activity.agents(true, true, &start), Transition::Started);
    let midway = badges(&[
        ("old.rs", Some(Change::Modified)),
        ("new.rs", Some(Change::Untracked)),
    ]);
    assert_eq!(activity.git_answered(&midway), [PathBuf::from("new.rs")]);
    // Marked already: not announced again.
    assert!(activity.git_answered(&midway).is_empty());

    assert_eq!(activity.agents(false, false, &midway), Transition::Ended);
    let last = badges(&[
        ("old.rs", Some(Change::Modified)),
        ("new.rs", Some(Change::Untracked)),
        ("late.rs", Some(Change::Modified)),
    ]);
    assert_eq!(activity.git_answered(&last), [PathBuf::from("late.rs")]);
    // The turn is settled; the user's own edits afterwards are not the agent's.
    let user = badges(&[("mine.rs", Some(Change::Modified))]);
    assert!(activity.git_answered(&user).is_empty());
    assert!(activity.touched.contains_key(Path::new("late.rs")));
}

#[test]
fn a_new_turn_clears_the_marks_of_the_last() {
    let mut activity = AgentActivity::default();
    let none = BTreeMap::new();
    assert_eq!(activity.agents(true, false, &none), Transition::Started);
    assert_eq!(activity.reported(PathBuf::from("a.rs")), None);
    assert_eq!(
        activity.reported(PathBuf::from("a.rs")),
        Some(TouchSource::AgentHook)
    );
    assert_eq!(activity.agents(true, false, &none), Transition::None);
    assert_eq!(activity.agents(false, false, &none), Transition::None);
    assert!(activity.touched.contains_key(Path::new("a.rs")));
    assert_eq!(activity.agents(true, false, &none), Transition::Started);
    assert!(activity.touched.is_empty());
    // Hook paths need no Git answer.
    assert!(
        activity
            .git_answered(&badges(&[("b.rs", Some(Change::Added))]))
            .is_empty()
    );
}

#[test]
fn a_hook_confirms_a_git_mark_and_git_never_downgrades_a_hook() {
    let mut activity = AgentActivity::default();
    activity.agents(true, true, &BTreeMap::new());
    let first = PathBuf::from("first.rs");
    let second = PathBuf::from("second.rs");
    assert_eq!(activity.reported(first.clone()), None);
    let git = badges(&[
        ("first.rs", Some(Change::Added)),
        ("second.rs", Some(Change::Added)),
    ]);
    assert_eq!(activity.git_answered(&git), std::slice::from_ref(&second));
    assert_eq!(activity.touched[&first], TouchSource::AgentHook);
    assert_eq!(activity.touched[&second], TouchSource::Git);
    assert_eq!(activity.reported(second.clone()), Some(TouchSource::Git));
    assert_eq!(activity.touched[&second], TouchSource::AgentHook);
    assert!(activity.git_answered(&git).is_empty());
}

use gpui_kit as gpui;

#[gpui::test]
fn focusing_a_file_clears_its_mark_from_either_source(cx: &mut gpui_kit::TestAppContext) {
    use super::Files;
    use gpui_kit::AppContext as _;
    let files = cx.new(|cx| Files::listed_for_test(Default::default(), Default::default(), cx));
    files.update(cx, |files, _| {
        let hook = Path::new("hook.rs");
        let git = Path::new("during.rs");
        files.agent.agents(true, true, &BTreeMap::new());
        files.agent.reported(hook.to_owned());
        files
            .agent
            .git_answered(&badges(&[("during.rs", Some(Change::Added))]));
        files.seen(hook);
        assert_eq!(files.touch_source(hook), None);
        assert_eq!(files.touch_source(git), Some(TouchSource::Git));
        files.seen(git);
        assert_eq!(files.touch_source(git), None);
    });
}

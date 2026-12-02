use super::{AgentActivity, Transition, activity, changed_files};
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
    assert!(activity.touched.contains(Path::new("late.rs")));
}

#[test]
fn a_new_turn_clears_the_marks_of_the_last() {
    let mut activity = AgentActivity::default();
    let none = BTreeMap::new();
    assert_eq!(activity.agents(true, false, &none), Transition::Started);
    assert!(activity.reported(PathBuf::from("a.rs")));
    assert!(!activity.reported(PathBuf::from("a.rs")));
    assert_eq!(activity.agents(true, false, &none), Transition::None);
    assert_eq!(activity.agents(false, false, &none), Transition::None);
    assert!(activity.touched.contains(Path::new("a.rs")));
    assert_eq!(activity.agents(true, false, &none), Transition::Started);
    assert!(activity.touched.is_empty());
    // Hook paths need no Git answer.
    assert!(
        activity
            .git_answered(&badges(&[("b.rs", Some(Change::Added))]))
            .is_empty()
    );
}

use super::GitPanel;
use crate::state::{git::Git, projects::Projects, pull_requests::PullRequests, store::Store};
use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use hive_core::{git::changes::Action, host::Host, projects::Target, state::StateError};

fn worktree(path: &str) -> Target {
    Target {
        host: Host::Local,
        project: "/unused/project".into(),
        path: path.into(),
    }
}

#[test]
fn the_active_file_follows_the_worktree_path_and_revision_being_viewed() {
    use super::{ActiveGitFile, Change, DiffSource, FileChange};
    let target = worktree("/first");
    let other = worktree("/second");
    let mut row = FileChange {
        path: "src/lib.rs".into(),
        old_path: None,
        staged: Some(Change::Modified),
        unstaged: Some(Change::Modified),
        submodule: false,
        conflict: None,
        staged_stats: None,
        unstaged_stats: None,
    };
    let mut file = ActiveGitFile {
        target: target.clone(),
        path: row.path.clone().into(),
        source: None,
    };
    let matches = |file: &ActiveGitFile, row: &FileChange, source: &DiffSource| {
        file.matches(Some(&target), row, source)
    };
    assert!(matches(&file, &row, &DiffSource::WorkingTree));
    assert!(!matches(&file, &row, &DiffSource::Staged));
    row.unstaged = None;
    assert!(matches(&file, &row, &DiffSource::Staged));
    for source in [
        DiffSource::Staged,
        DiffSource::Compare("origin/main".into()),
        DiffSource::Commit("rev-a".into()),
    ] {
        file.source = Some(source.clone());
        assert!(matches(&file, &row, &source));
        assert!(!matches(&file, &row, &DiffSource::WorkingTree));
        assert!(!matches(&file, &row, &DiffSource::Commit("rev-b".into())));
        assert!(!file.matches(Some(&other), &row, &source));
    }
    row.path = "tests/lib.rs".into();
    assert!(!matches(&file, &row, file.source.as_ref().unwrap()));
}

/// A window with source control that shows `shown` and a panel opened on it.
fn open<'a>(
    shown: Option<&Target>,
    cx: &'a mut TestAppContext,
) -> (Entity<Git>, Entity<GitPanel>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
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
    let requests = cx.new(|cx| PullRequests::new(projects.clone(), git.clone(), cx));
    // Opening the window lets the empty project list settle before a worktree is shown.
    let cx = cx.add_empty_window();
    git.update(cx, |git, _| git.target = shown.cloned());
    let panel = cx.update(|window, cx| {
        let git = git.clone();
        cx.new(|cx| GitPanel::over(git, projects, store, requests, window, cx))
    });
    (git, panel, cx)
}

#[gpui::test]
fn all_three_sections_fit_the_narrow_sidebar_with_a_change_count(cx: &mut TestAppContext) {
    use gpui_kit::{Context, IntoElement, Render, Styled as _, Window, px};
    struct NarrowTabs(Entity<GitPanel>);
    impl Render for NarrowTabs {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let width = px(280.);
            self.0.update(cx, |panel, cx| {
                panel
                    .tabs(super::Section::Changes, 125, window, cx)
                    .w(width)
                    .on_children_prepainted(move |bounds, _, _| {
                        assert_eq!(bounds.len(), 3);
                        assert!(
                            bounds.iter().all(|tab| tab.top() == bounds[0].top()),
                            "{bounds:?}"
                        );
                        assert!(bounds[2].right() <= width, "{bounds:?}");
                    })
            })
        }
    }
    let (_, panel, cx) = open(None, cx);
    cx.update(|window, cx| {
        window.replace_root(cx, |_, _| NarrowTabs(panel));
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn a_long_compare_base_uses_the_sidebar_width_without_overflow(cx: &mut TestAppContext) {
    use gpui_kit::{
        Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px,
    };
    struct NarrowCompare(Entity<GitPanel>);
    impl Render for NarrowCompare {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let compare = self.0.update(cx, |panel, cx| panel.compare(window, cx));
            div().w(px(280.)).child(compare)
        }
    }

    let (git, panel, cx) = open(None, cx);
    git.update(cx, |git, _| {
        git.base = Some("refs/heads/feature/very-long-branch-name-for-compare-view".into());
    });
    cx.update(|window, cx| {
        window.replace_root(cx, |_, _| NarrowCompare(panel));
        window.draw(cx).clear(cx);
    });
    let picker = cx.debug_bounds("compare-base").unwrap();
    assert_eq!(picker.size.width, px(280.));
}

#[gpui::test]
fn dragging_the_top_edge_can_triple_the_commit_message_height(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton::Left, base::Root, point, px, size};

    let (git, panel, cx) = open(Some(&worktree("/unused/project")), cx);
    git.update(cx, |git, _| git.status = Some(staged_file_status().into()));
    cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.replace_root(cx, |window, cx| Root::new(panel, window, cx));
        window.draw(cx).clear(cx);
    });

    let field = cx.debug_bounds("commit-message").unwrap();
    let start = point(field.left() + px(40.), field.top());
    let height = field.size.height;
    cx.simulate_mouse_move(start, None, Default::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let grip = cx.debug_bounds("commit-message-grip").unwrap();
    assert_eq!(grip.size, size(px(20.), px(3.)));
    assert_eq!(grip.center().x, field.center().x);
    assert!(grip.bottom() <= field.top());

    cx.simulate_mouse_down(start, Left, Default::default());
    cx.simulate_mouse_move(start - point(px(0.), px(8.)), Left, Default::default());
    for (delta, expected) in [
        (height / 2., height * 1.5),
        (height * 3., height * 3.),
        (-height, height),
    ] {
        cx.simulate_mouse_move(start - point(px(0.), delta), Left, Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let resized = cx.debug_bounds("commit-message").unwrap();
        assert_eq!(resized.size.height, expected);
        assert_eq!(resized.bottom(), field.bottom());
    }
    cx.simulate_mouse_up(start + point(px(0.), height), Left, Default::default());

    // One move starts a drag but delivers no DragMoveEvent before release.
    let end = grip.center() - point(px(0.), height);
    cx.simulate_mouse_down(grip.center(), Left, Default::default());
    cx.simulate_mouse_move(end, Left, Default::default());
    cx.simulate_mouse_up(end, Left, Default::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        cx.debug_bounds("commit-message").unwrap().size.height,
        height * 2.
    );
}

/// Makes `target` the worktree `git` shows, as following the project selection does.
fn show(git: &Entity<Git>, target: &Target, cx: &mut VisualTestContext) {
    git.update(cx, |git, cx| {
        git.target = Some(target.clone());
        cx.notify();
    });
}

fn set_filter(panel: &Entity<GitPanel>, text: &'static str, cx: &mut VisualTestContext) {
    panel.update_in(cx, |panel, window, cx| {
        panel
            .filter
            .update(cx, |filter, cx| filter.set_value(text, window, cx));
    });
}

fn filter(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) -> String {
    panel.read_with(cx, |panel, cx| panel.filter.read(cx).value().to_string())
}

fn staged_file_status() -> super::Status {
    use super::{Change, FileChange, Status};
    Status {
        branch: Some("main".into()),
        files: vec![FileChange {
            path: "src/lib.rs".into(),
            old_path: None,
            staged: Some(Change::Modified),
            unstaged: None,
            submodule: false,
            conflict: None,
            staged_stats: None,
            unstaged_stats: None,
        }],
        ..Status::default()
    }
}

#[gpui::test]
fn closing_filters_stop_accepting_input_during_the_animation(cx: &mut TestAppContext) {
    use super::Section;
    use gpui_kit::{Focusable as _, base::Root};
    use hive_core::git::history::Commit;
    use std::time::Duration;

    let (git, panel, cx) = open(Some(&worktree("/unused/project")), cx);
    git.update(cx, |git, _| git.status = Some(staged_file_status().into()));
    let (files, commits) = panel.read_with(cx, |panel, _| {
        (panel.filter.clone(), panel.commit_filter.clone())
    });
    cx.update(|window, cx| {
        cx.set_reduce_motion(false);
        window.replace_root(cx, |window, cx| Root::new(panel.clone(), window, cx));
        window.activate_window();
        window.draw(cx).clear(cx);
    });

    for (field, next) in [(files, Section::History), (commits, Section::Changes)] {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.update(|window, cx| {
            field.focus_handle(cx).focus(window, cx);
            window.draw(cx).clear(cx);
        });
        cx.simulate_keystrokes("s");
        assert_eq!(field.read_with(cx, |input, _| input.value()).as_ref(), "s");

        git.update(cx, |git, cx| {
            git.set_section(next, cx);
            if next == Section::History {
                git.commits.push(Commit {
                    oid: "abc1234".into(),
                    subject: "save".into(),
                    author: "Sam".into(),
                    date: "2026-01-01".into(),
                });
            }
        });
        cx.update(|window, cx| {
            assert!(!field.focus_handle(cx).is_focused(window));
            window.draw(cx).clear(cx);
        });
        cx.executor().advance_clock(Duration::from_millis(80));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes("x");
        assert_eq!(field.read_with(cx, |input, _| input.value()).as_ref(), "s");
    }
    assert_eq!(filter(&panel, cx), "s");

    // A refresh that removes the last file must leave the commit message alone.
    let message = panel.read_with(cx, |panel, _| panel.message.clone());
    cx.update(|window, cx| message.focus_handle(cx).focus(window, cx));
    git.update(cx, |git, cx| {
        git.status = Some(super::Status::default().into());
        cx.notify();
    });
    cx.update(|window, cx| assert!(message.focus_handle(cx).is_focused(window)));
}

fn folded(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) -> Vec<&'static str> {
    panel.read_with(cx, |panel, _| panel.collapsed.iter().copied().collect())
}

#[gpui::test]
fn the_filter_and_folded_groups_stay_with_their_worktree(cx: &mut TestAppContext) {
    let (first, second) = (worktree("/unused/project"), worktree("/unused/worktree"));
    let (git, panel, cx) = open(None, cx);

    show(&git, &first, cx);
    set_filter(&panel, "lib", cx);
    panel.update(cx, |panel, cx| panel.toggle_group("Staged", cx));

    show(&git, &second, cx);
    assert_eq!(filter(&panel, cx), "");
    assert!(folded(&panel, cx).is_empty());
    panel.update(cx, |panel, cx| panel.toggle_group("Changes", cx));

    show(&git, &first, cx);
    assert_eq!(filter(&panel, cx), "lib");
    assert_eq!(folded(&panel, cx), ["Staged"]);

    show(&git, &second, cx);
    assert_eq!(filter(&panel, cx), "");
    assert_eq!(folded(&panel, cx), ["Changes"]);
}

#[gpui::test]
fn a_scan_removing_the_visible_checkout_drops_its_filters_and_review(cx: &mut TestAppContext) {
    use hive_core::projects::{Head, Project, Worktree};

    cx.update(gpui_kit::init);
    let store = cx.new(Store::with_held_recovery);
    let projects = cx.new(|cx| Projects::new(&store, cx));
    let git = cx.new(|cx| Git::new(projects.clone(), cx));
    let requests = cx.new(|cx| PullRequests::new(projects.clone(), git.clone(), cx));
    cx.run_until_parked();
    let cx = cx.add_empty_window();
    let panel = cx.update(|window, cx| {
        cx.new(|cx| GitPanel::over(git.clone(), projects.clone(), store, requests, window, cx))
    });
    let target = worktree("/unused/worktree");
    let select = |cx: &mut VisualTestContext| {
        projects.update(cx, |projects, cx| {
            projects.items = vec![Project {
                host: Host::Local,
                name: "test".into(),
                path: target.project.clone(),
                identity: Default::default(),
                filter: Default::default(),
                worktrees: vec![Worktree {
                    path: target.path.clone(),
                    head: Head::Detached,
                }],
            }];
            projects.select(&target.host, &target.project, Some(&target.path), cx);
        });
    };
    select(cx);
    set_filter(&panel, "lib", cx);
    panel.update(cx, |panel, cx| panel.toggle_group("Staged", cx));
    git.update(cx, |git, cx| {
        git.section = super::Section::History;
        git.set_draft(target.clone(), "old draft".into(), cx);
    });
    // The test store lists no projects. Its accepted scan removes even the active one.
    projects.update(cx, |projects, cx| projects.rescan(cx).detach());
    cx.run_until_parked();
    assert!(git.read_with(cx, |git, _| git.target.is_none()));
    select(cx);
    assert_eq!(filter(&panel, cx), "");
    assert!(folded(&panel, cx).is_empty());
    git.read_with(cx, |git, _| {
        assert_eq!(git.section, super::Section::Changes);
        assert!(git.draft(&target).is_empty());
    });
}

#[gpui::test]
fn an_update_of_the_shown_worktree_keeps_the_filter(cx: &mut TestAppContext) {
    let shown = worktree("/unused/project");
    // The panel opens on a worktree that is already shown, as after a restart.
    let (git, panel, cx) = open(Some(&shown), cx);
    set_filter(&panel, "lib", cx);
    panel.update(cx, |panel, cx| panel.toggle_group("Staged", cx));

    git.update(cx, |_, cx| cx.notify());
    assert_eq!(git.read_with(cx, |git, _| git.target.clone()), Some(shown));
    assert_eq!(filter(&panel, cx), "lib");
    assert_eq!(folded(&panel, cx), ["Staged"]);
}

fn toggle_menu(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) {
    panel.update_in(cx, |panel, window, cx| {
        panel.toggle_actions_menu(window, cx)
    });
}

fn menu_is_open(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) -> bool {
    panel.read_with(cx, |panel, _| panel.actions_menu.is_open())
}

#[gpui::test]
fn the_actions_menu_closes_when_another_worktree_is_shown(cx: &mut TestAppContext) {
    let (first, second) = (worktree("/unused/project"), worktree("/unused/worktree"));
    let (git, panel, cx) = open(Some(&first), cx);

    toggle_menu(&panel, cx);
    assert!(menu_is_open(&panel, cx));
    toggle_menu(&panel, cx);
    assert!(!menu_is_open(&panel, cx));

    toggle_menu(&panel, cx);
    // An update of the same worktree leaves the menu the user is reading.
    git.update(cx, |_, cx| cx.notify());
    assert!(menu_is_open(&panel, cx));

    show(&git, &second, cx);
    assert!(!menu_is_open(&panel, cx));
}

#[gpui::test]
fn the_actions_menu_closes_when_a_mutation_starts(cx: &mut TestAppContext) {
    let shown = worktree("/unused/project");
    let (git, panel, cx) = open(Some(&shown), cx);
    toggle_menu(&panel, cx);
    assert!(menu_is_open(&panel, cx));

    // Staging nothing runs no process; the worktree is busy until the task is polled.
    git.update(cx, |git, cx| git.perform(Action::Stage(vec![]), cx));
    assert!(git.read_with(cx, |git, _| git.is_busy()));
    assert!(git.read_with(cx, |git, _| super::running_git_action(git)));
    assert!(!menu_is_open(&panel, cx));

    // A busy worktree offers no menu to open.
    toggle_menu(&panel, cx);
    assert!(!menu_is_open(&panel, cx));
}

#[gpui::test]
fn regenerating_replaces_entered_text_instead_of_appending_to_it(cx: &mut TestAppContext) {
    use gpui_kit::{
        App, EntityInputHandler as _, Focusable as _, Window, base::Root,
        component::ActiveTheme as _,
    };

    cx.update(gpui_kit::init);
    // Sample the frame at rest, including the draw before the generator task is polled.
    cx.update(|cx| cx.set_reduce_motion(true));
    let has_focus_border = |window: &Window, cx: &App| {
        window
            .painted_quads()
            .iter()
            .any(|q| q.border_color == cx.theme().ring)
    };
    let shown = worktree("/unused/project");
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
    let requests = cx.new(|cx| PullRequests::new(projects.clone(), git.clone(), cx));
    // Let the empty project scan finish before setting the shown worktree.
    cx.run_until_parked();
    let mut panel_handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        git.update(cx, |git, cx| {
            git.target = Some(shown.clone());
            git.status = Some(staged_file_status().into());
            git.set_draft(shown.clone(), "initial draft".into(), cx);
        });
        let panel = cx.new(|cx| GitPanel::over(git.clone(), projects, store, requests, window, cx));
        panel_handle = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = panel_handle.unwrap();
    let message = panel.read_with(cx, |panel, _| panel.message.clone());

    // A panel opened over an existing draft shows it right away.
    assert_eq!(
        message.read_with(cx, |message, _| message.value().to_string()),
        "initial draft"
    );

    // Focus the textarea, type text with the caret at the end, and leave an IME mark active.
    cx.update(|window, cx| {
        window.activate_window();
        message.focus_handle(cx).focus(window, cx);
        window.draw(cx).clear(cx);
        assert!(has_focus_border(window, cx));
    });
    cx.update(|window, cx| {
        message.update(cx, |message, cx| {
            message.set_value(
                "perf(checkout): start loading payment form sooner",
                window,
                cx,
            );
            let end = message.value().len();
            message.set_selected_range(end..end, cx);
            message.replace_and_mark_text_in_range(None, "…", None, window, cx);
        });
        window.draw(cx).clear(cx);
    });

    cx.update(|window, cx| {
        let target = shown.clone();
        panel.update(cx, |panel, cx| {
            panel.sync_message_draft(target.clone(), window, cx);
            panel.git.update(cx, |git, cx| {
                git.generate(target, cx, move |previous, _| {
                    assert_eq!(
                        previous,
                        "perf(checkout): start loading payment form sooner…"
                    );
                    Ok("feat(checkout): preload the payment form on modal open\n\nWarm the SDK connection before checkout.".into())
                });
            });
        });
        assert!(git.read(cx).is_generating());
        assert!(!super::running_git_action(git.read(cx)));
        // Draw while generating (textarea is disabled while focused).
        window.draw(cx).clear(cx);
        assert!(message.focus_handle(cx).is_focused(window));
        assert!(!has_focus_border(window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(has_focus_border(window, cx));
        message.update(cx, |message, cx| {
            assert_eq!(
                message.value().as_ref(),
                "feat(checkout): preload the payment form on modal open\n\nWarm the SDK connection before checkout."
            );
            assert_eq!(message.selected_range(), 0..0);
            assert!(message.marked_text_range(window, cx).is_none());
        });
    });

    // Place the caret in the middle of the first message and regenerate a second time.
    cx.update(|window, cx| {
        message.update(cx, |message, cx| {
            message.set_selected_range(14..14, cx);
        });
        let target = shown.clone();
        panel.update(cx, |panel, cx| {
            panel.sync_message_draft(target.clone(), window, cx);
        });
        git.update(cx, |git, cx| {
            git.generate(target, cx, |previous, _| {
                assert!(previous.starts_with("feat(checkout): preload the payment form"));
                Ok("refactor(checkout): initialize payment form earlier".into())
            });
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert_eq!(
        message.read_with(cx, |message, _| message.value().to_string()),
        "refactor(checkout): initialize payment form earlier"
    );
}

#[gpui::test]
fn changes_share_the_status_and_release_it_when_the_worktree_becomes_clean(
    cx: &mut TestAppContext,
) {
    use gpui_kit::base::Root;
    let (git, panel, cx) = open(Some(&worktree("/unused/project")), cx);
    let mut status = staged_file_status();
    status.files = (0..10000)
        .map(|i| {
            let mut f = status.files[0].clone();
            f.path = format!("my_project/src/worktree-example/branch/fixture_{i}.rs");
            f
        })
        .collect();
    let status = std::sync::Arc::new(status);
    let weak = std::sync::Arc::downgrade(&status);
    git.update(cx, |g, cx| {
        g.status = Some(status);
        cx.notify();
    });
    cx.update(|w, cx| {
        w.replace_root(cx, |w, cx| Root::new(panel.clone(), w, cx));
        w.draw(cx).clear(cx);
    });
    panel.read_with(cx, |p, _| {
        assert_eq!(p.change_files().len(), 10000);
        assert!(std::ptr::eq(
            p.change_files().as_ptr(),
            weak.upgrade().unwrap().files.as_ptr()
        ));
        p.changes_list.scroll_to(gpui::ListOffset {
            item_ix: 9_000,
            ..Default::default()
        });
    });
    git.update(cx, |g, cx| {
        g.status = Some(super::Status::default().into());
        cx.notify();
    });
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    assert_eq!(
        panel.read_with(cx, |p, _| (p.change_files().len(), p.change_rows.len())),
        (0, 0)
    );
    assert!(
        weak.upgrade().is_none(),
        "clean panel retained the old status"
    );
    git.update(cx, |g, cx| {
        g.status = Some(staged_file_status().into());
        cx.notify();
    });
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    panel.read_with(cx, |p, _| {
        assert_eq!(p.change_files().len(), 1);
        assert_eq!(p.change_rows.len(), 2);
        assert_eq!(
            p.changes_list.logical_scroll_top(),
            gpui::ListOffset::default()
        );
        assert!(p.selected_change.is_none());
    });
}

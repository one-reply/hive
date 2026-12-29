use super::{
    AgentKind, AgentSession, AgentStatus, Host, Project, SessionStrip, SteppedSpinner, Tab,
    Worktree, location,
};
use gpui_kit as gpui;
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, EntityId, FocusHandle, ScrollHandle, TestAppContext, Window, div, point, px,
};
use hive_core::{identity::ProjectIdentity, projects::Head, state::WorktreeFilter};

fn session(id: u64) -> AgentSession {
    AgentSession {
        session: EntityId::from(id),
        kind: AgentKind::Codex,
        status: AgentStatus::Idle,
        reported: true,
        unread: false,
        title: None,
        name: None,
    }
}

#[test]
fn identical_agents_use_the_review_pickers_pane_numbers() {
    let peers = [session(1), session(2)];
    let [first, second] = peers
        .each_ref()
        .map(|session| Tab::new(session, &peers, "feature".into(), false));
    assert_eq!(first.name, "Codex #1");
    assert_eq!(second.name, "Codex #2");
    assert_ne!(first.id, second.id);
    let reversed = [session(2), session(1)];
    assert_eq!(peers[0].display_name(&reversed), first.name);
    assert_eq!(peers[1].display_name(&reversed), second.name);
}

#[test]
fn the_same_branch_on_another_project_or_host_has_context() {
    let project = |name: &str, host| Project {
        name: name.into(),
        path: name.into(),
        host,
        filter: WorktreeFilter::All,
        identity: ProjectIdentity::default(),
        worktrees: vec![Worktree {
            path: name.into(),
            head: Head::Branch("main".into()),
        }],
    };
    let projects = [
        project("Atlas", Host::Local),
        project("Guide", Host::Local),
        project(
            "Atlas",
            Host::Ssh {
                target: "build".into(),
            },
        ),
    ];
    let label = |index: usize, pipeline| {
        let p = &projects[index];
        location(&p.host, &p.path, Some(p), &projects, pipeline)
    };
    assert_eq!(label(0, false), "Atlas · main");
    assert_eq!(label(1, false), "Guide · main");
    assert_eq!(label(2, false), "build · main");
    assert_eq!(label(2, true), "Pipeline · build · main");
}

#[test]
fn same_named_projects_on_the_same_branch_have_distinct_tabs() {
    let projects = [
        "/a/long/shared/prefix/east/src/Atlas",
        "/a/long/shared/prefix/west/src/Atlas",
    ]
    .map(|path| Project {
        name: "Atlas".into(),
        path: path.into(),
        host: Host::Local,
        filter: WorktreeFilter::All,
        identity: ProjectIdentity::default(),
        worktrees: vec![Worktree {
            path: path.into(),
            head: Head::Branch("main".into()),
        }],
    });
    let [first, second] = projects.each_ref().map(|project| {
        let agent = session(1);
        let location = location(
            &project.host,
            &project.path,
            Some(project),
            &projects,
            false,
        );
        Tab::new(&agent, std::slice::from_ref(&agent), location, false)
    });
    assert_eq!(first.location, "east/src/Atlas · main");
    assert_eq!(second.location, "west/src/Atlas · main");
    assert_ne!(first.label, second.label);
}

#[test]
fn an_estimate_never_claims_the_agent_wants_permission() {
    let mut agent = session(1);
    agent.status = AgentStatus::WaitingApproval;
    let tab =
        |agent: &AgentSession| Tab::new(agent, std::slice::from_ref(agent), "main".into(), false);
    assert_eq!(tab(&agent).prompt, Some("Needs approval"));
    agent.reported = false;
    assert_eq!(tab(&agent).prompt, Some("Needs attention"));
    assert_eq!(tab(&agent).status, AgentStatus::WaitingInput);
    assert!(tab(&agent).label.contains("estimated"));
    agent.status = AgentStatus::Failed;
    agent.reported = true;
    assert_eq!(tab(&agent).prompt, Some("Turn failed"));
    agent.status = AgentStatus::Done;
    agent.unread = true;
    assert_eq!(tab(&agent).prompt, None);
    assert!(tab(&agent).label.contains("Response finished"));
    let pipeline = Tab::new(
        &agent,
        std::slice::from_ref(&agent),
        "Pipeline".into(),
        true,
    );
    assert_eq!(pipeline.prompt, Some("Needs input"));
}

struct Strip {
    strip: SessionStrip,
    editor: FocusHandle,
    count: u64,
    width: f32,
}

impl Render for Strip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = (1..=self.count)
            .rev()
            .map(|id| {
                let agent = session(id);
                Tab::new(&agent, std::slice::from_ref(&agent), "test".into(), false)
            })
            .collect();
        let active = (self.count != 0).then(|| EntityId::from(self.count));
        div()
            .w(px(self.width))
            .track_focus(&self.editor)
            .child(self.strip.row(tabs, active, window, cx))
    }
}

#[gpui::test]
fn overflow_reveals_the_selected_tab_without_taking_focus_or_undoing_scroll(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let scroll = ScrollHandle::new();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.focus_handle();
        editor.focus(window, cx);
        Strip {
            strip: SessionStrip {
                scroll: scroll.clone(),
                last_revealed: None,
                working: SteppedSpinner::new(cx),
                _subscriptions: Vec::new(),
            },
            editor,
            count: 0,
            width: 340.,
        }
    });
    cx.run_until_parked();
    assert_eq!(scroll.children_count(), 0);
    for count in [1, 4, 10] {
        view.update(cx, |view, cx| {
            view.count = count;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(view.read(cx).editor.is_focused(window));
        });
        assert_eq!(scroll.children_count(), count as usize);
        assert_eq!(scroll.max_offset().x > px(0.), count > 1);
        assert_eq!(scroll.offset().x, -scroll.max_offset().x);
    }
    scroll.set_offset(point(px(0.), px(0.)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(scroll.offset().x, px(0.));
    for width in [1000., 350.] {
        view.update(cx, |view, cx| {
            view.width = width;
            view.count = 4;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert!(view.read(cx).editor.is_focused(window));
        });
        let selected = scroll.bounds_for_item(3).unwrap();
        assert!(selected.left() + scroll.offset().x >= scroll.bounds().left());
        assert!(selected.right() + scroll.offset().x <= scroll.bounds().right());
    }
}

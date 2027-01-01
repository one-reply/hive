use super::super::Sidebar;
use crate::state::{projects::Projects, store::Store};
use gpui_kit as gpui;
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, IntoElement, MouseButton, Render, TestAppContext, Window, div, point, px,
};
use hive_core::{host::Host, state::StateError};
use std::collections::HashSet;

struct Harness {
    sidebar: Entity<Sidebar>,
    selected: bool,
    selections: usize,
}

impl Render for Harness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected;
        let strip = self.sidebar.update(cx, |sidebar, cx| {
            sidebar.render_strip(
                &[],
                &(Host::Local, "/project".into()),
                0.,
                selected,
                window,
                cx,
            )
        });
        div()
            .id("card")
            .w(px(300.))
            .h(px(100.))
            .child(strip)
            .on_click(cx.listener(|this, _, _, cx| {
                this.selections += 1;
                this.selected = true;
                cx.notify();
            }))
    }
}

#[gpui::test]
fn inactive_strip_selects_card_then_active_strip_only_toggles_agents(cx: &mut TestAppContext) {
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
    let sidebar = cx.new(|cx| Sidebar {
        projects,
        store: store.clone(),
        collapsed: HashSet::new(),
        scroll: Default::default(),
        agents_open: Default::default(),
        working: crate::ui::stepped_spinner::SteppedSpinner::new(cx),
        _observers: vec![
            cx.observe(&store, |_, _, _| {}),
            cx.observe(&store, |_, _, _| {}),
            cx.observe(&store, |_, _, _| {}),
            cx.observe(&store, |_, _, _| {}),
        ],
    });
    let (view, cx) = cx.add_window_view(|_, _| Harness {
        sidebar: sidebar.clone(),
        selected: false,
        selections: 0,
    });
    for expected_open in [false, true, false] {
        cx.update(|window, cx| {
            window.activate_window();
            window.draw(cx).clear(cx);
        });
        let position = point(px(10.), px(10.));
        cx.simulate_mouse_down(position, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(position, MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(view.read(cx).selections, 1);
            assert_eq!(
                sidebar
                    .read(cx)
                    .agents_unfolded(&(Host::Local, "/project".into()), 0),
                expected_open
            );
        });
    }
    let path = (Host::Local, "/project".into());
    sidebar.update(cx, |sidebar, _| {
        assert!(
            !sidebar.agents_unfolded(&path, 2),
            "a fold by hand outlives the default"
        );
        sidebar.agents_open.clear();
        assert!(!sidebar.agents_unfolded(&path, 1));
        assert!(
            sidebar.agents_unfolded(&path, 2),
            "several agents show by default"
        );
    });
}

#[test]
fn a_card_flashes_only_for_an_agent_that_just_came_to_need_the_user() {
    use super::flash;
    use hive_core::agent::AgentStatus::{Done, Failed, Working};

    assert_eq!(flash(&[]), None);
    assert_eq!(flash(&[(Working, 0.5)]), None, "working needs no one");
    assert_eq!(
        flash(&[(Done, 1.)]),
        None,
        "a status at rest has no tint left"
    );
    assert_eq!(
        flash(&[(Done, 0.25), (Failed, 0.75), (Working, 0.)]),
        Some((Done, 0.75)),
        "the freshest arrival wins"
    );
}

struct ScrollingAgents {
    working: crate::ui::stepped_spinner::SteppedSpinner,
    scroll: gpui::ScrollHandle,
    expanded: bool,
    renders: usize,
}

impl Render for ScrollingAgents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let icon = self.expanded.then(|| {
            super::status_icon(
                "worktree",
                hive_core::agent::AgentStatus::Working,
                &self.working,
                window,
                cx,
            )
        });
        let view = cx.weak_entity();
        div()
            .on_children_prepainted(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.working.keep_ticking_if_visible(cx));
            })
            .id("test-project-list")
            .flex()
            .flex_col()
            .size(px(80.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(div().h(px(120.)).flex_none())
            .children(icon)
            .child(div().h(px(120.)).flex_none())
    }
}

#[gpui::test]
fn working_ticks_only_for_visible_rows_with_motion_enabled(cx: &mut TestAppContext) {
    cx.update(gpui::init);
    let (view, cx) = cx.add_window_view(|_, cx| ScrollingAgents {
        working: crate::ui::stepped_spinner::SteppedSpinner::new(cx),
        scroll: gpui::ScrollHandle::new(),
        expanded: true,
        renders: 0,
    });
    let count = |cx: &gpui::VisualTestContext| view.read_with(cx, |v, _| v.renders);
    let pass = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..5 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(80));
            cx.run_until_parked();
        }
    };
    cx.run_until_parked();
    for (offset, expanded, reduced, active) in [
        (0., true, false, false),
        (45., true, false, true),
        (100., true, false, true),
        (150., true, false, false),
        (100., true, true, false),
        (100., false, false, false),
        (100., true, false, true),
    ] {
        cx.update(|_, cx| cx.set_reduce_motion(reduced));
        view.update(cx, |v, cx| {
            v.scroll.set_offset(point(px(0.), px(-offset)));
            v.expanded = expanded;
            cx.notify();
        });
        cx.run_until_parked();
        pass(cx);
        let before = count(cx);
        pass(cx);
        let ticks = count(cx) - before;
        assert!(
            if active {
                (4..=6).contains(&ticks)
            } else {
                ticks == 0
            },
            "offset {offset}, expanded {expanded}, reduced {reduced}, renders {ticks}"
        );
    }
}

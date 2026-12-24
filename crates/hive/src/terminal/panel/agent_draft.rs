use super::*;
use crate::state::terminal_session::TerminalSession;
use hive_core::agent::launch::Launch;

impl TerminalPanel {
    pub(crate) fn active_session(&self, cx: &App) -> Entity<TerminalSession> {
        self.active.read(cx).session().clone()
    }
    pub(crate) fn worktree_panes(&self, worktree: &Path, cx: &App) -> Vec<Entity<TerminalView>> {
        let mut panes = Vec::new();
        self.panes.for_each(&mut |view| {
            if view.read(cx).cwd() == Some(worktree) && !view.read(cx).exited(cx) {
                panes.push(view.clone());
            }
        });
        panes
    }

    /// Opens `launch` in a new pane below `pane`.
    pub(crate) fn split_agent(
        &mut self,
        pane: Entity<TerminalView>,
        worktree: &Path,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalSession> {
        let view = cx.new(|cx| {
            TerminalView::on_host(
                &self.host,
                (Some(worktree), Some(worktree)),
                Some(launch),
                true,
                window,
                cx,
            )
        });
        self.place_agent_below(pane, view, window, cx)
    }

    fn place_agent_below(
        &mut self,
        pane: Entity<TerminalView>,
        view: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalSession> {
        let session = view.read(cx).session().clone();
        self.split_with(pane, view, Axis::Vertical, window, cx);
        session
    }

    /// Splits `pane` with `view`, which becomes the active pane.
    pub(crate) fn split_with(
        &mut self,
        pane: Entity<TerminalView>,
        view: Entity<TerminalView>,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = pane;
        self.insert_pane(view, axis, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Direction, PaneTree, Reveal, TerminalPanel, TerminalView};
    use crate::state::terminal_session::TerminalSession;
    use gpui_kit as gpui;
    use gpui_kit::component::dock::{DockArea, DockPlacement, panel_handle};
    use gpui_kit::prelude::*;
    use gpui_kit::{Axis, Context, Entity, TestAppContext, VisualTestContext, Window, div};
    use hive_core::host::Host;
    use std::collections::HashMap;

    struct Stage(Entity<DockArea>);

    impl Render for Stage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    fn pane(cx: &mut VisualTestContext) -> Entity<TerminalView> {
        let session = cx.new(|_| TerminalSession::starting_for_test());
        cx.update(|window, cx| cx.new(|cx| TerminalView::with_session(session, None, window, cx)))
    }

    #[gpui::test]
    fn agent_splits_open_below_the_chosen_pane_and_take_focus(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (stage, cx) = cx.add_window_view(|window, cx| {
            Stage(cx.new(|cx| DockArea::new("agent-draft-tests", None, window, cx)))
        });
        let left = pane(cx);
        let right = pane(cx);
        let agent = pane(cx);
        let dock = cx.read(|cx| stage.read(cx).0.clone());
        let panel = cx.update(|window, cx| {
            let panel = cx.new(|cx| {
                let mut tree = PaneTree::Leaf(left.clone());
                tree.split(&left, right.clone(), Axis::Horizontal);
                let mut panel = TerminalPanel {
                    host: Host::Local,
                    panes: tree,
                    active: left.clone(),
                    zoomed: false,
                    title: None,
                    pane_subscriptions: HashMap::new(),
                    area: dock.downgrade(),
                    group: None,
                    alone: false,
                    split_sizes: HashMap::new(),
                    split_states: HashMap::new(),
                    reveal: Reveal::Requested,
                    // No application state here, hence no agents to watch.
                    _agents: gpui_kit::Subscription::new(|| {}),
                };
                panel.watch_pane(&left, window, cx);
                panel.watch_pane(&right, window, cx);
                panel
            });
            dock.update(cx, |dock, cx| {
                dock.add_panel_view(
                    panel_handle(panel.clone()),
                    DockPlacement::Center,
                    None,
                    window,
                    cx,
                )
            });
            panel
        });
        cx.run_until_parked();

        let session = cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.place_agent_below(right.clone(), agent.clone(), window, cx)
            })
        });
        cx.run_until_parked();

        cx.read(|cx| {
            let panel = panel.read(cx);
            assert_eq!(session, *agent.read(cx).session());
            assert_eq!(panel.active, agent);
            assert_eq!(
                panel.panes.neighbor(&right, Direction::Down, &|_| None),
                Some(&agent)
            );
            assert_eq!(
                panel.panes.neighbor(&right, Direction::Right, &|_| None),
                None
            );
        });
        assert!(cx.update(|window, cx| agent.read(cx).focus_handle().is_focused(window)));
    }
}

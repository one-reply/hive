//! Convert pane entities to paths and back; the session owns all process work.
use super::*;
use crate::state::terminal_session::TerminalSession;
use hive_core::state::workspace::{Layout, SplitAxis, Tab, TerminalPane};

impl TerminalPanel {
    pub(crate) fn snapshot(&self, cx: &App) -> Tab {
        let mut index = 0;
        let mut active = 0;
        let panes = self.snapshot_panes(&self.panes, &mut index, &mut active, cx);
        Tab::Terminal {
            panes,
            active,
            title: self.title.as_ref().map(ToString::to_string),
        }
    }

    fn snapshot_panes(
        &self,
        pane: &PaneTree<Entity<TerminalView>>,
        index: &mut usize,
        active: &mut usize,
        cx: &App,
    ) -> Layout<TerminalPane> {
        match pane {
            PaneTree::Leaf(view) => {
                if *view == self.active {
                    *active = *index;
                }
                *index += 1;
                let session = view.read(cx).session().read(cx);
                Layout::Leaf {
                    value: TerminalPane {
                        directory: view.read(cx).restore_directory(cx),
                        worktree: view.read(cx).cwd().map(Path::to_owned),
                        remote_pty: session.remote_pty.clone(),
                        local_pty: session.local_pty.clone(),
                        local_shell: view
                            .read(cx)
                            .hidden_shell()
                            .and_then(|shell| shell.read(cx).local_pty.clone()),
                        remote_agent: (!self.host.is_local() || session.local_pty.is_some())
                            .then_some(session.launched_agent)
                            .flatten(),
                        // A job under an owner keeps its conversation while it may still run.
                        resume: session.resume.clone().filter(|_| {
                            !self.host.is_local() || !session.exited || session.local_pty.is_some()
                        }),
                        // A command pane comes back as a plain shell, so without its name.
                        name: session.name.clone().filter(|_| session.command.is_none()),
                        label: view.read(cx).label.as_ref().map(ToString::to_string),
                    },
                }
            }
            PaneTree::Split {
                key,
                axis,
                children,
            } => Layout::Split {
                axis: match axis {
                    Axis::Horizontal => SplitAxis::Horizontal,
                    Axis::Vertical => SplitAxis::Vertical,
                },
                sizes: self
                    .split_sizes
                    .get(&Self::split_id(*key, children.len()))
                    .cloned()
                    .unwrap_or_default(),
                children: children
                    .iter()
                    .map(|child| self.snapshot_panes(child, index, active, cx))
                    .collect(),
            },
        }
    }

    pub(crate) fn restore(
        host: &Host,
        panes: &Layout<TerminalPane>,
        active: usize,
        title: Option<&str>,
        area: WeakEntity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let panes =
            panes.filter_map(&mut |pane| pane.directory.is_absolute().then_some(pane.clone()))?;
        Some(cx.new(|cx| {
            let mut sizes = HashMap::new();
            let mut views = Vec::new();
            let tree = restore_panes(host, &panes, &mut sizes, &mut views, window, cx)
                .expect("filter_map removed empty and unknown nodes");
            let active = views.get(active).unwrap_or(&views[0]).clone();
            let mut panel = Self {
                host: host.clone(),
                panes: tree,
                active,
                zoomed: false,
                title: title.map(|title| title.to_owned().into()),
                pane_subscriptions: HashMap::new(),
                area,
                group: None,
                alone: false,
                split_sizes: sizes,
                split_states: HashMap::new(),
                // The workspace focuses the tab it saved as focused; the rest stay put.
                reveal: Reveal::Unprompted,
                _agents: Self::watch_agents(cx),
            };
            for view in views {
                panel.watch_pane(&view, window, cx);
            }
            panel
        }))
    }

    /// Names one split's sizes and dividers while it has `count` children.
    pub(super) fn split_id(key: u64, count: usize) -> SharedString {
        format!("pane-split-{key}-{count}").into()
    }
}

fn restore_panes(
    host: &Host,
    layout: &Layout<TerminalPane>,
    sizes: &mut HashMap<SharedString, Vec<f32>>,
    views: &mut Vec<Entity<TerminalView>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<PaneTree<Entity<TerminalView>>> {
    match layout {
        Layout::Leaf { value } => {
            let worktree = value.worktree.as_deref();
            let directory = Some(value.directory.as_path());
            // Another Hive holds the data folder, or nothing was ever hosted: restore as usual.
            let hosting = host.is_local() && AppState::get(cx).local_hosts.is_some();
            let view = cx.new(|cx| {
                if !host.is_local()
                    && let Some(id) = &value.remote_pty
                {
                    let session = cx.new(|cx| {
                        let mut session = TerminalSession::attach_remote(
                            host.clone(),
                            Some(value.directory.clone()),
                            value.worktree.clone(),
                            id.clone(),
                            cx,
                        );
                        session.launched_agent = value.remote_agent;
                        session.resume = value.resume.clone();
                        session
                    });
                    TerminalView::with_session(session, worktree, window, cx)
                } else if !host.is_local() {
                    TerminalView::on_host(host, (worktree, directory), None, true, window, cx)
                } else if let Some(id) = &value.local_pty
                    && hosting
                {
                    restore_hosted(value, id.clone(), window, cx)
                } else {
                    match value.resume.clone() {
                        Some(resume) => {
                            TerminalView::resuming(worktree, directory, resume, window, cx)
                        }
                        None => TerminalView::in_directory(worktree, directory, window, cx),
                    }
                }
            });
            if let Some(id) = &value.local_shell
                && hosting
            {
                let shell = attach(value, id.clone(), None, cx);
                view.update(cx, |view, _| view.restore_shell(true, Some(shell)));
            }
            if let Some(label) = &value.label {
                view.update(cx, |view, _| view.label = Some(label.clone().into()));
            }
            if value.name.is_some() {
                let session = view.read(cx).session().clone();
                session.update(cx, |session, cx| session.set_name(value.name.clone(), cx));
            }
            views.push(view.clone());
            Some(PaneTree::Leaf(view))
        }
        Layout::Split {
            axis,
            children,
            sizes: saved_sizes,
        } => {
            let axis = match axis {
                SplitAxis::Horizontal => Axis::Horizontal,
                SplitAxis::Vertical => Axis::Vertical,
            };
            let children: Vec<_> = children
                .iter()
                .filter_map(|child| restore_panes(host, child, sizes, views, window, cx))
                .collect();
            let count = children.len();
            let tree = PaneTree::branch(axis, children);
            if let PaneTree::Split { key, .. } = &tree {
                sizes.insert(TerminalPanel::split_id(*key, count), saved_sizes.clone());
            }
            Some(tree)
        }
        Layout::Unknown => None,
    }
}

/// The session of a pane's job under its owner, or of what replaces a job that is gone.
fn attach(
    value: &TerminalPane,
    id: hive_core::local_pty::Id,
    resume: Option<hive_core::agent::launch::ResumeSession>,
    cx: &mut App,
) -> Entity<TerminalSession> {
    let (directory, worktree) = (value.directory.clone(), value.worktree.clone());
    cx.new(|cx| TerminalSession::attach_local(directory, worktree, id, resume, cx))
}

/// A pane whose job may have outlived Hive.
fn restore_hosted(
    value: &TerminalPane,
    id: hive_core::local_pty::Id,
    window: &mut Window,
    cx: &mut Context<TerminalView>,
) -> TerminalView {
    let session = attach(value, id, value.resume.clone(), cx);
    session.update(cx, |session, _| {
        session.launched_agent = value.remote_agent;
        session.resume = value.resume.clone();
    });
    let mut view = TerminalView::with_session(session, value.worktree.as_deref(), window, cx);
    // A shell goes under an agent Hive resumed or launched, not under a shell the user
    // started one in.
    view.restore_shell(value.resume.is_some() && value.remote_agent.is_some(), None);
    view
}

#[cfg(test)]
mod tests {
    // Not a glob import: it would bring in GPUI's `test` attribute in place of std's.
    use super::{Tab, TerminalPanel, TerminalSession, TerminalView};
    use crate::terminal::panel::Reveal;
    use gpui_kit::{self as gpui, AppContext as _, TestAppContext, VisualTestContext};
    use hive_core::agent::AgentKind;
    use hive_core::agent::launch::ResumeSession;
    use hive_core::host::Host;
    use hive_core::local_pty::Id;
    use hive_core::state::workspace::{Layout, TerminalPane};

    struct Stage;

    impl gpui::Render for Stage {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::Empty
        }
    }

    /// What the saved layout keeps of a tab with one pane running `session`.
    fn saved(
        session: TerminalSession,
        hidden: Option<TerminalSession>,
        cx: &mut VisualTestContext,
    ) -> TerminalPane {
        let session = cx.new(|_| session);
        let hidden = hidden.map(|shell| cx.new(|_| shell));
        let view = cx.update(|window, cx| {
            cx.new(|cx| {
                let mut view = TerminalView::with_session(session, None, window, cx);
                view.restore_shell(hidden.is_some(), hidden);
                view
            })
        });
        let panel = cx.update(|window, cx| {
            let area = gpui::WeakEntity::new_invalid();
            let reveal = Reveal::Unprompted;
            TerminalPanel::open_with_view(&Host::Local, view, reveal, area, window, cx)
        });
        cx.read(|cx| {
            let Tab::Terminal {
                panes: Layout::Leaf { value },
                ..
            } = panel.read(cx).snapshot(cx)
            else {
                panic!("one pane was saved");
            };
            value
        })
    }

    #[gpui::test]
    fn a_hosted_pane_saves_its_jobs_and_keeps_its_conversation_after_exit(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| Stage);
        let (agent, shell) = (Id::fresh(), Id::fresh());
        let exited = |local_pty: Option<Id>| {
            let mut session = TerminalSession::starting_for_test();
            session.local_pty = local_pty;
            session.launched_agent = Some(AgentKind::ClaudeCode);
            session.resume = ResumeSession::new(AgentKind::ClaudeCode, "4f9d2b1a");
            session.exited = true;
            session
        };

        let mut hidden = TerminalSession::starting_for_test();
        hidden.local_pty = Some(shell.clone());
        let pane = saved(exited(Some(agent.clone())), Some(hidden), cx);
        assert_eq!(pane.local_pty, Some(agent));
        assert_eq!(pane.local_shell, Some(shell));
        assert_eq!(pane.remote_agent, Some(AgentKind::ClaudeCode));
        assert!(pane.resume.is_some());

        let plain = saved(exited(None), None, cx);
        assert_eq!((plain.local_pty, plain.local_shell), (None, None));
        assert_eq!(plain.remote_agent, None);
        assert_eq!(plain.resume, None);
    }
}

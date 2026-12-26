//! One project's center: its own dock of terminal, editor, diff and conflict tabs. A center stays alive while
//! another project is shown, so switching projects in the sidebar switches whole tab sets.
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::dock::{BasePanelView, DockEvent, Panel};

use super::center_dock::CenterDock;
use super::*;
use crate::state::git::{ConflictRequest, DiffRequest};
use crate::state::terminal_session::TerminalSession;
use crate::terminal::panel::Reveal;
use crate::terminal::view::TerminalView;

mod agent_draft;
mod files;
mod persistence;
mod recent;
mod spawn;
mod tabs;
mod worktree_tabs;
pub(super) use tabs::TabJump;

pub(super) struct ProjectCenter {
    pub(super) host: Host,
    dock: Entity<DockArea>,
    /// Tabs we opened; pruned when the dock no longer holds them.
    terminals: Vec<Entity<TerminalPanel>>,
    diffs: Vec<Entity<DiffPanel>>,
    /// Resolver tabs; left out of the saved layout because a conflict does not outlive its
    /// merge.
    conflicts: Vec<Entity<ConflictPanel>>,
    editors: Vec<Entity<crate::ui::editor_panel::EditorPanel>>,
    /// Space the tab bar leaves free at its left end, shared with the dock's renderer.
    tab_inset: Rc<Cell<Pixels>>,
    _observer: Subscription,
    _layout: Subscription,
    focused: Option<PanelId>,
    recent_tabs: recent::RecentTabs,
    worktree_tabs: worktree_tabs::WorktreeTabs,
    pub(super) navigation: crate::state::documents::history::History,
}

impl ProjectCenter {
    pub(super) fn new(
        project: &(Host, PathBuf),
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let id = format!("center:{:?}:{:?}", project.0, project.1);
        let tab_inset = Rc::new(Cell::new(px(0.)));
        let dock = CenterDock::dock_area(id, tab_inset.clone(), window, cx);
        let host = project.0.clone();
        let project = project.clone();
        // Tabs closed from the dock (× button, exited shell) must drop out of our lists so
        // the welcome screen comes back and the last tab draws its own ×.
        let observed_project = project.clone();
        let observer = cx.observe(&dock, move |workspace, _, cx| {
            if let Some(center) = workspace.centers.get_mut(&observed_project) {
                center.prune(cx);
                center.sync_alone(cx);
            }
            workspace.sync_active_worktrees(cx);
            cx.notify();
        });
        let layout = cx.subscribe_in(&dock, window, move |workspace, _, event, window, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                let shown = workspace.shown.as_ref() == Some(&project);
                // Only a tab the user saw counts: an agent's tab opening in a hidden project is
                // not the one they left there.
                if shown && let Some(center) = workspace.centers.get_mut(&project) {
                    center.remember_shown_tab(window, cx);
                }
                workspace.save_center(&project, window, cx);
                if shown {
                    workspace.sync_git_file(cx);
                    workspace.sync_status_file(cx);
                }
            }
        });
        Self {
            host,
            dock,
            terminals: Vec::new(),
            diffs: Vec::new(),
            conflicts: Vec::new(),
            editors: Vec::new(),
            tab_inset,
            _observer: observer,
            _layout: layout,
            focused: None,
            recent_tabs: Default::default(),
            worktree_tabs: Default::default(),
            navigation: Default::default(),
        }
    }

    pub(super) fn dock(&self) -> &Entity<DockArea> {
        &self.dock
    }

    /// The cell the dock's tab bar reads its left inset from. The dock is its own view, so
    /// the workspace hands the value over through this cell rather than through render args.
    pub(super) fn set_tab_inset(&self, inset: Pixels) {
        self.tab_inset.set(inset)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.terminals.is_empty()
            && self.diffs.is_empty()
            && self.conflicts.is_empty()
            && self.editors.is_empty()
    }

    /// Forgets panels the dock has already removed.
    fn prune(&mut self, cx: &App) {
        let dock = self.dock.read(cx);
        self.terminals
            .retain(|panel| dock.panel(PanelId::from(panel.entity_id())).is_some());
        self.diffs
            .retain(|panel| dock.panel(PanelId::from(panel.entity_id())).is_some());
        self.conflicts
            .retain(|panel| dock.panel(PanelId::from(panel.entity_id())).is_some());
        self.editors
            .retain(|panel| dock.panel(PanelId::from(panel.entity_id())).is_some());
        self.worktree_tabs
            .retain_open(|tab| dock.panel(tab).is_some());
    }

    /// Notes the tab holding the keyboard, if one does, as the last focused tab.
    fn note_focus(&mut self, window: &Window, cx: &App) {
        let dock = self.dock.read(cx);
        let Some(tree) = dock.layout(DockPlacement::Center) else {
            return;
        };
        if let Some(focused) = tree.panels().find(|id| {
            dock.panel(*id)
                .is_some_and(|p| p.focus_handle(cx).contains_focused(window, cx))
        }) {
            self.focused = Some(focused);
            self.recent_tabs.activate(focused);
        }
    }

    /// Worktree paths with an open terminal here.
    pub(super) fn terminal_paths<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = PathBuf> + 'a {
        self.terminals
            .iter()
            .filter_map(|panel| panel.read(cx).cwd(cx))
    }

    /// The agents running in this project's terminal tabs, one line each, for the question a
    /// closing window asks.
    pub(super) fn running_agents(&self, cx: &App) -> Vec<SharedString> {
        self.terminals
            .iter()
            .flat_map(|panel| panel.read(cx).running_agents(cx))
            .collect()
    }

    /// Activates and focuses the terminal tab whose shell runs in `cwd`, or opens one. Tells
    /// whether a tab is now showing: `false` when no tab existed and the PTY could not be spawned.
    pub(super) fn show_terminal(&mut self, cwd: &Path, window: &mut Window, cx: &mut App) -> bool {
        self.prune(cx);
        let existing = self
            .terminals
            .iter()
            .find(|panel| panel.read(cx).cwd(cx).as_deref() == Some(cwd))
            .cloned();
        let Some(panel) = existing else {
            return self.open_terminal(Some(cwd), window, cx);
        };
        self.select(&panel, window, cx);
        // Selecting a tab the dock already displays is a no-op there, including its focus:
        // the sidebar shows this tab on selection, so by the time the Git panel asks for it
        // the shell is usually visible already and only the focus is missing.
        panel.update(cx, |panel, cx| panel.focus_active(window, cx));
        true
    }

    /// Shows the tab and pane running terminal `session`. `false` when this center has none.
    pub(super) fn reveal_session(
        &mut self,
        session: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        self.prune(cx);
        let found = self.terminals.iter().find_map(|panel| {
            let pane = panel.read(cx).pane_of(session, cx)?;
            Some((panel.clone(), pane))
        });
        let Some((panel, pane)) = found else {
            return false;
        };
        self.select(&panel, window, cx);
        panel.update(cx, |panel, cx| panel.focus_pane(pane, window, cx));
        true
    }

    /// Closes the pane running terminal `session` without asking, as `hive agent close` does
    /// for a pane an agent opened. `false` when this center has none.
    pub(super) fn close_session(
        &mut self,
        session: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        self.prune(cx);
        let found = self.terminals.iter().find_map(|panel| {
            let pane = panel.read(cx).pane_of(session, cx)?;
            Some((panel.clone(), pane))
        });
        let Some((panel, pane)) = found else {
            return false;
        };
        panel.update(cx, |panel, cx| {
            panel.close_pane(&pane, Reveal::Unprompted, window, cx)
        });
        true
    }

    /// Opens a shell in `cwd` (`None` = the user's home directory) as a new tab.
    pub(super) fn open_terminal(
        &mut self,
        cwd: Option<&Path>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let panel = TerminalPanel::open(&self.host, cwd, self.dock.downgrade(), window, cx);
        self.add(panel_handle(panel.clone()), window, cx);
        self.terminals.push(panel);
        self.sync_alone(cx);
        true
    }

    /// Opens a tab on the job `id`, which runs under its own owner with no pane showing it.
    pub(super) fn open_job(
        &mut self,
        id: hive_core::local_pty::Id,
        worktree: &Path,
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = cx.new(|cx| {
            let session = cx.new(|cx| {
                let directory = worktree.to_path_buf();
                TerminalSession::attach_local(directory.clone(), Some(directory), id, None, cx)
            });
            TerminalView::with_session(session, Some(worktree), window, cx)
        });
        let panel = TerminalPanel::open_with_view(
            &self.host,
            view,
            Reveal::Requested,
            self.dock.downgrade(),
            window,
            cx,
        );
        self.add(panel_handle(panel.clone()), window, cx);
        self.terminals.push(panel);
        self.sync_alone(cx);
    }

    /// Ends the jobs under owners of every terminal tab: the project is gone.
    pub(super) fn stop_hosted(&self, cx: &App) {
        for panel in &self.terminals {
            panel.read(cx).stop_hosted(cx);
        }
    }

    pub(super) fn open_agent(
        &mut self,
        cwd: &Path,
        launch: Option<hive_core::agent::launch::Launch>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let panel = TerminalPanel::open_with_launch(
            &self.host,
            Some(cwd),
            launch,
            Reveal::Requested,
            self.dock.downgrade(),
            window,
            cx,
        );
        self.add(panel_handle(panel.clone()), window, cx);
        self.terminals.push(panel);
        self.sync_alone(cx);
    }

    /// Activates the diff tab for `request`, or opens one.
    pub(super) fn show_diff(&mut self, request: DiffRequest, window: &mut Window, cx: &mut App) {
        self.prune(cx);
        let existing = self
            .diffs
            .iter()
            .find(|panel| panel.read(cx).review.read(cx).request.target == request.target)
            .cloned();
        if let Some(panel) = existing {
            panel.update(cx, |panel, cx| panel.reveal(request, cx));
            self.select(&panel, window, cx);
            Focusable::focus_handle(&panel, cx).focus(window, cx);
            return;
        }
        let panel = cx.new(|cx| DiffPanel::new(request, self.dock.downgrade(), window, cx));
        self.add(panel_handle(panel.clone()), window, cx);
        self.diffs.push(panel);
        self.sync_alone(cx);
    }

    /// Activates the resolver tab for `request`, or opens one.
    pub(super) fn show_conflict(
        &mut self,
        request: ConflictRequest,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.prune(cx);
        let existing = self
            .conflicts
            .iter()
            .find(|panel| panel.read(cx).conflict.read(cx).request == request)
            .cloned();
        if let Some(panel) = existing {
            self.select(&panel, window, cx);
            Focusable::focus_handle(&panel, cx).focus(window, cx);
            return;
        }
        let panel = cx.new(|cx| ConflictPanel::new(request, self.dock.downgrade(), window, cx));
        self.add(panel_handle(panel.clone()), window, cx);
        self.conflicts.push(panel);
        self.sync_alone(cx);
    }

    fn select<P: Panel>(&self, panel: &Entity<P>, window: &mut Window, cx: &mut App) {
        let id = PanelId::from(panel.entity_id());
        self.dock
            .update(cx, |dock, cx| dock.select_panel(id, window, cx));
    }

    fn add(&self, panel: Arc<dyn BasePanelView>, window: &mut Window, cx: &mut App) {
        self.dock.update(cx, |dock, cx| {
            dock.add_panel_view(panel, DockPlacement::Center, None, window, cx)
        });
    }

    /// Tells every tab whether it is the only one, so the last tab can draw its own close
    /// button (the tab bar hides it then).
    fn sync_alone(&self, cx: &mut App) {
        let alone =
            self.terminals.len() + self.diffs.len() + self.conflicts.len() + self.editors.len()
                == 1;
        for panel in &self.editors {
            panel.update(cx, |panel, cx| panel.set_alone(alone, cx));
        }
        for panel in &self.terminals {
            panel.update(cx, |panel, cx| panel.set_alone(alone, cx));
        }
        for panel in &self.diffs {
            panel.update(cx, |panel, cx| panel.set_alone(alone, cx));
        }
        for panel in &self.conflicts {
            panel.update(cx, |panel, cx| panel.set_alone(alone, cx));
        }
    }
}

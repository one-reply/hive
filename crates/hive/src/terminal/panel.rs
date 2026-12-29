//! A dock tab holding a tree of terminal panes (Orca-style tiles), with "+" (new tab) and
//! "split" toolbar buttons, ⌘D / ⌘⇧D / ⌘W for splitting and closing the active pane and
//! ⌘←/→/↑/↓ for moving focus to the pane on that side. Zoom, keyboard resizing and swapping
//! are in `arrange`, the names a user gives a tab or pane in `rename`. All shortcuts are
//! reassignable, so their bindings live in `ui::keymap`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{BasePanel, DockArea, DockEvent, Panel, PanelEvent, TabGroup};
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::component::{ActiveTheme as _, IconName, Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::pane_tree::{Direction, PaneTree};
use super::view::{TerminalView, TerminalViewEvent};
use crate::app::AppState;
use crate::ui::agent_status;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::keymap;
use crate::ui::workspace::{NewTerminal, OpenHistory, right_sidebar_toggle};
use hive_core::agent::AgentStatus;
use hive_core::host::Host;

actions!(
    terminal_panel,
    [
        SplitRight,
        SplitDown,
        ClosePane,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        ToggleZoom,
        ResizePaneLeft,
        ResizePaneRight,
        ResizePaneUp,
        ResizePaneDown,
        SwapPaneLeft,
        SwapPaneRight,
        SwapPaneUp,
        SwapPaneDown,
        RenameTab,
        RenamePane
    ]
);

mod agent_draft;
mod arrange;
mod close_guard;
mod focus;
mod persistence;
mod rename;
#[cfg(test)]
mod tests;
mod tiles;

pub(crate) use close_guard::{Ending, all_running_agents, asks_before_stopping, confirm_stopping};
pub(crate) use focus::Reveal;

/// Gap between a pane's top-right corner and its hover close button.
const PANE_CLOSE_INSET: Pixels = px(6.);
/// The room the close button takes, border included.
const PANE_CLOSE_SLOT: Pixels = px(22.);
/// A longer pane name is cut short.
const PANE_LABEL_WIDTH: Pixels = px(160.);
/// The icon in the status badge of a pane's agent. The badge is the size of the close button's
/// box and stands left of it, so hovering the pane moves neither.
const PANE_STATUS_ICON: Pixels = px(14.);
/// The focused pane among several glows inward from its edges: this far, and this strong at
/// the edge itself (a blurred inset shadow shows about half its color there).
const FOCUS_GLOW_DEPTH: Pixels = px(4.);
const FOCUS_GLOW_OPACITY: f32 = 0.32;
const FOCUS_GLOW_DURATION: std::time::Duration = std::time::Duration::from_millis(160);

pub struct TerminalPanel {
    host: Host,
    panes: PaneTree<Entity<TerminalView>>,
    /// The pane that last had focus: it is split and closed by the shortcuts and names the tab.
    active: Entity<TerminalView>,
    /// The active pane covers the tab, hiding the others.
    zoomed: bool,
    /// The user's name for the tab, shown in place of the active pane's title.
    title: Option<SharedString>,
    /// Per-pane subscriptions, dropped together with the pane.
    pane_subscriptions: HashMap<EntityId, Vec<Subscription>>,
    area: WeakEntity<DockArea>,
    group: Option<WeakEntity<TabGroup>>,
    alone: bool,
    split_sizes: HashMap<SharedString, Vec<f32>>,
    /// The dividers of each split, so that keys can move them as a drag does.
    split_states: HashMap<SharedString, (Entity<ResizableState>, Subscription)>,
    /// Why this tab comes to the front the next time the dock displays it. Whoever opens a
    /// tab for the user says so here; it is spent on the first display.
    reveal: Reveal,
    /// See [`Self::watch_agents`].
    _agents: Subscription,
}

impl TerminalPanel {
    fn layout_changed(&self, cx: &mut Context<Self>) {
        let Some(area) = self.area.upgrade() else {
            return;
        };
        // gpui-base does not forward PanelEvent::LayoutChanged to its DockArea.
        cx.defer(move |cx| area.update(cx, |_, cx| cx.emit(DockEvent::LayoutChanged)));
    }

    /// Open a panel the user asked for; its session starts the shell in the background.
    pub fn open(
        host: &Host,
        cwd: Option<&Path>,
        area: WeakEntity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        Self::open_with_launch(host, cwd, None, Reveal::Requested, area, window, cx)
    }

    /// `reveal` says whether the user asked for this tab, which decides if it takes the
    /// keyboard once the dock displays it.
    pub(crate) fn open_with_launch(
        host: &Host,
        cwd: Option<&Path>,
        launch: Option<hive_core::agent::launch::Launch>,
        reveal: Reveal,
        area: WeakEntity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let view = cx.new(|cx| TerminalView::on_host(host, (cwd, cwd), launch, true, window, cx));
        Self::open_with_view(host, view, reveal, area, window, cx)
    }

    /// A panel whose only pane is `view`.
    pub(crate) fn open_with_view(
        host: &Host,
        view: Entity<TerminalView>,
        reveal: Reveal,
        area: WeakEntity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
                host: host.clone(),
                panes: PaneTree::Leaf(view.clone()),
                active: view.clone(),
                zoomed: false,
                title: None,
                pane_subscriptions: HashMap::new(),
                area,
                group: None,
                alone: false,
                split_sizes: HashMap::new(),
                split_states: HashMap::new(),
                reveal,
                _agents: Self::watch_agents(cx),
            };
            this.watch_pane(&view, window, cx);
            this
        })
    }

    /// The agents' statuses changed: the tiles' badges and the tab's icon show them. A panel
    /// without application state has no agents to watch.
    fn watch_agents(cx: &mut Context<Self>) -> Subscription {
        match cx.try_global::<AppState>().map(|app| app.agents.clone()) {
            Some(agents) => cx.observe(&agents, |this: &mut Self, _, cx| this.notify_group(cx)),
            None => Subscription::new(|| {}),
        }
    }

    fn watch_pane(
        &mut self,
        view: &Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = view.read(cx).focus_handle().clone();
        let weak_view = view.downgrade();
        let subscriptions = vec![
            // The tab group renders this panel through `AnyView::cached`, which only re-renders when the
            // panel itself is dirty; forward the view's notifications so grid updates reach the screen.
            cx.observe(view, |_, _, cx| cx.notify()),
            cx.subscribe_in(view, window, |this, view, event, window, cx| match event {
                TerminalViewEvent::TitleChanged => this.notify_group(cx),
                TerminalViewEvent::DirectoryChanged => this.layout_changed(cx),
                TerminalViewEvent::Exited => {
                    if view.read(cx).session().read(cx).opened_for_agents() && this.host.is_local()
                    {
                        // Keep its final screen addressable and drop its saved resume.
                        this.layout_changed(cx);
                    } else if this.host.is_local() {
                        this.close_pane(view, Reveal::Unprompted, window, cx);
                    } else {
                        this.notify_group(cx);
                    }
                }
                TerminalViewEvent::StartAgent(agent, placement) => {
                    if let Some(worktree) = view.read(cx).cwd().map(Path::to_path_buf) {
                        let launch = hive_core::agent::launch::Launch::New(*agent);
                        match placement {
                            crate::state::terminal_session::AgentPlacement::CurrentPane => {
                                view.update(cx, |view, cx| view.start_agent(launch, window, cx));
                                this.focus_pane(view.clone(), window, cx);
                            }
                            crate::state::terminal_session::AgentPlacement::Below => {
                                this.split_agent(view.clone(), &worktree, launch, window, cx);
                            }
                        }
                    }
                }
            }),
            // `focus_in`, so that typing in the pane's find bar makes it the active one too.
            cx.on_focus_in(&focus_handle, window, move |this, _, cx| {
                if let Some(view) = weak_view.upgrade() {
                    this.activate(view);
                    this.select_workspace(cx);
                    this.notify_group(cx);
                }
                this.layout_changed(cx);
            }),
        ];
        self.pane_subscriptions
            .insert(view.entity_id(), subscriptions);
    }

    /// The status of the agent in pane `view`, as the last poll saw it.
    fn pane_agent_status(view: &Entity<TerminalView>, cx: &App) -> Option<AgentStatus> {
        let session = view.read(cx).session().entity_id();
        let agents = cx.try_global::<AppState>()?.agents.read(cx);
        agents.agent(session).map(|agent| agent.display_status())
    }

    /// The status that speaks for the agents in this tab's panes, which its tab shows;
    /// idle when no pane runs one.
    pub(crate) fn agent_status(&self, cx: &App) -> AgentStatus {
        let mut statuses = Vec::new();
        self.panes
            .for_each(&mut |view| statuses.extend(Self::pane_agent_status(view, cx)));
        agent_status::foremost(statuses)
    }

    pub fn cwd(&self, cx: &App) -> Option<PathBuf> {
        self.active.read(cx).cwd().map(Path::to_path_buf)
    }

    /// The tab bar reads titles on render; make sure it renders.
    fn notify_group(&self, cx: &mut Context<Self>) {
        if let Some(group) = self.group.as_ref().and_then(|g| g.upgrade()) {
            group.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    /// Moves keyboard focus into the pane that last had it. The dock focuses a tab only when
    /// it becomes active, so callers that show an already active tab call this themselves.
    pub(crate) fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.active.read(cx).focus_handle().clone();
        handle.focus(window, cx);
    }

    /// The pane whose terminal session is `session`, if this tab holds it.
    pub(crate) fn pane_of(&self, session: EntityId, cx: &App) -> Option<Entity<TerminalView>> {
        self.panes
            .find(&|view: &Entity<TerminalView>| view.read(cx).session().entity_id() == session)
            .cloned()
    }

    /// The pane the shortcuts act on from now; another pane than the zoomed one ends the zoom.
    fn activate(&mut self, view: Entity<TerminalView>) {
        self.zoomed &= view == self.active;
        self.active = view;
    }

    /// Makes `view` the active pane and moves keyboard focus into it.
    pub(crate) fn focus_pane(
        &mut self,
        view: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(view);
        self.focus_active(window, cx);
        self.notify_group(cx);
        self.layout_changed(cx);
    }

    /// Moves focus to the pane next to the active one on the `direction` side; at the edge of
    /// the tab it stays where it is.
    fn focus_neighbor(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sizes = |split: &PaneTree<Entity<TerminalView>>| self.split_sizes_of(split);
        let Some(neighbor) = self
            .panes
            .neighbor(&self.active, direction, &sizes)
            .cloned()
        else {
            return;
        };
        self.focus_pane(neighbor, window, cx);
    }

    /// The sizes the user dragged a split's children to; `None` until a split is resized.
    fn split_sizes_of(&self, split: &PaneTree<Entity<TerminalView>>) -> Option<Vec<f32>> {
        let PaneTree::Split { key, children, .. } = split else {
            return None;
        };
        self.split_sizes
            .get(&Self::split_id(*key, children.len()))
            .cloned()
    }

    /// Split the active pane: a new shell in the same cwd lands after it along `axis`.
    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.cwd(cx);
        let view = cx.new(|cx| {
            TerminalView::on_host(
                &self.host,
                (cwd.as_deref(), cwd.as_deref()),
                None,
                true,
                window,
                cx,
            )
        });
        self.insert_pane(view, axis, window, cx);
    }

    fn insert_pane(
        &mut self,
        view: Entity<TerminalView>,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_pane(&view, window, cx);
        self.panes.split(&self.active, view.clone(), axis);
        self.zoomed = false;
        self.active = view;
        self.focus_active(window, cx);
        self.notify_group(cx);
        self.layout_changed(cx);
    }

    /// Close one pane; closing the last one closes the tab. `reveal` says whether the user
    /// closed it: the pane that takes its place gets the keyboard then, or when the keyboard
    /// was in the closed pane, and never from a field the user is typing in elsewhere.
    pub(crate) fn close_pane(
        &mut self,
        view: &Entity<TerminalView>,
        reveal: Reveal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        view.read(cx).stop_hosted(cx);
        if let PaneTree::Leaf(only) = &self.panes {
            // A pane that ended while its close was being confirmed is already gone, and the
            // pane left alone in the tab is not the one the user asked to close.
            if only == view {
                self.close(reveal, window, cx);
            }
            return;
        }
        let keyboard_was_here = view.read(cx).focus_handle().contains_focused(window, cx);
        let Some(neighbor) = self.panes.remove(view) else {
            return;
        };
        self.pane_subscriptions.remove(&view.entity_id());
        if matches!(self.panes, PaneTree::Leaf(_)) {
            self.zoomed = false;
        }
        if self.active == *view {
            self.activate(neighbor);
            if focus::takes_focus(reveal, keyboard_was_here) {
                self.focus_active(window, cx);
            }
        }
        self.notify_group(cx);
        self.layout_changed(cx);
    }

    /// Ends the jobs of this tab's panes that run under owners.
    pub(crate) fn stop_hosted(&self, cx: &App) {
        self.panes
            .for_each(&mut |view| view.read(cx).stop_hosted(cx));
    }

    /// Remove this tab. Goes through the dock, not the tab group, so the last
    /// terminal can be closed too (the group refuses to empty itself). The tab the group
    /// shows next gets the keyboard by the same rule as a pane's neighbor.
    fn close(&mut self, reveal: Reveal, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_hosted(cx);
        let Some(area) = self.area.upgrade() else {
            return;
        };
        let me = cx.entity();
        let group = self.group.clone();
        let hands_keyboard_on = focus::takes_focus(reveal, self.holds_focus(window, cx));
        // We are inside our own `update` (click handler / event subscription); the dock
        // reads the panel while removing it, so run the removal after this update ends.
        window.defer(cx, move |window, cx| {
            area.update(cx, |area, cx| area.remove_panel(me, window, cx));
            if hands_keyboard_on {
                Self::focus_successor(group, window, cx);
            }
        });
    }

    /// The workspace tells us when we are the only terminal in the dock: the tab bar then
    /// hides its own close button, so we draw one. (Reading the tab group here is not an
    /// option: `title_suffix` runs inside the group's render, while it is leased.)
    pub fn set_alone(&mut self, alone: bool, cx: &mut Context<Self>) {
        if self.alone != alone {
            self.alone = alone;
            self.notify_group(cx);
        }
    }

    fn select_workspace(&self, cx: &mut Context<Self>) {
        let Some(path) = self.cwd(cx) else {
            return;
        };
        let host = self.host.clone();
        let git = AppState::get(cx).git.clone();
        cx.defer(move |cx| git.update(cx, |g, cx| g.activate_path(&host, &path, cx)));
    }

    /// Let Workspace own new tabs so close tracking includes every terminal.
    fn open_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.dispatch_action(Box::new(NewTerminal), cx);
    }
}

impl EventEmitter<PanelEvent> for TerminalPanel {}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.active.read(cx).focus_handle().clone()
    }
}

impl BasePanel for TerminalPanel {
    fn panel_name(&self) -> &'static str {
        "TerminalPanel"
    }

    /// The dock reports every display of this tab, asked for or not: a tab closing on its
    /// own displays its neighbor. A click on a tab needs nothing here, the dock focuses it.
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        let reveal = std::mem::replace(&mut self.reveal, Reveal::Unprompted);
        if focus::takes_focus(reveal, self.group_holds_focus(window, cx)) {
            self.select_workspace(cx);
            self.focus_active(window, cx);
        }
    }

    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, _: &mut Context<Self>) {
        self.group = Some(group);
    }
}

impl Panel for TerminalPanel {
    /// A plain name while the tab bar draws its own close button; `None` when we are the
    /// last tab, so the bar renders [`Panel::title`] with our own "×" inside the tab instead.
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        (!self.alone).then(|| self.tab_title(cx).into())
    }

    fn title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close_hover = Hover::new("terminal-close", window, cx);
        let title = self.tab_title(cx);
        h_flex()
            .gap_2()
            .items_center()
            .when(self.active.read(cx).exited(cx), |d| d.opacity(0.6))
            .child(title)
            .when(self.alone, |this| {
                this.child(
                    Button::new("terminal-close")
                        .cursor_pointer()
                        .icon(IconName::Close)
                        .xsmall()
                        .tooltip("Close terminal")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.request_close_tab(window, cx)),
                        )
                        .smooth_hover(ButtonLook::Ghost, &close_hover, cx),
                )
            })
    }

    /// "+" and the split buttons; the right-sidebar toggle joins them while that sidebar is
    /// closed, so it keeps its place in the window's top-right corner.
    fn toolbar_buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Vec<Button>> {
        let mut buttons = vec![
            Button::new("terminal-new")
                .cursor_pointer()
                .icon(IconName::Plus)
                .tooltip("New terminal tab")
                .on_click(cx.listener(|this, _, window, cx| this.open_tab(window, cx))),
            Button::new("terminal-split-right")
                .cursor_pointer()
                .icon(Lucide::SquareSplitHorizontal)
                .tooltip_with_action("Split right", &SplitRight, Some(keymap::TERMINAL_CONTEXT))
                .on_click(
                    cx.listener(|this, _, window, cx| this.split(Axis::Horizontal, window, cx)),
                ),
            Button::new("terminal-split-down")
                .cursor_pointer()
                .icon(Lucide::SquareSplitVertical)
                .tooltip_with_action("Split down", &SplitDown, Some(keymap::TERMINAL_CONTEXT))
                .on_click(
                    cx.listener(|this, _, window, cx| this.split(Axis::Vertical, window, cx)),
                ),
        ];
        if self.zoomed {
            // Also the sign that other panes are hidden behind this one.
            buttons.push(
                Button::new("terminal-unzoom")
                    .cursor_pointer()
                    .selected(true)
                    .icon(Lucide::Minimize2)
                    .tooltip_with_action("Unzoom pane", &ToggleZoom, Some(keymap::TERMINAL_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_zoom(window, cx))),
            );
        }
        if self.host.is_local() {
            buttons.push(
                Button::new("terminal-history")
                    .cursor_pointer()
                    .icon(Lucide::MessagesSquare)
                    .tooltip_with_action(
                        "Conversation history",
                        &OpenHistory,
                        Some(keymap::CONTEXT),
                    )
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenHistory), cx)),
            );
        }
        if !AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .git_panel_open
        {
            buttons.push(right_sidebar_toggle());
        }
        Some(buttons)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_split_states(cx);
        let panes = if self.zoomed {
            self.render_leaf(&self.active, window, cx)
        } else {
            self.render_pane(&self.panes, window, cx)
        };
        Self::arrange_actions(div(), cx)
            .size_full()
            .key_context(keymap::TERMINAL_CONTEXT)
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(Axis::Horizontal, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SplitDown, window, cx| {
                    this.split(Axis::Vertical, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                let active = this.active.clone();
                this.request_close_pane(active, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, window, cx| {
                this.focus_neighbor(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneRight, window, cx| {
                this.focus_neighbor(Direction::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, window, cx| {
                this.focus_neighbor(Direction::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneDown, window, cx| {
                this.focus_neighbor(Direction::Down, window, cx)
            }))
            .child(panes)
    }
}

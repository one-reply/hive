//! Main window layout: TitleBar | Sidebar + center | StatusBar.
//! The center shows the selected project's own `DockArea` of terminal and diff tabs
//! (`ProjectCenter`); every project keeps its tabs while another one is shown.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{DockArea, DockPlacement, PanelId, panel_handle};
use gpui_kit::component::{
    ActiveTheme as _, Icon, InteractiveElementExt as _, Sizable as _, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::host::Host;
use hive_core::settings::clamp_sidebar_width;

use crate::app::AppState;
use crate::state::agents::{AgentSession, AgentsEvent};
use crate::state::attention_queue::{Waiter, interrupts};
use crate::state::files::SearchMode;
use crate::state::pipelines::{RunWaits, Waiting};
use crate::state::projects::Projects;
use crate::terminal::TerminalPanel;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::sidebar::Sidebar;
use crate::ui::status_bar::StatusBarView;
use crate::ui::{conflict_panel::ConflictPanel, diff_panel::DiffPanel, git_panel::GitPanel};
use crate::ui::{keymap, theme};
use hive_core::agent::AgentStatus;
use hive_core::projects::{Project, Target, Worktree};
use switcher::attention::Attention;

mod center;
mod center_dock;
mod commands;
pub(crate) mod exit_guard;
mod files;
mod git;
pub(crate) mod history;
mod jobs;
mod persistence;
mod pipelines;
mod project_center;
mod right_tab;
pub(crate) mod switcher;
mod tab_keys;

use crate::state::store::SaveError;
pub(crate) use git::right_sidebar_toggle;
use gpui_kit::component::{WindowExt as _, notification::Notification};
pub(crate) use pipelines::{PipelinesOverview, task_key_bindings};
use project_center::ProjectCenter;
use right_tab::{RightTab, RightTabs};
pub(crate) use tab_keys::{
    GoToLastTab, GoToTab1, GoToTab2, GoToTab3, GoToTab4, GoToTab5, GoToTab6, GoToTab7, GoToTab8,
    NextTab, PreviousTab,
};

// Bound in `ui::keymap`, where the user can reassign them.
actions!(
    workspace,
    [
        ShowCommands,
        QuickSwitch,
        ShowAttention,
        NextWaiting,
        OpenHistory,
        NewTerminal,
        ToggleSidebar,
        ToggleGitPanel,
        TogglePipelines,
        ShowGitPanel,
        ShowFilesPanel
    ]
);

pub struct Workspace {
    focus: FocusHandle,
    sidebar: Entity<Sidebar>,
    sidebar_open: bool,
    drawers_moving: bool,
    /// Live width while dragging; written to the `Store` once the drag ends.
    sidebar_width: Pixels,
    /// The resize handle is held down; the next mouse-up persists `sidebar_width`.
    resizing_sidebar: bool,
    /// Mirrors `window.is_fullscreen()`; the title slides into the traffic lights' space.
    fullscreen: bool,
    /// Set by the first fullscreen change, so the title doesn't slide on launch.
    fullscreen_animate: bool,
    status_bar: Entity<StatusBarView>,
    projects: Entity<Projects>,
    /// One center per project path, created on first use and dropped with the project.
    centers: HashMap<(Host, PathBuf), ProjectCenter>,
    /// The project whose center fills the window; `None` shows the welcome screen.
    shown: Option<(Host, PathBuf)>,
    pipeline_panels: HashMap<(Host, PathBuf), pipelines::PanelSlot>,
    git_panel: Entity<GitPanel>,
    /// The Files panel of the selected worktree, one of `files_panels`.
    files_panel: Entity<crate::ui::files_panel::FilesPanel>,
    /// One Files panel per worktree visited this session, so each keeps its tree, scroll
    /// and search; `None` is the panel shown while nothing is selected.
    files_panels: HashMap<Option<Target>, files::WorktreeFiles>,
    /// The right sidebar's tab in the worktrees that are not shown.
    right_tabs: RightTabs,
    git_open: bool,
    git_width: Pixels,
    resizing_git: bool,
    last_selection: Option<(Host, PathBuf)>,
    _observers: Vec<Subscription>,
    /// Left button went down on the tab-bar band; the next mouse move drags the window.
    should_move: bool,
}

/// Height of the band at the top of the center column that behaves like a title bar. Equals the
/// center tab bar, which is as tall as gpui-component's default `Tab`, so the bottom lines of
/// the title bar, the tab bar and the right sidebar's header form one line.
const TAB_BAR_HEIGHT: Pixels = px(32.);
/// Grab area straddling the sidebar's right border.
const RESIZE_HANDLE_WIDTH: Pixels = px(6.);
/// `TitleBar`'s left padding that clears the macOS traffic lights.
const TRAFFIC_LIGHTS_INSET: Pixels = px(80.);
/// Width of the sidebar toggle in the collapsed title bar, after the inset.
const COLLAPSED_TITLE_CONTENT_WIDTH: Pixels = px(32.);
/// Left padding `TitleBar` adds on its own in fullscreen, where the traffic lights are hidden.
const FULLSCREEN_INSET: Pixels = px(12.);
const TITLE_INSET_DURATION: Duration = Duration::from_millis(200);

/// The id of agent `session`'s attention notification: a newer report replaces the older one.
fn attention_notice_key(session: EntityId) -> (&'static str, u64) {
    ("agent", session.as_u64())
}

/// The id of pipeline `run`'s notification: its next gate or failure replaces the older one.
fn run_notice_key(run: u64) -> (&'static str, u64) {
    ("pipeline-run", run)
}

/// Shows whoever is next in the attention queue; with nobody waiting, the empty list says so.
fn show_next_waiting(window: &mut Window, cx: &mut App) {
    let app = AppState::get(cx);
    let (agents, pipelines) = (app.agents.clone(), app.pipelines.clone());
    match app.attention.clone().update(cx, |queue, _| queue.advance()) {
        Some(Waiter::Session(session)) => {
            agents.update(cx, |agents, cx| agents.reveal(session, cx))
        }
        Some(Waiter::Run(run)) => pipelines.update(cx, |pipelines, cx| pipelines.reveal(run, cx)),
        None => switcher::open(true, window, cx),
    }
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.on_window_should_close(cx, |window, cx| {
            if exit_guard::closes_at_once(window, cx) {
                return true;
            }
            exit_guard::close_window(window, cx);
            false
        });
        let app = AppState::get(cx);
        let (store, projects, agents) =
            (app.store.clone(), app.projects.clone(), app.agents.clone());
        let updates = app.updates.clone();
        let sidebar_width = px(store.read(cx).state.settings.sidebar_width());
        let git_width = px(store.read(cx).state.settings.git_panel_width());
        let git_open = store.read(cx).state.settings.git_panel_open;

        let release_store = store.clone();
        window.defer(cx, move |window, cx| {
            crate::ui::update_available::sync(window, cx);
            if release_store.update(cx, |store, cx| store.take_release_notes(cx)) {
                crate::ui::release_notes::show(window, cx);
            }
        });

        if let Some(notice) = &store.read(cx).notice {
            let notice = notice.clone();
            // It may say that nothing this session does is saved: it stays until dismissed.
            window.defer(cx, move |window, cx| {
                window.push_notification(
                    Notification::error(notice)
                        .title("State recovery")
                        .autohide(false),
                    cx,
                );
            });
        }
        let pipeline_runs = AppState::get(cx).pipelines.clone();
        let mut observers = vec![
            cx.subscribe_in(
                &pipeline_runs,
                window,
                |this, _, event: &crate::state::pipelines::RevealRun, window, cx| {
                    this.show_pipeline_run(event.0, None, window, cx)
                },
            ),
            cx.subscribe_in(
                &pipeline_runs,
                window,
                |this, _, event: &crate::state::pipelines::RevealDraft, window, cx| {
                    this.show_pipeline_draft(&event.0, &event.1, window, cx)
                },
            ),
            cx.subscribe_in(
                &pipeline_runs,
                window,
                |_, pipelines, event: &RunWaits, window, cx| {
                    let settings = &AppState::get(cx).store.read(cx).state.settings;
                    let asks = matches!(event.reason, Waiting::Gate(_) | Waiting::Failed(_));
                    if asks && settings.agent_sound {
                        window.play_system_bell();
                    }
                    if !settings.agent_notifications {
                        return;
                    }
                    let Some((title, body)) = pipelines.read(cx).notice(event, cx) else {
                        return;
                    };
                    let notification = match event.reason {
                        Waiting::Gate(_) | Waiting::Slow { .. } | Waiting::PlanAutoApproved => {
                            Notification::info(body)
                        }
                        Waiting::Failed(_) => Notification::error(body),
                    };
                    let run = event.run;
                    let pipelines = pipelines.clone();
                    window.push_notification(
                        notification
                            .title(title)
                            .id1::<RunWaits>(run_notice_key(run))
                            .system()
                            .on_click(move |_, _, cx| {
                                pipelines.update(cx, |pipelines, cx| pipelines.reveal(run, cx))
                            }),
                        cx,
                    );
                },
            ),
            cx.observe_in(&updates, window, |_, _, window, cx| {
                crate::ui::update_available::sync(window, cx);
            }),
            cx.subscribe_in(&store, window, |_, _, error: &SaveError, window, cx| {
                window.push_notification(
                    Notification::error(error.0.clone()).title("Could not save state"),
                    cx,
                );
            }),
            cx.observe_in(&projects, window, |this, _, window, cx| {
                this.sync_right_sidebar(window, cx);
                this.sync_selection(window, cx)
            }),
            cx.subscribe_in(&agents, window, |this, _, event, window, cx| match event {
                AgentsEvent::Reveal(session) => this.reveal_session(*session, window, cx),
                AgentsEvent::Launch(host, path, launch) => {
                    if let Some(project) = this.project_of(host, path, cx) {
                        this.shown = Some(project.clone());
                        this.restore_dock(window, cx);
                        this.center(&project, window, cx).open_agent(
                            path,
                            launch.clone(),
                            window,
                            cx,
                        );
                        this.sync_active_worktrees(cx);
                        this.save_center(&project, window, cx);
                        cx.notify();
                    } else if let Some(task) = launch
                        .as_ref()
                        .and_then(hive_core::agent::launch::Launch::task)
                    {
                        // The worktree exists but no scan lists it yet: keep what was typed.
                        cx.write_to_clipboard(ClipboardItem::new_string(task.to_owned()));
                        window.push_notification(
                            Notification::warning(
                                "The new worktree is not listed yet, so its agent did not start. \
                                 The task is on the clipboard.",
                            ),
                            cx,
                        );
                    }
                }
                // Each worktree's Files marks the files its agents change.
                AgentsEvent::Touched { .. } => {}
                AgentsEvent::Spawn(request) => {
                    let project = this.project_of(&request.host, &request.worktree, cx);
                    let session = match project {
                        Some(project) => {
                            let session = this
                                .center(&project, window, cx)
                                .spawn_agent(request, window, cx);
                            this.sync_active_worktrees(cx);
                            this.save_center(&project, window, cx);
                            cx.notify();
                            Ok(session)
                        }
                        None => Err("The caller's project is no longer open in Hive".to_owned()),
                    };
                    let name = request.name.clone();
                    AppState::get(cx)
                        .agents
                        .clone()
                        .update(cx, |agents, cx| agents.started(&name, session, cx));
                }
                AgentsEvent::Close(session) => {
                    let project = this.centers.iter_mut().find_map(|(project, center)| {
                        center
                            .close_session(*session, window, cx)
                            .then(|| project.clone())
                    });
                    if let Some(project) = project {
                        this.sync_active_worktrees(cx);
                        this.save_center(&project, window, cx);
                        cx.notify();
                    }
                }
                AgentsEvent::Attention(session, status) => {
                    let app = AppState::get(cx);
                    let session = *session;
                    let step = app.pipelines.read(cx).ticket_for_session(session).is_some();
                    // A turn that ran to its end waits in the attention queue without a word.
                    if !interrupts(*status, step) {
                        return;
                    }
                    let settings = &app.store.read(cx).state.settings;
                    if settings.agent_sound {
                        window.play_system_bell();
                    }
                    if !settings.agent_notifications {
                        return;
                    }
                    let agents = app.agents.clone();
                    let (title, body) = this.attention_text(session, *status, cx);
                    window.push_notification(
                        Notification::info(body)
                            .title(title)
                            .id1::<AgentsEvent>(attention_notice_key(session))
                            .system()
                            .on_click(move |_, _, cx| {
                                agents.update(cx, |agents, cx| agents.reveal(session, cx))
                            }),
                        cx,
                    );
                }
            }),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    gpui_kit::base::apply_system_reduce_motion(cx);
                }
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::sync_system_appearance(window, cx)
            }),
            // Entering or leaving fullscreen resizes the window; there is no dedicated event.
            cx.observe_window_bounds(window, |this, window, cx| {
                crate::window_frame::remember(window, cx);
                let fullscreen = window.is_fullscreen();
                if this.fullscreen != fullscreen {
                    this.fullscreen = fullscreen;
                    this.fullscreen_animate = true;
                    cx.notify();
                }
            }),
        ];

        observers.extend(Self::watch_jobs(window, cx));

        let target = projects.read(cx).target();
        let shown_files = files::WorktreeFiles::new(target.clone(), window, cx);
        let files_panel = shown_files.panel();
        let workspace = cx.weak_entity();
        let mut this = Self {
            focus: cx.focus_handle(),
            sidebar: cx.new(Sidebar::new),
            sidebar_open: true,
            drawers_moving: false,
            sidebar_width,
            resizing_sidebar: false,
            fullscreen: window.is_fullscreen(),
            fullscreen_animate: false,
            status_bar: cx.new(|cx| StatusBarView::new(workspace, cx)),
            projects,
            centers: HashMap::new(),
            pipeline_panels: HashMap::new(),
            shown: None,
            git_panel: cx.new(|cx| GitPanel::new(window, cx)),
            files_panel,
            files_panels: HashMap::from([(target, shown_files)]),
            right_tabs: RightTabs::default(),
            git_open,
            git_width,
            resizing_git: false,
            last_selection: None,
            _observers: observers,
            should_move: false,
        };
        this.watch_git(window, cx);
        this.watch_files(window, cx);
        this.sync_selection(window, cx);
        this
    }

    /// The selected project and the folder terminals open in: its selected worktree, or the
    /// project folder itself when it is not a git repository.
    fn selected_target(&self, cx: &App) -> Option<((Host, PathBuf), PathBuf)> {
        let target = self.projects.read(cx).target()?;
        Some(((target.host, target.project), target.path))
    }

    /// Show the selected project's center with the tab its selected worktree showed last, or
    /// with that worktree's terminal: an existing tab for that path, or a new one.
    fn sync_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_removed_centers(cx);
        let Some((project, cwd)) = self.selected_target(cx) else {
            self.last_selection = None;
            self.shown = None;
            cx.notify();
            return;
        };
        let selection = (project.0.clone(), cwd.clone());
        if self.last_selection.as_ref() == Some(&selection) && self.shown.as_ref() == Some(&project)
        {
            return;
        }
        self.last_selection = Some(selection);
        self.shown = Some(project.clone());
        let restore = !self.centers.contains_key(&project)
            && self
                .saved_center(&project, cx)
                .is_some_and(|saved| saved.worktree.as_ref() == Some(&cwd));
        let panel = self.open_pipeline_panel();
        let center = self.center(&project, window, cx);
        if !restore && panel.is_none() {
            center.show_worktree(&cwd, window, cx);
        }
        if let Some(panel) = panel {
            panel.read(cx).focus.clone().focus(window, cx);
        }
        self.sync_active_worktrees(cx);
        self.save_center(&project, window, cx);
        cx.notify();
    }

    /// The open project that is, or holds the worktree, `path` on `host`.
    fn project_of(&self, host: &Host, path: &std::path::Path, cx: &App) -> Option<(Host, PathBuf)> {
        self.projects
            .read(cx)
            .owner(host, path)
            .map(|project| (project.host.clone(), project.path.clone()))
    }

    /// Shows the project, tab and pane running terminal `session`, wherever it is.
    fn reveal_session(&mut self, session: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        // The agent is seen now, however the user got here: its notification would only be stale.
        window.remove_notification1::<AgentsEvent>(attention_notice_key(session), cx);
        if let Some(ticket) = AppState::get(cx)
            .pipelines
            .read(cx)
            .ticket_for_session(session)
        {
            self.show_pipeline_run(ticket.run, Some(ticket), window, cx);
            return;
        }
        self.select_place_of(session, cx);
        let project = self.centers.iter_mut().find_map(|(project, center)| {
            center
                .reveal_session(session, window, cx)
                .then(|| project.clone())
        });
        if let Some(project) = project {
            if let Some(slot) = self.pipeline_panels.get_mut(&project) {
                slot.hide_for_reveal();
            }
            self.shown = Some(project);
            cx.notify();
        }
    }

    /// The open project, its listed worktree (none for a plain folder) and the agent of
    /// terminal `session`.
    fn place_of(
        &self,
        session: EntityId,
        cx: &App,
    ) -> Option<(Project, Option<Worktree>, AgentSession)> {
        let agents = AppState::get(cx).agents.read(cx);
        let ((host, path), agent) = agents.all().find(|(_, agent)| agent.session == session)?;
        let (_, project) = self.project_of(host, path, cx)?;
        let project = self.projects.read(cx).project(host, &project)?.clone();
        let worktree = project.worktrees.iter().find(|w| w.path == *path).cloned();
        Some((project, worktree, agent.clone()))
    }

    /// Selects the project and worktree of `session`, so the sidebar follows a reveal that did
    /// not start there (a system notification). `last_selection` goes first: the selection's
    /// `sync_selection` then keeps the revealed tab instead of showing the worktree's first one.
    fn select_place_of(&mut self, session: EntityId, cx: &mut Context<Self>) {
        let Some((project, worktree, _)) = self.place_of(session, cx) else {
            return;
        };
        let worktree = worktree.map(|worktree| worktree.path);
        let cwd = worktree.clone().unwrap_or_else(|| project.path.clone());
        self.last_selection = Some((project.host.clone(), cwd));
        self.shown = Some((project.host.clone(), project.path.clone()));
        self.projects.update(cx, |projects, cx| {
            projects.select(&project.host, &project.path, worktree.as_deref(), cx)
        });
    }

    /// Title and body of the notification that agent `session` reported `status`.
    fn attention_text(&self, session: EntityId, status: AgentStatus, cx: &App) -> (String, String) {
        match self.place_of(session, cx) {
            Some((project, worktree, agent)) => {
                Attention::new(&project, worktree.as_ref(), &agent).notification(status)
            }
            None => (
                "Agent needs attention".to_owned(),
                status.label().to_owned(),
            ),
        }
    }

    /// A project removed from the sidebar takes its tabs (and their shells) with it.
    fn drop_removed_centers(&mut self, cx: &App) {
        let projects = self.projects.read(cx);
        self.pipeline_panels
            .retain(|(host, path), _| projects.project(host, path).is_some());
        self.centers.retain(|(host, path), center| {
            let kept = projects.project(host, path).is_some();
            if !kept {
                center.stop_hosted(cx);
            }
            kept
        });
    }

    /// The project's center, created on first use.
    fn center(
        &mut self,
        project: &(Host, PathBuf),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> &mut ProjectCenter {
        let saved = (!self.centers.contains_key(project))
            .then(|| self.saved_center(project, cx))
            .flatten();
        self.centers.entry(project.clone()).or_insert_with(|| {
            let mut center = ProjectCenter::new(project, window, cx);
            if let Some(saved) = saved {
                center.restore(&saved, window, cx);
            }
            center
        })
    }

    /// Lets `band` drag and double-click-zoom the window the way `TitleBar` does, for the
    /// part of it where `in_band` holds: mouse-down only arms the move, the first mouse-move
    /// starts it, so clicks on buttons inside the band still work. Elements that must not drag
    /// the window (tabs) stop mouse-down propagation themselves.
    fn window_drag_band(
        &self,
        band: Stateful<Div>,
        in_band: impl Fn(Point<Pixels>) -> bool + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        band.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, _| {
                this.should_move = in_band(event.position)
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.should_move = false),
        )
        .on_mouse_move(cx.listener(|this, _, window, _| {
            if this.should_move {
                this.should_move = false;
                window.start_window_move();
            }
        }))
        .on_double_click(move |event, window, _| {
            if in_band(event.position()) {
                window.titlebar_double_click();
            }
        })
    }

    fn shown_center(&self) -> Option<&ProjectCenter> {
        self.shown.as_ref().and_then(|path| self.centers.get(path))
    }

    /// Gives the status bar the editor tab on screen, whose file controls it shows.
    fn sync_status_file(&self, cx: &mut Context<Self>) {
        let editor = self
            .shown_center()
            .and_then(|center| center.shown_editor(cx));
        self.status_bar
            .update(cx, |status_bar, cx| status_bar.set_editor(editor, cx));
    }

    /// Worktrees with an open terminal in any project get a lit status dot in the sidebar.
    fn sync_active_worktrees(&self, cx: &mut Context<Self>) {
        let paths: HashSet<(Host, PathBuf)> = self
            .centers
            .values()
            .flat_map(|center| {
                center
                    .terminal_paths(cx)
                    .map(|path| (center.host.clone(), path))
            })
            .collect();
        self.projects
            .update(cx, |projects, cx| projects.set_active(paths, cx));
    }

    /// Opens another terminal tab in the selected worktree. Terminals belong to a project,
    /// so this does nothing while no project is selected.
    fn new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let Some((project, cwd)) = self.selected_target(cx) else {
            return;
        };
        self.shown = Some(project.clone());
        self.restore_dock(window, cx);
        self.center(&project, window, cx)
            .open_terminal(Some(&cwd), window, cx);
        self.sync_active_worktrees(cx);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    /// Width of the title bar once the sidebar is collapsed: the traffic lights' inset (gone
    /// in fullscreen, where `TitleBar` pads by `FULLSCREEN_INSET` instead) plus its content.
    fn collapsed_title_width(&self) -> Pixels {
        let inset = if self.fullscreen {
            FULLSCREEN_INSET
        } else {
            TRAFFIC_LIGHTS_INSET
        };
        inset + COLLAPSED_TITLE_CONTENT_WIDTH
    }

    /// Slides the title from the traffic lights' inset to the left edge on entering fullscreen;
    /// `TitleBar` alone would jump. Leaving fullscreen snaps it back at once: macOS draws no
    /// frames during its exit transition, so a slide would freeze under the traffic lights.
    fn animate_title_inset(&self, title_bar: TitleBar) -> AnyElement {
        if !(self.fullscreen && self.fullscreen_animate) {
            return title_bar.into_any_element();
        }
        // In fullscreen `TitleBar` pads its content by `FULLSCREEN_INSET` itself.
        let from = TRAFFIC_LIGHTS_INSET - FULLSCREEN_INSET;
        title_bar
            .with_animation(
                "title-inset",
                Animation::new(TITLE_INSET_DURATION).with_easing(ease_in_out),
                move |bar, t| bar.pl(from * (1. - t)),
            )
            .into_any_element()
    }

    fn finish_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.resizing_sidebar) {
            return;
        }
        let width = f32::from(self.sidebar_width);
        AppState::get(cx).store.clone().update(cx, |store, cx| {
            if store.state.settings.sidebar_width() != width {
                store.set_sidebar_width(width, cx);
            }
        });
    }

    /// Invisible band over the sidebar's right border that drags its width. Mouse-up is caught
    /// both on and off the band because the pointer usually leaves it while dragging.
    fn render_sidebar_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("sidebar-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left(self.sidebar_width - RESIZE_HANDLE_WIDTH / 2.)
            .w(RESIZE_HANDLE_WIDTH)
            .occlude()
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.resizing_sidebar = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_sidebar_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_sidebar_resize(cx)),
            )
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| SidebarResize))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SidebarResize>, _, cx| {
                    // The sidebar starts at the window's left edge, so the pointer's x is its width.
                    let width = px(clamp_sidebar_width(f32::from(event.event.position.x)));
                    if width != this.sidebar_width {
                        this.sidebar_width = width;
                        cx.notify();
                    }
                }),
            )
    }
}

fn workspace_in(window: &Window, cx: &App) -> Option<Entity<Workspace>> {
    window
        .root::<gpui_kit::base::Root>()
        .flatten()
        .and_then(|root| root.read(cx).view().clone().downcast::<Workspace>().ok())
}

/// The center still lays out each frame while its PTYs wait for the final column count.
pub(crate) fn drawers_moving(window: &Window, cx: &App) -> bool {
    workspace_in(window, cx).is_some_and(|workspace| workspace.read(cx).drawers_moving)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The welcome screen has no focused input or panel to route workspace actions through.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        // A switched project or a closed tab re-renders the workspace; the bar follows it.
        self.sync_status_file(cx);
        let toggle_hover = Hover::new("toggle-sidebar", window, cx);
        let bg = cx.theme().background;
        let open = self.sidebar_open;
        // The toggle keeps a fixed slot in both states, so it does not jump when the sidebar
        // collapses and the center's tab bar starts right after it.
        let sidebar_border = cx.theme().sidebar_border;
        // Open, the title bar draws the sidebar border over the tab bar's first column, where
        // the center dock tucks the first tab's left border so the two don't double up.
        let title_bar = TitleBar::new()
            .h(TAB_BAR_HEIGHT)
            .bg(bg)
            .when(open, |bar| bar.border_r_1().border_color(sidebar_border))
            .child(
                h_flex()
                    .pr_2()
                    .w(COLLAPSED_TITLE_CONTENT_WIDTH)
                    .flex_none()
                    .child(
                        Button::new("toggle-sidebar")
                            .cursor_pointer()
                            .small()
                            .icon(Lucide::PanelLeft)
                            .tooltip_with_action(
                                "Toggle sidebar",
                                &ToggleSidebar,
                                Some(keymap::CONTEXT),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_sidebar(&ToggleSidebar, window, cx)
                            }))
                            .panel_toggle(open, &toggle_hover, cx),
                    ),
            );
        let title_bar = self.animate_title_inset(title_bar);
        let left = super::disclosure::openness("workspace-left", open, window, cx);
        let right = super::disclosure::openness("workspace-right", self.git_open, window, cx);
        self.drawers_moving = (left > 0. && left < 1.) || (right > 0. && right < 1.);
        let width = self.sidebar_width;
        let inset = self.collapsed_title_width() * (1. - left);
        if let Some(center) = self.shown_center() {
            center.set_tab_inset(inset);
        }
        let left_el = v_flex()
            .h_full()
            .w(width * left)
            .flex_shrink_0()
            .overflow_hidden()
            .when(left > 0., |el| {
                el.border_r_1().border_color(sidebar_border).child(
                    v_flex()
                        .w(width)
                        .h_full()
                        .child(div().h(TAB_BAR_HEIGHT).flex_none())
                        .child(div().flex_1().min_h_0().child(cached(&self.sidebar))),
                )
            });
        let center_el = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_center(window, cx));
        let overlay = self.pipeline_overlay(window, cx);
        let covered = overlay.as_ref().is_some_and(|(covered, _)| *covered);
        let mut content = h_flex()
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .when(!covered, |el| el.child(center_el))
            .when(!covered && right > 0., |el| {
                el.child(self.render_right_sidebar(right, window, cx))
            })
            .when(!covered && self.git_open && right >= 1., |el| {
                el.child(self.render_git_resize_handle(cx))
            });
        if let Some((_, overlay)) = overlay {
            content = content.child(overlay);
        }
        let body = h_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .child(left_el)
            .child(content)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(width * left + inset)
                    .child(title_bar),
            )
            .when(open && left >= 1., |el| {
                el.child(self.render_sidebar_resize_handle(cx))
            });
        Self::tab_actions(v_flex(), cx)
            .size_full()
            .track_focus(&self.focus)
            .key_context("Workspace")
            // A click is when a window that stopped drawing gets noticed; bring it back then.
            .capture_any_mouse_down(|_, window, cx| crate::frame_recovery::check(window, cx))
            .on_action(cx.listener(|_, _: &ShowCommands, window, cx| commands::open(window, cx)))
            .on_action(cx.listener(Self::new_terminal))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
                if let Some(center) = this.shown.as_ref().and_then(|p| this.centers.get_mut(p)) {
                    center.release_tab_cycle(event.modifiers);
                }
            }))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::SwitchRecentTab, window, cx| {
                    if let Some(center) = this.shown.as_ref().and_then(|p| this.centers.get_mut(p))
                    {
                        center.switch_recent(window, cx);
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::ReopenClosedFile, window, cx| {
                    if let Some(file) = this
                        .shown
                        .as_ref()
                        .and_then(|p| this.centers.get_mut(p))
                        .and_then(|c| c.navigation.reopen())
                    {
                        this.open_file(file, window, cx);
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::LastEditLocation, window, cx| {
                    if let Some(file) = this
                        .shown_center()
                        .and_then(|c| c.navigation.last_edit.clone())
                    {
                        this.open_file(file, window, cx);
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::NavigateBack, window, cx| {
                    this.navigate_file(false, window, cx)
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::NavigateForward, window, cx| {
                    this.navigate_file(true, window, cx)
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::OpenFileSearch, window, cx| {
                    this.open_file_search(SearchMode::Names, window, cx)
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::WorkspaceSymbols, window, cx| {
                    if let Some(target) = this.projects.read(cx).target() {
                        crate::ui::editor_panel::workspace_symbols::open(target, window, cx);
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::ui::editor_panel::SearchInFiles, window, cx| {
                    this.open_file_search(SearchMode::Content, window, cx)
                },
            ))
            .on_action(
                cx.listener(|_, _: &QuickSwitch, window, cx| switcher::open(false, window, cx)),
            )
            .on_action(
                cx.listener(|_, _: &ShowAttention, window, cx| switcher::open(true, window, cx)),
            )
            .on_action(cx.listener(|_, _: &NextWaiting, window, cx| show_next_waiting(window, cx)))
            .on_action(
                cx.listener(|_, _: &OpenHistory, window, cx| history::open_selected(window, cx)),
            )
            .on_action(cx.listener(Self::toggle_pipelines))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(|this, _: &ToggleGitPanel, window, cx| {
                this.restore_dock(window, cx);
                this.toggle_git(cx)
            }))
            .on_action(cx.listener(|this, _: &ShowGitPanel, window, cx| {
                this.restore_dock(window, cx);
                this.show_right_tab(RightTab::Git, cx);
                this.git_panel
                    .update(cx, |panel, cx| panel.focus_changes(window, cx));
            }))
            .map(|root| {
                crate::ui::git_panel::bind_commands(
                    root,
                    cx.listener(
                        |this, command: &crate::ui::git_panel::Command, window, cx| {
                            this.restore_dock(window, cx);
                            this.show_right_tab(RightTab::Git, cx);
                            let command = *command;
                            this.git_panel
                                .update(cx, |panel, cx| panel.run_command(command, window, cx));
                        },
                    ),
                )
            })
            .on_action(cx.listener(|this, _: &ShowFilesPanel, window, cx| {
                this.restore_dock(window, cx);
                // Show Files means the tree, as Explorer does: leave content search behind.
                let files = this.files_panel.read(cx).files.clone();
                files.update(cx, |files, cx| files.set_search_mode(SearchMode::Names, cx));
                this.show_right_tab(RightTab::Files, cx)
            }))
            .bg(bg)
            .text_color(cx.theme().foreground)
            .child(body)
            .child(self.status_bar.clone())
    }
}

/// A side panel that fills its slot and re-renders only when it notifies, not on every frame
/// a terminal draws: a notify dirties the whole ancestor chain up to `Workspace`, which would
/// otherwise rebuild the sidebar and the right panel too. Safe because each panel observes
/// the entities it reads; theme changes refresh the window.
fn cached<V: Render>(view: &Entity<V>) -> impl IntoElement {
    view.clone().cached(StyleRefinement::default().size_full())
}

/// A panel faded in to `entered` ([`crate::ui::entrance::entering`]), [`cached`] once it is
/// at rest. A cached view replays its last paint with the opacity it had then, so while it
/// fades in it is rebuilt on every frame instead.
fn cached_at_rest<V: Render>(view: &Entity<V>, entered: f32) -> AnyElement {
    if entered < 1. {
        div()
            .size_full()
            .opacity(entered)
            .child(view.clone())
            .into_any_element()
    } else {
        cached(view).into_any_element()
    }
}

#[cfg(test)]
mod cached_tests;

/// Drag payload of the sidebar resize handle; renders nothing under the pointer.
struct SidebarResize;

impl Render for SidebarResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

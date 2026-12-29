//! One row of live sessions across all projects, including pipeline attempts.
use super::*;
use crate::ui::{
    agent_logo, agent_status, hover::SmoothHoverBg as _, stepped_spinner::SteppedSpinner,
    theme::readable,
};
use gpui_kit::component::{
    button::ButtonVariants as _,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    scroll::ScrollableMask,
    tooltip::Tooltip,
};
use hive_core::agent::{
    AgentKind,
    launch::{AGENTS, Launch},
};
use std::path::Path;

#[cfg(test)]
mod tests;

const HEIGHT: Rems = rems(3.);
const TAB_HEIGHT: Rems = rems(33. / 16.);
const LABEL_SIZE: Rems = rems(13. / 16.);
const LOGO_SIZE: Rems = rems(15. / 16.);
const MAX_LABEL_WIDTH: Rems = rems(12.);

pub(super) struct SessionStrip {
    scroll: ScrollHandle,
    last_revealed: Option<(EntityId, usize)>,
    working: SteppedSpinner,
    _subscriptions: Vec<Subscription>,
}

impl SessionStrip {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let app = AppState::get(cx);
        let (agents, projects, pipelines) = (
            app.agents.clone(),
            app.projects.clone(),
            app.pipelines.clone(),
        );
        Self {
            scroll: ScrollHandle::new(),
            last_revealed: None,
            working: SteppedSpinner::new(cx),
            _subscriptions: vec![
                cx.observe(&agents, |_, _, cx| cx.notify()),
                cx.observe(&projects, |_, _, cx| cx.notify()),
                cx.observe(&pipelines, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn row(
        &mut self,
        mut tabs: Vec<Tab>,
        active: Option<EntityId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        if tabs.is_empty() {
            self.last_revealed = None;
            return div();
        }
        // Agents::all traverses a hash map. A status change must never shuffle the targets.
        tabs.sort_unstable_by_key(|tab| tab.id);
        let mut reveal = None;
        let mut row = h_flex()
            .id("session-strip")
            .role(Role::Group)
            .aria_label("Agent sessions")
            .flex_initial()
            .min_w_0()
            .gap_0p5()
            .overflow_x_scroll()
            .lock_scroll_axis()
            .track_scroll(&self.scroll);
        for (index, tab) in tabs.into_iter().enumerate() {
            let focus = window.use_keyed_state(("session-focus", tab.id), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            });
            let focus = focus.read(cx).clone();
            let selected = Some(tab.id) == active;
            if focus.is_focused(window) || (selected && reveal.is_none()) {
                reveal = Some((tab.id, index));
            }
            row = row.child(
                tab.render(selected, &self.working, window, cx)
                    .track_focus(&focus),
            );
        }
        // Never undo a manual scroll when just a spinner or an agent status changes.
        if self.last_revealed != reveal {
            self.last_revealed = reveal;
            if let Some((_, index)) = reveal {
                self.scroll.scroll_to_item(index);
            }
        }
        let add = Button::new("new-agent")
            .cursor_pointer()
            .small()
            .ghost()
            .icon(Lucide::Plus)
            .tooltip("New agent")
            .accessibility_label("New agent")
            .dropdown_menu(new_agent_menu);
        let previous_width = self.scroll.bounds().size.width;
        let scroll = self.scroll.clone();
        h_flex()
            .relative()
            .flex_none()
            .w_full()
            .h(HEIGHT)
            .pb_2p5()
            .gap_1()
            .bg(cx.theme().title_bar)
            .child(row)
            .child(ScrollableMask::vertical_wheel(&self.scroll))
            .child(add)
            .on_children_prepainted(move |_, window, _| {
                // GPUI consumes scroll requests before updating the viewport bounds.
                // Only the next frame can reveal the tab against the narrower viewport.
                if let Some((_, index)) = reveal
                    && scroll.bounds().size.width < previous_width
                {
                    scroll.scroll_to_item(index);
                    window.request_animation_frame();
                }
            })
    }
}

impl Render for SessionStrip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = AppState::get(cx);
        let projects = app.projects.read(cx);
        let agents = app.agents.read(cx);
        let pipelines = app.pipelines.read(cx);
        let panel =
            workspace_in(window, cx).and_then(|workspace| workspace.read(cx).open_pipeline_panel());
        let active = match panel {
            Some(panel) => panel.read(cx).active_session(cx),
            None => projects
                .target()
                .and_then(|target| agents.active_session(&target.host, &target.path, cx)),
        };
        let tabs = agents
            .all()
            .filter_map(|((host, path), session)| {
                let ticket = pipelines.ticket_for_session(session.session);
                if let Some(ticket) = ticket {
                    pipelines.listed_run(ticket.run, projects, cx)?;
                }
                let pipeline = ticket.is_some();
                let location = location(
                    host,
                    path,
                    projects.owner(host, path),
                    &projects.items,
                    pipeline,
                );
                Some(Tab::new(
                    session,
                    agents.sessions(host, path),
                    location,
                    pipeline,
                ))
            })
            .collect();
        let row = self.row(tabs, active, window, cx);
        self.working.keep_ticking(cx);
        row
    }
}

fn location(
    host: &Host,
    path: &Path,
    project: Option<&Project>,
    projects: &[Project],
    pipeline: bool,
) -> String {
    let worktree = project.and_then(|p| p.worktrees.iter().find(|tree| tree.path == path));
    let branch = worktree.and_then(Worktree::branch).map_or_else(
        || {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        },
        str::to_owned,
    );
    let mut parts = Vec::new();
    let path_label;
    if pipeline {
        parts.push("Pipeline");
    } else if let Some(project) = project {
        let mut others = projects
            .iter()
            .filter(|p| p.host == *host && p.path != project.path);
        if others.clone().any(|other| other.name == project.name) {
            // Put the distinguishing directory before the tab's ellipsis.
            let suffix = project
                .path
                .ancestors()
                .skip(1)
                .filter_map(|parent| project.path.strip_prefix(parent).ok())
                .find(|suffix| {
                    !others
                        .clone()
                        .any(|other| other.name == project.name && other.path.ends_with(suffix))
                })
                .unwrap_or(&project.path);
            path_label = suffix.to_string_lossy();
            parts.push(path_label.as_ref());
        } else if others.any(|other| {
            other
                .worktrees
                .iter()
                .any(|tree| tree.branch() == Some(&branch))
        }) {
            parts.push(project.name.as_str());
        }
    }
    if let Host::Ssh { target } = host {
        parts.push(target);
    }
    parts.push(&branch);
    parts.join(" · ")
}

struct Tab {
    id: EntityId,
    kind: AgentKind,
    status: AgentStatus,
    name: String,
    location: String,
    label: SharedString,
    prompt: Option<&'static str>,
}

impl Tab {
    fn new(
        session: &AgentSession,
        peers: &[AgentSession],
        location: String,
        pipeline: bool,
    ) -> Self {
        let name = session.display_name(peers);
        // A pipeline turn that ended without its report waits for a reply.
        let status = match session.display_status() {
            AgentStatus::Done if pipeline => AgentStatus::WaitingInput,
            status => status,
        };
        let description = if !session.reported && interrupts(status, pipeline) {
            "Needs attention"
        } else {
            status.label()
        };
        let mut label = format!("{name} / {location} · {description}");
        if !session.reported {
            label.push_str(" · estimated");
        }
        if let Some(title) = &session.title {
            label.push_str(&format!(" · {title}"));
        }
        Self {
            id: session.session,
            kind: session.kind,
            status,
            name,
            location,
            label: label.into(),
            prompt: interrupts(status, pipeline).then_some(description),
        }
    }

    fn render(
        self,
        selected: bool,
        working: &SteppedSpinner,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let id = self.id;
        let hover = Hover::new(("session-tab", id), window, cx);
        let icon = agent_status::icon(
            ("strip-status", id),
            self.status,
            |cx| working.icon(cx),
            window,
            cx,
        );
        let theme = cx.theme();
        let background = if !selected {
            theme.title_bar
        } else if theme.tab_active == theme.title_bar {
            theme.title_bar.blend(theme.list_active)
        } else {
            theme.tab_active
        };
        let hovered = if selected {
            background.blend(theme.button_active)
        } else {
            theme.secondary
        };
        let surface = hover.mix(background, hovered);
        let focus = readable(theme.ring, surface);
        let muted = readable(theme.muted_foreground, surface);
        let secondary = readable(theme.secondary_foreground, surface);
        let text = if selected {
            readable(theme.tab_active_foreground, surface)
        } else {
            secondary
        };
        let status_ink = if self.prompt.is_some() {
            readable(agent_status::color(self.status, cx), surface)
        } else {
            muted
        };
        h_flex()
            .id(("session-tab", id))
            .role(Role::Button)
            .aria_label(self.label.clone())
            .aria_toggled(if selected {
                Toggled::True
            } else {
                Toggled::False
            })
            .cursor_pointer()
            .flex_none()
            .whitespace_nowrap()
            .h(TAB_HEIGHT)
            .px_2p5()
            .gap_1p5()
            .rounded_lg()
            .border_1()
            .border_color(theme.transparent)
            .focus_visible(move |style| style.border_color(focus))
            .text_size(LABEL_SIZE)
            .text_color(muted)
            .child(
                agent_logo::icon(self.kind, cx)
                    .size(LOGO_SIZE)
                    .text_color(if selected { text } else { muted }),
            )
            .child(
                div()
                    .max_w(MAX_LABEL_WIDTH)
                    .truncate()
                    .text_color(text)
                    .when(selected, |el| el.font_weight(FontWeight::MEDIUM))
                    .child(self.name),
            )
            .child("/")
            .child(
                div()
                    .max_w(MAX_LABEL_WIDTH)
                    .truncate()
                    .when(selected, |el| el.text_color(secondary))
                    .child(self.location),
            )
            .child(icon.size(LABEL_SIZE).text_color(status_ink))
            .when_some(self.prompt, |tab, prompt| {
                tab.child(div().text_xs().text_color(status_ink).child(prompt))
            })
            .tooltip(move |window, cx| Tooltip::new(self.label.clone()).build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, _, cx| {
                if AppState::get(cx)
                    .agents
                    .read(cx)
                    .can_reveal_agent(id, self.kind, cx)
                {
                    reveal_agent(id, cx);
                }
            })
            .hover_bg(&hover, background, hovered)
    }
}

/// Both launch buttons open a new tab in the selected checkout, leaving existing PTYs alone.
pub(crate) fn new_agent_menu(
    menu: PopupMenu,
    _: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let app = AppState::get(cx);
    let Some(target) = app.projects.read(cx).target() else {
        return menu.label("Select a project first");
    };
    let agents = app.agents.clone();
    let choices = if target.host.is_local() {
        agents.update(cx, |agents, cx| agents.refresh_installed(cx));
        agents.read(cx).installed()
    } else {
        &AGENTS
    };
    if choices.is_empty() {
        return menu.label("No agent CLI found");
    }
    choices.iter().fold(menu, |menu, &kind| {
        let target = target.clone();
        menu.item(
            PopupMenuItem::new(kind.name())
                .icon(agent_logo::icon(kind, cx))
                .on_click(move |_, window, cx| {
                    let target = target.clone();
                    window.defer(cx, move |_, cx| launch(target, kind, cx));
                }),
        )
    })
}

fn launch(target: Target, kind: AgentKind, cx: &mut App) {
    let app = AppState::get(cx);
    if app.projects.read(cx).target().as_ref() == Some(&target) {
        app.agents.clone().update(cx, |agents, cx| {
            agents.start(target.host, target.path, Some(Launch::New(kind)), cx)
        });
    }
}

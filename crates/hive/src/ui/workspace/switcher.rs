//! One keyboard-first destination list for workspaces and agent attention.
use super::*;
use crate::ui::key_hint;
use gpui_kit::component::{
    IndexPath,
    list::{List, ListDelegate, ListItem, ListState},
};

pub(super) mod attention;
mod destinations;
mod row;
use attention::Attention;
use destinations::{Header, Row, Section, Target};

pub(super) const WIDTH: Pixels = px(600.);
pub(super) const HEIGHT: Pixels = px(420.);

struct Destinations {
    attention: bool,
    query: String,
    sections: Vec<Section>,
    selected: Option<IndexPath>,
}

impl Destinations {
    fn refresh(&mut self, cx: &App) {
        let sections = match self.attention {
            true => attention_sections(cx),
            false => workspace_sections(cx),
        };
        self.sections = destinations::filter(sections, &self.query);
    }

    fn row(&self, ix: IndexPath) -> Option<&Row> {
        self.sections.get(ix.section)?.rows.get(ix.row)
    }
}

/// One section per project, as in the sidebar, then the agents working on pipeline steps.
fn workspace_sections(cx: &App) -> Vec<Section> {
    let app = AppState::get(cx);
    let projects = app.projects.read(cx);
    let agents = app.agents.read(cx);
    let pipelines = app.pipelines.read(cx);
    let mut sections: Vec<Section> = projects
        .items
        .iter()
        .enumerate()
        .map(|(position, project)| {
            destinations::project_section(
                position,
                project,
                |worktree| projects.is_selected(&project.host, &project.path, worktree),
                |path| agents.sessions(&project.host, path),
                |id| pipelines.ticket_for_session(id).is_some(),
            )
        })
        .collect();
    let rows = pipeline_rows(false, cx);
    if !rows.is_empty() {
        sections.push(Section {
            header: Some(Header::Pipelines),
            rows,
        });
    }
    sections
}

/// Unread agent reports, pipeline agents and gates waiting for the user, in the order of the
/// attention queue.
fn attention_sections(cx: &App) -> Vec<Section> {
    let app = AppState::get(cx);
    let agents = app.agents.read(cx);
    let pipelines = app.pipelines.read(cx);
    let projects = app.projects.read(cx);
    let mut rows = Vec::new();
    // A checkout registered both as a project and as a worktree still has one queue entry.
    for ((host, path), session) in agents.all() {
        if !session.unread || pipelines.ticket_for_session(session.session).is_some() {
            continue;
        }
        let Some(project) = projects.owner(host, path) else {
            continue;
        };
        let worktree = project.worktrees.iter().find(|tree| tree.path == *path);
        let attention = Attention::new(project, worktree, session, agents.sessions(host, path));
        rows.push(destinations::attention_row(attention, session.session));
    }
    rows.extend(pipeline_rows(true, cx));
    for (id, (host, path), status) in pipelines.attention(cx) {
        if let Some(project) = projects.project(&host, &path) {
            rows.push(destinations::gate_row(
                id,
                &project.name,
                &status,
                pipelines.error(id).is_some(),
            ));
        }
    }
    let queue = app.attention.read(cx);
    vec![destinations::attention_section(rows, |waiter| {
        queue.position(waiter)
    })]
}

fn pipeline_rows(unread_only: bool, cx: &App) -> Vec<Row> {
    let app = AppState::get(cx);
    let pipelines = app.pipelines.read(cx);
    let projects = app.projects.read(cx);
    let mut rows = Vec::new();
    for (_, session) in app.agents.read(cx).all() {
        if unread_only && !session.unread {
            continue;
        }
        let Some(ticket) = pipelines.ticket_for_session(session.session) else {
            continue;
        };
        let Some((run, project)) = pipelines.listed_run(ticket.run, projects, cx) else {
            continue;
        };
        rows.push(destinations::pipeline_row(
            &project.name,
            run.task(),
            session,
        ));
    }
    rows
}

impl ListDelegate for Destinations {
    type Item = ListItem;
    fn sections_count(&self, _: &App) -> usize {
        self.sections.len().max(1)
    }
    fn items_count(&self, section: usize, _: &App) -> usize {
        self.sections.get(section).map_or(0, |s| s.rows.len())
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let id = SharedString::from(format!("destination:{}:{}", ix.section, ix.row));
        Some(row::render(self.row(ix)?, id, self.attention, cx))
    }
    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        let header = self.sections.get(section)?.header.as_ref()?;
        Some(row::header(header, cx))
    }
    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }
    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.into();
        self.refresh(cx);
        Task::ready(())
    }
    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(target) = self
            .selected
            .and_then(|ix| self.row(ix))
            .map(|row| row.target.clone())
        else {
            return;
        };
        window.close_dialog(cx);
        // Run after the dialog returns focus; otherwise it would steal focus from the pane.
        window.defer(cx, move |window, cx| {
            let app = AppState::get(cx);
            match target {
                Target::Pipeline(id) => {
                    let pipelines = app.pipelines.clone();
                    pipelines.update(cx, |p, cx| p.reveal(id, cx));
                }
                Target::Session(session) => reveal_agent(session, cx),
                Target::Workspace {
                    host,
                    project,
                    worktree,
                } => {
                    let projects = app.projects.clone();
                    // Selecting the current worktree emits no change, so uncover it explicitly.
                    if let Some(workspace) = workspace_in(window, cx) {
                        workspace.update(cx, |workspace, cx| {
                            let destination = (host.clone(), project.clone());
                            if workspace.shown.as_ref() == Some(&destination) {
                                workspace.restore_dock(window, cx);
                            } else if let Some(slot) =
                                workspace.pipeline_panels.get_mut(&destination)
                            {
                                slot.hide_for_reveal();
                            }
                        });
                    }
                    projects.update(cx, |projects, cx| {
                        projects.select(&host, &project, worktree.as_deref(), cx)
                    });
                }
            }
        });
    }
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        window.close_dialog(cx);
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        v_flex()
            .size_full()
            .justify_center()
            .items_center()
            .p_4()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(if self.attention && self.query.is_empty() {
                Lucide::CircleCheck
            } else {
                Lucide::Search
            }))
            .child(empty_message(self.attention, &self.query))
    }
}

fn refresh_list(list: &WeakEntity<ListState<Destinations>>, window: &mut Window, cx: &mut App) {
    let _ = list.update(cx, |list, cx| {
        let delegate = list.delegate_mut();
        let target = delegate
            .selected
            .and_then(|ix| delegate.row(ix))
            .map(|row| row.target.clone());
        delegate.refresh(cx);
        let selected =
            selection_after_refresh(&delegate.sections, target.as_ref(), delegate.attention);
        if selected != list.selected_index() {
            list.set_selected_index(selected, window, cx);
            list.scroll_to_selected_item(window, cx);
        }
        cx.notify();
    });
}

/// A background change can move a destination across both rows and sections.
/// Only the attention queue advances to the next waiter if the selected target left.
fn selection_after_refresh(
    sections: &[Section],
    target: Option<&Target>,
    attention: bool,
) -> Option<IndexPath> {
    if let Some(target) = target {
        for (index, section) in sections.iter().enumerate() {
            if let Some(row) = section.rows.iter().position(|row| row.target == *target) {
                return Some(IndexPath::new(row).section(index));
            }
        }
    }
    (attention && !sections.first()?.rows.is_empty()).then_some(IndexPath::default())
}

pub(crate) fn open(attention: bool, window: &mut Window, cx: &mut App) {
    let mut delegate = Destinations {
        attention,
        query: String::new(),
        sections: Vec::new(),
        selected: None,
    };
    delegate.refresh(cx);
    let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(true));
    list.update(cx, |list, cx| {
        list.set_selected_index(Some(IndexPath::default()), window, cx);
    });
    let agents = AppState::get(cx).agents.clone();
    let weak = list.downgrade();
    // The dialog closure retains the subscription exactly as long as the list is visible.
    let subscription = window.observe(&agents, cx, move |_, window, cx| {
        refresh_list(&weak, window, cx);
    });
    let projects = AppState::get(cx).projects.clone();
    let weak = list.downgrade();
    let project_subscription = window.observe(&projects, cx, move |_, window, cx| {
        refresh_list(&weak, window, cx);
    });
    let pipelines = AppState::get(cx).pipelines.clone();
    let weak = list.downgrade();
    let pipeline_subscription = window.observe(&pipelines, cx, move |_, window, cx| {
        refresh_list(&weak, window, cx);
    });
    // The queue orders the attention list and settles after the agents it reads.
    let queue = AppState::get(cx).attention.clone();
    let weak = list.downgrade();
    let queue_subscription = window.observe(&queue, cx, move |_, window, cx| {
        refresh_list(&weak, window, cx);
    });
    let initial_focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            let list = list.clone();
            window.defer(cx, move |window, cx| {
                list.update(cx, |list, cx| list.focus(window, cx))
            });
        }
        let _keep_alive = (
            &subscription,
            &project_subscription,
            &pipeline_subscription,
            &queue_subscription,
        );
        dialog
            .title(if attention {
                "Needs attention"
            } else {
                "Go to workspace or agent"
            })
            .w(WIDTH)
            .child(List::new(&list).h(HEIGHT).search_placeholder(if attention {
                "Search tasks, projects, branches, agents…"
            } else {
                "Search projects, worktrees, agents…"
            }))
            .child(key_hints(!list.read(cx).delegate().sections.is_empty(), cx))
    });
}

/// How to move through the list and open a row, under it; the dialog has its own close button.
fn key_hints(has_rows: bool, cx: &App) -> impl IntoElement {
    let hint = |keys: &'static [&'static str], text: &'static str| {
        h_flex()
            .gap_1()
            .children(
                keys.iter()
                    .filter_map(|key| Keystroke::parse(key).ok())
                    .map(|key| key_hint::render(&key, cx)),
            )
            .child(text)
    };
    h_flex()
        .gap_4()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .when(has_rows, |row| {
            row.child(hint(&["up", "down"], "Move"))
                .child(hint(&["enter"], "Open"))
        })
        .child(hint(&["escape"], "Close"))
}

fn empty_message(attention: bool, query: &str) -> &'static str {
    match (attention, query.is_empty()) {
        (true, true) => "No tasks need attention",
        (true, false) => "No matching notifications. Try another search.",
        (false, _) => "No matching workspaces or agents",
    }
}

#[cfg(test)]
mod tests {
    use super::empty_message;

    #[test]
    fn empty_attention_distinguishes_a_search_from_no_notifications() {
        assert_eq!(empty_message(true, ""), "No tasks need attention");
        assert_eq!(
            empty_message(true, "missing"),
            "No matching notifications. Try another search."
        );
        assert_eq!(empty_message(false, ""), "No matching workspaces or agents");
    }
}

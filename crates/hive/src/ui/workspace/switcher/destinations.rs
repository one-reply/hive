//! What the switcher lists, grouped the way the sidebar shows it: one section per project with
//! its checkouts and the agents running in each, then agents working on pipeline steps.
use gpui_kit::{EntityId, SharedString};
use hive_core::agent::{AgentKind, AgentStatus};
use hive_core::host::Host;
use hive_core::identity::ProjectIdentity;
use hive_core::projects::{Project, Worktree};
use std::path::{Path, PathBuf};

use super::attention::Attention;
use crate::state::agents::AgentSession;
use crate::state::attention_queue::Waiter;

/// Where choosing a row goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Workspace {
        host: Host,
        project: PathBuf,
        worktree: Option<PathBuf>,
    },
    Session(EntityId),
    Pipeline(u64),
}

impl Target {
    /// Who waits behind an attention row.
    fn waiter(&self) -> Option<Waiter> {
        match self {
            Target::Session(session) => Some(Waiter::Session(*session)),
            Target::Pipeline(run) => Some(Waiter::Run(*run)),
            Target::Workspace { .. } => None,
        }
    }
}

/// What a row shows; the view picks icons and colors from it.
pub(super) enum Look {
    /// A checkout of the project, titled by its branch, or by its folder when HEAD is detached.
    Worktree {
        title: SharedString,
        detached: bool,
        primary: bool,
        current: bool,
    },
    /// A project folder that is not a git repository; its name is already the header.
    Folder { path: SharedString, current: bool },
    /// An agent in a terminal of the checkout listed above it.
    Agent {
        kind: AgentKind,
        title: SharedString,
        /// `None` over SSH when the agent has not reported its status.
        status: Option<AgentStatus>,
        status_text: SharedString,
    },
    /// An agent working on a pipeline step.
    PipelineAgent {
        kind: AgentKind,
        task: SharedString,
        project: SharedString,
        status: AgentStatus,
        reason: &'static str,
    },
    /// An unread agent report, in the attention list.
    Attention(Attention),
    /// A pipeline waiting at a gate, in the attention list.
    PipelineGate {
        project: SharedString,
        status: SharedString,
        failed: bool,
    },
}

pub(super) struct Row {
    pub look: Look,
    pub target: Target,
    /// The whole row in words, for screen readers and the tooltip of a truncated row.
    pub label: SharedString,
    /// Lowercased text every word of a query has to occur in.
    search: String,
}

/// The attention list in the order of the queue; `place` is a waiter's place in it. A row
/// the queue has not caught up with yet goes last until it does.
pub(super) fn attention_section(
    mut rows: Vec<Row>,
    place: impl Fn(Waiter) -> Option<usize>,
) -> Section {
    rows.sort_by_key(|row| row.target.waiter().and_then(&place).unwrap_or(usize::MAX));
    Section { header: None, rows }
}

impl Row {
    fn new(look: Look, target: Target, label: String, words: &[&str]) -> Self {
        Self {
            look,
            target,
            search: words.join(" ").to_lowercase(),
            label: label.into(),
        }
    }
}

pub(super) enum Header {
    Project {
        name: SharedString,
        identity: ProjectIdentity,
        /// The project's position, which picks its palette color when it has none of its own.
        position: usize,
        /// The SSH target of a remote project.
        host: Option<SharedString>,
    },
    Pipelines,
}

pub(super) struct Section {
    pub header: Option<Header>,
    pub rows: Vec<Row>,
}

/// The project's checkouts, each followed by the agents running in it. The primary checkout
/// stands for the project itself, so there is no separate project row that goes to the same
/// place. `is_current` says whether a checkout (`None` for a plain folder) is the one shown;
/// number panes against all peers before hiding pipeline steps in their own section.
pub(super) fn project_section<'a>(
    position: usize,
    project: &Project,
    is_current: impl Fn(Option<&Path>) -> bool,
    agents: impl Fn(&Path) -> &'a [AgentSession],
    is_pipeline: impl Fn(EntityId) -> bool,
) -> Section {
    let mut rows = Vec::new();
    let add_agents = |rows: &mut Vec<Row>, worktree: Option<&Worktree>| {
        let peers = agents(worktree.map_or(&project.path, |tree| &tree.path));
        let mut sessions: Vec<_> = peers.iter().filter(|s| !is_pipeline(s.session)).collect();
        // Discovery can finish out of order. Match the strip and its pane numbers.
        sessions.sort_unstable_by_key(|s| s.session);
        rows.extend(
            sessions
                .into_iter()
                .map(|session| agent_row(project, worktree, session, peers)),
        );
    };
    if project.worktrees.is_empty() {
        rows.push(folder_row(project, is_current(None)));
        add_agents(&mut rows, None);
    }
    for worktree in &project.worktrees {
        rows.push(worktree_row(
            project,
            worktree,
            is_current(Some(&worktree.path)),
        ));
        add_agents(&mut rows, Some(worktree));
    }
    Section {
        header: Some(Header::Project {
            name: project.name.clone().into(),
            identity: project.identity.clone(),
            position,
            host: ssh_target(&project.host),
        }),
        rows,
    }
}

fn ssh_target(host: &Host) -> Option<SharedString> {
    match host {
        Host::Local => None,
        Host::Ssh { target } => Some(target.clone().into()),
    }
}

fn workspace(project: &Project, worktree: Option<&Worktree>) -> Target {
    Target::Workspace {
        host: project.host.clone(),
        project: project.path.clone(),
        worktree: worktree.map(|worktree| worktree.path.clone()),
    }
}

fn worktree_row(project: &Project, worktree: &Worktree, current: bool) -> Row {
    let folder = worktree.name();
    let (title, detached) = match worktree.branch() {
        Some(branch) => (branch.to_owned(), false),
        None => (folder.clone(), true),
    };
    let primary = project.is_primary(worktree);
    let notes: Vec<&str> = [
        (primary, "primary"),
        (detached, "detached"),
        (current, "current"),
    ]
    .into_iter()
    .filter_map(|(shown, note)| shown.then_some(note))
    .collect();
    let mut label = format!("{}: {title}", project.name);
    if !notes.is_empty() {
        label.push_str(&format!(" ({})", notes.join(", ")));
    }
    let host = ssh_target(&project.host).unwrap_or_default();
    let words = [project.name.as_str(), &title, &folder, &host];
    Row::new(
        Look::Worktree {
            title: title.clone().into(),
            detached,
            primary,
            current,
        },
        workspace(project, Some(worktree)),
        label,
        &words,
    )
}

fn folder_row(project: &Project, current: bool) -> Row {
    let path = project.path.display().to_string();
    let host = ssh_target(&project.host).unwrap_or_default();
    Row::new(
        Look::Folder {
            path: path.clone().into(),
            current,
        },
        workspace(project, None),
        format!("{}: {path}", project.name),
        &[project.name.as_str(), &path, &host],
    )
}

fn agent_row(
    project: &Project,
    worktree: Option<&Worktree>,
    session: &AgentSession,
    peers: &[AgentSession],
) -> Row {
    let agent = session.display_name(peers);
    let task = session
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty());
    let description = match task {
        Some(task) => format!("{agent}: {task}"),
        None => agent.clone(),
    };
    // Keep the identifying pane name visible even when two agents report the same task.
    let title = if agent == session.kind.name() {
        task.unwrap_or(&agent)
    } else {
        &description
    };
    let (status, status_text) = if session.reported {
        (Some(session.status), session.status.label().to_owned())
    } else if !project.host.is_local() {
        (None, "Status unavailable".to_owned())
    } else {
        let label = session.status_label();
        (Some(session.status), format!("{label} · estimated"))
    };
    let (place, folder) = match worktree {
        Some(worktree) => (place(project, worktree), worktree.name()),
        None => (project.name.clone(), String::new()),
    };
    let host = ssh_target(&project.host).unwrap_or_default();
    Row::new(
        Look::Agent {
            kind: session.kind,
            title: title.to_owned().into(),
            status,
            status_text: status_text.clone().into(),
        },
        Target::Session(session.session),
        format!("{description} · {status_text} · {place}"),
        &[&description, &status_text, &place, &folder, &host],
    )
}

/// The project and the checkout's branch, or its folder when HEAD is detached.
fn place(project: &Project, worktree: &Worktree) -> String {
    let checkout = worktree
        .branch()
        .map_or_else(|| worktree.name(), str::to_owned);
    format!("{} / {checkout}", project.name)
}

/// An agent working on the step of a pipeline run in `project`.
pub(super) fn pipeline_row(project: &str, task: &str, session: &AgentSession) -> Row {
    let agent = session.kind.name();
    let status = session.status_label();
    Row::new(
        Look::PipelineAgent {
            kind: session.kind,
            task: task.to_owned().into(),
            project: project.to_owned().into(),
            status: session.status,
            reason: status,
        },
        Target::Session(session.session),
        format!("Pipeline · {project} · {task} · {agent} · {status}"),
        &["pipeline", project, task, agent, status],
    )
}

pub(super) fn attention_row(attention: Attention, session: EntityId) -> Row {
    let label = attention.label();
    Row::new(
        Look::Attention(attention),
        Target::Session(session),
        label.clone(),
        &[&label],
    )
}

pub(super) fn gate_row(id: u64, project: &str, status: &str, failed: bool) -> Row {
    Row::new(
        Look::PipelineGate {
            project: project.to_owned().into(),
            status: status.to_owned().into(),
            failed,
        },
        Target::Pipeline(id),
        format!("Pipeline · {project} · {status}"),
        &["pipeline", project, status],
    )
}

/// Keeps the rows that contain every word of `query`, in any order and case, so `omna fix`
/// finds the `fix/…` branch of `omna-app`; sections left without rows go away.
pub(super) fn filter(sections: Vec<Section>, query: &str) -> Vec<Section> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    sections
        .into_iter()
        .filter_map(|mut section| {
            section
                .rows
                .retain(|row| words.iter().all(|word| row.search.contains(word.as_str())));
            (!section.rows.is_empty()).then_some(section)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use hive_core::projects::Head;
    use hive_core::state::WorktreeFilter;

    fn project(worktrees: Vec<Worktree>) -> Project {
        Project {
            name: "omna-app".into(),
            path: "/projects/omna-app".into(),
            host: Host::Local,
            filter: WorktreeFilter::Hive,
            identity: ProjectIdentity::default(),
            worktrees,
        }
    }

    fn worktree(path: &str, branch: Option<&str>) -> Worktree {
        Worktree {
            path: path.into(),
            head: branch.map_or(Head::Detached, |branch| Head::Branch(branch.into())),
        }
    }

    fn checkouts() -> Vec<Worktree> {
        vec![
            worktree("/projects/omna-app", Some("main")),
            worktree("/projects/omna-app-worktrees/fix-pods", Some("fix/pods")),
        ]
    }

    fn session(id: u64, title: Option<&str>) -> AgentSession {
        AgentSession {
            session: EntityId::from(id),
            kind: AgentKind::ClaudeCode,
            status: AgentStatus::Working,
            reported: true,
            unread: false,
            title: title.map(Into::into),
            name: None,
        }
    }

    fn labels(section: &Section) -> Vec<&str> {
        section.rows.iter().map(|row| row.label.as_ref()).collect()
    }

    #[test]
    fn a_project_lists_its_checkouts_without_a_duplicate_project_row() {
        let project = project(checkouts());
        let section = project_section(0, &project, |_| false, |_| &[], |_| false);
        assert_eq!(
            labels(&section),
            ["omna-app: main (primary)", "omna-app: fix/pods"]
        );
        assert_eq!(
            section.rows[0].target,
            Target::Workspace {
                host: Host::Local,
                project: "/projects/omna-app".into(),
                worktree: Some("/projects/omna-app".into()),
            }
        );
        assert!(matches!(
            section.header,
            Some(Header::Project { ref name, position: 0, host: None, .. }) if name == "omna-app"
        ));
    }

    #[test]
    fn a_plain_folder_project_has_one_folder_row() {
        let project = project(Vec::new());
        let current = |worktree: Option<&Path>| worktree.is_none();
        let section = project_section(2, &project, current, |_| &[], |_| false);
        assert_eq!(labels(&section), ["omna-app: /projects/omna-app"]);
        assert!(matches!(
            section.rows[0].look,
            Look::Folder { current: true, .. }
        ));
        assert_eq!(
            section.rows[0].target,
            Target::Workspace {
                host: Host::Local,
                project: "/projects/omna-app".into(),
                worktree: None,
            }
        );
    }

    #[test]
    fn agents_follow_the_checkout_they_run_in() {
        let project = project(checkouts());
        let primary = [session(1, Some("Fix the build")), session(2, None)];
        let section = project_section(
            0,
            &project,
            |_| false,
            |path| match path == Path::new("/projects/omna-app") {
                true => &primary,
                false => &[],
            },
            |_| false,
        );
        assert_eq!(
            labels(&section),
            [
                "omna-app: main (primary)",
                "Claude Code #1: Fix the build · Working · omna-app / main",
                "Claude Code #2 · Working · omna-app / main",
                "omna-app: fix/pods",
            ]
        );
        assert_eq!(section.rows[1].target, Target::Session(EntityId::from(1)));
    }

    #[test]
    fn both_switchers_number_panes_in_creation_order() {
        let project = project(Vec::new());
        let agents = [session(9, None), session(4, None)];
        let section = project_section(0, &project, |_| false, |_| &agents, |_| false);
        for (index, session) in agents.iter().rev().enumerate() {
            let row = &section.rows[index + 1];
            assert_eq!(row.target, Target::Session(session.session));
            let name = format!("Claude Code #{}", index + 1);
            assert!(matches!(&row.look, Look::Agent { title, .. } if title.as_ref() == name));
            assert!(row.label.contains(&name));
            let attention = Attention::new(&project, None, session, &agents);
            assert!(attention.label().contains(&name));
        }
    }

    #[test]
    fn a_detached_checkout_is_titled_by_its_folder() {
        let project = project(vec![
            worktree("/projects/omna-app", Some("main")),
            worktree("/projects/omna-app-worktrees/bisect", None),
        ]);
        let section = project_section(0, &project, |_| false, |_| &[], |_| false);
        assert_eq!(section.rows[1].label, "omna-app: bisect (detached)");
        assert!(matches!(
            &section.rows[1].look,
            Look::Worktree { title, detached: true, primary: false, .. } if title == "bisect"
        ));
    }

    #[test]
    fn the_shown_checkout_is_marked_current() {
        let project = project(checkouts());
        let section = project_section(
            0,
            &project,
            |worktree| worktree == Some(Path::new("/projects/omna-app-worktrees/fix-pods")),
            |_| &[],
            |_| false,
        );
        assert_eq!(section.rows[1].label, "omna-app: fix/pods (current)");
        assert!(matches!(
            section.rows[0].look,
            Look::Worktree { current: false, .. }
        ));
    }

    #[test]
    fn agent_status_says_when_it_is_estimated_or_unreadable() {
        let mut estimated = session(1, Some("Task"));
        estimated.reported = false;
        let local = project(checkouts());
        let section = project_section(
            0,
            &local,
            |_| false,
            |path| match path == Path::new("/projects/omna-app") {
                true => std::slice::from_ref(&estimated),
                false => &[],
            },
            |_| false,
        );
        assert!(matches!(
            &section.rows[1].look,
            Look::Agent { status: Some(AgentStatus::Working), status_text, .. }
                if status_text == "Working · estimated"
        ));

        let mut remote = project(checkouts());
        remote.host = Host::Ssh {
            target: "build-server".into(),
        };
        let mut reported = session(2, Some("Task"));
        reported.status = AgentStatus::WaitingApproval;
        let sessions = [reported, estimated];
        let section = project_section(
            0,
            &remote,
            |_| false,
            |path| match path == Path::new("/projects/omna-app") {
                true => &sessions,
                false => &[],
            },
            |_| false,
        );
        assert!(matches!(
            &section.rows[2].look,
            Look::Agent { status: Some(AgentStatus::WaitingApproval), status_text, .. }
                if status_text == "Needs approval"
        ));
        assert!(matches!(
            &section.rows[1].look,
            Look::Agent { status: None, status_text, .. } if status_text == "Status unavailable"
        ));
        assert!(matches!(
            section.header,
            Some(Header::Project { host: Some(ref host), .. }) if host == "build-server"
        ));
    }

    fn sample() -> Vec<Section> {
        let first = project(checkouts());
        let mut second = project(vec![worktree("/projects/omna-back", Some("develop"))]);
        second.name = "omna-back".into();
        second.path = "/projects/omna-back".into();
        let agents = [session(1, Some("Write release notes"))];
        vec![
            project_section(0, &first, |_| false, |_| &[], |_| false),
            project_section(1, &second, |_| false, |_| &agents, |_| false),
        ]
    }

    #[test]
    fn search_needs_every_word_in_any_order_and_case() {
        let found = filter(sample(), "PODS omna");
        assert_eq!(found.len(), 1);
        assert_eq!(labels(&found[0]), ["omna-app: fix/pods"]);

        let found = filter(sample(), "claude release");
        assert_eq!(found.len(), 1);
        assert!(matches!(found[0].rows[0].look, Look::Agent { .. }));
    }

    #[test]
    fn a_project_name_finds_all_its_rows_and_drops_other_sections() {
        let found = filter(sample(), "omna-back");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rows.len(), 2, "the checkout and its agent");
        assert!(filter(sample(), "nothing-like-this").is_empty());
    }

    #[test]
    fn a_blank_query_keeps_everything() {
        for query in ["", "   ", "\t"] {
            let found = filter(sample(), query);
            assert_eq!(found.iter().map(|s| s.rows.len()).sum::<usize>(), 4);
        }
    }

    #[test]
    fn workspace_selection_follows_the_agent_across_background_updates() {
        use super::super::{IndexPath, selection_after_refresh};
        let project = project(Vec::new());
        let agents = [
            session(1, Some("One")),
            session(2, Some("Two")),
            session(3, Some("Three")),
        ];
        let sections = |live: &[AgentSession]| {
            vec![
                sample().remove(0),
                project_section(1, &project, |_| false, |_| live, |_| false),
            ]
        };
        let selected = sections(&agents)[1].rows[2].target.clone();
        let remaining = sections(&agents[1..]);
        assert_eq!(
            selection_after_refresh(&remaining, Some(&selected), false),
            Some(IndexPath::new(1).section(1))
        );
        assert_eq!(
            selection_after_refresh(&sections(&agents[2..]), Some(&selected), false),
            None
        );
        let filtered = filter(remaining, "Two");
        assert_eq!(
            selection_after_refresh(&filtered, Some(&selected), false),
            Some(IndexPath::default())
        );
    }

    #[test]
    fn attention_rows_follow_the_queue_and_selection_follows_the_target() {
        use super::super::selection_after_refresh;
        let project = project(checkouts());
        let ordinary = |id, status| {
            let mut agent = session(id, Some("Task"));
            agent.status = status;
            attention_row(Attention::new(&project, None, &agent, &[]), agent.session)
        };
        let mut failed = session(4, None);
        failed.status = AgentStatus::Failed;
        let rows = vec![
            ordinary(1, AgentStatus::Done),
            ordinary(2, AgentStatus::WaitingApproval),
            pipeline_row("omna-app", "task", &failed),
            gate_row(3, "omna-app", "Approve plan", false),
            ordinary(5, AgentStatus::WaitingInput),
        ];
        // The queue, longest wait first; it has not caught up with session 5 yet.
        let queue = [
            Waiter::Run(3),
            Waiter::Session(EntityId::from(4)),
            Waiter::Session(EntityId::from(2)),
            Waiter::Session(EntityId::from(1)),
        ];
        let section = attention_section(rows, |waiter| queue.iter().position(|w| *w == waiter));
        let targets: Vec<_> = section.rows.iter().map(|row| row.target.clone()).collect();
        let session = |id: u64| Target::Session(EntityId::from(id));
        assert_eq!(
            targets,
            [
                Target::Pipeline(3),
                session(4),
                session(2),
                session(1),
                session(5)
            ]
        );
        let sections = filter(vec![section], "omna");
        assert_eq!(
            selection_after_refresh(&sections, Some(&session(1)), true)
                .unwrap()
                .row,
            3
        );
        assert_eq!(
            selection_after_refresh(&sections, Some(&session(9)), true)
                .unwrap()
                .row,
            0
        );
        assert_eq!(selection_after_refresh(&[], Some(&session(1)), true), None);
    }

    #[gpui::test]
    fn pipeline_and_agent_cards_have_the_same_height_in_either_queue_order(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{Destinations, HEIGHT, List, ListState};
        use gpui::prelude::*;
        use gpui::{Context, Entity, Window, px};
        struct Queue(Entity<ListState<Destinations>>);
        impl Render for Queue {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                List::new(&self.0).w(px(460.)).h(HEIGHT)
            }
        }

        cx.update(gpui::init);
        for reverse in [false, true] {
            let agent = session(1, Some("Approve this change"));
            let mut rows = vec![
                gate_row(3, "omna-back", "Retry interrupted work", true),
                pipeline_row("omna-app", &"Long title ".repeat(40), &agent),
                attention_row(
                    Attention::new(&project(checkouts()), None, &agent, &[]),
                    agent.session,
                ),
            ];
            if reverse {
                rows.reverse();
            }
            let delegate = Destinations {
                attention: true,
                query: String::new(),
                sections: vec![Section { header: None, rows }],
                selected: None,
            };
            let (_, view) = cx.add_window_view(|window, cx| {
                Queue(cx.new(|cx| ListState::new(delegate, window, cx)))
            });
            view.run_until_parked();
            let first = view.debug_bounds("destination:0:0").unwrap();
            let second = view.debug_bounds("destination:0:1").unwrap();
            let third = view.debug_bounds("destination:0:2").unwrap();
            assert!(first.size.height > px(0.));
            assert_eq!(first.size.height, second.size.height);
            assert_eq!(second.size.height, third.size.height);
            assert!(first.bottom() <= second.top() && second.bottom() <= third.top());
        }
    }

    #[test]
    fn pipeline_and_gate_rows_are_found_by_the_word_pipeline() {
        let agent = session(7, None);
        let sections = vec![Section {
            header: Some(Header::Pipelines),
            rows: vec![
                pipeline_row("omna-app", "Add dark mode", &agent),
                gate_row(3, "omna-back", "Waiting for review", false),
            ],
        }];
        let found = filter(sections, "pipeline dark");
        assert_eq!(
            labels(&found[0]),
            ["Pipeline · omna-app · Add dark mode · Claude Code · Working"]
        );
        assert_eq!(found[0].rows[0].target, Target::Session(EntityId::from(7)));
    }
}

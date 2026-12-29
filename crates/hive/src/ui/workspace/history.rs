//! Past Claude Code, Codex and Antigravity conversations of the selected worktree; choosing one
//! resumes it in a new tab, or shows the tile that already runs it.
use super::*;
use crate::ui::key_hint;
use crate::ui::loading::{self, Arrival};
use gpui_kit::component::{
    IndexPath,
    list::{List, ListDelegate, ListState},
    spinner::Spinner,
};
use hive_core::agent::conversation::history::{Conversation, Origin};
use hive_core::agent::launch::ResumeSession;
use std::time::Instant;

mod row;
use row::Row;

enum Load {
    Reading,
    Ready(Vec<Conversation>),
    Failed(String),
}

struct History {
    host: Host,
    worktree: PathBuf,
    load: Load,
    query: String,
    /// Indexes into the loaded conversations that match `query`.
    matching: Vec<usize>,
    running: HashMap<ResumeSession, EntityId>,
    selected: Option<IndexPath>,
    /// When the list arrived, so its rows rise in one after another.
    arrived: Option<Instant>,
    /// Dropping the dialog cancels a read still in progress.
    _load: Option<Task<()>>,
}

impl History {
    fn conversations(&self) -> &[Conversation] {
        match &self.load {
            Load::Ready(conversations) => conversations,
            Load::Reading | Load::Failed(_) => &[],
        }
    }

    fn refilter(&mut self) {
        self.matching = self
            .conversations()
            .iter()
            .enumerate()
            .filter(|(_, conversation)| {
                matches(&self.query, &title(conversation), agent_label(conversation))
            })
            .map(|(ix, _)| ix)
            .collect();
    }

    fn loaded(&mut self, conversations: Vec<Conversation>, now: Instant) {
        self.load = Load::Ready(conversations);
        self.arrived = Some(now);
        self.refilter();
    }

    /// A quick read never shows a spinner; a slow one fades it in.
    fn reading_placeholder(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let opacity = loading::placeholder("history-reading", window, cx);
        if opacity == 0. {
            return div().into_any_element();
        }
        h_flex()
            .size_full()
            .justify_center()
            .p_4()
            .gap_2()
            .opacity(opacity)
            .text_color(cx.theme().muted_foreground)
            .child(Spinner::new().xsmall())
            .child(empty_message(&self.load, &self.query).to_owned())
            .into_any_element()
    }
}

impl ListDelegate for History {
    type Item = Row;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matching.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<Row> {
        let conversation = self.conversations().get(*self.matching.get(ix.row)?)?;
        let entrance = Arrival::since(self.arrived, window, cx).row(ix.row);
        let session = conversation.session();
        let detail = format!("{} · {}", agent_label(conversation), conversation.age());
        Some(
            Row::new(
                format!("history-{}", session.id()).into(),
                session.agent(),
                title(conversation).into(),
                detail.into(),
            )
            .open(self.running.contains_key(session))
            .entrance(entrance),
        )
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
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.into();
        self.refilter();
        Task::ready(())
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(conversation) = self
            .selected
            .and_then(|ix| self.matching.get(ix.row))
            .and_then(|&ix| self.conversations().get(ix))
        else {
            return;
        };
        let session = conversation.session().clone();
        let (host, worktree) = (self.host.clone(), self.worktree.clone());
        window.close_dialog(cx);
        // Run after the dialog returns focus; otherwise it would steal focus from the new tab.
        window.defer(cx, move |_, cx| {
            let agents = AppState::get(cx).agents.clone();
            agents.update(cx, |agents, cx| agents.resume(host, worktree, session, cx));
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        window.close_dialog(cx);
    }

    fn render_empty(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        match self.load {
            Load::Reading => self.reading_placeholder(window, cx),
            Load::Ready(_) | Load::Failed(_) => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p_4()
                .text_sm()
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(empty_message(&self.load, &self.query).to_owned())
                .into_any_element(),
        }
    }
}

/// Opens the history of the selected worktree, or of the project when it has none.
pub(crate) fn open_selected(window: &mut Window, cx: &mut App) {
    let projects = AppState::get(cx).projects.read(cx);
    let Some((project, worktree)) = projects.selection() else {
        return;
    };
    let host = project.host.clone();
    let path = worktree.map_or_else(|| project.path.clone(), |w| w.path.clone());
    let place = match worktree.and_then(|w| w.branch()) {
        Some(branch) => format!("{} / {branch}", project.name),
        None => project.name.clone(),
    };
    open(host, path, place, window, cx);
}

fn open(host: Host, worktree: PathBuf, place: String, window: &mut Window, cx: &mut App) {
    let app = AppState::get(cx);
    let agents = app.agents.clone();
    let delegate = History {
        load: Load::Reading,
        running: agents.read(cx).running(&host, cx),
        host: host.clone(),
        worktree: worktree.clone(),
        query: String::new(),
        matching: Vec::new(),
        selected: None,
        arrived: None,
        _load: None,
    };
    let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(true));
    list.update(cx, |list, cx| {
        list.set_selected_index(Some(IndexPath::default()), window, cx);
    });
    {
        let read = agents.read(cx).history(&host, &worktree, cx);
        let weak = list.downgrade();
        let load = cx.spawn(async move |cx| {
            let conversations = read.await;
            let _ = weak.update(cx, |list, cx| {
                let now = cx.background_executor().now();
                match conversations {
                    Ok(conversations) => list.delegate_mut().loaded(conversations, now),
                    Err(error) => {
                        tracing::warn!(%error, "could not read conversation history");
                        list.delegate_mut().load = Load::Failed(error);
                    }
                }
                cx.notify();
            });
        });
        list.update(cx, |list, _| list.delegate_mut()._load = Some(load));
    }
    let weak = list.downgrade();
    // The dialog closure retains the subscription exactly as long as the list is visible.
    let subscription = cx.observe(&agents, move |agents, cx| {
        let running = agents.read(cx).running(&host, cx);
        let _ = weak.update(cx, |list, cx| {
            list.delegate_mut().running = running;
            cx.notify();
        });
    });
    let initial_focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            let list = list.clone();
            window.defer(cx, move |window, cx| {
                list.update(cx, |list, cx| list.focus(window, cx))
            });
        }
        let _keep_alive = &subscription;
        dialog
            .title(format!("Conversation history · {place}"))
            .w(switcher::WIDTH)
            .child(
                List::new(&list)
                    .h(switcher::HEIGHT)
                    .search_placeholder("Search conversations…"),
            )
            .child(footer(cx))
    });
}

fn footer(cx: &App) -> impl IntoElement {
    let hint = |key: &'static str, label: &'static str| {
        h_flex()
            .gap_1()
            .children(
                Keystroke::parse(key)
                    .ok()
                    .map(|key| key_hint::render(&key, cx)),
            )
            .child(label)
    };
    h_flex()
        .pt_2()
        .justify_between()
        .gap_3()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .truncate()
                .child("Claude Code, Codex and Antigravity conversations in this folder"),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_3()
                .child(hint("enter", "Resume"))
                .child(hint("escape", "Close")),
        )
}

fn title(conversation: &Conversation) -> String {
    conversation
        .title()
        .unwrap_or("Untitled conversation")
        .to_owned()
}

fn agent_label(conversation: &Conversation) -> &'static str {
    match conversation.origin() {
        Origin::ClaudeApp => "Claude app",
        Origin::Cli => conversation.session().agent().name(),
    }
}

/// Every word of the query must occur in the title or the agent's name, ignoring case.
fn matches(query: &str, title: &str, agent: &str) -> bool {
    let haystack = format!("{title} {agent}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|term| haystack.contains(term))
}

fn empty_message<'a>(load: &'a Load, query: &str) -> &'a str {
    match (load, query.trim().is_empty()) {
        (Load::Reading, _) => "Reading conversations…",
        (Load::Failed(error), _) => error,
        (Load::Ready(_), true) => {
            "No Claude Code, Codex or Antigravity conversations in this folder yet."
        }
        (Load::Ready(_), false) => "No matching conversations. Try another search.",
    }
}

#[cfg(test)]
mod tests {
    use super::{Load, empty_message, matches};

    #[test]
    fn every_search_term_must_match_title_or_agent() {
        assert!(matches("", "Fix the build", "Codex"));
        assert!(matches("build codex", "Fix the build", "Codex"));
        assert!(matches("claude app", "Release notes", "Claude app"));
        assert!(matches(
            "seo antigravity",
            "SEO recommendations",
            "Antigravity"
        ));
        assert!(!matches("build claude", "Fix the build", "Codex"));
    }

    #[test]
    fn search_ignores_case_including_cyrillic() {
        assert!(matches("ЗБІРКУ", "Виправити збірку", "Claude Code"));
        assert!(matches(
            "  виправити   CLAUDE ",
            "Виправити збірку",
            "Claude Code"
        ));
    }

    #[test]
    fn empty_state_names_reading_remote_no_history_and_no_match() {
        assert_eq!(empty_message(&Load::Reading, ""), "Reading conversations…");
        assert_eq!(
            empty_message(&Load::Failed("offline".into()), "x"),
            "offline"
        );
        assert_eq!(
            empty_message(&Load::Ready(Vec::new()), " "),
            "No Claude Code, Codex or Antigravity conversations in this folder yet."
        );
        assert_eq!(
            empty_message(&Load::Ready(Vec::new()), "missing"),
            "No matching conversations. Try another search."
        );
    }
}

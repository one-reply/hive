//! Which agents the agent draft dialog offers, which it picks first, and what it says will
//! happen to the draft.
use super::*;
use crate::{state::agents::AgentSession, ui::agent_logo};
use gpui_kit::component::searchable_list::SearchableListItem;
use hive_core::agent::AgentKind;

/// Where the draft goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Destination {
    /// An agent CLI in this worktree: its running session, or a new one.
    Local(AgentKind),
    /// A running agent on the SSH host, shown once the draft is copied.
    Remote(EntityId),
}

/// One agent the dialog offers, a row of its agent select.
#[derive(Clone, Debug, PartialEq, IntoElement)]
pub(super) struct Choice {
    pub(super) destination: Destination,
    kind: AgentKind,
    label: SharedString,
    running: bool,
}

impl SearchableListItem for Choice {
    type Value = Destination;
    fn title(&self) -> SharedString {
        match self.running {
            true => format!("{} (running)", self.label).into(),
            false => self.label.clone(),
        }
    }
    fn display_title(&self) -> Option<AnyElement> {
        Some(self.clone().into_any_element())
    }
    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.clone()
    }
    fn value(&self) -> &Destination {
        &self.destination
    }
}

/// The agent's logo and name; one already running in the worktree says so.
impl RenderOnce for Choice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(agent_logo::icon(self.kind, cx).size_4().flex_none())
            .child(div().min_w_0().truncate().child(self.label))
            .when(self.running, |row| {
                row.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().size_1p5().rounded_full().bg(theme.success))
                        .child("Running"),
                )
            })
    }
}

/// The agents to offer and the one started last in the worktree. Here: the CLIs found on
/// this Mac and any agent already running in the worktree. On an SSH host only running
/// agents can take a draft.
pub(super) fn offered(
    agents: &Entity<Agents>,
    target: &Target,
    cx: &App,
) -> (Vec<Choice>, Option<Destination>) {
    let agents = agents.read(cx);
    let sessions = agents.sessions(&target.host, &target.path);
    if !target.host.is_local() {
        let latest = sessions
            .last()
            .map(|session| Destination::Remote(session.session));
        return (sessions.iter().map(remote_choice).collect(), latest);
    }
    let running: Vec<_> = sessions.iter().map(|session| session.kind).collect();
    let latest = running.last().copied().map(Destination::Local);
    (local_choices(agents.installed(), &running), latest)
}

/// Every kind found installed or running, in `AgentKind::ALL` order.
fn local_choices(installed: &[AgentKind], running: &[AgentKind]) -> Vec<Choice> {
    AgentKind::ALL
        .into_iter()
        .filter(|kind| installed.contains(kind) || running.contains(kind))
        .map(|kind| Choice {
            destination: Destination::Local(kind),
            kind,
            label: kind.name().into(),
            running: running.contains(&kind),
        })
        .collect()
}

/// A remote agent goes by the name `hive agent start` gave it, else its terminal title.
fn remote_choice(session: &AgentSession) -> Choice {
    Choice {
        destination: Destination::Remote(session.session),
        kind: session.kind,
        label: session
            .name
            .clone()
            .or_else(|| session.title.clone())
            .unwrap_or_else(|| session.kind.name().into()),
        running: true,
    }
}

/// The first offered of `preferred`, else the first choice; `None` when nothing is offered.
pub(super) fn chosen(
    choices: &[Choice],
    preferred: impl IntoIterator<Item = Option<Destination>>,
) -> Option<Destination> {
    preferred
        .into_iter()
        .flatten()
        .find(|destination| {
            choices
                .iter()
                .any(|choice| choice.destination == *destination)
        })
        .or_else(|| choices.first().map(|choice| choice.destination))
}

/// What the dialog says will happen, and its button.
pub(super) fn wording(choice: Option<&Choice>, local: bool) -> (SharedString, &'static str) {
    match choice {
        Some(Choice {
            destination: Destination::Local(_),
            label,
            running: true,
            ..
        }) => (
            format!("Pastes into {label}, already running in this worktree. Nothing is submitted.")
                .into(),
            "Prepare draft",
        ),
        Some(Choice {
            destination: Destination::Local(_),
            label,
            ..
        }) => (
            format!("Opens {label} in this worktree and pastes the draft. Nothing is submitted.")
                .into(),
            "Prepare draft",
        ),
        Some(Choice {
            destination: Destination::Remote(_),
            ..
        }) => (
            "Copies the draft and shows the agent. Paste it when ready.".into(),
            "Copy & show agent",
        ),
        None if local => (
            "No agent CLI was found on this Mac, so the draft is only copied.".into(),
            "Copy draft",
        ),
        None => (
            "No agent is running in this worktree on the host, so the draft is only copied.".into(),
            "Copy draft",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Destination, chosen, local_choices, wording};
    use hive_core::agent::AgentKind;

    fn kinds(choices: &[Choice]) -> Vec<(AgentKind, bool)> {
        choices
            .iter()
            .map(|choice| (choice.kind, choice.running))
            .collect()
    }

    #[test]
    fn only_installed_or_running_agents_are_offered_in_catalog_order() {
        let choices = local_choices(
            &[AgentKind::Codex, AgentKind::ClaudeCode],
            &[AgentKind::Antigravity, AgentKind::Codex],
        );
        assert_eq!(
            kinds(&choices),
            [
                (AgentKind::ClaudeCode, false),
                (AgentKind::Codex, true),
                (AgentKind::Antigravity, true),
            ]
        );
        assert!(local_choices(&[], &[]).is_empty());
    }

    #[test]
    fn the_latest_agent_is_chosen_then_the_default_then_the_first() {
        use Destination::Local;
        let choices = local_choices(&[AgentKind::ClaudeCode, AgentKind::Codex], &[]);
        let claude = Some(Local(AgentKind::ClaudeCode));
        let codex = Some(Local(AgentKind::Codex));
        let missing = Some(Local(AgentKind::Aider));
        assert_eq!(chosen(&choices, [codex, claude]), codex);
        assert_eq!(chosen(&choices, [None, codex]), codex);
        assert_eq!(chosen(&choices, [missing, codex]), codex);
        assert_eq!(chosen(&choices, [missing, missing]), claude);
        assert_eq!(chosen(&[], [codex, claude]), None);
    }

    #[test]
    fn the_wording_says_whether_the_draft_reaches_an_agent_or_is_only_copied() {
        let choices = local_choices(&[AgentKind::Codex], &[AgentKind::ClaudeCode]);
        let (running, ok) = wording(choices.first(), true);
        assert!(running.contains("Claude Code, already running") && ok == "Prepare draft");
        let (opens, _) = wording(choices.get(1), true);
        assert!(opens.starts_with("Opens Codex"));
        assert_eq!(wording(None, true).1, "Copy draft");
        assert!(wording(None, false).0.contains("on the host"));
    }
}

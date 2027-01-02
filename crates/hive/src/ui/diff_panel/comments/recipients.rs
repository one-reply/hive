//! Running agents in the reviewed worktree as recipients of a review draft: their logo,
//! human-readable name (never a raw entity id), task title, live status, and dialog copy.
use crate::{state::agents::AgentSession, ui::agent_logo};
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, h_flex, searchable_list::SearchableListItem,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::agent::{AgentKind, AgentStatus};

/// One running agent session offered in the "Send to" picker.
#[derive(Clone, Debug, PartialEq, IntoElement)]
pub(super) struct Recipient {
    pub(super) id: (EntityId, AgentKind),
    pub(super) name: SharedString,
    pub(super) detail: Option<SharedString>,
    pub(super) status: AgentStatus,
}

impl SearchableListItem for Recipient {
    type Value = (EntityId, AgentKind);

    fn title(&self) -> SharedString {
        match &self.detail {
            Some(detail) => format!("{} · {} ({})", self.name, detail, self.status.label()).into(),
            None => format!("{} ({})", self.name, self.status.label()).into(),
        }
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(self.clone().into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

impl RenderOnce for Recipient {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let dot = status_color(self.status, cx);
        h_flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(agent_logo::icon(self.id.1, cx).size_4().flex_none())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.name),
            )
            .when_some(self.detail, |row, detail| {
                row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().size_1p5().rounded_full().bg(dot))
                    .child(self.status.label()),
            )
    }
}

fn status_color(status: AgentStatus, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status {
        AgentStatus::Working => theme.ring,
        AgentStatus::WaitingInput | AgentStatus::WaitingApproval => theme.warning,
        AgentStatus::Done => theme.success,
        AgentStatus::Failed => theme.danger,
        AgentStatus::Idle => theme.muted_foreground,
    }
}

/// Formats running `sessions` for the picker, numbering only panes that share the same agent
/// and pane name (`Codex #1`, `Codex #2`).
pub(super) fn recipients(sessions: &[AgentSession]) -> Vec<Recipient> {
    sessions
        .iter()
        .map(|session| Recipient {
            id: (session.session, session.kind),
            name: session.display_name(sessions).into(),
            detail: task_detail(session),
            status: session.display_status(),
        })
        .collect()
}

/// Keeps a terminal title only when it adds task context beyond the CLI or pane name.
fn task_detail(session: &AgentSession) -> Option<SharedString> {
    let title = session.title.as_deref()?.trim();
    if title.is_empty() {
        return None;
    }
    let redundant = [
        Some("agent"),
        Some(session.kind.name()),
        Some(session.kind.executable()),
        session.name.as_deref().map(str::trim),
    ]
    .into_iter()
    .flatten()
    .any(|known| title.eq_ignore_ascii_case(known));
    (!redundant).then(|| title.to_owned().into())
}

/// Preselects the active session when offered, else the last running session in the worktree.
pub(super) fn selected_index(choices: &[Recipient], active: Option<EntityId>) -> Option<IndexPath> {
    let row = active
        .and_then(|id| choices.iter().position(|choice| choice.id.0 == id))
        .or_else(|| choices.len().checked_sub(1))?;
    Some(IndexPath::default().row(row))
}

/// Subtitle and primary button label for the current recipient selection.
pub(super) fn wording(
    recipient: Option<&Recipient>,
    any_running: bool,
    local: bool,
    starts: Option<AgentKind>,
) -> (SharedString, &'static str) {
    match (recipient, local) {
        (Some(recipient), true) => (
            format!(
                "Pastes into {} in this worktree. Nothing is submitted.",
                recipient.name
            )
            .into(),
            "Paste into agent",
        ),
        (Some(recipient), false) => (
            format!(
                "Copies the feedback and shows {}. Paste it when ready.",
                recipient.name
            )
            .into(),
            "Copy & go to agent",
        ),
        (None, _) if let Some(agent) = starts => (
            format!(
                "No agent is running in this worktree, so Hive starts {} and pastes this there. Nothing is submitted.",
                agent.name()
            )
            .into(),
            "Start agent",
        ),
        (None, _) if any_running => (
            "Copies the feedback to the clipboard without switching panes.".into(),
            "Copy",
        ),
        (None, _) => (
            "No agent is running in this worktree, so the feedback is copied to the clipboard."
                .into(),
            "Copy",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Recipient, recipients, selected_index, wording};
    use crate::state::agents::AgentSession;
    use gpui_kit::EntityId;
    use hive_core::agent::{AgentKind, AgentStatus};

    fn session(
        id: u64,
        kind: AgentKind,
        name: Option<&str>,
        title: Option<&str>,
        status: AgentStatus,
    ) -> AgentSession {
        AgentSession {
            session: EntityId::from(id),
            kind,
            status,
            reported: true,
            unread: false,
            title: title.map(Into::into),
            name: name.map(Into::into),
        }
    }

    #[test]
    fn single_and_named_sessions_omit_ordinals_while_duplicates_get_clean_numbers() {
        let single = recipients(&[session(
            4294967398,
            AgentKind::Codex,
            None,
            Some("Codex"),
            AgentStatus::Idle,
        )]);
        assert_eq!(single[0].name.as_ref(), "Codex");
        assert_eq!(single[0].detail, None);
        assert!(!single[0].name.contains("4294967398"));

        let list = recipients(&[
            session(1, AgentKind::Codex, None, None, AgentStatus::Working),
            session(
                2,
                AgentKind::Codex,
                None,
                Some("Fix auth flow"),
                AgentStatus::Idle,
            ),
            session(
                3,
                AgentKind::Codex,
                Some("qa"),
                Some("qa"),
                AgentStatus::Done,
            ),
            session(
                4,
                AgentKind::ClaudeCode,
                None,
                Some("Review API"),
                AgentStatus::WaitingInput,
            ),
        ]);
        let summary: Vec<(&str, Option<&str>)> = list
            .iter()
            .map(|r| (r.name.as_ref(), r.detail.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                ("Codex #1", None),
                ("Codex #2", Some("Fix auth flow")),
                ("Codex / qa", None),
                ("Claude Code", Some("Review API")),
            ]
        );
    }

    #[test]
    fn preselection_prefers_the_active_session_then_the_last_running_one() {
        let list = recipients(&[
            session(10, AgentKind::Codex, None, None, AgentStatus::Idle),
            session(20, AgentKind::ClaudeCode, None, None, AgentStatus::Idle),
        ]);
        assert_eq!(
            selected_index(&list, Some(EntityId::from(10))).map(|ix| ix.row),
            Some(0)
        );
        assert_eq!(
            selected_index(&list, Some(EntityId::from(99))).map(|ix| ix.row),
            Some(1)
        );
        assert_eq!(selected_index(&list, None).map(|ix| ix.row), Some(1));
        assert_eq!(selected_index(&[], Some(EntityId::from(10))), None);
    }

    #[test]
    fn only_a_chosen_local_agent_gets_the_draft_pasted() {
        let recipient = Recipient {
            id: (EntityId::from(1), AgentKind::Codex),
            name: "Codex".into(),
            detail: None,
            status: AgentStatus::Idle,
        };
        let (local_hint, local_ok) = wording(Some(&recipient), true, true, None);
        assert_eq!(local_ok, "Paste into agent");
        assert!(local_hint.contains("Pastes into Codex"));

        let (ssh_hint, ssh_ok) = wording(Some(&recipient), true, false, None);
        assert_eq!(ssh_ok, "Copy & go to agent");
        assert!(ssh_hint.contains("shows Codex"));

        assert_eq!(wording(None, true, true, None).1, "Copy");
        assert_eq!(wording(None, false, false, None).1, "Copy");
        assert!(
            wording(None, false, true, None)
                .0
                .contains("No agent is running")
        );
        let (start_hint, start_ok) = wording(None, false, true, Some(AgentKind::ClaudeCode));
        assert!(
            start_hint.contains("starts Claude Code")
                && start_hint.contains("Nothing is submitted")
        );
        assert_eq!(start_ok, "Start agent");
    }
}

//! A note and a batch of review comments use the same pane identity and delivery checks.
use super::recipients::{Recipient, recipients, selected_index, wording};
use super::*;
use crate::state::agents::ReviewDraftError;
use gpui_kit::component::{searchable_list::SearchableVec, select::SelectState};

pub(super) struct Picker {
    target: Target,
    agents: Entity<Agents>,
    pub(super) select: Entity<SelectState<SearchableVec<Recipient>>>,
    choices: Vec<Recipient>,
    /// Agent to start when nothing runs in the worktree; without one the text is copied.
    start_with: Option<AgentKind>,
    error: Option<ReviewDraftError>,
    _subscriptions: Vec<Subscription>,
}

impl Picker {
    pub(super) fn new(
        target: &Target,
        agents: Entity<Agents>,
        start_with: Option<AgentKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = agents.read(cx);
        let choices = recipients(state.sessions(&target.host, &target.path));
        let active = state.active_session(&target.host, &target.path, cx);
        let selected = selected_index(&choices, active);
        let select = cx
            .new(|cx| SelectState::new(SearchableVec::new(choices.clone()), selected, window, cx));
        let subscriptions = vec![
            cx.observe(&select, |this, select, cx| {
                if select.read(cx).selected_value().is_some()
                    || this.error == Some(ReviewDraftError::PendingDraft)
                {
                    this.error = None;
                }
                cx.notify();
            }),
            cx.observe_in(&agents, window, |this, _, window, cx| {
                this.refresh(window, cx);
            }),
        ];
        Self {
            target: target.clone(),
            agents,
            select,
            choices,
            // Hive cannot paste into an agent on another host.
            start_with: start_with.filter(|_| target.host.is_local()),
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices = recipients(
            self.agents
                .read(cx)
                .sessions(&self.target.host, &self.target.path),
        );
        if choices == self.choices {
            return;
        }
        self.choices = choices;
        self.select.update(cx, |select, cx| {
            // set_items follows the selected value across reordering and clears a vanished pane.
            let had_recipient = select.selected_value().is_some();
            select.set_items(SearchableVec::new(self.choices.clone()), window, cx);
            if had_recipient && select.selected_value().is_none() {
                self.error = Some(ReviewDraftError::RecipientGone);
            }
        });
    }

    /// The agent that would be started for the text, when there is no running one to choose.
    pub(super) fn starts(&self) -> Option<AgentKind> {
        self.start_with.filter(|_| self.choices.is_empty())
    }

    pub(super) fn field(&self) -> Select<SearchableVec<Recipient>> {
        Select::new(&self.select)
            .cleanable(true)
            .placeholder("Copy to clipboard only")
            .w_full()
    }

    pub(super) fn wording(&self, cx: &App) -> (SharedString, &'static str) {
        let chosen = self.select.read(cx).selected_value();
        let recipient = self.choices.iter().find(|r| Some(&r.id) == chosen);
        wording(
            recipient,
            !self.choices.is_empty(),
            self.target.host.is_local(),
            self.starts(),
        )
    }

    pub(super) fn warning(&self, cx: &App) -> Option<Div> {
        let message = match self.error? {
            ReviewDraftError::PendingDraft => {
                "Insert or dismiss the previous draft in this session first."
            }
            ReviewDraftError::RecipientGone => {
                "This session closed. Choose another agent or copy your draft."
            }
        };
        Some(
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(Icon::new(Lucide::CircleAlert).size_3p5().flex_none())
                .child(message),
        )
    }

    pub(super) fn send(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SendOutcome {
        if prompt.trim().is_empty() {
            return SendOutcome::Empty;
        }
        let Some((id, kind)) = self.select.read(cx).selected_value().copied() else {
            if let Some(agent) = self.starts() {
                return SendOutcome::Start(agent, prompt);
            }
            cx.write_to_clipboard(ClipboardItem::new_string(prompt));
            return SendOutcome::Sent(None);
        };
        let delivered = if self.target.host.is_local() {
            self.agents.update(cx, |agents, cx| {
                agents.prepare_review_draft(&self.target, id, kind, prompt, cx)
            })
        } else {
            let agents = self.agents.read(cx);
            let belongs_to_review = agents
                .sessions(&self.target.host, &self.target.path)
                .iter()
                .any(|session| session.session == id && session.kind == kind);
            if belongs_to_review && agents.can_reveal_agent(id, kind, cx) {
                cx.write_to_clipboard(ClipboardItem::new_string(prompt));
                Ok(())
            } else {
                Err(ReviewDraftError::RecipientGone)
            }
        };
        if let Err(error) = delivered {
            self.error = Some(error);
            if error == ReviewDraftError::RecipientGone {
                self.refresh(window, cx);
                self.select
                    .update(cx, |select, cx| select.set_selected_index(None, window, cx));
            }
            cx.notify();
            return SendOutcome::Blocked;
        }
        SendOutcome::Sent(Some(id))
    }
}

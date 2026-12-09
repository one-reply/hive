//! Review drafts stay local until sent: a local agent gets them pasted without Enter, any
//! other destination through the clipboard. Nothing submits input to a CLI.
use super::*;
use crate::state::agents::Agents;
use crate::ui::text_field::TextField;
use gpui_kit::component::diff::DiffLineRange;
use gpui_kit::component::{
    IndexPath, WindowExt as _,
    dialog::DialogButtonProps,
    input::{Textarea, TextareaState},
    searchable_list::{SearchableListItem, SearchableVec},
    select::{Select, SelectState},
};
use gpui_kit::prelude::FluentBuilder as _;
use hive_core::agent::AgentKind;
use hive_core::git::review_notes::{self, Note};
use hive_core::projects::Target;
use std::{cell::Cell, rc::Rc};

const WIDTH: Pixels = px(640.);
const ROWS: usize = 7;

#[derive(Clone)]
struct Recipient {
    id: (EntityId, AgentKind),
    label: SharedString,
}

impl SearchableListItem for Recipient {
    type Value = (EntityId, AgentKind);

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

fn recipients(agents: &Agents, target: &Target) -> Vec<Recipient> {
    agents
        .sessions(&target.host, &target.path)
        .iter()
        .map(|session| Recipient {
            id: (session.session, session.kind),
            label: format!(
                "{} · {} ({})",
                session.kind.name(),
                session.title.as_deref().unwrap_or("Agent"),
                session.session
            )
            .into(),
        })
        .collect()
}

impl DiffPanel {
    pub(super) fn add_note(&self, range: DiffLineRange, window: &mut Window, cx: &mut App) {
        let Some(block) = self.review.read(cx).blocks.get(range.path()) else {
            return;
        };
        let request = block.entry.request.clone();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(ROWS)
                .placeholder("What should the agent change?")
        });
        let git = self.git.clone();
        let initial_focus = Cell::new(true);
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                let input = input.clone();
                window.defer(cx, move |window, cx| {
                    input.focus_handle(cx).focus(window, cx)
                });
            }
            let (input, git, request, range) =
                (input.clone(), git.clone(), request.clone(), range.clone());
            dialog
                .title(format!(
                    "{} · lines {}–{}",
                    request.path,
                    range.start(),
                    range.end()
                ))
                .w(WIDTH)
                .child(TextField::textarea(Textarea::new(&input), &input, cx))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Add to review")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let text = input.read(cx).value().to_string();
                            if text.trim().is_empty() {
                                return false;
                            }
                            git.update(cx, |git, cx| {
                                git.add_note(
                                    request.target.clone(),
                                    Note {
                                        path: request.path.clone(),
                                        source: request.source.clone(),
                                        start: line(range.side(), range.start()),
                                        end: line(range.end_side(), range.end()),
                                        text,
                                    },
                                    cx,
                                )
                            });
                            true
                        }),
                )
        });
    }

    pub(super) fn review_prompt(&self, window: &mut Window, cx: &mut App) {
        let target = self.review.read(cx).request.target.clone();
        let notes = self.git.read(cx).notes(&target);
        let prompt = review_notes::prompt(notes);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(ROWS * 2)
                .default_value(prompt)
        });
        let agents = AppState::get(cx).agents.clone();
        let choices = recipients(agents.read(cx), &target);
        let selected = (!choices.is_empty()).then_some(IndexPath::default());
        let select =
            cx.new(|cx| SelectState::new(SearchableVec::new(choices), selected, window, cx));
        let git = self.git.clone();
        let unavailable = Rc::new(Cell::new(false));
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            let (input, select, agents) = (input.clone(), select.clone(), agents.clone());
            let (git, target) = (git.clone(), target.clone());
            let unavailable = unavailable.clone();
            let chosen = select.read(cx).selected_value().is_some();
            let local = target.host.is_local();
            let cleared = target.clone();
            let hover = Hover::new("clear-review", window, cx);
            dialog
                .title("Review feedback")
                .w(WIDTH)
                .child(TextField::textarea(Textarea::new(&input), &input, cx))
                .child(
                    Select::new(&select)
                        .cleanable(true)
                        .placeholder("Copy only")
                        .w_full(),
                )
                .child(
                    Button::new("clear-review")
                        .cursor_pointer()
                        .small()
                        .label("Clear review draft")
                        .on_click(move |_, window, cx| {
                            git.update(cx, |git, cx| git.clear_notes(&cleared, cx));
                            window.close_dialog(cx);
                        })
                        .smooth_hover(ButtonLook::Ghost, &hover, cx),
                )
                .when(unavailable.get() && !chosen, |dialog| dialog.child(
                    div().text_sm().text_color(cx.theme().danger)
                        .child("The selected agent is no longer available. Choose another agent or copy your draft.")
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(ok_text(local, chosen))
                        .show_cancel(true)
                        .on_ok(move |_, window, cx| {
                            let prompt = input.read(cx).value().to_string();
                            let chosen = select.read(cx).selected_value().copied();
                            if send(prompt, chosen, &target, &agents, window, cx) {
                                return true;
                            }
                            unavailable.set(true);
                            let choices = recipients(agents.read(cx), &target);
                            select.update(cx, |select, cx| {
                                select.set_items(SearchableVec::new(choices), window, cx);
                                select.set_selected_index(None, window, cx);
                            });
                            false
                        }),
                )
        });
    }
}

fn ok_text(local: bool, chosen: bool) -> &'static str {
    match (local, chosen) {
        (true, true) => "Paste into agent",
        (false, true) => "Copy & go to agent",
        (_, false) => "Copy",
    }
}

/// A local agent gets the draft pasted, not submitted; an agent on an SSH host cannot be
/// typed into from here, so the draft is copied and its pane shown.
fn send(
    prompt: String,
    chosen: Option<(EntityId, AgentKind)>,
    target: &Target,
    agents: &Entity<Agents>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if let Some((id, kind)) = chosen.filter(|_| target.host.is_local()) {
        if !agents.update(cx, |agents, cx| {
            agents.prepare_review_draft(target, id, kind, prompt, cx)
        }) {
            return false;
        }
    } else {
        cx.write_to_clipboard(ClipboardItem::new_string(prompt));
    }
    if let Some((session, _)) = chosen {
        let agents = agents.clone();
        window.defer(cx, move |_, cx| {
            agents.update(cx, |agents, cx| agents.reveal(session, cx))
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::ok_text;

    #[test]
    fn only_a_chosen_local_agent_gets_the_draft_pasted() {
        assert_eq!(ok_text(true, true), "Paste into agent");
        assert_eq!(ok_text(false, true), "Copy & go to agent");
        assert_eq!(ok_text(true, false), "Copy");
        assert_eq!(ok_text(false, false), "Copy");
    }
}

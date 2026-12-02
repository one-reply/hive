//! Review drafts stay local until sent: a local agent gets them pasted without Enter, any
//! other destination through the clipboard. Nothing submits input to a CLI.
use super::*;
use crate::state::{agents::Agents, documents::DocumentEvent};
use crate::ui::text_field::TextField;
use gpui_kit::component::diff::DiffLineRange;
use gpui_kit::component::{
    IndexPath, WindowExt as _,
    dialog::DialogButtonProps,
    input::{Textarea, TextareaState},
    searchable_list::SearchableVec,
    select::{Select, SelectState},
};
use hive_core::agent::AgentKind;
use hive_core::git::review_notes::{self, Note};
use hive_core::projects::Target;
use std::cell::Cell;

const WIDTH: Pixels = px(640.);
const ROWS: usize = 7;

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
        let sessions = agents
            .read(cx)
            .sessions(&target.host, &target.path)
            .to_vec();
        let labels: Vec<String> = sessions
            .iter()
            .map(|session| {
                format!(
                    "{} · {} ({})",
                    session.kind.name(),
                    session.title.as_deref().unwrap_or("Agent"),
                    session.session
                )
            })
            .collect();
        let select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(labels.clone()),
                (!labels.is_empty()).then_some(IndexPath::default()),
                window,
                cx,
            )
        });
        let git = self.git.clone();
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            let (input, select, agents, sessions, labels) = (
                input.clone(),
                select.clone(),
                agents.clone(),
                sessions.clone(),
                labels.clone(),
            );
            let (git, target) = (git.clone(), target.clone());
            let chosen = select
                .read(cx)
                .selected_value()
                .and_then(|label| labels.iter().position(|l| l == label))
                .and_then(|index| sessions.get(index))
                .map(|s| (s.session, s.kind));
            let local = target.host.is_local();
            let cleared = target.clone();
            let hover = Hover::new("clear-review", window, cx);
            dialog
                .title("Review feedback")
                .w(WIDTH)
                .child(TextField::textarea(Textarea::new(&input), &input, cx))
                .child(
                    Select::new(&select)
                        .placeholder("Copy only — no running agent")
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
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(ok_text(local, chosen.is_some()))
                        .show_cancel(true)
                        .on_ok(move |_, window, cx| {
                            let prompt = input.read(cx).value().to_string();
                            send(prompt, chosen, &target, &agents, window, cx);
                            true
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
) {
    if let Some((_, kind)) = chosen.filter(|_| target.host.is_local()) {
        let target = target.clone();
        window.defer(cx, move |_, cx| {
            AppState::get(cx).documents.clone().update(cx, |_, cx| {
                cx.emit(DocumentEvent::AgentDraft(target, kind, prompt))
            })
        });
        return;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(prompt));
    if let Some((session, _)) = chosen {
        let agents = agents.clone();
        window.defer(cx, move |_, cx| {
            agents.update(cx, |agents, cx| agents.reveal(session, cx))
        });
    }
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

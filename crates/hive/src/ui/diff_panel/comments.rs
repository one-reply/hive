//! Review drafts stay local until sent: a local agent gets them pasted without Enter, any
//! other destination through the clipboard. Nothing submits input to a CLI.
use super::*;
use crate::{
    state::agents::Agents,
    ui::{
        copied::Copied,
        dialog::{field, initial_focus},
        key_hint,
        text_field::TextField,
    },
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::diff::DiffLineRange;
use gpui_kit::component::{
    Icon, WindowExt as _,
    dialog::DialogButtonProps,
    input::{Enter, Textarea, TextareaState},
    searchable_list::SearchableVec,
    select::{Select, SelectState},
};
use gpui_kit::prelude::FluentBuilder as _;
use hive_core::{
    git::review_notes::{self, Note},
    projects::Target,
    settings::FileIcons,
};
use notes::{range_label, render_notes_card};
use recipients::{Recipient, recipients, selected_index, wording};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

mod notes;
mod recipients;

const WIDTH: Pixels = px(640.);
const NOTE_MIN_ROWS: usize = 4;
const NOTE_MAX_ROWS: usize = 10;
const FEEDBACK_MIN_ROWS: usize = 6;
const FEEDBACK_MAX_ROWS: usize = 12;

#[derive(Clone)]
pub(super) struct DraftPrompt {
    pub(super) input: Entity<TextareaState>,
    pub(super) last_generated: Rc<RefCell<String>>,
}

impl DraftPrompt {
    pub(super) fn is_untouched(&self, cx: &App) -> bool {
        self.input.read(cx).value().as_ref() == self.last_generated.borrow().as_str()
    }

    pub(super) fn replace(&self, prompt: String, window: &mut Window, cx: &mut App) {
        *self.last_generated.borrow_mut() = prompt.clone();
        self.input
            .update(cx, |input, cx| input.set_value(prompt, window, cx));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendOutcome {
    Sent(Option<EntityId>),
    Empty,
    RecipientGone,
}

impl DiffPanel {
    pub(super) fn add_note(&self, range: DiffLineRange, window: &mut Window, cx: &mut App) {
        let Some(block) = self.review.read(cx).blocks.get(range.path()) else {
            return;
        };
        let request = block.entry.request.clone();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(NOTE_MIN_ROWS, NOTE_MAX_ROWS)
                .placeholder("What should the agent change?")
        });
        let git = self.git.clone();
        let focus_input = initial_focus(input.focus_handle(cx));
        let heading = format!(
            "{} · {}",
            request.path,
            range_label(range.start(), range.end())
        );
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            focus_input(window, cx);
            let input_field = input.clone();
            let submit = Rc::new({
                let (input, git, request, range) =
                    (input.clone(), git.clone(), request.clone(), range.clone());
                move |window: &mut Window, cx: &mut App| {
                    let text = input.read(cx).value().to_string();
                    if text.trim().is_empty() {
                        input.focus_handle(cx).focus(window, cx);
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
                }
            });
            let by_shortcut = submit.clone();
            dialog
                .icon(Icon::new(Lucide::MessageSquarePlus))
                .title(heading.clone())
                .description(
                    "Saved to this worktree's local review draft until you send or clear it.",
                )
                .w(WIDTH)
                .max_w(WIDTH)
                .child(
                    v_flex()
                        .gap_1p5()
                        .capture_action(move |enter: &Enter, window, cx| {
                            if enter.secondary {
                                cx.stop_propagation();
                                if by_shortcut(window, cx) {
                                    window.close_dialog(cx);
                                }
                            }
                        })
                        .child(TextField::textarea(
                            Textarea::new(&input_field),
                            &input_field,
                            cx,
                        ))
                        .child(key_hints("Add to review", cx)),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Add to review")
                        .show_cancel(true)
                        .on_ok(move |_, window, cx| submit(window, cx)),
                )
        });
    }

    pub(super) fn review_prompt(&self, window: &mut Window, cx: &mut App) {
        let target = self.review.read(cx).request.target.clone();
        let icon_mode = self.store.read(cx).state.settings.files.icons;
        let agents = AppState::get(cx).agents.clone();
        open_review_dialog(target, self.git.clone(), agents, icon_mode, window, cx);
    }
}

fn open_review_dialog(
    target: Target,
    git: Entity<Git>,
    agents: Entity<Agents>,
    icon_mode: FileIcons,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = review_notes::prompt(git.read(cx).notes(&target));
    let input = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(FEEDBACK_MIN_ROWS, FEEDBACK_MAX_ROWS)
            .placeholder("Write feedback for the agent…")
            .default_value(prompt.clone())
    });
    let last_generated = Rc::new(RefCell::new(prompt));
    let (choices, selected) = {
        let agents = agents.read(cx);
        let list = recipients(agents.sessions(&target.host, &target.path));
        let active = agents.active_session(&target.host, &target.path, cx);
        let selected = selected_index(&list, active);
        (list, selected)
    };
    let listed = Rc::new(RefCell::new(choices.clone()));
    let select = cx.new(|cx| SelectState::new(SearchableVec::new(choices), selected, window, cx));
    let unavailable = Rc::new(Cell::new(false));
    let focus_input = initial_focus(input.focus_handle(cx));
    let subscriptions = (
        window.observe(&git, cx, |_, window, _| window.refresh()),
        window.observe(&input, cx, |_, window, _| window.refresh()),
        window.observe(&select, cx, |_, window, _| window.refresh()),
    );
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        let _keep_alive = &subscriptions;
        focus_input(window, cx);
        let (input, select, agents) = (input.clone(), select.clone(), agents.clone());
        let (git, target) = (git.clone(), target.clone());
        let (unavailable, listed, last_generated) = (
            unavailable.clone(),
            listed.clone(),
            last_generated.clone(),
        );
        let notes = git.read(cx).notes(&target).to_vec();
        let generated = review_notes::prompt(&notes);
        let current = input.read(cx).value().to_string();
        let edited = !notes.is_empty() && current != generated;
        let chosen_id = select.read(cx).selected_value().copied();
        if chosen_id.is_some() {
            unavailable.set(false);
        }
        let local = target.host.is_local();
        let (hint, ok) = {
            let borrowed = listed.borrow();
            let recipient = chosen_id.and_then(|id| borrowed.iter().find(|r| r.id == id));
            wording(recipient, !borrowed.is_empty(), local)
        };
        let confirm = Rc::new({
            let (input, select, listed, target, agents, unavailable) = (
                input.clone(),
                select.clone(),
                listed.clone(),
                target.clone(),
                agents.clone(),
                unavailable.clone(),
            );
            move |window: &mut Window, cx: &mut App| {
                match send(&input, &select, &listed, &target, &agents, window, cx) {
                    SendOutcome::Sent(reveal) => {
                        // Close before revealing so the dialog's focus teardown does not take
                        // focus back from the target agent pane.
                        window.close_dialog(cx);
                        if let Some(session) = reveal {
                            let agents = agents.clone();
                            window.defer(cx, move |_, cx| {
                                agents.update(cx, |agents, cx| agents.reveal(session, cx))
                            });
                        }
                    }
                    SendOutcome::Empty => {
                        input.focus_handle(cx).focus(window, cx);
                    }
                    SendOutcome::RecipientGone => {
                        unavailable.set(true);
                    }
                }
            }
        });
        let by_shortcut = confirm.clone();
        let draft = DraftPrompt {
            input: input.clone(),
            last_generated: last_generated.clone(),
        };
        let notes_section = (!notes.is_empty())
            .then(|| render_notes_card(&git, &target, &draft, icon_mode, window, cx));
        let feedback_section = render_feedback_section(
            &draft,
            generated,
            edited,
            chosen_id.is_some(),
            ok,
            window,
            cx,
        );
        dialog
            .icon(Icon::new(Lucide::MessageSquareText))
            .title("Review feedback")
            .description(hint)
            .w(WIDTH)
            .max_w(WIDTH)
            .child(
                v_flex()
                    .gap_3()
                    .capture_action(move |enter: &Enter, window, cx| {
                        if enter.secondary {
                            cx.stop_propagation();
                            by_shortcut(window, cx);
                        }
                    })
                    .children(notes_section)
                    .child(feedback_section)
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(field(
                                "Send to",
                                Select::new(&select)
                                    .cleanable(true)
                                    .placeholder("Copy to clipboard only")
                                    .w_full(),
                                cx,
                            ))
                            .when(unavailable.get() && chosen_id.is_none(), |section| {
                                section.child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(cx.theme().danger)
                                        .child(
                                            Icon::new(Lucide::CircleAlert).size_3p5().flex_none(),
                                        )
                                        .child(
                                            "The selected agent is no longer available. Choose another agent or copy your draft.",
                                        ),
                                )
                            }),
                    ),
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text(ok)
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        confirm(window, cx);
                        false
                    }),
            )
    });
}

fn render_feedback_section(
    draft: &DraftPrompt,
    generated: String,
    edited: bool,
    show_copy: bool,
    ok: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let current = draft.input.read(cx).value().to_string();
    let reset_hover = Hover::new("reset-review-prompt", window, cx);
    let copy_hover = Hover::new("copy-review-prompt", window, cx);
    let copied = Copied::new("copy-review-prompt", window, cx);
    let reset_draft = draft.clone();
    let copy_disabled = current.trim().is_empty();
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child("Feedback"),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .when(edited, |actions| {
                            actions.child(
                                Button::new("reset-review-prompt")
                                    .cursor_pointer()
                                    .xsmall()
                                    .icon(Lucide::RotateCcw)
                                    .label("Reset")
                                    .tooltip("Restore prompt from the comments above")
                                    .on_click(move |_, window, cx| {
                                        reset_draft.replace(generated.clone(), window, cx);
                                    })
                                    .smooth_hover(ButtonLook::Ghost, &reset_hover, cx),
                            )
                        })
                        .when(show_copy, |actions| {
                            actions.child(
                                Button::new("copy-review-prompt")
                                    .cursor_pointer()
                                    .xsmall()
                                    .icon(copied.icon())
                                    .label("Copy")
                                    .disabled(copy_disabled)
                                    .tooltip("Copy feedback to the clipboard")
                                    .on_click(move |_, _, cx| copied.copy(current.clone(), cx))
                                    .smooth_hover(ButtonLook::Ghost, &copy_hover, cx),
                            )
                        }),
                ),
        )
        .child(TextField::textarea(
            Textarea::new(&draft.input),
            &draft.input,
            cx,
        ))
        .child(key_hints(ok, cx))
}

fn key_hints(confirm_label: &'static str, cx: &App) -> Div {
    let os = cx.platform_info().os;
    let hint = |key: &'static str, text: &'static str| {
        h_flex()
            .items_center()
            .gap_1()
            .children(
                Keystroke::parse_with_os(key, os)
                    .ok()
                    .map(|key| key_hint::render(&key, cx)),
            )
            .child(text)
    };
    h_flex()
        .justify_end()
        .gap_4()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(hint("secondary-enter", confirm_label))
        .child(hint("enter", "New line"))
}

/// A local agent gets the draft pasted, not submitted; an agent on an SSH host cannot be
/// typed into from here, so the draft is copied and its pane shown.
fn send(
    input: &Entity<TextareaState>,
    select: &Entity<SelectState<SearchableVec<Recipient>>>,
    listed: &Rc<RefCell<Vec<Recipient>>>,
    target: &Target,
    agents: &Entity<Agents>,
    window: &mut Window,
    cx: &mut App,
) -> SendOutcome {
    let prompt = input.read(cx).value().to_string();
    if prompt.trim().is_empty() {
        return SendOutcome::Empty;
    }
    let chosen = select.read(cx).selected_value().copied();
    if let Some((id, kind)) = chosen.filter(|_| target.host.is_local()) {
        if !agents.update(cx, |agents, cx| {
            agents.prepare_review_draft(target, id, kind, prompt, cx)
        }) {
            let choices = recipients(agents.read(cx).sessions(&target.host, &target.path));
            *listed.borrow_mut() = choices.clone();
            select.update(cx, |select, cx| {
                select.set_items(SearchableVec::new(choices), window, cx);
                select.set_selected_index(None, window, cx);
            });
            return SendOutcome::RecipientGone;
        }
    } else {
        cx.write_to_clipboard(ClipboardItem::new_string(prompt));
    }
    SendOutcome::Sent(chosen.map(|(session, _)| session))
}

#[cfg(test)]
mod tests {
    use super::{
        Agents, Recipient, SearchableVec, SelectState, SendOutcome, TextareaState,
        open_review_dialog, send,
    };
    use crate::state::{git::Git, projects::Projects, store::Store};
    use crate::ui::destructive::testing::{is_open, press, window};
    use gpui_kit as gpui;
    use gpui_kit::component::IndexPath;
    use gpui_kit::{AppContext as _, ClipboardItem, TestAppContext};
    use hive_core::{
        agent::{AgentKind, AgentStatus},
        git::{
            diff::DiffSource,
            review_notes::{Line, Note},
        },
        host::Host,
        projects::Target,
        settings::FileIcons,
        state::{Access, StateError},
    };
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    fn a_closed_recipient_keeps_the_edited_feedback_available_to_copy(cx: &mut TestAppContext) {
        let cx = window(cx);
        cx.update(|window, cx| {
            let target = Target {
                host: Host::Local,
                project: "/fixture".into(),
                path: "/fixture/worktree".into(),
            };
            let agents = cx.new(|cx| Agents::new(None, cx));
            let session = cx.new(|_| ());
            let items = vec![Recipient {
                id: (session.entity_id(), AgentKind::Codex),
                name: "Codex".into(),
                detail: None,
                status: AgentStatus::Idle,
            }];
            let listed = Rc::new(RefCell::new(items.clone()));
            let select = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(items),
                    Some(IndexPath::default()),
                    window,
                    cx,
                )
            });
            let input = cx.new(|cx| TextareaState::new(window, cx).default_value("original note"));
            let edited = "edited by the reviewer\nwith a second line";
            input.update(cx, |input, cx| input.set_value(edited, window, cx));
            drop(session);
            cx.write_to_clipboard(ClipboardItem::new_string("existing clipboard".into()));

            assert_eq!(
                send(&input, &select, &listed, &target, &agents, window, cx),
                SendOutcome::RecipientGone
            );
            assert!(select.read(cx).selected_value().is_none());
            assert_eq!(input.read(cx).value().as_ref(), edited);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("existing clipboard")
            );

            assert_eq!(
                send(&input, &select, &listed, &target, &agents, window, cx),
                SendOutcome::Sent(None)
            );
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(edited)
            );

            input.update(cx, |input, cx| input.set_value("   \n  ", window, cx));
            assert_eq!(
                send(&input, &select, &listed, &target, &agents, window, cx),
                SendOutcome::Empty
            );
        });
    }

    #[gpui::test]
    fn opening_focuses_the_feedback_and_cmd_enter_submits_from_the_textarea(
        cx: &mut TestAppContext,
    ) {
        let cx = window(cx);
        let target = Target {
            host: Host::Local,
            project: "/fixture".into(),
            path: "/fixture/worktree".into(),
        };
        let store = cx.new(|cx| {
            Store::new(
                Err(StateError::Io {
                    operation: "test",
                    path: "/fixture/state.json".into(),
                    source: std::io::Error::other("read only"),
                }),
                Access::Held,
                cx,
            )
        });
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let git = cx.new(|cx| {
            let mut git = Git::new(projects, cx);
            git.add_note(
                target.clone(),
                Note {
                    path: "review.txt".into(),
                    source: DiffSource::WorkingTree,
                    start: Line::Modified(2),
                    end: Line::Modified(2),
                    text: "Check edge case".into(),
                },
                cx,
            );
            git.add_note(
                target.clone(),
                Note {
                    path: "src/lib.rs".into(),
                    source: DiffSource::Staged,
                    start: Line::Original(4),
                    end: Line::Modified(8),
                    text: "Preserve existing behavior".into(),
                },
                cx,
            );
            git
        });
        let agents = cx.new(|cx| Agents::new(None, cx));
        cx.update(|window, cx| {
            open_review_dialog(
                target.clone(),
                git.clone(),
                agents.clone(),
                FileIcons::default(),
                window,
                cx,
            );
        });
        cx.run_until_parked();
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        assert!(is_open(cx));

        cx.simulate_input("Extra instruction ");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        press("cmd-enter", cx);
        assert!(!is_open(cx));
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert!(
            copied.as_deref().is_some_and(
                |text| text.contains("Extra instruction") && text.contains("Check edge case")
            ),
            "unexpected clipboard: {copied:?}"
        );
    }
}

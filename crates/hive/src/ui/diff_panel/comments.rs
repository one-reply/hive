//! Review drafts stay local until sent: a local agent gets them pasted without Enter, any
//! other destination through the clipboard. Nothing submits input to a CLI.
use super::*;
use crate::{
    state::{agents::Agents, git::GitEvent},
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
    select::Select,
};
use hive_core::{
    agent::AgentKind,
    git::review_notes::{self, Note},
    projects::Target,
    settings::FileIcons,
};
use notes::{range_label, render_notes_card};
use picker::Picker;
use std::{cell::RefCell, rc::Rc};

mod composer;
mod notes;
mod picker;
pub(super) use composer::Composer;
mod recipients;

const WIDTH: Pixels = px(640.);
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum SendOutcome {
    Sent(Option<EntityId>),
    /// Nothing runs in the worktree: this agent is started with the text as its draft.
    Start(AgentKind, String),
    Empty,
    Blocked,
}

impl DiffPanel {
    pub(super) fn review_prompt(&self, window: &mut Window, cx: &mut App) {
        let target = self.review.read(cx).request.target.clone();
        let icon_mode = self.store.read(cx).state.settings.files.icons;
        let agents = AppState::get(cx).agents.clone();
        let origin = Origin::Notes(icon_mode);
        open_review_dialog(target, self.git.clone(), agents, origin, window, cx);
    }
}

/// Where the text of the dialog comes from, which is also what Reset returns it to.
enum Origin {
    /// The notes left on diff lines, listed above the text.
    Notes(FileIcons),
    /// What a hosting service holds against the worktree's request.
    Request {
        title: SharedString,
        prompt: String,
        /// CI ends and reviewers answer long after the agent that did the work was closed, so
        /// this one is started when none runs.
        start_with: AgentKind,
    },
}

/// Shows `prompt`, read from a hosting service for the request of `target`, for the user to
/// edit before it is pasted into an agent there. Others wrote most of it, so it never goes to
/// an agent unseen.
pub(crate) fn open_request_feedback(
    target: Target,
    git: Entity<Git>,
    title: impl Into<SharedString>,
    prompt: String,
    window: &mut Window,
    cx: &mut App,
) {
    let state = AppState::get(cx);
    let agents = state.agents.clone();
    let origin = Origin::Request {
        title: title.into(),
        prompt,
        start_with: state.store.read(cx).state.settings.default_cli_agent(),
    };
    open_review_dialog(target, git, agents, origin, window, cx);
}

fn open_review_dialog(
    target: Target,
    git: Entity<Git>,
    agents: Entity<Agents>,
    origin: Origin,
    window: &mut Window,
    cx: &mut App,
) {
    let (prompt, start_with) = match &origin {
        Origin::Notes(_) => (review_notes::prompt(git.read(cx).notes(&target)), None),
        Origin::Request {
            prompt, start_with, ..
        } => (prompt.clone(), Some(*start_with)),
    };
    let input = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(FEEDBACK_MIN_ROWS, FEEDBACK_MAX_ROWS)
            .placeholder("Write feedback for the agent…")
            .default_value(prompt.clone())
    });
    let last_generated = Rc::new(RefCell::new(prompt));
    let picker = cx.new(|cx| Picker::new(&target, agents.clone(), start_with, window, cx));
    let focus_input = initial_focus(input.focus_handle(cx));
    let subscriptions = (
        window.observe(&git, cx, |_, window, _| window.refresh()),
        window.observe(&input, cx, |_, window, _| window.refresh()),
        window.observe(&picker, cx, |_, window, _| window.refresh()),
    );
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        let _keep_alive = &subscriptions;
        focus_input(window, cx);
        let input = input.clone();
        let state = picker.read(cx);
        let starts = state.starts().is_some();
        let pastes = starts || state.select.read(cx).selected_value().is_some();
        let (hint, ok) = state.wording(cx);
        let recipient = (!starts).then(|| state.field());
        let warning = state.warning(cx);
        let notes = git.read(cx).notes(&target);
        let (title, generated, notes_shown) = match &origin {
            Origin::Notes(icon_mode) => (
                "Review feedback".into(),
                review_notes::prompt(notes),
                (!notes.is_empty()).then_some(*icon_mode),
            ),
            Origin::Request { title, prompt, .. } => (title.clone(), prompt.clone(), None),
        };
        let has_source = notes_shown.is_some() || matches!(origin, Origin::Request { .. });
        let edited = has_source && input.read(cx).value().as_ref() != generated;
        let confirm = Rc::new({
            let (input, picker, agents) = (input.clone(), picker.clone(), agents.clone());
            let (git, target) = (git.clone(), target.clone());
            move |window: &mut Window, cx: &mut App| {
                let text = input.read(cx).value().to_string();
                match picker.update(cx, |picker, cx| picker.send(text, window, cx)) {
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
                    SendOutcome::Start(agent, text) => {
                        window.close_dialog(cx);
                        let draft = GitEvent::AgentDraft(target.clone(), agent, text);
                        let git = git.clone();
                        window.defer(cx, move |_, cx| git.update(cx, |_, cx| cx.emit(draft)));
                    }
                    SendOutcome::Empty => {
                        input.focus_handle(cx).focus(window, cx);
                    }
                    SendOutcome::Blocked => {}
                }
            }
        });
        let by_shortcut = confirm.clone();
        let draft = DraftPrompt {
            input,
            last_generated: last_generated.clone(),
        };
        let notes_section = notes_shown
            .map(|icon_mode| render_notes_card(&git, &target, &draft, icon_mode, window, cx));
        let feedback_section =
            render_feedback_section(&draft, generated, edited, pastes, ok, window, cx);
        dialog
            .icon(Icon::new(Lucide::MessageSquareText))
            .title(title)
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
                            .children(recipient.map(|select| field("Send to", select, cx)))
                            .children(warning),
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
                                    .tooltip("Restore the original text")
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

#[cfg(test)]
mod tests {
    use super::{
        Agents, Picker, SendOutcome, TextareaState, open_review_dialog, recipients::Recipient,
    };
    use crate::state::{
        git::{Git, GitEvent},
        projects::Projects,
        store::Store,
    };
    use crate::ui::destructive::testing::{is_open, press, window};
    use gpui_kit as gpui;
    use gpui_kit::component::IndexPath;
    use gpui_kit::component::searchable_list::SearchableVec;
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
            let picker = cx.new(|cx| Picker::new(&target, agents, None, window, cx));
            let select = picker.read(cx).select.clone();
            select.update(cx, |select, cx| {
                select.set_items(SearchableVec::new(items), window, cx);
                select.set_selected_index(Some(IndexPath::default()), window, cx);
            });
            let input = cx.new(|cx| TextareaState::new(window, cx).default_value("original note"));
            let edited = "edited by the reviewer\nwith a second line";
            input.update(cx, |input, cx| input.set_value(edited, window, cx));
            drop(session);
            cx.write_to_clipboard(ClipboardItem::new_string("existing clipboard".into()));

            assert_eq!(
                picker.update(cx, |picker, cx| picker.send(
                    input.read(cx).value().to_string(),
                    window,
                    cx
                )),
                SendOutcome::Blocked
            );
            assert!(select.read(cx).selected_value().is_none());
            assert_eq!(input.read(cx).value().as_ref(), edited);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("existing clipboard")
            );

            assert_eq!(
                picker.update(cx, |picker, cx| picker.send(
                    input.read(cx).value().to_string(),
                    window,
                    cx
                )),
                SendOutcome::Sent(None)
            );
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(edited)
            );

            input.update(cx, |input, cx| input.set_value("   \n  ", window, cx));
            assert_eq!(
                picker.update(cx, |picker, cx| picker.send(
                    input.read(cx).value().to_string(),
                    window,
                    cx
                )),
                SendOutcome::Empty
            );
        });
    }

    /// A project list that never touches the disk.
    fn projects(cx: &mut gpui_kit::VisualTestContext) -> gpui_kit::Entity<Projects> {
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
        cx.new(|cx| Projects::new(&store, cx))
    }

    #[gpui::test]
    fn request_feedback_without_a_running_agent_becomes_the_draft_of_a_new_one(
        cx: &mut TestAppContext,
    ) {
        let cx = window(cx);
        let target = Target {
            host: Host::Local,
            project: "/fixture".into(),
            path: "/fixture/worktree".into(),
        };
        let projects = projects(cx);
        let git = cx.new(|cx| Git::new(projects, cx));
        let drafts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = drafts.clone();
        cx.update(|_, cx| {
            cx.subscribe(&git, move |_, event: &GitEvent, _| {
                if let GitEvent::AgentDraft(target, agent, text) = event {
                    seen.borrow_mut()
                        .push((target.clone(), *agent, text.clone()));
                }
            })
            .detach();
            cx.write_to_clipboard(ClipboardItem::new_string("existing clipboard".into()));
        });
        let agents = cx.new(|cx| Agents::new(None, cx));
        let origin = super::Origin::Request {
            title: "Fix failing checks".into(),
            prompt: "the log".into(),
            start_with: AgentKind::ClaudeCode,
        };
        cx.update(|window, cx| {
            open_review_dialog(target.clone(), git, agents, origin, window, cx);
        });
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        cx.simulate_input("Look at ");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        press("cmd-enter", cx);
        cx.run_until_parked();
        assert!(!is_open(cx));
        let drafts = drafts.borrow();
        let [(to, agent, text)] = &drafts[..] else {
            panic!("one draft expected: {drafts:?}");
        };
        assert_eq!((to, *agent), (&target, AgentKind::ClaudeCode));
        assert!(
            text.contains("Look at ") && text.contains("the log"),
            "{text}"
        );
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(clipboard.as_deref(), Some("existing clipboard"));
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
        let projects = projects(cx);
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
                super::Origin::Notes(FileIcons::default()),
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

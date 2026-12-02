//! The dialog that turns an editor selection, or the problems on its lines, into a draft for
//! an agent: the user's task, typed or dictated, above that context, pasted into an agent of
//! the worktree without being submitted.
use super::*;
use crate::{
    state::{
        agents::Agents,
        dictation::{Availability, Dictation, Transcribed},
        documents::DocumentEvent,
    },
    ui::{
        dialog::{field, initial_focus},
        dictation::{self, Microphone},
        key_hint,
        text_field::TextField,
    },
};
use choices::{Destination, chosen, offered, wording};
use gpui_kit::component::{
    IndexPath, WindowExt as _,
    dialog::DialogButtonProps,
    input::{Textarea, TextareaState},
    notification::Notification,
    searchable_list::SearchableVec,
    select::{Select, SelectState},
};
use hive_core::agent::draft::{Problems, Selection};
use hive_core::projects::Target;
use preview::preview;
use std::rc::Rc;

mod choices;
mod preview;

const WIDTH: Pixels = px(640.);
/// The task field grows with its text between these line counts, then scrolls. At its
/// smallest it still shows a line or two above the dictation panel.
const TASK_MIN_ROWS: usize = 5;
const TASK_MAX_ROWS: usize = 8;
const MICROPHONE: Microphone = Microphone {
    id: "agent-draft-dictate",
    label: "Dictate the task",
    tooltip: "Dictate the task",
};

/// What a draft carries besides the task.
pub(super) enum Draft {
    Selection(Selection),
    Problems(Problems),
}

impl Draft {
    fn prompt(&self, task: &str) -> String {
        match self {
            Self::Selection(selection) => selection.prompt(task),
            Self::Problems(problems) => problems.prompt(task),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Selection(_) => "Selection",
            Self::Problems(_) => "Problems",
        }
    }

    fn placeholder(&self) -> &'static str {
        match self {
            Self::Selection(_) => "What should the agent do with this code?",
            Self::Problems(_) => "What should the agent do about these problems?",
        }
    }

    /// Fixing is why problems are sent; the user can still rewrite it.
    fn task(&self) -> &'static str {
        match self {
            Self::Selection(_) => "",
            Self::Problems(_) => "Fix these problems.",
        }
    }
}

/// The selected code as a draft.
pub(super) fn open(document: &Entity<Document>, window: &mut Window, cx: &mut App) {
    if let Some(selection) = document.read(cx).selection_draft(cx) {
        open_draft(document, Draft::Selection(selection), window, cx);
    }
}

/// The problems on the selected lines, or the caret's line, as a draft.
pub(super) fn fix_problems(document: &Entity<Document>, window: &mut Window, cx: &mut App) {
    match document.read(cx).problems_draft(cx) {
        Some(problems) => open_draft(document, Draft::Problems(problems), window, cx),
        None => {
            window.push_notification(Notification::info("No problems on the selected lines."), cx)
        }
    }
}

fn open_draft(document: &Entity<Document>, draft: Draft, window: &mut Window, cx: &mut App) {
    let document = document.read(cx);
    let (target, path) = (document.target.clone(), document.path.clone());
    let task = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(TASK_MIN_ROWS, TASK_MAX_ROWS)
            .submit_on_enter(true)
            .placeholder(draft.placeholder())
            .default_value(draft.task())
    });
    let app = AppState::get(cx);
    let (agents, settings) = (app.agents.clone(), &app.store.read(cx).state.settings);
    let (default, dictating_with) = (settings.default_cli_agent(), settings.dictation.provider());
    let (choices, latest) = offered(&agents, &target, cx);
    let selected =
        chosen(&choices, [latest, Some(Destination::Local(default))]).and_then(|destination| {
            choices
                .iter()
                .position(|choice| choice.destination == destination)
        });
    if target.host.is_local() {
        // The rescan serves the next opening; this one offers the cached list.
        agents.update(cx, |agents, cx| agents.refresh_installed(cx));
    }
    let choices = Rc::new(choices);
    let select = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(choices.to_vec()),
            selected.map(|row| IndexPath::default().row(row)),
            window,
            cx,
        )
    });
    let dictation = cx.new(|_| Dictation::new());
    // The microphone explains a missing key, which only a check of the Keychain shows.
    if let Some(provider) = dictating_with {
        let providers = AppState::get(cx).ai_providers.clone();
        providers.update(cx, |providers, cx| providers.check(provider, cx));
    }
    // Lives as long as the dictation, which the dialog alone holds.
    let dictated = task.clone();
    window
        .subscribe(&dictation, cx, move |_, text: &Transcribed, window, cx| {
            dictation::insert(&dictated, &text.0, window, cx)
        })
        .detach();
    let draft = Rc::new(draft);
    let focus_task = initial_focus(task.focus_handle(cx));
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        focus_task(window, cx);
        let destination = select.read(cx).selected_value().copied();
        let choice = choices
            .iter()
            .find(|choice| Some(choice.destination) == destination);
        let (hint, ok) = wording(choice, target.host.is_local());
        let (task_state, draft, target, agents) =
            (task.clone(), draft.clone(), target.clone(), agents.clone());
        let (sending, closing) = (dictation.clone(), dictation.clone());
        dialog
            .icon(Icon::new(Lucide::BotMessageSquare))
            .title("Prepare agent draft")
            .description(hint)
            .w(WIDTH)
            .max_w(WIDTH)
            .child(field(
                "Task",
                task_field(&task, &dictation, ok, window, cx),
                cx,
            ))
            .child(field(draft.label(), preview(&path, &draft, cx), cx))
            .when(!choices.is_empty(), |dialog| {
                dialog.child(field("Agent", Select::new(&select).w_full(), cx))
            })
            .on_close(move |_, _, cx| closing.update(cx, |dictation, cx| dictation.cancel(cx)))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(ok)
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        sending.update(cx, |dictation, cx| dictation.cancel(cx));
                        let prompt = draft.prompt(&task_state.read(cx).value());
                        send(prompt, destination, &target, &agents, window, cx);
                        false
                    }),
            )
    });
}

fn send(
    prompt: String,
    destination: Option<Destination>,
    target: &Target,
    agents: &Entity<Agents>,
    window: &mut Window,
    cx: &mut App,
) {
    // Close first: the dialog's own close restores focus to the editor after its animation,
    // taking it back from the agent pane focused below.
    window.close_dialog(cx);
    if let Some(Destination::Local(kind)) = destination {
        let target = target.clone();
        window.defer(cx, move |_, cx| {
            AppState::get(cx).documents.clone().update(cx, |_, cx| {
                cx.emit(DocumentEvent::AgentDraft(target, kind, prompt))
            })
        });
        return;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(prompt));
    window.push_notification(Notification::info("Draft copied to the clipboard."), cx);
    if let Some(Destination::Remote(session)) = destination {
        let agents = agents.clone();
        window.defer(cx, move |_, cx| {
            agents.update(cx, |agents, cx| agents.reveal(session, cx))
        });
    }
}

/// The task field with its microphone, and the keys that confirm or break a line under it.
fn task_field(
    task: &Entity<TextareaState>,
    dictation: &Entity<Dictation>,
    ok: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let hint = |key: &'static str, text: &'static str, cx: &App| {
        h_flex()
            .gap_1()
            .children(
                Keystroke::parse(key)
                    .ok()
                    .map(|key| key_hint::render(&key, cx)),
            )
            .child(text)
    };
    let ready = {
        let dictation = dictation.read(cx);
        dictation.availability(cx) == Availability::Ready && !dictation.is_active()
    };
    let field = TextField::textarea(Textarea::new(task), task, cx);
    v_flex()
        .gap_1p5()
        .child(dictation::with_panel(
            "agent-draft-dictation",
            field,
            dictation,
            window,
            cx,
        ))
        .child(
            h_flex()
                .gap_4()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(dictation::button(&MICROPHONE, dictation, ready, window, cx))
                .child(div().flex_1())
                .child(hint("enter", ok, cx))
                .child(hint("shift-enter", "New line", cx)),
        )
}

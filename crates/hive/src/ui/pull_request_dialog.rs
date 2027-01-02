//! What a pull or merge request will say, shown and editable before anything leaves the
//! machine: its title, description and the branch to merge into.

use crate::ui::{
    dialog::{field, initial_focus},
    hover::{ButtonLook, Hover, SmoothButton as _},
    text_field::TextField,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::git::pull_request::Draft;
use std::rc::Rc;

/// Lines the description takes when empty, and the most it shows before it scrolls.
const DESCRIPTION_MIN_ROWS: usize = 3;
const DESCRIPTION_MAX_ROWS: usize = 12;
/// Keeps the AI button clear of the description's scrollbar.
const AI_BUTTON_RIGHT: Pixels = px(14.);
/// Room the description keeps free on the right for the AI button.
const DESCRIPTION_TRAILING_ROOM: Pixels = px(42.);

/// Starts writing a description of what the branch adds to the base it is given; `None` when
/// that cannot start yet. Dropping the task ends the writing.
pub(crate) type Describe = Rc<dyn Fn(String, &mut App) -> Option<Task<Result<String, String>>>>;

/// The description being written for the open dialog. It goes, and the writing with it, when
/// the dialog closes.
#[derive(Default)]
struct Writing {
    task: Option<Task<()>>,
    error: Option<SharedString>,
}

impl Writing {
    /// Puts `answer` into `body` once it arrives; a failure leaves the text as it is.
    fn start(
        &mut self,
        answer: Task<Result<String, String>>,
        body: Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                match result {
                    Ok(text) => body.update(cx, |body, cx| body.set_value(text, window, cx)),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Opens the dialog on `draft`. `hint` says what has to be true of the branch, or what
/// happens first. With `describe` the description can be written from the branch's changes.
/// `submit` gets the edited draft once it has a title; an empty title keeps
/// the dialog open.
pub(crate) fn open(
    hint: impl Into<SharedString>,
    draft: &Draft,
    describe: Option<Describe>,
    window: &mut Window,
    cx: &mut App,
    submit: impl Fn(Draft, &mut Window, &mut App) + 'static,
) {
    let hint: SharedString = hint.into();
    let title = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(draft.title.clone())
            .placeholder("Title")
    });
    let body = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(DESCRIPTION_MIN_ROWS, DESCRIPTION_MAX_ROWS)
            .default_value(draft.body.clone())
            .placeholder("Description")
    });
    let base = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(draft.base.clone())
            .placeholder("The repository's default branch")
    });
    let submit = Rc::new(submit);
    let writing = cx.new(|_| Writing::default());
    let redraw = window.observe(&writing, cx, |_, window, _| window.refresh());
    let focus_title = initial_focus(title.focus_handle(cx));
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        let _keep_alive = &redraw;
        focus_title(window, cx);
        let (title, body, base) = (title.clone(), body.clone(), base.clone());
        let submit = submit.clone();
        dialog
            .icon(Icon::new(Lucide::GitPullRequest))
            .title("Create pull request")
            .description(hint.clone())
            .child(field(
                "Title",
                TextField::input(Input::new(&title), &title, cx),
                cx,
            ))
            .child(field(
                "Description",
                description(&body, &base, &writing, describe.as_ref(), window, cx),
                cx,
            ))
            .child(field(
                "Merge into",
                TextField::input(Input::new(&base), &base, cx),
                cx,
            ))
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Create pull request")
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        let draft = Draft {
                            title: title.read(cx).value().to_string(),
                            body: body.read(cx).value().to_string(),
                            base: base.read(cx).value().trim().to_owned(),
                        };
                        if draft.title.trim().is_empty() {
                            return false;
                        }
                        submit(draft, window, cx);
                        true
                    }),
            )
    });
}

fn description(
    body: &Entity<TextareaState>,
    base: &Entity<InputState>,
    writing: &Entity<Writing>,
    describe: Option<&Describe>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let Writing { task, error } = writing.read(cx);
    let (busy, error) = (task.is_some(), error.clone());
    let area = Textarea::new(body)
        .disabled(busy)
        .when(describe.is_some(), |area| {
            area.pr(DESCRIPTION_TRAILING_ROOM)
        });
    let button = describe.cloned().map(|describe| {
        let (body, base, writing) = (body.clone(), base.clone(), writing.clone());
        let hover = Hover::new("generate-request-description", window, cx).enabled(!busy);
        Button::new("generate-request-description")
            .cursor_pointer()
            .small()
            .icon(Lucide::Sparkles)
            .loading(busy)
            .disabled(busy)
            .accessibility_label("Generate description with AI")
            .tooltip("Generate from the branch's commits · configure in Git settings")
            .on_click(move |_, window, cx| {
                let base = base.read(cx).value().to_string();
                if let Some(answer) = describe(base, cx) {
                    writing.update(cx, |writing, cx| {
                        writing.start(answer, body.clone(), window, cx)
                    });
                }
            })
            .smooth_hover(ButtonLook::Ghost, &hover, cx)
            .debug_selector(|| "generate-description".into())
    });
    v_flex()
        .gap_1()
        .child(
            div()
                .relative()
                .child(TextField::textarea(area, body, cx))
                .children(button.map(|button| {
                    div()
                        .absolute()
                        .top_1()
                        .right(AI_BUTTON_RIGHT)
                        .child(button)
                })),
        )
        .children(error.map(|error| div().text_xs().text_color(cx.theme().danger).child(error)))
}

#[cfg(test)]
mod tests {
    use super::{Describe, open};
    use gpui_kit as gpui;
    use gpui_kit::base::Root;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, TestAppContext, Window, div};
    use hive_core::git::pull_request::Draft;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Host;
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui::test]
    fn a_description_is_written_for_the_chosen_base_and_a_failure_keeps_the_text(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| Host);
            Root::new(view, window, cx)
        });
        let submitted = Rc::new(RefCell::new(None));
        let sink = submitted.clone();
        let bases = Rc::new(RefCell::new(Vec::new()));
        let asked = bases.clone();
        let (answer, answers) = async_channel::unbounded::<Result<String, String>>();
        let describe: Describe = Rc::new(move |base, cx| {
            asked.borrow_mut().push(base);
            let answers = answers.clone();
            Some(cx.spawn(async move |_| answers.recv().await.unwrap()))
        });
        let draft = Draft {
            title: "Subject".into(),
            base: "develop".into(),
            ..Draft::default()
        };
        cx.update(|window, cx| {
            open(
                "hint",
                &draft,
                Some(describe),
                window,
                cx,
                move |draft, _, _| {
                    *sink.borrow_mut() = Some(draft);
                },
            );
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..2 {
                cx.run_until_parked();
                cx.update(|window, cx| window.draw(cx).clear(cx));
            }
        };
        draw(cx);
        let button = cx.debug_bounds("generate-description").unwrap().center();
        for result in [Ok("What changed".to_owned()), Err("offline".to_owned())] {
            cx.simulate_click(button, gpui::Modifiers::default());
            draw(cx);
            // A click while it is being written starts nothing more.
            cx.simulate_click(button, gpui::Modifiers::default());
            answer.try_send(result).unwrap();
            draw(cx);
        }
        assert_eq!(*bases.borrow(), ["develop", "develop"]);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let body = submitted.borrow().as_ref().map(|draft| draft.body.clone());
        assert_eq!(body.as_deref(), Some("What changed"));
    }

    #[gpui::test]
    fn the_title_has_the_focus_when_the_dialog_opens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| Host);
            Root::new(view, window, cx)
        });
        let submitted = Rc::new(RefCell::new(None));
        let sink = submitted.clone();
        let draft = Draft {
            title: "Subject".into(),
            ..Draft::default()
        };
        cx.update(|window, cx| {
            open("hint", &draft, None, window, cx, move |draft, _, _| {
                *sink.borrow_mut() = Some(draft);
            });
        });
        cx.run_until_parked();
        // The first frame mounts the dialog layer, the second paints the fields in it.
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }

        // Typed without clicking anywhere: it has to land in the title.
        cx.simulate_input("!");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let title = submitted.borrow().as_ref().map(|draft| draft.title.clone());
        assert_eq!(title.as_deref().map(str::len), Some("Subject!".len()));
        assert!(title.is_some_and(|title| title.contains('!')));
    }
}

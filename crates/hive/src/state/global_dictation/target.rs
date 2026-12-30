//! Deliver to Hive's own focused input without a round trip through macOS Accessibility.

use crate::state::terminal_session::TerminalSession;
use gpui_kit as gpui;
use gpui_kit::base::Root;
use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::component::{WindowExt as _, input::AnyInputState};
use gpui_kit::*;
use ropey::extra::esoterica::ropes_are_instances;

/// Only a running terminal handles this action, along the focused pane's dispatch path.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json, no_register)]
pub(crate) struct PasteTranscript(Entity<Option<String>>);

impl PasteTranscript {
    pub(crate) fn dispatch(text: &str, window: &mut Window, cx: &mut App) -> bool {
        let Some(focus) = window.focused(cx) else {
            return false;
        };
        let request = Self(cx.new(|_| Some(text.to_owned())));
        focus.dispatch_action(&request, window, cx);
        request.0.read(cx).is_none()
    }

    /// Leave rejected text unclaimed so the caller copies it to the clipboard.
    pub(crate) fn paste_into(&self, session: &Entity<TerminalSession>, cx: &mut App) -> bool {
        self.0.update(cx, |pending, cx| {
            pending
                .take_if(|text| {
                    session.update(cx, |session, cx| session.paste_transcript(text, cx))
                })
                .is_some()
        })
    }
}

/// None means another app may own the keyboard.
pub(super) fn insert_in_hive(text: &str, cx: &mut App) -> Option<bool> {
    let handle = cx.active_window()?;
    handle.downcast::<Root>()?;
    // Updating the window without leasing Root lets focused_input read its registry.
    handle
        .update(cx, |_, window, cx| {
            if !window.is_window_active() {
                return None;
            }
            let inserted = match window.focused_input(cx) {
                Some(AnyInputState::Input(field)) => insert(&field, text, window, cx),
                Some(AnyInputState::Textarea(field)) => insert(&field, text, window, cx),
                Some(AnyInputState::Editor(field)) => insert(&field, text, window, cx),
                Some(AnyInputState::Otp(_)) => false,
                None => PasteTranscript::dispatch(text, window, cx),
            };
            Some(inserted)
        })
        .ok()
        .flatten()
}

fn insert<M: InputModeKind>(
    field: &Entity<InputBaseState<M>>,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    field.update(cx, |field, cx| {
        if !field.is_editable() {
            return false;
        }
        let text = if field.is_multi_line() {
            text.to_owned()
        } else {
            text.replace(['\n', '\r'], "")
        };
        // A field with a validator can reject the edit and restore its previous rope.
        let before = field.text().clone();
        field.replace(text, window, cx);
        !ropes_are_instances(&before, field.text())
    })
}

#[cfg(test)]
mod tests {
    use crate::state::dictation::Transcribed;
    use crate::state::global_dictation::{GlobalDictation, Outcome};
    use crate::state::store::Store;
    use gpui_kit as gpui;
    use gpui_kit::base::Root;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::prelude::*;
    use gpui_kit::{ClipboardItem, Context, Entity, TestAppContext, Window};

    struct Field {
        input: Entity<InputState>,
        readonly: bool,
    }

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Input::new(&self.input).readonly(self.readonly)
        }
    }

    #[gpui::test]
    fn a_focused_field_replaces_the_selection_and_only_fallbacks_change_the_clipboard(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let store = cx.new(Store::with_held_recovery);
        let global = cx.new(|cx| GlobalDictation::new(store.clone(), cx));
        let dictation = global.read_with(cx, |global, _| global.dictation().clone());
        let mut view = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value("before after")
                    .validate(|value, _| !value.contains('!'))
            });
            let field = cx.new(|_| Field {
                input,
                readonly: false,
            });
            view = Some(field.clone());
            Root::new(field, window, cx)
        });
        let view = view.unwrap();
        let field = cx.read(|cx| view.read(cx).input.clone());
        cx.update(|window, cx| {
            window.activate_window();
            field.update(cx, |input, cx| {
                input.focus(window, cx);
                input.set_selected_range(7..12, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let deliver = |text: &str, outcome: Outcome, clipboard: &str, cx: &mut TestAppContext| {
            dictation.update(cx, |_, cx| {
                cx.emit(Transcribed {
                    text: text.into(),
                    formatting_failed: false,
                })
            });
            cx.run_until_parked();
            assert_eq!(
                global.read_with(cx, |global, _| global.notice().cloned()),
                Some(outcome)
            );
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(clipboard)
            );
        };
        cx.write_to_clipboard(ClipboardItem::new_string("kept".into()));
        deliver("слово 😀", Outcome::Pasted, "kept", cx);
        assert_eq!(cx.read(|cx| field.read(cx).value()), "before слово 😀");
        dictation.update(cx, |_, cx| {
            cx.emit(Transcribed {
                text: " ok".into(),
                formatting_failed: true,
            })
        });
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| field.read(cx).value()), "before слово 😀 ok");
        assert_eq!(
            global.read_with(cx, |global, _| global.notice().cloned()),
            Some(Outcome::PastedWithoutFormatting)
        );
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("kept")
        );
        deliver("!", Outcome::Copied, "!", cx);
        store.update(cx, |store, cx| {
            store.edit_global_dictation(cx, |global| global.paste = false)
        });
        deliver("copy only", Outcome::Copied, "copy only", cx);
        store.update(cx, |store, cx| {
            store.edit_global_dictation(cx, |global| global.paste = true)
        });
        view.update(cx, |view, cx| {
            view.readonly = true;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        deliver("read only", Outcome::Copied, "read only", cx);
        cx.update(|window, cx| window.blur(cx));
        deliver("no field", Outcome::Copied, "no field", cx);
        assert_eq!(cx.read(|cx| field.read(cx).value()), "before слово 😀 ok");
    }
}

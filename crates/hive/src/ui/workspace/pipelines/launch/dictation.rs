//! Dictating the task: the microphone of the Task toolbar and holding Space in the field.
//! The button and the panel that slides over the field are shared, in `ui::dictation`.
use super::*;
use crate::state::dictation::Availability;
use crate::ui::dictation::{self as shared, Microphone};

const MICROPHONE: Microphone = Microphone {
    id: "task-dictate",
    label: "Dictate the task",
    tooltip: "Dictate the task, or hold Space in it",
};

/// Holding Space in the Task field. A tap types a space as usual; once the key repeats, the
/// hold records, and letting go sends the recording.
#[derive(Default)]
pub(super) enum SpaceHold {
    #[default]
    Up,
    /// Space went down and typed a space over `replaced`, the selection there was.
    Pressed { replaced: String },
    /// The hold started a dictation.
    Recording,
}

/// What a Space key-down in the Task field does.
#[derive(Debug, PartialEq, Eq)]
enum SpaceDown {
    Type,
    Record,
    /// The key repeats while recording: no spaces are typed under the dictation.
    Swallow,
}

fn space_down(hold: &SpaceHold, is_held: bool, ready: bool) -> SpaceDown {
    match hold {
        SpaceHold::Recording => SpaceDown::Swallow,
        SpaceHold::Pressed { .. } if is_held && ready => SpaceDown::Record,
        _ => SpaceDown::Type,
    }
}

fn is_plain_space(keystroke: &Keystroke) -> bool {
    keystroke.key == "space" && keystroke.modifiers.number_of_modifiers() == 0
}

/// The space the press that turned into a hold typed just before the caret.
fn typed_space(value: &str, caret: usize) -> Option<std::ops::Range<usize>> {
    let start = caret.checked_sub(1)?;
    (value.get(start..caret) == Some(" ")).then_some(start..caret)
}

impl LaunchForm {
    /// Ends a dictation under way: the form is being left or its run started.
    pub(in crate::ui::workspace::pipelines) fn stop_dictation(&mut self, cx: &mut Context<Self>) {
        self.dictation
            .update(cx, |dictation, cx| dictation.cancel(cx));
    }

    /// Whether the microphone can start a dictation now.
    fn can_dictate(&self, cx: &App) -> bool {
        let dictation = self.dictation.read(cx);
        dictation.availability(cx) == Availability::Ready
            && !dictation.is_active()
            && !self.is_starting()
    }

    /// Space in the Task field: types as usual until the key repeats, then records instead.
    pub(super) fn space_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !is_plain_space(&event.keystroke) {
            return;
        }
        match space_down(&self.space, event.is_held, self.can_dictate(cx)) {
            SpaceDown::Type if !event.is_held => {
                let task = self.task.read(cx);
                let replaced = task.value()[task.selected_range()].to_owned();
                self.space = SpaceHold::Pressed { replaced };
            }
            SpaceDown::Type => {}
            SpaceDown::Record => {
                if let SpaceHold::Pressed { replaced } =
                    std::mem::replace(&mut self.space, SpaceHold::Recording)
                {
                    self.take_back_space(replaced, window, cx);
                }
                self.dictation
                    .update(cx, |dictation, cx| dictation.start(cx));
                cx.stop_propagation();
            }
            SpaceDown::Swallow => cx.stop_propagation(),
        }
    }

    /// Letting go of Space sends what the hold recorded.
    pub(super) fn space_up(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) {
        if event.keystroke.key != "space" {
            return;
        }
        if matches!(std::mem::take(&mut self.space), SpaceHold::Recording) {
            self.dictation
                .update(cx, |dictation, cx| dictation.release(cx));
        }
    }

    /// Undoes the space the press typed before it turned into a hold, putting back the
    /// selection it replaced.
    fn take_back_space(&mut self, replaced: String, window: &mut Window, cx: &mut Context<Self>) {
        self.task.update(cx, |task, cx| {
            let caret = task.selected_range();
            if !caret.is_empty() {
                return;
            }
            let Some(space) = typed_space(&task.value(), caret.start) else {
                return;
            };
            task.set_selected_range(space, cx);
            task.replace(replaced, window, cx);
        });
    }

    /// Puts a finished dictation where the caret is.
    pub(super) fn insert_dictated(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        shared::insert(&self.task, text, window, cx);
    }

    /// The microphone of the toolbar.
    pub(super) fn dictation_button(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ready = self.can_dictate(cx);
        shared::button(&MICROPHONE, &self.dictation, ready, window, cx)
    }

    /// The Task field with the dictation panel over its bottom edge while one is under way.
    pub(super) fn with_dictation(
        &self,
        field: impl IntoElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        shared::with_panel("task-dictation-panel", field, &self.dictation, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{SpaceDown, SpaceHold, space_down, typed_space};

    #[test]
    fn a_held_space_records_only_after_its_own_press_and_when_dictation_is_ready() {
        let pressed = SpaceHold::Pressed {
            replaced: String::new(),
        };
        assert_eq!(space_down(&SpaceHold::Up, false, true), SpaceDown::Type);
        assert_eq!(space_down(&pressed, false, true), SpaceDown::Type);
        assert_eq!(space_down(&pressed, true, true), SpaceDown::Record);
        // Without a ready microphone a held key repeats spaces as it always did.
        assert_eq!(space_down(&pressed, true, false), SpaceDown::Type);
        // A repeat whose press the field never saw is not taken for a hold.
        assert_eq!(space_down(&SpaceHold::Up, true, true), SpaceDown::Type);
        assert_eq!(
            space_down(&SpaceHold::Recording, true, false),
            SpaceDown::Swallow
        );
    }

    #[test]
    fn only_a_space_right_before_the_caret_is_taken_back() {
        assert_eq!(typed_space("Fix ", 4), Some(3..4));
        assert_eq!(typed_space(" ", 1), Some(0..1));
        assert_eq!(typed_space("Fix", 3), None);
        assert_eq!(typed_space("", 0), None);
        // A caret inside a multibyte character or past the end finds nothing.
        assert_eq!(typed_space("й", 1), None);
        assert_eq!(typed_space("a ", 9), None);
    }
}

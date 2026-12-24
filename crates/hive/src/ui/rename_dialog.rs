//! The one-field dialog that names a terminal tab or pane.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;
use hive_core::state::workspace::clean_title;

use super::dialog::initial_focus;
use super::text_field::TextField;

/// Asks for a name, starting from `current`. `apply` gets `None` for a blank answer, which
/// goes back to the automatic name shown as the placeholder.
pub(crate) fn open(
    heading: &'static str,
    current: Option<SharedString>,
    automatic: String,
    window: &mut Window,
    cx: &mut App,
    apply: impl Fn(Option<String>, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(automatic));
    input.update(cx, |input, cx| {
        input.set_value(current.unwrap_or_default(), window, cx);
        input.select_all(window, cx);
    });
    let focus = initial_focus(input.focus_handle(cx));
    let apply = Rc::new(apply);
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        focus(window, cx);
        let (field, apply) = (input.clone(), apply.clone());
        dialog
            .title(heading)
            .child(TextField::input(Input::new(&input), &input, cx))
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Rename")
                    .show_cancel(true)
                    .on_ok(move |_, _, cx| {
                        apply(clean_title(&field.read(cx).value()), cx);
                        true
                    }),
            )
    });
}

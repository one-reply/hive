//! A choice of a few exclusive options drawn as one control, macOS's segmented control.

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex};
use gpui_kit::*;

use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

/// Room between the track's border and its segments.
const TRACK_PADDING: Pixels = px(2.);
const SEGMENT_GAP: Pixels = px(2.);

/// One button per choice on a shared track. Separate buttons keep Tab, Enter and Space.
///
/// The track carries a border because several palettes paint `muted` exactly like the card
/// it sits on.
pub(crate) fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    choices: impl IntoIterator<Item = (T, &'static str)>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let segments: Vec<_> = choices
        .into_iter()
        .enumerate()
        .map(|(ix, (choice, label))| {
            let hover = Hover::new((id, ix), window, cx);
            let set = set.clone();
            let selected = choice == current;
            Button::new((id, ix))
                .cursor_pointer()
                .small()
                .label(label)
                .selected(selected)
                .toggled(selected)
                .on_click(move |_, window, cx| set(choice, window, cx))
                .smooth_hover(ButtonLook::Segment { selected }, &hover, cx)
        })
        .collect();
    let theme = cx.theme();
    h_flex()
        .flex_wrap()
        .gap(SEGMENT_GAP)
        .p(TRACK_PADDING)
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .children(segments)
}

#[cfg(test)]
mod tests {
    use super::segmented;
    use crate::ui::destructive::testing::press;
    use crate::ui::theme::catalog::{contrast, resolved};
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, Modifiers, TestAppContext, Window, div, point, px};
    use std::{cell::RefCell, rc::Rc};

    struct Harness {
        chosen: Rc<RefCell<Vec<u8>>>,
    }

    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let chosen = self.chosen.clone();
            let set = move |choice: u8, _: &mut Window, _: &mut gpui::App| {
                chosen.borrow_mut().push(choice)
            };
            div().tab_group().child(segmented(
                "choice",
                [(1, "One"), (2, "Two")],
                2,
                set,
                window,
                cx,
            ))
        }
    }

    #[gpui::test]
    fn a_segment_is_chosen_once_per_click_and_per_press_of_enter_or_space(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            chosen: chosen.clone(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // Inside the first segment, past the track's border and padding.
        cx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
        assert_eq!(*chosen.borrow(), [1]);
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        for key in ["enter", "space"] {
            press(key, cx);
        }
        assert_eq!(*chosen.borrow(), [1, 1, 1]);
    }

    // Several palettes paint `muted` exactly like a card, so the borders carry the control.
    #[test]
    fn the_track_and_the_chosen_segment_stay_visible_on_a_card_in_every_palette() {
        for (name, theme) in resolved() {
            assert!(
                contrast(theme.border, theme.group_box) >= 1.1,
                "{name}: track on a card"
            );
            assert!(
                contrast(theme.border, theme.muted) >= 1.1,
                "{name}: chosen segment on the track"
            );
        }
    }
}

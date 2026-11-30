//! A font size changed by whole pixels, `[ − │ 16 │ + ]`, with a reset beside it while the
//! size is not its default.

use std::ops::RangeInclusive;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

/// Room for the widest value, two digits.
const VALUE_WIDTH: Pixels = px(32.);
/// Sizes change by whole pixels.
const STEP: f32 = 1.;

pub(super) fn stepper(
    id: &'static str,
    value: f32,
    range: RangeInclusive<f32>,
    default: f32,
    set: impl Fn(f32, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let [decrease_hover, increase_hover, reset_hover] =
        [0usize, 1, 2].map(|ix| Hover::new((id, ix), window, cx));
    let step = |delta: f32, ix: usize, icon: Lucide, disabled: bool, hover: &Hover| {
        let set = set.clone();
        Button::new((id, ix))
            .cursor_pointer()
            .xsmall()
            .icon(icon)
            .tooltip(if delta < 0. {
                "Decrease font size"
            } else {
                "Increase font size"
            })
            .disabled(disabled)
            .on_click(move |_, _, cx| set(value + delta, cx))
            .smooth_hover(ButtonLook::Ghost, &hover.clone().enabled(!disabled), cx)
    };
    let (at_min, at_max) = (value <= *range.start(), value >= *range.end());
    let theme = cx.theme();
    let pill = h_flex()
        .items_center()
        .p_0p5()
        .rounded_md()
        .border_1()
        .border_color(theme.input)
        .bg(theme.background)
        .child(step(-STEP, 0, Lucide::Minus, at_min, &decrease_hover))
        .child(
            div()
                .w(VALUE_WIDTH)
                .text_center()
                .text_sm()
                .child(format!("{value:.0}")),
        )
        .child(step(STEP, 1, Lucide::Plus, at_max, &increase_hover));
    h_flex()
        .gap_1()
        .items_center()
        .child(pill)
        .when(value != default, |stepper| {
            let set = set.clone();
            stepper.child(
                Button::new((id, 2usize))
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::RotateCcw)
                    .tooltip(format!("Reset to {default:.0}"))
                    .on_click(move |_, _, cx| set(default, cx))
                    .smooth_hover(ButtonLook::Ghost, &reset_hover, cx),
            )
        })
}

#[cfg(test)]
mod tests {
    use crate::ui::theme::catalog::{contrast, resolved};

    #[test]
    fn the_stepper_outline_stays_visible_on_a_card_in_every_palette() {
        for (name, theme) in resolved() {
            assert!(contrast(theme.input, theme.group_box) >= 1.1, "{name}");
        }
    }
}

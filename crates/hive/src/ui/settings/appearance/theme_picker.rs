//! Live palette previews use the editor’s syntax and the terminal’s paper and ink.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::settings::{DarkTheme, LightTheme};

use crate::state::store::Store;
use crate::ui::hover::{Hover, SmoothHoverBg as _, mix_colors};
use crate::ui::settings::section::{caption_color, stacked};
use crate::ui::theme::catalog::{self, Definition};
use gpui_kit::base::motion::{Transition, transition};
use std::time::Duration;

/// Three cards share a row; below this width each they wrap instead.
const CARD_MIN_WIDTH: Rems = rems(9.);
const PREVIEW_HEIGHT: Rems = rems(5.25);
const CARD_RADIUS: Pixels = px(12.);
const PREVIEW_RADIUS: Pixels = px(9.);
const SAMPLE_SIZE: Rems = rems(0.65);
const SELECTED_EDGE: f32 = 0.45;
const FOCUS_OPACITY: f32 = 0.12;
const PREVIEW_BORDER_OPACITY: f32 = 0.12;
const SWATCH_SELECTION_DURATION: Duration = Duration::from_millis(180);

/// The titles of the two rows of palettes.
pub(super) const DARK_THEME: &str = "Dark theme";
pub(super) const LIGHT_THEME: &str = "Light theme";

/// The Dark and Light rows of the Theme section, each with its three palettes.
pub(super) fn rows(store: &Entity<Store>, window: &mut Window, cx: &mut App) -> [Div; 2] {
    let settings = &store.read(cx).state.settings;
    let (dark, light) = (settings.dark_theme(), settings.light_theme());
    let dark_in_use = cx.theme().is_dark();
    let dark_cards = DarkTheme::ALL.map(|choice| {
        let store = store.clone();
        swatch(
            choice.label(),
            choice == dark,
            catalog::dark(choice),
            move |cx| {
                store.update(cx, |store, cx| store.set_dark_theme(choice, cx));
            },
            window,
            cx,
        )
    });
    let light_cards = LightTheme::ALL.map(|choice| {
        let store = store.clone();
        swatch(
            choice.label(),
            choice == light,
            catalog::light(choice),
            move |cx| {
                store.update(cx, |store, cx| store.set_light_theme(choice, cx));
            },
            window,
            cx,
        )
    });
    [
        group(DARK_THEME, dark_in_use, dark_cards, cx),
        group(LIGHT_THEME, !dark_in_use, light_cards, cx),
    ]
}

/// One mode's palettes; the mode Hive is showing now is marked "In use".
fn group(title: &'static str, in_use: bool, cards: [Stateful<Div>; 3], cx: &App) -> Div {
    let accent = cx.theme().secondary_foreground;
    let label = h_flex()
        .gap_2()
        .items_center()
        .child(
            div()
                .text_xs()
                .text_color(caption_color(cx.theme()))
                .child(title),
        )
        .when(in_use, |label| {
            label.child(
                div()
                    .px_1p5()
                    .rounded_full()
                    .bg(cx.theme().tab_active)
                    .text_xs()
                    .text_color(accent)
                    .child("In use"),
            )
        });
    stacked(label, h_flex().flex_wrap().gap_3().children(cards))
}

fn swatch(
    name: &'static str,
    selected: bool,
    palette: &Definition,
    select: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let hover = Hover::new(name, window, cx);
    let selected_t = transition(
        (name, "swatch-selected"),
        if selected { 1.0_f32 } else { 0. },
        Transition::new(SWATCH_SELECTION_DURATION).ease(ease_in_out),
        window,
        cx,
    );
    let theme = cx.theme();
    let (fg, accent) = (theme.foreground, theme.ring);
    let caption = mix_colors(caption_color(theme), fg, selected_t);
    v_flex()
        .id(name)
        .role(Role::Button)
        .aria_label(name)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .tab_index(0)
        .flex_1()
        .min_w(CARD_MIN_WIDTH)
        .p_0p5()
        .gap_1()
        .border_1()
        .border_color(theme.transparent)
        .rounded(CARD_RADIUS)
        .cursor_pointer()
        .focus_visible(move |style| style.border_color(accent).bg(accent.opacity(FOCUS_OPACITY)))
        .child(preview(palette, selected_t, cx))
        .child(
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(caption)
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().size_3p5().flex_none().when(selected_t > 0., |el| {
                    el.child(
                        Icon::new(IconName::CircleCheck).size_3p5().text_color(
                            crate::ui::theme::readable(theme.warning, theme.group_box)
                                .opacity(selected_t),
                        ),
                    )
                })),
        )
        // Enter and Space on the focused card arrive as this click too.
        .on_click(move |_, _, cx| select(cx))
        .hover_bg(&hover, theme.transparent, theme.button)
}

fn preview(definition: &Definition, selected_t: f32, cx: &App) -> Div {
    let palette = definition.terminal();
    let ink = palette.foreground;
    let paper = palette.background;
    let token =
        |text: &'static str, role| div().text_color(definition.syntax_color(role)).child(text);
    let dot = || div().size_1().rounded_full().bg(ink.opacity(0.28));
    let tree = v_flex()
        .flex_none()
        .w_9()
        .p_1p5()
        .gap_1()
        .bg(ink.opacity(0.05))
        .children(
            [0.2, 0.8, 0.3, 0.2].map(|opacity| div().rounded_full().h_1().bg(ink.opacity(opacity))),
        );
    v_flex()
        .w_full()
        .h(PREVIEW_HEIGHT)
        .flex_none()
        .overflow_hidden()
        .rounded(PREVIEW_RADIUS)
        .border_1()
        .border_color(ink.opacity(
            PREVIEW_BORDER_OPACITY + (SELECTED_EDGE - PREVIEW_BORDER_OPACITY) * selected_t,
        ))
        .bg(paper)
        .text_color(ink)
        .text_size(SAMPLE_SIZE)
        .child(
            h_flex()
                .h_5()
                .flex_none()
                .px_2()
                .gap_1()
                .bg(ink.opacity(0.07))
                .child(dot())
                .child(dot())
                .child(dot())
                .child(
                    div()
                        .ml_3()
                        .font_weight(FontWeight::MEDIUM)
                        .child("route.rs"),
                ),
        )
        .child(
            h_flex().items_stretch().flex_1().child(tree).child(
                v_flex()
                    .justify_center()
                    .pl_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        h_flex()
                            .child(token("fn ", "keyword"))
                            .child(token("ascent", "function"))
                            .child("() {"),
                    )
                    .child(
                        h_flex()
                            .pl_3()
                            .child("route.")
                            .child(token("gain", "function"))
                            .child("()"),
                    )
                    .child("}"),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::{catalog, swatch};
    use crate::ui::destructive::testing::press;
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, TestAppContext, Window, div, point, px};
    use hive_core::settings::DarkTheme;
    use std::{cell::Cell, rc::Rc};

    struct Harness {
        chosen: Rc<Cell<u32>>,
    }
    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let chosen = self.chosen.clone();
            let palette = catalog::dark(DarkTheme::ALL[0]);
            let choose = move |_: &mut gpui::App| chosen.set(chosen.get() + 1);
            div()
                .w(px(200.))
                .child(swatch("Sample", false, palette, choose, window, cx))
        }
    }

    #[gpui::test]
    fn a_focused_swatch_is_chosen_once_per_press_of_enter_or_space(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let chosen = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            chosen: chosen.clone(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // The click focuses the card, as Tab would.
        cx.simulate_click(point(px(20.), px(20.)), Default::default());
        assert_eq!(chosen.get(), 1);
        for (key, total) in [("enter", 2), ("space", 3)] {
            press(key, cx);
            assert_eq!(chosen.get(), total, "{key}");
        }
    }
}

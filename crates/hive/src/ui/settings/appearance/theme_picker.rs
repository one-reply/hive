//! Palette cards. Their previews use the terminal's resolved colors, so they cannot drift
//! from what the palette paints.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::settings::{DarkTheme, LightTheme};

use crate::state::store::Store;
use crate::ui::hover::{Hover, SmoothHoverBg as _};
use crate::ui::settings::section::stacked;
use crate::ui::theme::catalog::{self, TerminalPalette};

/// Three cards share a row; below this width each they wrap instead.
const CARD_MIN_WIDTH: Rems = rems(5.5);
const PREVIEW_HEIGHT: Rems = rems(3.75);
const CARD_RADIUS: Pixels = px(10.);
const PREVIEW_RADIUS: Pixels = px(6.);
const LINE_HEIGHT: Rems = rems(0.3);
const LINE_GAP: Rems = rems(0.35);
const INDENT: Rems = rems(0.6);
const SELECTED_OPACITY: f32 = 0.035;
const HOVER_OPACITY: f32 = 0.065;
const FOCUS_OPACITY: f32 = 0.12;
const PREVIEW_BORDER_OPACITY: f32 = 0.12;
const COMMENT_OPACITY: f32 = 0.35;
const IN_USE_OPACITY: f32 = 0.15;

/// The titles of the two rows of palettes.
pub(super) const DARK_THEME: &str = "Dark theme";
pub(super) const LIGHT_THEME: &str = "Light theme";

/// A word of the sample code a preview draws.
#[derive(Clone, Copy)]
enum Token {
    /// One of the palette's ANSI colors, as a syntax color would use it.
    Ansi(usize),
    Text,
    Comment,
}

/// The sample code: per line, whether it is indented, and the widths (rem) and colors of
/// its words.
const SAMPLE: [(bool, &[(f32, Token)]); 4] = [
    (false, &[(1.1, Token::Ansi(5)), (2.2, Token::Ansi(4))]),
    (true, &[(1.6, Token::Text), (1.4, Token::Ansi(2))]),
    (true, &[(2.6, Token::Comment)]),
    (false, &[(0.9, Token::Ansi(3)), (1.8, Token::Ansi(1))]),
];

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
            catalog::dark(choice).terminal(),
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
            catalog::light(choice).terminal(),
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
    let accent = cx.theme().blue;
    let label = h_flex()
        .gap_2()
        .items_center()
        .child(div().text_sm().child(title))
        .when(in_use, |label| {
            label.child(
                div()
                    .px_1p5()
                    .rounded_full()
                    .bg(accent.opacity(IN_USE_OPACITY))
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
    palette: TerminalPalette,
    select: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let hover = Hover::new(name, window, cx);
    let theme = cx.theme();
    let (fg, accent) = (theme.foreground, theme.blue);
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
        .p_1p5()
        .gap_1p5()
        .border_2()
        .border_color(if selected { accent } else { theme.transparent })
        .rounded(CARD_RADIUS)
        .cursor_pointer()
        .focus_visible(move |style| style.border_color(accent).bg(accent.opacity(FOCUS_OPACITY)))
        .child(preview(palette))
        .child(
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(if selected { fg } else { theme.muted_foreground })
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().size_3p5().flex_none().when(selected, |el| {
                    el.child(Icon::new(IconName::Check).size_3p5().text_color(accent))
                })),
        )
        // Enter and Space on the focused card arrive as this click too.
        .on_click(move |_, _, cx| select(cx))
        .hover_bg(
            &hover,
            fg.opacity(if selected { SELECTED_OPACITY } else { 0. }),
            fg.opacity(HOVER_OPACITY),
        )
}

/// A few lines of code in the palette's colors.
fn preview(palette: TerminalPalette) -> Div {
    let color = |token: Token| match token {
        Token::Ansi(ix) => palette.ansi[ix],
        Token::Text => palette.foreground,
        Token::Comment => palette.foreground.opacity(COMMENT_OPACITY),
    };
    let lines = SAMPLE.map(|(indented, words)| {
        h_flex()
            .gap_1()
            .when(indented, |line| line.pl(INDENT))
            .children(words.iter().map(|(width, token)| {
                div()
                    .w(rems(*width))
                    .h(LINE_HEIGHT)
                    .rounded_full()
                    .bg(color(*token))
            }))
    });
    v_flex()
        .w_full()
        .h(PREVIEW_HEIGHT)
        .flex_none()
        .p_2p5()
        .gap(LINE_GAP)
        .overflow_hidden()
        .rounded(PREVIEW_RADIUS)
        .border_1()
        .border_color(palette.foreground.opacity(PREVIEW_BORDER_OPACITY))
        .bg(palette.background)
        .children(lines)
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
            let palette = catalog::dark(DarkTheme::ALL[0]).terminal();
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

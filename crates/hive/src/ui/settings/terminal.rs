//! Terminal page: text size, scrollback and what Option does in terminal tabs.

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Side, Sizable as _};
use gpui_kit::*;
use hive_core::settings::{
    TERMINAL_FONT_SIZE_DEFAULT, TERMINAL_FONT_SIZE_MAX, TERMINAL_FONT_SIZE_MIN,
    TERMINAL_SCROLLBACK_MAX, TERMINAL_SCROLLBACK_MIN,
};

use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, row, switch};
use super::stepper::stepper;
use crate::app::AppState;

const FONT_SIZE: Item = Item::new("Font size", "Text size in every terminal tab.");
const SCROLLBACK: Item = Item::new(
    "Scrollback",
    "Lines of history a terminal keeps, for the terminals opened from now on. A longer history \
     takes more memory.",
)
.keywords(&["history", "buffer", "lines"]);
/// What the menu offers; a hand-edited value in between is kept and shown as it is.
const SCROLLBACK_CHOICES: [usize; 6] = [
    TERMINAL_SCROLLBACK_MIN,
    5_000,
    10_000,
    25_000,
    50_000,
    TERMINAL_SCROLLBACK_MAX,
];
const OPTION_AS_META: Item = Item::new(
    "Option as Meta",
    "Option with a key sends that key after Esc, for word motions and Alt shortcuts in shells \
     and editors. When off, Option types the characters macOS puts on the key, such as accents.",
)
.keywords(&["alt"]);

/// The Terminal settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    vec![
        Findable::setting(Page::Terminal, &FONT_SIZE),
        Findable::setting(Page::Terminal, &SCROLLBACK),
        Findable::setting(Page::Terminal, &OPTION_AS_META),
    ]
}

pub(super) fn render(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let store = AppState::get(cx).store.clone();
    let settings = &store.read(cx).state.settings;
    let (font_size, option_as_meta) = (settings.terminal_font_size(), settings.option_as_meta);
    let scrollback = settings.terminal_scrollback();
    let font_size_stepper = stepper(
        "terminal-font-size",
        font_size,
        TERMINAL_FONT_SIZE_MIN..=TERMINAL_FONT_SIZE_MAX,
        TERMINAL_FONT_SIZE_DEFAULT,
        {
            let store = store.clone();
            move |size, cx| store.update(cx, |store, cx| store.set_terminal_font_size(size, cx))
        },
        window,
        cx,
    );
    let scrollback_menu = Button::new("terminal-scrollback")
        .cursor_pointer()
        .small()
        .label(lines_label(scrollback))
        .accessibility_label(SCROLLBACK.title)
        .dropdown_caret(true)
        .dropdown_menu({
            let store = store.clone();
            move |menu, _, _| {
                SCROLLBACK_CHOICES
                    .into_iter()
                    .fold(menu.check_side(Side::Right), |menu, lines| {
                        let store = store.clone();
                        menu.item(
                            PopupMenuItem::new(lines_label(lines))
                                .checked(lines == scrollback)
                                .on_click(move |_, _, cx| {
                                    store.update(cx, |store, cx| {
                                        store.set_terminal_scrollback(lines, cx)
                                    })
                                }),
                        )
                    })
            }
        });
    let option_as_meta = switch(&OPTION_AS_META, option_as_meta, move |checked, cx| {
        store.update(cx, |store, cx| store.set_option_as_meta(checked, cx))
    });
    Section::new()
        .row(row(FONT_SIZE.label(cx), font_size_stepper))
        .row(row(SCROLLBACK.label(cx), scrollback_menu))
        .row(row(OPTION_AS_META.label(cx), option_as_meta))
}

/// `25000` as `25,000 lines`.
fn lines_label(lines: usize) -> String {
    let digits = lines.to_string();
    let mut grouped = String::with_capacity(digits.len() * 2);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{grouped} lines")
}

#[cfg(test)]
mod tests {
    use super::lines_label;

    #[test]
    fn scrollback_is_labelled_with_thousands_grouped() {
        assert_eq!(lines_label(1_000), "1,000 lines");
        assert_eq!(lines_label(25_000), "25,000 lines");
        assert_eq!(lines_label(100_000), "100,000 lines");
        assert_eq!(lines_label(999), "999 lines");
    }
}

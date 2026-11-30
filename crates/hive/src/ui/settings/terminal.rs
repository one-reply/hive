//! Terminal page: text size and what Option does in terminal tabs.

use gpui_kit::*;
use hive_core::settings::{
    TERMINAL_FONT_SIZE_DEFAULT, TERMINAL_FONT_SIZE_MAX, TERMINAL_FONT_SIZE_MIN,
};

use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, row, switch};
use super::stepper::stepper;
use crate::app::AppState;

const FONT_SIZE: Item = Item::new("Font size", "Text size in every terminal tab.");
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
        Findable::setting(Page::Terminal, &OPTION_AS_META),
    ]
}

pub(super) fn render(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let store = AppState::get(cx).store.clone();
    let settings = &store.read(cx).state.settings;
    let (font_size, option_as_meta) = (settings.terminal_font_size(), settings.option_as_meta);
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
    let option_as_meta = switch(&OPTION_AS_META, option_as_meta, move |checked, cx| {
        store.update(cx, |store, cx| store.set_option_as_meta(checked, cx))
    });
    Section::new()
        .row(row(FONT_SIZE.label(cx), font_size_stepper))
        .row(row(OPTION_AS_META.label(cx), option_as_meta))
}

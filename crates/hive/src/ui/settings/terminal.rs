//! Terminal page: text size, scrollback, what Option does in terminal tabs, and whether
//! terminals run on after Hive quits.

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Side, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use hive_core::settings::{
    TERMINAL_FONT_SIZE_DEFAULT, TERMINAL_FONT_SIZE_MAX, TERMINAL_FONT_SIZE_MIN,
    TERMINAL_SCROLLBACK_MAX, TERMINAL_SCROLLBACK_MIN,
};

use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, label, row, switch};
use super::stepper::stepper;
use crate::app::AppState;
use crate::state::local_hosts::{LocalHosts, Orphan};
use crate::ui::destructive;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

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
const KEEP_RUNNING: Item = Item::new(
    "Keep terminals running",
    "Shells and CLIs on this Mac keep running while Hive is closed, and come back with their \
     screen when it opens. A change applies the next time Hive opens.",
)
.keywords(&[
    "background",
    "persist",
    "restart",
    "quit",
    "crash",
    "update",
]);

/// The Terminal settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    vec![
        Findable::setting(Page::Terminal, &FONT_SIZE),
        Findable::setting(Page::Terminal, &SCROLLBACK),
        Findable::setting(Page::Terminal, &OPTION_AS_META),
        Findable::setting(Page::Terminal, &KEEP_RUNNING),
    ]
}

pub(super) fn render(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let store = AppState::get(cx).store.clone();
    let settings = &store.read(cx).state.settings;
    let (font_size, option_as_meta) = (settings.terminal_font_size(), settings.option_as_meta);
    let keep_running = settings.keep_terminals_running;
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
    let option_as_meta = switch(&OPTION_AS_META, option_as_meta, {
        let store = store.clone();
        move |checked, cx| store.update(cx, |store, cx| store.set_option_as_meta(checked, cx))
    });
    let keep_running = switch(&KEEP_RUNNING, keep_running, move |checked, cx| {
        store.update(cx, |store, cx| {
            store.set_keep_terminals_running(checked, cx)
        })
    });
    let terminals = Section::new()
        .row(row(FONT_SIZE.label(cx), font_size_stepper))
        .row(row(SCROLLBACK.label(cx), scrollback_menu))
        .row(row(OPTION_AS_META.label(cx), option_as_meta))
        .row(row(KEEP_RUNNING.label(cx), keep_running));
    v_flex()
        .gap_6()
        .child(terminals)
        .children(orphans(window, cx))
}

/// The terminals that run on with no pane to show them, to open or to stop.
fn orphans(window: &mut Window, cx: &mut App) -> Option<Section> {
    let hosts = AppState::get(cx).local_hosts.clone()?;
    let orphans = hosts.read(cx).orphans().to_vec();
    if orphans.is_empty() {
        return None;
    }
    let rows: Vec<Div> = orphans
        .into_iter()
        .enumerate()
        .map(|(ix, orphan)| orphan_row(ix, &hosts, orphan, window, cx))
        .collect();
    Some(
        Section::titled("Running without a pane")
            .description("Terminals Hive started that no tab shows.")
            .rows(rows),
    )
}

fn orphan_row(
    ix: usize,
    hosts: &Entity<LocalHosts>,
    orphan: Orphan,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let folder = orphan.directory.as_ref().map_or_else(
        || "Unknown folder".to_owned(),
        |directory| directory.display().to_string(),
    );
    let open_hover = Hover::new(("open-terminal", ix), window, cx);
    let stop_hover = Hover::new(("stop-terminal", ix), window, cx);
    let open = Button::new(("open-terminal", ix))
        .cursor_pointer()
        .small()
        .label("Open")
        .on_click({
            let (hosts, id) = (hosts.clone(), orphan.id.clone());
            move |_, _, cx| {
                // The pane needs the main window, which may be closed.
                crate::show_main_window(cx);
                hosts.update(cx, |hosts, cx| hosts.open_orphan(&id, cx));
            }
        })
        .smooth_hover(ButtonLook::Outline, &open_hover, cx);
    let stop = Button::new(("stop-terminal", ix))
        .cursor_pointer()
        .small()
        .label("Stop")
        .on_click({
            let (hosts, id) = (hosts.clone(), orphan.id.clone());
            move |_, window, cx| confirm_stop(hosts.clone(), id.clone(), window, cx)
        })
        .smooth_hover(ButtonLook::Danger, &stop_hover, cx);
    let name = format!("Terminal {}", &orphan.id.to_string()[..8]);
    row(
        label(folder, name, cx),
        h_flex().gap_2().child(open).child(stop),
    )
}

fn confirm_stop(
    hosts: Entity<LocalHosts>,
    id: hive_core::local_pty::Id,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (hosts, id) = (hosts.clone(), id.clone());
        destructive::confirmation(
            alert
                .confirm()
                .title("Stop this terminal?")
                .description("Whatever still runs in it stops."),
            "Stop",
            move |_, cx| {
                hosts.update(cx, |hosts, cx| hosts.stop_orphan(id.clone(), cx));
                true
            },
        )
    });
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

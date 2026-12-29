//! The find bar as the window drives it: what is typed there stays out of the program.

use super::super::{Find, TerminalView};
use super::{hidden_at_top, rows_above, step_for_return};
use crate::state::terminal_session::TerminalSession;
use alacritty_terminal::vte::ansi::Processor;
use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, KeyBinding, TestAppContext, VisualTestContext, px};
use hive_core::terminal::{SearchStep, Terminal, TerminalSize};

fn setup(cx: &mut TestAppContext) -> (Entity<TerminalView>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new(
            "cmd-f",
            Find,
            Some(crate::ui::keymap::TERMINAL_VIEW_CONTEXT),
        )]);
    });
    let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
    let mut parser: Processor = Processor::new();
    parser.advance(
        &mut *terminal.term().lock(),
        b"apple\r\nbanana\r\napple pie\r\n",
    );
    let session = cx.new(|_| TerminalSession::for_test(terminal));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = TerminalView::with_session(session, None, window, cx);
        view.focus_handle.focus(window, cx);
        view
    });
    draw(cx);
    (view, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn written(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> Vec<u8> {
    cx.read(|cx| view.read(cx).session.read(cx).written.clone())
}

fn selected_row(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> Option<i32> {
    cx.read(|cx| {
        let session = view.read(cx).session.read(cx);
        let term = session.terminal().unwrap().term().lock();
        let range = term.selection.as_ref()?.to_range(&*term)?;
        Some(range.start.line.0)
    })
}

#[gpui::test]
fn typing_in_the_find_bar_searches_and_stays_out_of_the_program(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.simulate_keystrokes("cmd-f");
    draw(cx);
    cx.simulate_input("apple");
    draw(cx);
    assert_eq!(selected_row(&view, cx), Some(2), "the newest match first");
    cx.simulate_keystrokes("enter");
    assert_eq!(selected_row(&view, cx), Some(0));
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(selected_row(&view, cx), Some(2));
    assert_eq!(written(&view, cx), b"", "nothing reached the program");

    // The pane still counts as holding the keyboard, but the program does not have it.
    cx.update(|window, cx| {
        let view = view.read(cx);
        let handle = view.focus_handle();
        assert!(!handle.is_focused(window));
        assert!(handle.contains_focused(window, cx));
    });

    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.read(|cx| assert!(!view.read(cx).is_searching()));
    cx.update(|window, cx| assert!(view.read(cx).focus_handle().is_focused(window)));
    cx.simulate_keystrokes("enter");
    assert_eq!(written(&view, cx), b"\r");
}

#[gpui::test]
fn a_missed_search_stays_inside_a_narrow_pane(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let width = px(290.);
    cx.simulate_resize(gpui::size(width, px(360.)));
    cx.simulate_keystrokes("cmd-f");
    draw(cx);
    cx.simulate_input("absent");
    draw(cx);
    let bar = cx.debug_bounds("terminal-search").expect("find bar");
    assert!(bar.left() >= super::BAR_INSET, "{bar:?}");
    assert!(bar.right() <= width - super::BAR_RIGHT, "{bar:?}");
    assert!(view.read_with(cx, |view, _| view.search.as_open().unwrap().missed));
    assert_eq!(written(&view, cx), b"");
}

#[gpui::test]
fn find_again_returns_to_the_field_with_its_text_selected(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.simulate_keystrokes("cmd-f");
    draw(cx);
    cx.simulate_input("pie");
    cx.update(|window, cx| {
        let handle = view.read(cx).focus_handle().clone();
        handle.focus(window, cx);
    });
    draw(cx);
    cx.simulate_keystrokes("cmd-f");
    draw(cx);
    cx.simulate_input("banana");
    draw(cx);
    assert_eq!(
        selected_row(&view, cx),
        Some(1),
        "the old text was replaced"
    );
    assert_eq!(written(&view, cx), b"");
}

#[gpui::test]
fn the_bar_moves_to_the_bottom_for_a_match_on_the_first_row(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.simulate_keystrokes("cmd-f");
    draw(cx);
    cx.simulate_input("apple");
    draw(cx);
    let top = cx
        .debug_bounds("terminal-search")
        .expect("the bar")
        .origin
        .y;
    assert_eq!(selected_row(&view, cx), Some(2), "below the bar");

    // No history: the match on the first row cannot be scrolled out from under it.
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(selected_row(&view, cx), Some(0));
    let moved = cx
        .debug_bounds("terminal-search")
        .expect("the bar")
        .origin
        .y;
    assert!(moved > top + px(100.), "{top:?} {moved:?}");

    // The field kept the keyboard through the move, and comes back up with the match.
    cx.simulate_keystrokes("shift-enter");
    draw(cx);
    assert_eq!(selected_row(&view, cx), Some(2));
    assert_eq!(cx.debug_bounds("terminal-search").unwrap().origin.y, top);
    assert_eq!(written(&view, cx), b"");
}

#[gpui::test]
fn closing_the_find_bar_fades_it_out_while_returning_focus_at_once(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;
    let (view, cx) = setup(cx);
    let fade = cx.update(|_, cx| cx.theme().motion_tokens().duration_fast);
    cx.simulate_keystrokes("cmd-f");
    draw(cx);
    cx.executor()
        .advance_clock(fade + std::time::Duration::from_millis(1));
    draw(cx);
    assert!(cx.debug_bounds("terminal-search").is_some());

    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|window, cx| assert!(view.read(cx).focus_handle().is_focused(window)));
    assert!(
        cx.debug_bounds("terminal-search").is_some(),
        "still drawn while fading out"
    );

    cx.executor()
        .advance_clock(fade + std::time::Duration::from_millis(1));
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("terminal-search").is_none());
}

#[test]
fn only_a_match_on_the_rows_under_the_bar_moves_it() {
    // The bar ends 30px below the first row's top.
    assert_eq!(rows_above(px(30.), px(17.)), 2);
    assert_eq!(rows_above(px(44.), px(14.)), 4);
    assert_eq!(rows_above(px(30.), px(36.)), 1);
    assert!(hidden_at_top(Some(0..=0), 2));
    assert!(hidden_at_top(Some(1..=1), 2));
    assert!(!hidden_at_top(Some(2..=2), 2));
    assert!(hidden_at_top(Some(-1..=0), 2), "wrapped into view");
    assert!(!hidden_at_top(Some(-3..=-3), 2), "scrolled away");
    assert!(!hidden_at_top(None, 2));
}

#[test]
fn return_walks_to_older_output_and_shift_return_back() {
    assert_eq!(step_for_return(false), SearchStep::Older);
    assert_eq!(step_for_return(true), SearchStep::Newer);
}

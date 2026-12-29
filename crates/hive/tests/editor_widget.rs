//! Integration checks for the vendored editor in a rendered window.
use gpui_kit as gpui;
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext,
    Window,
    base::{Root, input::Diagnostic},
    component::{
        WindowExt as _,
        input::{Editor, EditorState, Position},
    },
    div,
};

struct Pane {
    editor: Option<Entity<EditorState>>,
    focus: FocusHandle,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .children(self.editor.as_ref().map(Editor::new))
    }
}

fn editor_pane(cx: &mut TestAppContext) -> (Entity<Pane>, &mut VisualTestContext) {
    cx.update(gpui::init);
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| EditorState::new(window, cx));
        let pane = cx.new(|cx| Pane {
            editor: Some(editor),
            focus: cx.focus_handle(),
        });
        handle = Some(pane.clone());
        Root::new(pane, window, cx)
    });
    (handle.unwrap(), cx)
}

fn confirm(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

fn finish_dialog_exit(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

#[gpui::test]
fn confirming_replace_restores_focus_unless_the_preview_took_it(cx: &mut TestAppContext) {
    let (pane, cx) = editor_pane(cx);
    let (field, preview) = cx.read(|cx| {
        let pane = pane.read(cx);
        (
            pane.editor.as_ref().unwrap().focus_handle(cx),
            pane.focus.clone(),
        )
    });
    for reduced in [false, true] {
        for move_focus in [false, true] {
            cx.update(|window, cx| {
                cx.set_reduce_motion(reduced);
                field.focus(window, cx);
                window.open_alert_dialog(cx, |alert, _, _| alert.title("Apply to buffers"));
            });
            confirm(cx);
            cx.update(|window, cx| {
                assert!(!window.has_active_dialog(cx));
                if move_focus {
                    preview.focus(window, cx);
                }
            });
            finish_dialog_exit(cx);
            cx.update(|window, _| {
                let expected = if move_focus { &preview } else { &field };
                assert!(
                    expected.is_focused(window),
                    "reduced={reduced} move_focus={move_focus}"
                );
            });
        }
    }
}

#[gpui::test]
fn a_follow_up_dialog_returns_focus_to_the_parent_then_the_original_pane(cx: &mut TestAppContext) {
    let (pane, cx) = editor_pane(cx);
    let original = cx.read(|cx| pane.read(cx).focus.clone());
    let parent = cx.update(|window, cx| {
        original.focus(window, cx);
        window.open_alert_dialog(cx, |alert, _, _| alert.title("Rename"));
        let parent = window.focused(cx).unwrap();
        window.open_alert_dialog(cx, |alert, _, _| alert.title("Review"));
        parent
    });
    confirm(cx);
    cx.update(|window, cx| window.open_alert_dialog(cx, |alert, _, _| alert.title("Retry")));
    finish_dialog_exit(cx);
    cx.update(|window, _| assert!(!parent.is_focused(window)));
    confirm(cx);
    finish_dialog_exit(cx);
    cx.update(|window, _| assert!(parent.is_focused(window)));
    confirm(cx);
    finish_dialog_exit(cx);
    cx.update(|window, _| assert!(original.is_focused(window)));
}

#[gpui::test]
fn closing_the_last_focused_editor_releases_its_buffer(cx: &mut TestAppContext) {
    let (pane, cx) = editor_pane(cx);
    let weak = cx.read(|cx| pane.read(cx).editor.as_ref().unwrap().downgrade());
    cx.update(|window, cx| {
        weak.upgrade().unwrap().focus_handle(cx).focus(window, cx);
        window.draw(cx).clear(cx);
        assert!(window.focused_input(cx).unwrap().as_editor().is_some());
        pane.update(cx, |pane, cx| {
            pane.focus.focus(window, cx);
            pane.editor = None;
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    assert!(weak.upgrade().is_none());
}

#[gpui::test]
fn editing_a_nested_block_preserves_adjacent_and_enclosing_folds(cx: &mut TestAppContext) {
    cx.update(gpui::init);
    const SOURCE: &str = "function first() {
  a();
}
function outer() {
  if (ok) {
    b();
  }
}
function last() {
  c();
}
";
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("typescript")
                .folding(true)
        });
        handle = Some(editor.clone());
        let pane = cx.new(|cx| Pane {
            editor: Some(editor),
            focus: cx.focus_handle(),
        });
        Root::new(pane, window, cx)
    });
    let editor = handle.unwrap();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        editor.update(cx, |state, cx| {
            state.set_value(SOURCE, window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|window, cx| {
        editor.update(cx, |state, cx| {
            assert!(state.display_map().is_fold_candidate(3));
            state.set_cursor_position(Position::new(5, 4), window, cx);
            state.insert("if (ok) {\n      nested();\n    }\n    ", window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let starts: Vec<_> = (0..15)
            .filter(|line| editor.read(cx).display_map().is_fold_candidate(*line))
            .collect();
        assert_eq!(starts, [0, 3, 4, 5, 11]);
    });
}

struct OverlaidPane {
    editor: Entity<EditorState>,
}

impl Render for OverlaidPane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            Editor::new(&self.editor).size_full().text_overlay(
                div()
                    .debug_selector(|| "overlay".into())
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(gpui::px(10.)),
            ),
        )
    }
}

fn searchable_editor(cx: &mut TestAppContext) -> (Entity<EditorState>, &mut VisualTestContext) {
    cx.update(gpui::init);
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .searchable(true)
                .default_value("fn main() {}")
        });
        handle = Some(editor.clone());
        OverlaidPane { editor }
    });
    (handle.unwrap(), cx)
}

#[gpui::test]
fn delete_in_find_removes_one_character_after_paste(cx: &mut TestAppContext) {
    let (editor, cx) = searchable_editor(cx);
    cx.update(|window, cx| {
        editor.focus_handle(cx).focus(window, cx);
        window.draw(cx).clear(cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("mainїx".into()));
    });
    for (keys, expected) in [
        ("cmd-f", ""),
        ("cmd-v", "mainїx"),
        ("backspace", "mainї"),
        ("backspace", "main"),
        ("left delete", "mai"),
        ("cmd-a backspace", ""),
    ] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(editor.read(cx).search_session().query, expected, "{keys}");
        });
    }
}

#[gpui::test]
fn hovering_a_diagnostic_keeps_the_find_result_in_place(cx: &mut TestAppContext) {
    let (editor, cx) = searchable_editor(cx);
    let mut source = String::from("target\n");
    // Include lines near the wrap boundary so a narrower editor moves the match.
    for len in 180..300 {
        source.push_str(&"a".repeat(len));
        source.push('\n');
    }
    let start = source.len();
    let row = source.lines().count() as u32;
    source.push_str("target\n");
    source.push_str(&"tail\n".repeat(100));
    let target = start..start + "target".len();
    cx.update(|window, cx| {
        editor.update(cx, |state, cx| {
            state.set_value(source, window, cx);
            state.diagnostics_mut().unwrap().push(Diagnostic::new(
                Position::new(row, 0)..Position::new(row, 6),
                "message",
            ));
            state.open_search(false, cx);
            state.set_search_query("target", true, cx);
        });
        window.draw(cx).clear(cx);
        editor.update(cx, |state, cx| {
            assert_eq!(state.next_search_match(cx), Some(target.clone()));
        });
        window.draw(cx).clear(cx);
    });
    let geometry = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let state = editor.read(cx);
            (
                state.input_bounds(),
                state.range_to_bounds(&target),
                state.scroll_offset(),
            )
        })
    };
    let before = geometry(cx);
    cx.simulate_mouse_move(before.1.unwrap().center(), None, gpui::Modifiers::default());
    cx.run_until_parked();
    cx.read(|cx| assert!(editor.read(cx).diagnostic_popover().is_some()));
    assert_eq!(geometry(cx), before);
    cx.simulate_mouse_move(before.0.center(), None, gpui::Modifiers::default());
    cx.run_until_parked();
    cx.read(|cx| assert!(editor.read(cx).diagnostic_popover().is_none()));
    assert_eq!(geometry(cx), before);
}

#[gpui::test]
fn the_text_overlay_starts_below_the_open_search_panel(cx: &mut TestAppContext) {
    let (editor, cx) = searchable_editor(cx);
    let overlay_top = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.debug_bounds("overlay")
            .expect("the overlay must lay out")
            .top()
    };
    let closed = overlay_top(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.open_search(false, cx)));
    let open = overlay_top(cx);
    let text_top = cx.read(|cx| editor.read(cx).input_bounds().top());
    assert!(
        open > closed,
        "the search panel pushes it down: {closed:?} -> {open:?}"
    );
    assert!(
        open <= text_top,
        "and it starts at the text area: {open:?} vs {text_top:?}"
    );
}

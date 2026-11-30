use crate::state::{
    documents::{Document, OpenFile},
    store::Store,
};
use gpui::{
    AppContext as _, Context, Entity, Focusable as _, IntoElement, MouseButton, MouseDownEvent,
    MouseUpEvent, ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext,
    WeakEntity, Window, div, point, px,
};
use gpui_kit as gpui;
use gpui_kit::component::input::{Editor, FoldRange};
use hive_core::{files::Snapshot, host::Host, projects::Target};
use std::ops::Range;
use std::path::Path;

struct Harness(Entity<Document>);

impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(400.)).h(px(140.)).child(
            Editor::new(&self.0.read(cx).editor)
                .bordered(false)
                .size_full(),
        )
    }
}

fn setup<'a>(
    source: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Document>, &'a mut VisualTestContext) {
    cx.update(gpui::init);
    let (harness, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(Store::with_held_recovery);
        let request = OpenFile {
            target: Target {
                host: Host::Local,
                project: "/unused".into(),
                path: "/unused".into(),
            },
            path: "source.txt".into(),
            position: None,
            preview: false,
            placement: Default::default(),
        };
        let document = cx.new(|cx| {
            Document::isolated_for_test(request, store, WeakEntity::new_invalid(), window, cx)
        });
        document.update(cx, |document, cx| {
            let snapshot = Snapshot::parse(Path::new("source.txt"), source.as_bytes()).unwrap();
            document.accept_snapshot(snapshot, window, cx);
            document.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
        Harness(document)
    });
    settle(cx);
    (cx.read(|cx| harness.read(cx).0.clone()), cx)
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(super::SELECTION_DELAY);
    for _ in 0..2 {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
}

fn marks(document: &Entity<Document>, cx: &VisualTestContext) -> Vec<Range<usize>> {
    cx.read(|cx| document.read(cx).selection_highlights.marks.get_ranges(cx))
}

#[gpui::test]
fn double_click_highlights_other_literal_matches_and_typing_replaces_only_the_selection(
    cx: &mut TestAppContext,
) {
    let (document, cx) = setup("збіг + збіг + ЗБІГ", cx);
    let at = cx.read(|cx| {
        document
            .read(cx)
            .editor
            .read(cx)
            .range_to_bounds(&(0.."збіг".len()))
            .unwrap()
            .center()
    });
    cx.simulate_event(MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_event(MouseUpEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    settle(cx);
    cx.read(|cx| {
        assert_eq!(
            document.read(cx).editor.read(cx).selected_range(),
            0.."збіг".len()
        );
    });
    let start = "збіг + ".len();
    let last = "збіг + збіг + ".len();
    assert_eq!(
        marks(&document, cx),
        [start..start + "збіг".len(), last..last + "ЗБІГ".len()]
    );
    cx.simulate_input("x");
    settle(cx);
    assert!(marks(&document, cx).is_empty());
    cx.read(|cx| assert_eq!(document.read(cx).text(cx), "x + збіг + ЗБІГ"));
}

#[gpui::test]
fn scrolling_shows_distant_occurrences_and_changing_selection_preserves_find(
    cx: &mut TestAppContext,
) {
    let source = format!("one two one two\n{}one two\n", "line one\n".repeat(150));
    let distant = source.rfind("one").unwrap();
    let (document, cx) = setup(&source, cx);
    let editor = cx.read(|cx| document.read(cx).editor.clone());
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_search_query("line", false, cx);
            editor.set_selected_range(0..3, cx);
        });
    });
    settle(cx);
    let first_screen = marks(&document, cx);
    assert!(first_screen.contains(&(8..11)));
    assert!(!first_screen.contains(&(distant..distant + 3)));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let top = editor.line_height().unwrap() * 149.;
            editor.set_scroll_offset(point(px(0.), -top), cx);
        });
    });
    settle(cx);
    let last_screen = marks(&document, cx);
    cx.read(|cx| assert!(editor.read(cx).visible_row_range().unwrap().contains(&151)));
    assert!(
        last_screen.contains(&(distant..distant + 3)),
        "expected {distant} in {last_screen:?}"
    );
    assert!(!last_screen.contains(&(8..11)));
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_selected_range(4..7, cx)));
    settle(cx);
    let highlights = marks(&document, cx);
    assert!(highlights.contains(&(12..15)));
    assert!(!highlights.contains(&(8..11)));
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.selected_range(), 4..7);
        assert_eq!(editor.search_session().query, "line");
        assert!(editor.search_session().is_active());
        assert_eq!(editor.search_session().matcher.len(), 150);
    });
}

#[gpui::test]
fn replacing_text_at_the_same_selection_updates_matches(cx: &mut TestAppContext) {
    let (document, cx) = setup("red red tan", cx);
    let editor = cx.read(|cx| document.read(cx).editor.clone());
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_selected_range(0..3, cx)));
    settle(cx);
    assert_eq!(marks(&document, cx), std::slice::from_ref(&(4..7)));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_value("red tan red", window, cx);
            editor.set_selected_range(0..3, cx);
        });
    });
    settle(cx);
    assert_eq!(marks(&document, cx), std::slice::from_ref(&(8..11)));
}

#[gpui::test]
fn folding_hides_only_interior_matches_and_unfolding_restores_them(cx: &mut TestAppContext) {
    let source = "key {\nkey inside\n} key\nkey";
    let (document, cx) = setup(source, cx);
    let editor = cx.read(|cx| document.read(cx).editor.clone());
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(0..3, cx);
            editor.apply_highlighter_fold_candidates(vec![FoldRange::new(0, 2)], cx);
        });
    });
    settle(cx);
    let expected: Vec<_> = source
        .match_indices("key")
        .skip(1)
        .map(|(i, s)| i..i + s.len())
        .collect();
    assert_eq!(marks(&document, cx), expected);
    let toggle = cx.read(|cx| {
        let line = editor.read(cx).range_to_bounds(&(0..0)).unwrap();
        // The fold chevron occupies the gutter slot immediately before the text.
        point(line.left() - px(15.), line.center().y)
    });
    cx.simulate_click(toggle, Default::default());
    settle(cx);
    cx.read(|cx| assert!(editor.read(cx).display_map().is_folded_at(0)));
    assert_eq!(marks(&document, cx), expected[1..]);
    cx.simulate_click(toggle, Default::default());
    settle(cx);
    assert_eq!(marks(&document, cx), expected);
}

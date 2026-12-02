use super::{
    Document, OpenFile, STICKY_BORDER_WIDTH, STICKY_SCROLL_ROWS, Snapshot, Store,
    reveal_below_sticky, sticky_row_limit,
};
use crate::state::documents::FileLocation;
use gpui::{
    AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, WeakEntity, Window, div, point, px, size,
};
use gpui_kit as gpui;
use gpui_kit::component::input::{Editor, Position};
use hive_core::{host::Host, projects::Target};
use std::{cell::Cell, path::Path, rc::Rc};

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

fn empty_editor(
    cx: &mut TestAppContext,
    sticky: bool,
    position: Option<FileLocation>,
) -> (Entity<Document>, &mut VisualTestContext) {
    cx.update(gpui::init);
    let mut document = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|cx| {
            let mut store = Store::with_held_recovery(cx);
            store.state.settings.files.sticky_scroll = sticky;
            store.state.settings.files.language_tools = false;
            store
        });
        let request = OpenFile {
            target: Target {
                host: Host::Local,
                project: "/unused".into(),
                path: "/unused".into(),
            },
            path: "source.txt".into(),
            position,
            preview: true,
            placement: Default::default(),
        };
        let entity = cx.new(|cx| {
            Document::isolated_for_test(request, store, WeakEntity::new_invalid(), window, cx)
        });
        document = Some(entity.clone());
        Harness(entity)
    });
    draw(cx);
    (document.unwrap(), cx)
}

fn setup(cx: &mut TestAppContext, sticky: bool) -> (Entity<Document>, &mut VisualTestContext) {
    let (document, cx) = empty_editor(cx, sticky, None);
    let source: String = (0..100)
        .map(|line| format!("line {line}: {}\n", "x".repeat(160)))
        .collect();
    cx.update(|window, cx| {
        document.update(cx, |document, cx| {
            document.accept_snapshot(
                Snapshot::parse(Path::new("source.txt"), source.as_bytes()).unwrap(),
                window,
                cx,
            );
        });
    });
    draw(cx);
    (document, cx)
}

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
}

// TestAppContext draws at the end of update; deliver the first native frame callback
// inside the same update as goto so it cannot accidentally observe an already-painted layout.
fn navigate(document: &Entity<Document>, positions: &[Position], cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        for position in positions {
            document.update(cx, |document, cx| document.goto(*position, window, cx));
        }
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    draw(cx);
}

#[gpui::test]
fn navigation_leaves_the_cursor_below_sticky_rows_after_scrolling_up(cx: &mut TestAppContext) {
    let (document, cx) = setup(cx, true);
    navigate(&document, &[Position::new(90, 0)], cx);
    navigate(&document, &[Position::new(20, 2)], cx);
    cx.read(|cx| {
        let editor = document.read(cx).editor.read(cx);
        let cursor = editor.cursor();
        let caret = editor.range_to_bounds(&(cursor..cursor)).unwrap();
        assert_eq!(editor.cursor_position(), Position::new(20, 2));
        assert!(
            caret.top()
                >= editor.input_bounds().top()
                    + editor.line_height().unwrap() * STICKY_SCROLL_ROWS
                    + STICKY_BORDER_WIDTH
        );
        assert!(caret.bottom() <= editor.input_bounds().bottom());
    });
}

#[gpui::test]
fn a_newer_navigation_keeps_its_cursor_and_horizontal_visibility(cx: &mut TestAppContext) {
    let (document, cx) = setup(cx, true);
    navigate(&document, &[Position::new(90, 0)], cx);
    navigate(
        &document,
        &[Position::new(20, 2), Position::new(40, 150)],
        cx,
    );
    cx.read(|cx| {
        let editor = document.read(cx).editor.read(cx);
        let cursor = editor.cursor();
        let caret = editor.range_to_bounds(&(cursor..cursor)).unwrap();
        assert_eq!(editor.cursor_position(), Position::new(40, 150));
        assert!(caret.left() >= editor.input_bounds().left());
        assert!(caret.right() <= editor.input_bounds().right());
    });
}

#[gpui::test]
fn navigation_without_sticky_scroll_keeps_the_editors_minimal_padding(cx: &mut TestAppContext) {
    let (document, cx) = setup(cx, false);
    navigate(&document, &[Position::new(90, 0)], cx);
    navigate(&document, &[Position::new(20, 2)], cx);
    cx.read(|cx| {
        let editor = document.read(cx).editor.read(cx);
        let cursor = editor.cursor();
        let caret = editor.range_to_bounds(&(cursor..cursor)).unwrap();
        assert!(
            caret.top()
                < editor.input_bounds().top() + editor.line_height().unwrap() * STICKY_SCROLL_ROWS
        );
    });
}

#[gpui::test]
fn preview_reveals_the_search_match_when_the_file_finishes_loading(cx: &mut TestAppContext) {
    let prefix = "перед 🐝 ".repeat(20);
    let needle = "збіг🔍";
    let source = format!("{}{prefix}{needle} suffix\n", "other line\n".repeat(112));
    let start = source.find(needle).unwrap();
    let expected = start..start + needle.len();
    let first = Position::new(112, prefix.chars().count() as u32);
    let last = Position::new(first.line, first.character + needle.chars().count() as u32);
    let target = FileLocation::Selection(lsp_types::Range::new(first, last));
    let (document, cx) = empty_editor(cx, false, Some(target));
    let focus = cx.update(|window, cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        document.update(cx, |document, cx| {
            document.accept_snapshot(
                Snapshot::parse(Path::new("source.txt"), source.as_bytes()).unwrap(),
                window,
                cx,
            );
        });
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        focus
    });
    draw(cx);
    cx.update(|window, cx| {
        assert!(focus.is_focused(window));
        let editor = document.read(cx).editor.read(cx);
        assert_eq!(editor.selected_range(), expected);
        let hit = editor
            .range_to_bounds(&expected)
            .expect("search hit is visible");
        let viewport = editor.input_bounds();
        assert!(hit.top() >= viewport.top() && hit.bottom() <= viewport.bottom());
        assert!(hit.left() >= viewport.left() && hit.right() <= viewport.right());
    });
}

#[gpui::test]
fn choosing_another_match_in_an_open_file_replaces_the_pending_selection(cx: &mut TestAppContext) {
    let (document, cx) = setup(cx, true);
    let range = |line, start, end| {
        FileLocation::Selection(lsp_types::Range::new(
            Position::new(line, start),
            Position::new(line, end),
        ))
    };
    cx.update(|window, cx| {
        document.update(cx, |document, cx| {
            document.goto(range(20, 0, 7), window, cx);
            document.goto(range(90, 0, 7), window, cx);
        });
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    draw(cx);
    cx.read(|cx| {
        let editor = document.read(cx).editor.read(cx);
        let selection = editor.selected_range();
        assert_eq!(
            editor.text().slice(selection.clone()).to_string(),
            "line 90"
        );
        let hit = editor
            .range_to_bounds(&selection)
            .expect("latest match is visible");
        let viewport = editor.input_bounds();
        assert!(hit.top() >= viewport.top() && hit.bottom() <= viewport.bottom());
    });
}

#[gpui::test]
fn the_breadcrumbs_switch_redraws_the_header_only_when_it_changes(cx: &mut TestAppContext) {
    let (document, cx) = empty_editor(cx, false, None);
    let redraws = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        let redraws = redraws.clone();
        cx.observe(&document, move |_, _| redraws.set(redraws.get() + 1))
            .detach();
    });
    let shown = |cx: &mut VisualTestContext| document.read_with(cx, |d, _| d.shows_breadcrumbs());
    let settings_changed = |breadcrumbs: bool, cx: &mut VisualTestContext| {
        document.update(cx, |document, cx| {
            document.store.update(cx, |store, _| {
                store.state.settings.files.breadcrumbs = breadcrumbs;
            });
            document.apply_breadcrumbs_setting(cx);
        });
        cx.run_until_parked();
    };
    assert!(!shown(cx), "off until Settings turns them on");

    settings_changed(true, cx);
    assert!(shown(cx));
    assert_eq!(redraws.get(), 1);

    settings_changed(true, cx);
    assert_eq!(redraws.get(), 1, "another setting changed, not this one");

    settings_changed(false, cx);
    assert!(!shown(cx));
    assert_eq!(redraws.get(), 2);
}

#[test]
fn sticky_reveal_preserves_visible_targets_and_fits_short_viewports() {
    assert_eq!(sticky_row_limit(px(100.), px(20.)), 2);
    assert_eq!(sticky_row_limit(px(41.), px(20.)), 1);
    assert_eq!(sticky_row_limit(px(30.), px(20.)), 0);
    assert_eq!(sticky_row_limit(px(10.), px(0.)), 0);
    let offset = point(px(-80.), px(-200.));
    let viewport = Bounds::new(point(px(0.), px(10.)), size(px(400.), px(100.)));
    let caret = Bounds::new(point(px(40.), px(70.)), size(px(0.), px(20.)));
    assert_eq!(
        reveal_below_sticky(offset, viewport, caret, px(20.)),
        offset
    );
    let viewport = Bounds::new(point(px(0.), px(10.)), size(px(400.), px(30.)));
    let caret = Bounds::new(point(px(40.), px(10.)), size(px(0.), px(20.)));
    assert_eq!(
        reveal_below_sticky(offset, viewport, caret, px(20.)),
        offset
    );
}

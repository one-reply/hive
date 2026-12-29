use super::DiffPanel;
use crate::state::{
    git::{DiffRequest, Git},
    projects::Projects,
    store::Store,
};
use gpui_kit as gpui;
use gpui_kit::component::diff::{DiffFile, DiffLineRange, DiffSide, DiffState};
use gpui_kit::component::dock::DockArea;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, ScrollDelta,
    ScrollEvent, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px,
};
use hive_core::{
    git::{diff::DiffSource, testing},
    host::Host,
    projects::Target,
    state::{Access, StateError},
};
use std::{fs, path::PathBuf, time::Duration};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct WindowHost(Entity<DiffPanel>);
impl Render for WindowHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(650.)).h(px(280.)).child(self.0.clone())
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

fn open_panel(
    request: DiffRequest,
    cx: &mut TestAppContext,
) -> (Entity<DiffPanel>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let store = cx.new(|cx| {
        Store::new(
            Err(StateError::Io {
                operation: "test",
                path: request.target.path.clone(),
                source: std::io::Error::other("read only"),
            }),
            Access::Held,
            cx,
        )
    });
    let projects = cx.new(|cx| Projects::new(&store, cx));
    let git = cx.new(|cx| Git::new(projects, cx));
    let (host, cx) = cx.add_window_view(|window, cx| {
        let dock = cx.new(|cx| DockArea::new("test-review", None, window, cx));
        WindowHost(cx.new(|cx| DiffPanel::over(request, dock.downgrade(), git, store, window, cx)))
    });
    let panel = host.read_with(cx, |w, _| w.0.clone());
    (panel, cx)
}

#[gpui::test]
fn returning_to_a_review_restores_the_unfinished_note_and_its_original_line(
    cx: &mut TestAppContext,
) {
    use crate::{state::agents::Agents, ui::destructive::testing::press};
    use gpui_kit::Focusable as _;
    use gpui_kit::component::dock::BasePanel;
    use hive_core::git::review_notes::Line;
    let fixture =
        Fixture(std::env::temp_dir().join(format!("hive-inline-note-{}", std::process::id())));
    testing::init(&fixture.0);
    testing::run(&fixture.0, &["commit", "-qm", "base", "--allow-empty"]);
    fs::write(fixture.0.join("route.rs"), "first\nsecond\n").unwrap();
    let target = Target {
        host: Host::Local,
        project: fixture.0.clone(),
        path: fixture.0.clone(),
    };
    let request = DiffRequest {
        target: target.clone(),
        path: "route.rs".into(),
        old_path: None,
        source: DiffSource::Untracked,
        whole_file_only: false,
    };
    let range = DiffLineRange::new(request.block_key(), DiffSide::Modified, 2, 2);
    let (panel, cx) = open_panel(request, cx);
    let agents = cx.new(|cx| Agents::new(None, cx));
    panel.update_in(cx, |p, window, cx| p.set_active(true, window, cx));
    draw(cx);
    panel.update_in(cx, |p, window, cx| {
        p.add_note(range.clone(), agents.clone(), window, cx)
    });
    draw(cx);
    panel.update_in(cx, |p, window, cx| {
        assert!(p.focus.is_focused(window), "new note did not acquire focus");
        assert!(
            !p.display.read(cx).focus_handle(cx).is_focused(window),
            "diff kept focus"
        );
    });
    cx.simulate_input("Check ascent");
    panel.update_in(cx, |p, window, cx| {
        assert!(p.composer.is_some());
        p.set_active(false, window, cx);
        window.blur(cx);
        p.store.update(cx, |s, cx| s.set_diff_split(true, cx));
    });
    draw(cx);
    panel.update_in(cx, |p, window, cx| p.set_active(true, window, cx));
    draw(cx);
    panel.update_in(cx, |p, window, cx| {
        assert!(
            p.focus.is_focused(window),
            "returning did not restore focus"
        );
        assert!(
            !p.display.read(cx).focus_handle(cx).is_focused(window),
            "diff took focus"
        );
    });
    cx.simulate_input(" and descent");
    draw(cx);
    press("cmd-enter", cx);
    panel.read_with(cx, |p, cx| {
        assert!(p.composer.is_none());
        let notes = p.git.read(cx).notes(&target);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].text, "Check ascent and descent");
        assert_eq!(notes[0].path, "route.rs");
        assert_eq!(notes[0].source, DiffSource::Untracked);
        assert_eq!(notes[0].start, Line::Modified(2));
    });
    panel.update_in(cx, |p, window, cx| p.add_note(range, agents, window, cx));
    draw(cx);
    cx.simulate_input("Keep this draft on close");
    panel.update_in(cx, |p, window, cx| p.on_removed(window, cx));
    panel.read_with(cx, |p, cx| {
        let notes = p.git.read(cx).notes(&target);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1].text, "Keep this draft on close");
    });
}

#[gpui::test]
fn loading_a_neighbor_preserves_a_code_selection_until_its_own_patch_changes(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n";
    let file = DiffFile::parse(patch).unwrap().remove(0);
    let display = cx.new(|cx| DiffState::new([file.clone()], cx));
    display.update(cx, |d, cx| {
        d.set_selected_lines(Some(DiffLineRange::new("a", DiffSide::Modified, 1, 1)), cx);
        d.set_review_files(vec![file, DiffFile::notice("b", "Loading changes…")], cx);
        assert_eq!(d.selected_text(cx), "new\n");
        d.previous_change(cx);
        assert_eq!(
            d.file_at_row(d.list().logical_scroll_top().item_ix)
                .unwrap()
                .path()
                .as_str(),
            "b"
        );
        d.set_review_files(
            DiffFile::parse(&patch.replace("+new", "+changed")).unwrap(),
            cx,
        );
        assert!(d.selected_lines().is_none());
    });
}

#[gpui::test]
fn the_shared_view_loads_visible_files_and_a_manual_scroll_cancels_the_sidebar_target(
    cx: &mut TestAppContext,
) {
    let fixture =
        Fixture(std::env::temp_dir().join(format!("hive-review-window-{}", std::process::id())));
    testing::init(&fixture.0);
    testing::run(&fixture.0, &["commit", "-qm", "base", "--allow-empty"]);
    for i in 0..24 {
        fs::write(fixture.0.join(format!("file-{i:02}")), "code\n".repeat(28)).unwrap();
    }
    let request = |i| DiffRequest {
        target: Target {
            host: Host::Local,
            project: fixture.0.clone(),
            path: fixture.0.clone(),
        },
        path: format!("file-{i:02}"),
        old_path: None,
        source: DiffSource::Untracked,
        whole_file_only: false,
    };
    let (panel, cx) = open_panel(request(0), cx);
    let review = panel.read_with(cx, |p, _| p.review.clone());
    review.update(cx, |r, cx| r.set_active(true, cx));
    draw(cx);
    let last = request(23).block_key();
    review.read_with(cx, |r, _| {
        assert_eq!(r.order.len(), 24);
        assert!(r.blocks[&request(0).block_key()].patch.is_some());
        assert!(r.blocks[&last].patch.is_none());
    });
    panel.update(cx, |p, cx| p.reveal(request(23), cx));
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    draw(cx);
    panel.read_with(cx, |p, cx| {
        let d = p.display.read(cx);
        assert_eq!(
            d.file_at_row(d.list().logical_scroll_top().item_ix)
                .unwrap()
                .path(),
            &last
        );
    });
    panel.update(cx, |p, cx| p.reveal(request(0), cx));
    draw(cx);
    let bounds = panel.read_with(cx, |p, cx| p.display.read(cx).list().viewport_bounds());
    assert!(bounds.size.height > px(0.));
    cx.simulate_event(ScrollEvent {
        position: bounds.origin + point(px(40.), px(40.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(80.))),
        ..Default::default()
    });
    draw(cx);
    panel.read_with(cx, |p, cx| {
        assert!(p.reveal.is_none());
        let d = p.display.read(cx);
        let top = d
            .file_at_row(d.list().logical_scroll_top().item_ix)
            .unwrap();
        assert_eq!(p.review.read(cx).request.block_key(), *top.path());
    });
    let mut empty = request(0);
    empty.source = DiffSource::Compare("main".into());
    panel.update(cx, |p, cx| p.reveal(empty, cx));
    draw(cx);
    review.read_with(cx, |r, _| {
        assert!(r.listed && r.order.is_empty() && r.error.is_none())
    });
}

#[gpui::test]
fn image_changes_render_in_split_and_unified_modes_and_collapse_cleanly(cx: &mut TestAppContext) {
    let fixture =
        Fixture(std::env::temp_dir().join(format!("hive-review-img-ui-{}", std::process::id())));
    testing::init(&fixture.0);
    ::image::RgbaImage::from_pixel(16, 16, ::image::Rgba([10, 20, 30, 255]))
        .save(fixture.0.join("edited.png"))
        .unwrap();
    fs::write(
        fixture.0.join("badge.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="10" fill="blue"/></svg>"#,
    )
    .unwrap();
    testing::run(&fixture.0, &["add", "edited.png", "badge.svg"]);
    testing::run(&fixture.0, &["commit", "-qm", "base"]);

    ::image::RgbaImage::from_pixel(32, 20, ::image::Rgba([200, 100, 50, 255]))
        .save(fixture.0.join("edited.png"))
        .unwrap();
    ::image::RgbaImage::from_pixel(20, 20, ::image::Rgba([50, 220, 100, 255]))
        .save(fixture.0.join("supplement.png"))
        .unwrap();
    fs::write(
        fixture.0.join("badge.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="10" fill="green"/></svg>"#,
    )
    .unwrap();

    let target = Target {
        host: Host::Local,
        project: fixture.0.clone(),
        path: fixture.0.clone(),
    };
    let request = DiffRequest {
        target: target.clone(),
        path: "badge.svg".into(),
        old_path: None,
        source: DiffSource::WorkingTree,
        whole_file_only: false,
    };

    let (panel, cx) = open_panel(request, cx);
    let store = panel.read_with(cx, |p, _| p.store.clone());
    let review = panel.read_with(cx, |p, _| p.review.clone());
    review.update(cx, |r, cx| r.set_active(true, cx));
    draw(cx);
    draw(cx);

    // Reveal each changed image so the 280px viewport visits and loads all three blocks.
    for (path, source) in [
        ("edited.png", DiffSource::WorkingTree),
        ("supplement.png", DiffSource::Untracked),
    ] {
        panel.update(cx, |p, cx| {
            p.reveal(
                DiffRequest {
                    target: target.clone(),
                    path: path.into(),
                    old_path: None,
                    source,
                    whole_file_only: false,
                },
                cx,
            )
        });
        cx.executor().advance_clock(Duration::from_millis(300));
        draw(cx);
        draw(cx);
    }

    review.read_with(cx, |r, _| {
        assert_eq!(r.order.len(), 3);
        let untracked = &r.blocks["untracked/supplement.png"];
        assert!(untracked.file.has_preview());
        assert!(untracked.images.as_ref().unwrap().modified.is_some());
        let edited = &r.blocks["changes/edited.png"];
        assert!(edited.file.has_preview());
        assert!(edited.images.as_ref().unwrap().original.is_some());
        assert!(edited.images.as_ref().unwrap().modified.is_some());
        let svg = &r.blocks["changes/badge.svg"];
        assert!(svg.file.has_preview());
        assert!(svg.patch.as_ref().unwrap().hunks().len() == 1);
    });

    // Switch to Split mode and collapse the SVG file; both preview and code hunks fold away.
    store.update(cx, |s, cx| s.set_diff_split(true, cx));
    draw(cx);
    panel.update(cx, |p, cx| {
        let before = p.display.read(cx).list().item_count();
        p.display.update(cx, |d, cx| {
            d.set_file_collapsed("changes/badge.svg", true, cx)
        });
        let after = p.display.read(cx).list().item_count();
        assert!(
            after + 2 <= before,
            "collapsing hides both preview and hunks"
        );
    });
    draw(cx);

    // Closing the review releases all retained block previews.
    review.update(cx, |r, cx| r.close(cx));
    draw(cx);
    review.read_with(cx, |r, _| assert!(r.blocks.is_empty()));
}

#[gpui::test]
fn the_second_hunk_header_stages_only_its_patch_and_can_unstage_it(cx: &mut TestAppContext) {
    use gpui_kit::Modifiers;
    let fixture =
        Fixture(std::env::temp_dir().join(format!("hive-hunk-button-{}", std::process::id())));
    testing::init(&fixture.0);
    let path = "висота.txt";
    let original = (1..=16).map(|n| format!("рядок {n}\n")).collect::<String>();
    fs::write(fixture.0.join(path), &original).unwrap();
    testing::run(&fixture.0, &["add", path]);
    testing::run(&fixture.0, &["commit", "-qm", "base"]);
    let last = original.replace("рядок 16", "спуск");
    let working = last.replace("рядок 1\n", "підйом\n");
    fs::write(fixture.0.join(path), &working).unwrap();
    let mut request = DiffRequest {
        target: Target {
            host: Host::Local,
            project: fixture.0.clone(),
            path: fixture.0.clone(),
        },
        path: path.into(),
        old_path: None,
        source: DiffSource::WorkingTree,
        whole_file_only: false,
    };
    let (panel, cx) = open_panel(request.clone(), cx);
    let review = panel.read_with(cx, |p, _| p.review.clone());
    review.update(cx, |r, cx| r.set_active(true, cx));
    draw(cx);
    panel.update(cx, |panel, cx| {
        panel.reveal = None;
        panel.display.read(cx).list().scroll_to_end();
        cx.notify();
    });
    let click = |selector, cx: &mut VisualTestContext| {
        draw(cx);
        let point = cx
            .debug_bounds(selector)
            .expect("visible hunk toggle")
            .center();
        cx.simulate_click(point, Modifiers::default());
        draw(cx);
    };
    click("toggle-hunk-false-1", cx);
    let index = || testing::run(&fixture.0, &["show", ":висота.txt"]);
    assert_eq!(index(), last.trim_end());
    request.source = DiffSource::Staged;
    panel.update(cx, |p, cx| p.reveal(request, cx));
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    draw(cx);
    click("toggle-hunk-true-0", cx);
    assert_eq!(index(), original.trim_end());
    assert_eq!(fs::read_to_string(fixture.0.join(path)).unwrap(), working);
}

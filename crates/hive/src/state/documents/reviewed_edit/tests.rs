use super::{
    Disk, Documents, OpenFile, Path, ReviewedFile, Target, apply_reviewed, rows, verify_disks,
};
use crate::state::store::Store;
use gpui::{AppContext as _, Context, IntoElement, Render, TestAppContext, Window, div};
use gpui_kit as gpui;
use hive_core::{command::Cancellation, host::Host};
use std::fs;

const STALE: &str = "stale";

#[test]
fn rows_list_each_file_then_its_edits_by_line_and_column() {
    let file = ReviewedFile {
        path: "src/a.rs".into(),
        disk: Disk::parse(Path::new("src/a.rs"), b"").unwrap(),
        before: "λ old\nold\n".into(),
        after: String::new(),
        edits: vec![(3..6, "new".into()), (7..10, String::new())],
    };
    assert_eq!(
        rows(&[file]),
        ["src/a.rs", "  1:3   old → new", "  2:1   old → ∅"]
    );
}

#[test]
fn review_positions_follow_the_original_text_across_multiline_edits_and_insertions() {
    let file = ReviewedFile {
        path: "a.txt".into(),
        disk: Disk::parse(Path::new("a.txt"), b"").unwrap(),
        before: "😀a\nbλc".into(),
        after: String::new(),
        edits: vec![(4..7, "x".into()), (7..7, "!".into()), (7..9, "L".into())],
    };
    assert_eq!(
        rows(&[file]),
        ["a.txt", "  1:2   a↵b → x", "  2:2   ∅ → !", "  2:2   λ → L"]
    );
}

struct Harness;
impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn a_reviewed_disk_edit_reopens_a_retained_tab_before_its_panel_is_mounted(
    cx: &mut TestAppContext,
) {
    cx.update(gpui::init);
    let root = std::env::temp_dir().join(format!("hive-reviewed-closed-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let target = Target {
        host: Host::Local,
        project: root.clone(),
        path: root.clone(),
    };
    let path = Path::new("a.txt");
    fs::write(root.join(path), "old disk").unwrap();
    let (_, cx) = cx.add_window_view(|_, _| Harness);
    let request = OpenFile {
        target: target.clone(),
        path: path.into(),
        position: None,
        preview: false,
        placement: Default::default(),
    };
    let (registry, doc) = cx.update(|window, cx| {
        let store = cx.new(Store::with_held_recovery);
        let registry = cx.new(|cx| Documents::new(store, Default::default(), cx));
        let doc = registry.update(cx, |r, cx| r.get(&request, window, cx));
        (registry, doc)
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(doc.read(cx).text(cx), "old disk");
        doc.update(cx, |d, cx| {
            d.panel_added(cx);
            d.panel_removed(cx);
        });
        assert!(registry.read(cx).in_path(&target, path, cx).is_empty());
    });
    fs::write(root.join(path), "current disk").unwrap();
    let reopened = cx.update(|window, cx| {
        let change = ReviewedFile {
            path: path.into(),
            disk: Disk::parse(path, b"current disk").unwrap(),
            before: "current disk".into(),
            after: "reviewed edit".into(),
            edits: Vec::new(),
        };
        let changes = [change];
        verify_disks(&target, &changes, STALE, &Cancellation::default()).unwrap();
        apply_reviewed(&target, Some(path), &registry, &changes, STALE, window, cx).unwrap();
        assert_eq!(
            registry.read(cx).in_path(&target, path, cx),
            vec![doc.clone()]
        );
        let reopened = registry.update(cx, |r, cx| r.get(&request, window, cx));
        assert_eq!(reopened, doc);
        assert_eq!(reopened.read(cx).text(cx), "reviewed edit");
        reopened
    });
    cx.run_until_parked();
    cx.read(|cx| assert!(reopened.read(cx).dirty));
    assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "current disk");
    fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn a_changed_second_buffer_rejects_the_entire_preview_and_preserves_unsaved_text(
    cx: &mut TestAppContext,
) {
    cx.update(gpui::init);
    let root = std::env::temp_dir().join(format!("hive-reviewed-rename-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let target = Target {
        host: Host::Local,
        project: root.clone(),
        path: root.clone(),
    };
    let (_, cx) = cx.add_window_view(|_, _| Harness);
    cx.update(|window, cx| {
        let store = cx.new(Store::with_held_recovery);
        let registry = cx.new(|cx| Documents::new(store, Default::default(), cx));
        let mut docs = Vec::new();
        let mut changes = Vec::new();
        for (name, buffer) in [("a.txt", "old mine"), ("b.txt", "concurrent")] {
            let path = std::path::PathBuf::from(name);
            fs::write(root.join(&path), "old").unwrap();
            let disk = Disk::parse(&path, b"old").unwrap();
            let request = OpenFile {
                target: target.clone(),
                path: path.clone(),
                position: None,
                preview: false,
                placement: Default::default(),
            };
            docs.push(registry.update(cx, |reg, cx| {
                reg.open_edited_for_test(request, disk.clone(), buffer, window, cx)
            }));
            changes.push(ReviewedFile {
                path,
                before: if name == "a.txt" { "old mine" } else { "old" }.into(),
                after: if name == "a.txt" { "new mine" } else { "new" }.into(),
                disk,
                edits: Vec::new(),
            });
        }
        assert!(verify_disks(&target, &changes, STALE, &Cancellation::default()).is_ok());
        assert!(
            apply_reviewed(
                &target,
                Some(Path::new("a.txt")),
                &registry,
                &changes,
                STALE,
                window,
                cx
            )
            .is_err()
        );
        assert_eq!(docs[0].read(cx).text(cx), "old mine");
        assert_eq!(docs[1].read(cx).text(cx), "concurrent");
        docs[1]
            .read(cx)
            .editor
            .clone()
            .update(cx, |e, cx| e.set_value("old", window, cx));
        apply_reviewed(
            &target,
            Some(Path::new("a.txt")),
            &registry,
            &changes,
            STALE,
            window,
            cx,
        )
        .unwrap();
        assert_eq!(docs[0].read(cx).text(cx), "new mine");
        assert_eq!(docs[1].read(cx).text(cx), "new");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "old");
        fs::write(root.join("b.txt"), "agent edit").unwrap();
        assert!(verify_disks(&target, &changes, STALE, &Cancellation::default()).is_err());
        assert_eq!(
            fs::read_to_string(root.join("b.txt")).unwrap(),
            "agent edit"
        );
    });
    fs::remove_dir_all(root).unwrap();
}

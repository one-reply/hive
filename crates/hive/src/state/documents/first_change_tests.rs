//! Open file from a Git row puts the caret on the row's first change.
use super::{DiffRequest, DocumentEvent, Documents, FileLocation};
use crate::state::store::Store;
use gpui_kit as gpui;
use gpui_kit::component::input::Position;
use gpui_kit::{AppContext as _, TestAppContext};
use hive_core::{git::diff::DiffSource, git::testing, host::Host, projects::Target};
use std::{cell::RefCell, path::Path, rc::Rc};

/// The caret positions of the opens `open_at_first_change` emits for `a.txt` in `root`.
fn opened(root: &Path, cx: &mut TestAppContext) -> Vec<Option<FileLocation>> {
    let store = cx.new(Store::with_held_recovery);
    let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
    let opens = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|cx| {
        let opens = opens.clone();
        cx.subscribe(&documents, move |_, event, _| {
            if let DocumentEvent::Open(request) = event {
                opens.borrow_mut().push(request.position);
            }
        })
    });
    let target = Target {
        host: Host::Local,
        project: root.to_path_buf(),
        path: root.to_path_buf(),
    };
    documents.update(cx, |documents, cx| {
        documents.open_at_first_change(
            DiffRequest {
                target,
                path: "a.txt".into(),
                old_path: None,
                source: DiffSource::WorkingTree,
                whole_file_only: false,
            },
            cx,
        )
    });
    cx.run_until_parked();
    opens.take()
}

#[gpui::test]
fn opens_at_the_first_changed_line_or_at_the_top_without_a_patch(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("hive-first-change-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    testing::init(&root);
    std::fs::write(root.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    testing::run(&root, &["add", "a.txt"]);
    testing::run(&root, &["commit", "-qm", "initial"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\nthree\nFOUR\nfive\n").unwrap();

    assert_eq!(
        opened(&root, cx),
        [Some(FileLocation::Cursor(Position::new(3, 0)))]
    );
    // Not a repository any more: the file still opens, at the top.
    std::fs::remove_dir_all(root.join(".git")).unwrap();
    assert_eq!(opened(&root, cx), [None]);
    std::fs::remove_dir_all(&root).unwrap();
}

//! Saves against real files in a temporary worktree: what a failed write leaves behind.
use super::{Document, DocumentError, SaveBlocker, Snapshot};
use crate::state::documents::{Documents, OpenFile};
use crate::state::store::Store;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext,
    Window, div,
};
use gpui_kit as gpui;
use hive_core::{host::Host, projects::Target};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Worktree(PathBuf);
impl Worktree {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "hive-document-save-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        // The temporary folder is reached through a link on macOS; documents name real paths.
        Self(fs::canonicalize(root).unwrap())
    }
}
impl Drop for Worktree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Harness {
    _documents: Entity<Documents>,
}
impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// `name` on disk as `disk`, open in an editor that read `read` and now holds `buffer`.
fn open<'a>(
    cx: &'a mut TestAppContext,
    worktree: &Worktree,
    name: &str,
    [disk, read, buffer]: [&str; 3],
) -> (Entity<Document>, &'a mut VisualTestContext) {
    cx.update(gpui::init);
    fs::write(worktree.0.join(name), disk).unwrap();
    let request = OpenFile {
        target: Target {
            host: Host::Local,
            project: worktree.0.clone(),
            path: worktree.0.clone(),
        },
        path: name.into(),
        position: None,
        preview: false,
        placement: Default::default(),
    };
    let base = Snapshot::parse(Path::new(name), read.as_bytes()).unwrap();
    let mut document = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(Store::with_held_recovery);
        let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
        document = Some(documents.update(cx, |documents, cx| {
            documents.open_edited_for_test(request, base, buffer, window, cx)
        }));
        Harness {
            _documents: documents,
        }
    });
    (document.unwrap(), cx)
}

mod focus;

fn save(document: &Entity<Document>, cx: &mut VisualTestContext) -> bool {
    let saved = cx.update(|window, cx| document.update(cx, |d, cx| d.save(None, window, cx)));
    cx.run_until_parked();
    saved.try_recv() == Ok(true)
}

#[gpui::test]
fn change_during_save_is_reconciled_without_replacing_the_draft(cx: &mut TestAppContext) {
    let tree = Worktree::new();
    let (doc, cx) = open(
        cx,
        &tree,
        "watched",
        ["changed elsewhere", "original", "draft"],
    );
    cx.update(|window, cx| {
        doc.update(cx, |d, cx| {
            d.saving = true;
            d.external_change(window, cx);
            assert!(d.pending_external_refresh && !d.loading);
            d.saving = false;
            d.refresh(window, cx);
            assert!(!d.pending_external_refresh && d.loading);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let d = doc.read(cx);
        assert_eq!(d.text(cx), "draft");
        assert!(d.conflict.is_some() && d.dirty);
    });
}

#[gpui::test]
fn a_reopened_tab_shares_its_pending_save_and_discard_with_the_retained_buffer(
    cx: &mut TestAppContext,
) {
    let worktree = Worktree::new();
    let (doc, cx) = open(cx, &worktree, "a.txt", ["old\n", "old\n", "mine\n"]);
    let saved = cx.update(|window, cx| {
        let mut request = doc.read(cx).at_cursor(cx);
        request.preview = true;
        let registry = doc.read(cx).registry.upgrade().unwrap();
        let saved = doc.update(cx, |d, cx| {
            d.panel_added(cx);
            let result = d.save(None, window, cx);
            d.panel_removed(cx);
            result
        });
        let reopened = registry.update(cx, |r, cx| r.get(&request, window, cx));
        assert_eq!(reopened, doc);
        assert!(reopened.read(cx).saving && reopened.read(cx).pinned);
        reopened.update(cx, |d, cx| d.panel_added(cx));
        saved
    });
    cx.run_until_parked();
    assert_eq!(saved.try_recv(), Ok(true));
    assert_eq!(
        fs::read_to_string(worktree.0.join("a.txt")).unwrap(),
        "mine\n"
    );
    cx.update(|window, cx| {
        let registry = doc.read(cx).registry.upgrade().unwrap();
        let mut request = doc.read(cx).at_cursor(cx);
        request.preview = true;
        doc.update(cx, |d, cx| {
            d.replace_preserving_view("discard me".into(), window, cx);
            d.discard(window, cx);
            d.panel_removed(cx);
        });
        let reopened = registry.update(cx, |r, cx| r.get(&request, window, cx));
        assert_eq!(reopened, doc);
        assert_eq!(reopened.read(cx).text(cx), "mine\n");
        assert!(!reopened.read(cx).pinned && !reopened.read(cx).dirty);
    });
}

#[gpui::test]
fn a_closed_window_releases_all_save_waiters_for_a_retained_document(cx: &mut TestAppContext) {
    let worktree = Worktree::new();
    let (document, cx) = open(cx, &worktree, "close.txt", ["base", "base", "draft"]);
    let (first, joined) = cx.update(|window, cx| {
        let receivers = document.update(cx, |d, cx| {
            (d.save(None, window, cx), d.save(None, window, cx))
        });
        window.remove_window();
        receivers
    });
    cx.run_until_parked();
    assert_eq!(first.try_recv(), Ok(false));
    assert_eq!(joined.try_recv(), Ok(false));
    assert!(!cx.read(|cx| document.read(cx).saving));
}

#[gpui::test]
fn a_save_writes_the_buffer_and_leaves_nothing_in_its_way(cx: &mut TestAppContext) {
    let worktree = Worktree::new();
    let (document, cx) = open(cx, &worktree, "a.txt", ["old\n", "old\n", "mine\n"]);

    assert!(save(&document, cx));

    assert_eq!(
        fs::read_to_string(worktree.0.join("a.txt")).unwrap(),
        "mine\n"
    );
    cx.read(|cx| {
        let document = document.read(cx);
        assert!(!document.dirty);
        assert_eq!(document.save_blocker(), None);
    });
}

#[gpui::test]
fn a_file_changed_on_disk_fails_the_save_and_becomes_a_conflict(cx: &mut TestAppContext) {
    let worktree = Worktree::new();
    // An agent rewrote the file after the editor read it.
    let (document, cx) = open(cx, &worktree, "a.txt", ["theirs\n", "old\n", "mine\n"]);

    assert!(!save(&document, cx));

    assert_eq!(
        fs::read_to_string(worktree.0.join("a.txt")).unwrap(),
        "theirs\n",
        "the other writer's version is not replaced"
    );
    cx.read(|cx| {
        let document = document.read(cx);
        assert!(document.dirty, "the buffer is kept");
        // The read that follows a failed write has found what changed.
        assert_eq!(document.save_blocker(), Some(SaveBlocker::Conflict));
    });
    // Asking again cannot help, and says so at once.
    assert!(!save(&document, cx));
    assert_eq!(
        fs::read_to_string(worktree.0.join("a.txt")).unwrap(),
        "theirs\n"
    );
}

#[gpui::test]
fn a_file_deleted_on_disk_fails_the_save_with_the_reason(cx: &mut TestAppContext) {
    let worktree = Worktree::new();
    let (document, cx) = open(cx, &worktree, "a.txt", ["old\n", "old\n", "mine\n"]);
    fs::remove_file(worktree.0.join("a.txt")).unwrap();

    assert!(!save(&document, cx));

    assert!(
        !worktree.0.join("a.txt").exists(),
        "a deleted file is not created again"
    );
    cx.read(|cx| {
        let document = document.read(cx);
        assert!(document.dirty);
        assert!(matches!(document.error, Some(DocumentError::Read(_))));
        let Some(SaveBlocker::Failed(reason)) = document.save_blocker() else {
            panic!("expected the failure to be reported");
        };
        assert!(reason.contains("a.txt"), "{reason}");
    });
}

#[gpui::test]
fn a_failed_write_keeps_its_reason_while_the_file_is_unchanged(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let worktree = Worktree::new();
    let (document, cx) = open(cx, &worktree, "a.txt", ["old\n", "old\n", "mine\n"]);
    // Nothing can be created in the folder, so the write fails and the file stays as read.
    fs::set_permissions(&worktree.0, fs::Permissions::from_mode(0o555)).unwrap();

    let saved = save(&document, cx);
    fs::set_permissions(&worktree.0, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(!saved);
    assert_eq!(
        fs::read_to_string(worktree.0.join("a.txt")).unwrap(),
        "old\n"
    );
    cx.read(|cx| {
        let document = document.read(cx);
        assert!(document.dirty);
        // The read after the failed write found the file as it was, which is no answer.
        let Some(SaveBlocker::Failed(reason)) = document.save_blocker() else {
            panic!("expected the failure to be reported");
        };
        assert!(reason.contains("Permission denied"), "{reason}");
    });
}

#[gpui::test]
fn an_upgrade_rewrites_only_the_requirement_its_row_offers(cx: &mut TestAppContext) {
    use hive_core::package_lens::{Change, Channel, Lens, Manifest, Upgrade, Version, Versions};
    let worktree = Worktree::new();
    let source = r#"{"name":"тест","dependencies":{"minimatch":"3.1.5"},"resolutions":{
        "**/eslint-plugin-import/minimatch":"3.1.5",
        "**/eslint-plugin-react/minimatch":"3.1.5"
    }}"#;
    let (doc, cx) = open(cx, &worktree, "package.json", [source, source, source]);
    let entries = Manifest::parse(source).unwrap().entries;
    let [direct, import, react] = entries.as_slice() else {
        panic!("expected the direct dependency and both resolution rules");
    };
    let mut moved = react.clone();
    moved.pair = moved.pair.start + 1..moved.pair.end + 1;
    moved.value = moved.value.start + 1..moved.value.end + 1;
    cx.update(|window, cx| {
        doc.update(cx, |d, cx| {
            d.packages.answer(Lens {
                dependency: react.clone(),
                resolved: None,
                versions: Versions::Found(vec![Upgrade {
                    channel: Channel::Latest,
                    version: Version::parse("11.0.4").unwrap(),
                    change: Some(Change::Major),
                    spec: "11.0.4".into(),
                }]),
                advisories: Vec::new(),
                more_advisories: false,
            });
            d.apply_upgrade(&moved, "11.0.4", window, cx);
            d.apply_upgrade(react, "9.0.0", window, cx);
            d.apply_upgrade(direct, "11.0.4", window, cx);
            d.apply_upgrade(import, "11.0.4", window, cx);
            assert_eq!(d.text(cx), source, "no row offers these");
            d.apply_upgrade(react, "11.0.4", window, cx);
            assert_eq!(
                d.text(cx),
                source.replace(
                    r#"react/minimatch":"3.1.5""#,
                    r#"react/minimatch":"11.0.4""#
                )
            );
        })
    });
    assert_eq!(
        fs::read_to_string(worktree.0.join("package.json")).unwrap(),
        source,
        "an upgrade edits the buffer; saving stays explicit"
    );
}

#[gpui::test]
fn unchanged_save_preserves_hard_links_and_checks_the_disk(cx: &mut TestAppContext) {
    use std::os::unix::fs::MetadataExt;
    let tree = Worktree::new();
    let (doc, cx) = open(cx, &tree, "a", ["same"; 3]);
    let path = tree.0.join("a");
    fs::hard_link(&path, tree.0.join("linked")).unwrap();
    let before = fs::metadata(&path).unwrap().ino();
    assert!(!cx.read(|cx| doc.read(cx).dirty));
    assert!(save(&doc, cx));
    assert_eq!(before, fs::metadata(&path).unwrap().ino());
    assert_eq!(before, fs::metadata(tree.0.join("linked")).unwrap().ino());
    fs::write(&path, "changed externally").unwrap();
    assert!(!save(&doc, cx));
    assert_eq!(fs::read_to_string(path).unwrap(), "changed externally");
}

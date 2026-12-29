//! When the panel reads every row of its tree. The tree notifies for each frame of a row's
//! hover, chevron and accordion animation, far more often than its rows or cursor change.
use super::{
    CancelFileEdit, CopyFiles, FilesPanel, PasteFiles, RenameSelectedFile, selection::Gesture, tree,
};
use crate::state::files::Files;
use gpui_kit as gpui;
use gpui_kit::base::Root;
use gpui_kit::{
    AppContext as _, Entity, KeyBinding, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    point, px, size,
};
use hive_core::{files::Entry, host::Host, projects::Target};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const FOLDERS: usize = 2;
const FILES: usize = 3;
/// One frame of a 60 Hz display.
const FRAME: Duration = Duration::from_micros(16_667);

#[gpui::test]
fn the_selected_row_stays_distinct_from_hover(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        let (idle, hover) = super::row::row_fills(false, cx);
        let (selected, selected_hover) = super::row::row_fills(true, cx);
        assert_ne!(idle, hover);
        assert_ne!(hover, selected);
        assert_eq!(selected, selected_hover);
    });
}

fn folder(index: usize) -> PathBuf {
    format!("module_{index}").into()
}

fn file(folder_index: usize, index: usize) -> PathBuf {
    folder(folder_index).join(format!("file_{index}.rs"))
}

/// A panel over two open folders of three files each, drawn in a window.
fn panel(cx: &mut TestAppContext) -> (Entity<FilesPanel>, &mut VisualTestContext) {
    panel_with_files_per_folder(cx, [FILES; FOLDERS])
}

fn panel_with_files_per_folder(
    cx: &mut TestAppContext,
    counts: [usize; FOLDERS],
) -> (Entity<FilesPanel>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let mut entries = BTreeMap::new();
    let mut root = Vec::new();
    for (index, count) in counts.into_iter().enumerate() {
        root.push(Entry {
            path: folder(index),
            directory: true,
            unsupported: false,
        });
        let children = (0..count)
            .map(|child| Entry {
                path: file(index, child),
                directory: false,
                unsupported: false,
            })
            .collect();
        entries.insert(folder(index), children);
    }
    entries.insert(PathBuf::new(), root);
    let expanded: HashSet<PathBuf> = (0..FOLDERS).map(folder).collect();
    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let files = cx.new(|cx| Files::listed_for_test(entries, expanded, cx));
        let view = cx.new(|cx| FilesPanel::new(files, window, cx));
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    cx.simulate_resize(size(px(320.), px(600.)));
    frame(cx);
    (panel.unwrap(), cx)
}

fn frame(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(FRAME);
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

fn row_scans(panel: &Entity<FilesPanel>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| panel.read(cx).row_scans)
}

fn row_count(panel: &Entity<FilesPanel>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| {
        let tree = panel.read(cx).tree.read(cx);
        (0..).take_while(|ix| tree.entry(*ix).is_some()).count()
    })
}

fn is_selected(panel: &Entity<FilesPanel>, path: &Path, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| panel.read(cx).selection.contains(path))
}

fn focus_tree(panel: &Entity<FilesPanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let tree = panel.read(cx).tree.clone();
        tree.update(cx, |tree, cx| tree.focus(window, cx));
    });
    frame(cx);
}

/// Puts the tree's cursor on `path`, as an arrow key or the library's own click does.
fn move_cursor(panel: &Entity<FilesPanel>, path: &Path, cx: &mut VisualTestContext) {
    let id = tree::key(path);
    cx.update(|_, cx| {
        let tree = panel.read(cx).tree.clone();
        tree.update(cx, |tree, cx| {
            let index = tree.index_of(&id);
            assert!(index.is_some(), "{path:?} is not a row");
            tree.set_selected_index(index, cx);
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn hovering_rows_reads_none_of_them(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    assert_eq!(row_count(&panel, cx), FOLDERS * (FILES + 1));
    let before = row_scans(&panel, cx);

    // Half a second of the pointer travelling down the panel, a few frames per row.
    for step in 0..30 {
        let y = 60. + 8. * step as f32;
        cx.simulate_mouse_move(point(px(120.), px(y)), None, Modifiers::default());
        frame(cx);
    }
    // And a notification that changes nothing, such as a right click's.
    cx.update(|_, cx| {
        let tree = panel.read(cx).tree.clone();
        tree.update(cx, |_, cx| cx.notify());
    });
    cx.run_until_parked();

    assert_eq!(row_scans(&panel, cx), before);
}

#[gpui::test]
fn a_cursor_the_tree_moved_brings_the_selection_along_once(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    let before = row_scans(&panel, cx);

    move_cursor(&panel, &file(0, 1), cx);
    assert_eq!(row_scans(&panel, cx), before + 1);
    assert!(is_selected(&panel, &file(0, 1), cx));

    // The arrow keys move the tree's own cursor; the panel learns of it from the tree.
    focus_tree(&panel, cx);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert_eq!(row_scans(&panel, cx), before + 2);
    assert!(is_selected(&panel, &file(0, 2), cx));
    assert!(!is_selected(&panel, &file(0, 1), cx));
    assert_eq!(cx.read(|cx| panel.read(cx).selected(cx)), Some(file(0, 2)));
}

#[gpui::test]
fn a_folder_closed_from_the_keyboard_is_read_again(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    move_cursor(&panel, &folder(0), cx);
    focus_tree(&panel, cx);
    let before = row_scans(&panel, cx);

    cx.simulate_keystrokes("left");
    cx.run_until_parked();

    assert_eq!(row_count(&panel, cx), FOLDERS * (FILES + 1) - FILES);
    assert_eq!(row_scans(&panel, cx), before + 1);
}

#[gpui::test]
fn rows_that_leave_the_tree_leave_the_selected_group(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.select_row(&file(1, 1), Gesture::Replace, window, cx);
            panel.select_row(&file(0, 0), Gesture::Toggle, window, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 2);
    let before = row_scans(&panel, cx);

    // The model closes the second folder; the cursor stays on its row in the first one,
    // so only the changed rows can tell the panel.
    cx.update(|_, cx| {
        let files = panel.read(cx).files.clone();
        files.update(cx, |files, cx| files.toggle_directory(folder(1), cx));
    });
    cx.run_until_parked();

    assert_eq!(row_count(&panel, cx), FOLDERS * (FILES + 1) - FILES);
    assert_eq!(row_scans(&panel, cx), before + 1);
    assert!(is_selected(&panel, &file(0, 0), cx));
    assert!(!is_selected(&panel, &file(1, 1), cx));
}

#[gpui::test]
fn shift_click_selects_visible_rows_without_toggling_folders(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (panel, cx) = panel(cx);
    let click = |selector, modifiers, cx: &mut VisualTestContext| {
        let point = cx.debug_bounds(selector).expect("visible row").center();
        cx.simulate_click(point, modifiers);
        frame(cx);
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    click("files-row-2", Modifiers::default(), cx);
    click("files-row-5", shift, cx);
    for path in [file(0, 1), file(0, 2), folder(1), file(1, 0)] {
        assert!(is_selected(&panel, &path, cx), "{path:?}");
    }
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 4);

    click("files-row-0", shift, cx);
    for path in [folder(0), file(0, 0), file(0, 1)] {
        assert!(is_selected(&panel, &path, cx), "{path:?}");
    }
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 3);
    assert_eq!(row_count(&panel, cx), FOLDERS * (FILES + 1));

    click("files-row-0", Modifiers::default(), cx);
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 1);
    assert!(is_selected(&panel, &folder(0), cx));
    assert_eq!(row_count(&panel, cx), FOLDERS * (FILES + 1) - FILES);

    click("files-row-1", shift, cx);
    assert!(is_selected(&panel, &folder(0), cx));
    assert!(is_selected(&panel, &folder(1), cx));
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 2);
}

#[gpui::test]
fn shift_arrows_extend_and_shrink_from_the_same_file(cx: &mut TestAppContext) {
    let (panel, cx) = panel(cx);
    cx.update(|_, cx| cx.bind_keys(crate::ui::keymap::file_selection_bindings()));
    move_cursor(&panel, &file(0, 2), cx);
    focus_tree(&panel, cx);

    cx.simulate_keystrokes("shift-down shift-down");
    frame(cx);
    for path in [file(0, 2), folder(1), file(1, 0)] {
        assert!(is_selected(&panel, &path, cx), "{path:?}");
    }
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 3);

    cx.simulate_keystrokes("shift-up shift-up shift-up");
    frame(cx);
    assert!(is_selected(&panel, &file(0, 1), cx));
    assert!(is_selected(&panel, &file(0, 2), cx));
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 2);

    cx.simulate_keystrokes("down");
    frame(cx);
    assert_eq!(cx.read(|cx| panel.read(cx).selected(cx)), Some(file(0, 2)));
}

#[gpui::test]
fn shift_down_resumes_after_an_empty_folder_placeholder_and_stops_at_the_end(
    cx: &mut TestAppContext,
) {
    let (panel, cx) = panel_with_files_per_folder(cx, [0, 1]);
    cx.update(|_, cx| cx.bind_keys(crate::ui::keymap::file_selection_bindings()));
    move_cursor(&panel, &folder(0), cx);
    focus_tree(&panel, cx);
    assert!(is_selected(&panel, &folder(0), cx));

    cx.simulate_keystrokes("down");
    frame(cx);
    cx.read(|cx| {
        let panel = panel.read(cx);
        assert!(panel.tree.read(cx).selected_entry().unwrap().is_disabled());
        assert_eq!(panel.selection.count(), 0);
    });

    cx.simulate_keystrokes("shift-down");
    frame(cx);
    assert_eq!(cx.read(|cx| panel.read(cx).selected(cx)), Some(folder(1)));
    cx.simulate_keystrokes("shift-down shift-down");
    frame(cx);
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 2);
    assert!(is_selected(&panel, &folder(1), cx));
    assert!(is_selected(&panel, &file(1, 0), cx));
}

struct TemporaryWorktree(PathBuf);
impl TemporaryWorktree {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "hive-files-copy-paste-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for TemporaryWorktree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[gpui::test]
fn dropping_on_content_moves_to_the_root_but_clicking_switches_modes(cx: &mut TestAppContext) {
    let worktree = TemporaryWorktree::new();
    std::fs::create_dir(worktree.0.join("src")).unwrap();
    std::fs::write(worktree.0.join("src/example.rs"), "example").unwrap();
    let target = Target {
        host: Host::Local,
        project: worktree.0.clone(),
        path: worktree.0.clone(),
    };
    cx.update(gpui_kit::init);
    let files = cx.new(|cx| Files::worktree_for_test(target, cx));
    files.update(cx, |files, cx| files.expand("src".into(), cx));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| FilesPanel::new(files.clone(), window, cx));
        Root::new(panel, window, cx)
    });
    cx.simulate_resize(size(px(hive_core::settings::GIT_PANEL_WIDTH_MIN), px(600.)));
    frame(cx);

    let from = cx.debug_bounds("files-row-1").expect("example.rs").center();
    let modes = cx.debug_bounds("files-search-mode").unwrap();
    let content = point(modes.left() + modes.size.width * 0.75, modes.center().y);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for at in [from + point(px(12.), px(0.)), content] {
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
    }
    cx.simulate_mouse_up(content, MouseButton::Left, Modifiers::default());
    frame(cx);
    assert!(worktree.0.join("example.rs").is_file());
    assert_eq!(
        files.read_with(cx, |f, _| f.search_mode()),
        super::SearchMode::Names
    );

    cx.simulate_click(content, Modifiers::default());
    frame(cx);
    assert_eq!(
        files.read_with(cx, |f, _| f.search_mode()),
        super::SearchMode::Content
    );
}

#[gpui::test]
fn copying_and_pasting_in_place_adds_copy_suffix_and_opens_inline_rename(cx: &mut TestAppContext) {
    let worktree = TemporaryWorktree::new();
    std::fs::write(
        worktree.0.join("Cargo.toml"),
        "[package]\nname = \"hive\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(worktree.0.join(".claude")).unwrap();
    std::fs::write(worktree.0.join(".claude/settings.json"), "{}").unwrap();
    let target = Target {
        host: Host::Local,
        project: worktree.0.clone(),
        path: worktree.0.clone(),
    };

    cx.update(|cx| {
        gpui_kit::init(cx);
        let tree_ctx = Some(crate::ui::keymap::FILES_TREE_CONTEXT);
        cx.bind_keys([
            KeyBinding::new("cmd-c", CopyFiles, tree_ctx),
            KeyBinding::new("cmd-v", PasteFiles, tree_ctx),
            KeyBinding::new("enter", RenameSelectedFile, tree_ctx),
            KeyBinding::new("escape", CancelFileEdit, Some("FileNameEdit > Input")),
        ]);
    });

    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let files = cx.new(|cx| Files::worktree_for_test(target, cx));
        let view = cx.new(|cx| FilesPanel::new(files, window, cx));
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.simulate_resize(size(px(320.), px(600.)));
    frame(cx);

    // Copy Cargo.toml and paste it in the same folder: creates Cargo copy.toml and enters rename.
    move_cursor(&panel, Path::new("Cargo.toml"), cx);
    focus_tree(&panel, cx);
    cx.simulate_keystrokes("cmd-c cmd-v");
    frame(cx);

    assert_eq!(
        std::fs::read_to_string(worktree.0.join("Cargo copy.toml")).unwrap(),
        "[package]\nname = \"hive\"\n"
    );
    cx.read(|cx| {
        let panel = panel.read(cx);
        let edit = panel
            .edit
            .as_ref()
            .expect("pasted duplicate opens inline rename");
        assert_eq!(edit.renaming(), Some(Path::new("Cargo copy.toml")));
        let input = edit.input().read(cx);
        assert_eq!(input.value().as_ref(), "Cargo copy.toml");
        assert_eq!(input.selected_range(), 0.."Cargo copy".len());
    });

    // Type a new stem over the preselected "Cargo copy" and confirm with Enter.
    cx.simulate_input("Cargo.local");
    cx.simulate_keystrokes("enter");
    frame(cx);

    cx.read(|cx| assert!(panel.read(cx).edit.is_none()));
    assert!(!worktree.0.join("Cargo copy.toml").exists());
    assert_eq!(
        std::fs::read_to_string(worktree.0.join("Cargo.local.toml")).unwrap(),
        "[package]\nname = \"hive\"\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.0.join("Cargo.toml")).unwrap(),
        "[package]\nname = \"hive\"\n"
    );

    // Copy a folder while it is selected and paste it in place: creates .claude copy beside it.
    move_cursor(&panel, Path::new(".claude"), cx);
    focus_tree(&panel, cx);
    cx.simulate_keystrokes("cmd-c cmd-v");
    frame(cx);

    assert_eq!(
        std::fs::read_to_string(worktree.0.join(".claude copy/settings.json")).unwrap(),
        "{}"
    );
    cx.read(|cx| {
        let panel = panel.read(cx);
        let edit = panel
            .edit
            .as_ref()
            .expect("pasted folder duplicate opens inline rename");
        assert_eq!(edit.renaming(), Some(Path::new(".claude copy")));
        assert_eq!(
            edit.input().read(cx).selected_range(),
            0..".claude copy".len()
        );
    });

    cx.simulate_keystrokes("escape");
    frame(cx);
    cx.read(|cx| assert!(panel.read(cx).edit.is_none()));
    assert!(worktree.0.join(".claude copy/settings.json").exists());
}

#[gpui::test]
fn right_clicking_empty_space_opens_root_menu_without_interfering_with_row_menu(
    cx: &mut TestAppContext,
) {
    let worktree = TemporaryWorktree::new();
    std::fs::write(worktree.0.join("Cargo.toml"), "[package]\n").unwrap();
    let target = Target {
        host: Host::Local,
        project: worktree.0.clone(),
        path: worktree.0.clone(),
    };

    cx.update(|cx| {
        cx.set_reduce_motion(true);
        gpui_kit::init(cx);
        let tree_ctx = Some(crate::ui::keymap::FILES_TREE_CONTEXT);
        cx.bind_keys([
            KeyBinding::new("cmd-c", CopyFiles, tree_ctx),
            KeyBinding::new("cmd-v", PasteFiles, tree_ctx),
            KeyBinding::new("escape", CancelFileEdit, Some("FileNameEdit > Input")),
        ]);
    });

    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let files = cx.new(|cx| Files::worktree_for_test(target, cx));
        let view = cx.new(|cx| FilesPanel::new(files, window, cx));
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.simulate_resize(size(px(320.), px(600.)));
    frame(cx);

    let right_click = |position, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(position, None, Modifiers::default());
        cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
        frame(cx);
    };

    // Right-clicking a file row still selects it and opens the row menu (Copy is item #5:
    // Open, Reveal in Finder, New File…, New Folder…, Copy).
    let row_center = cx.debug_bounds("files-row-0").expect("file row").center();
    right_click(row_center, cx);
    assert_eq!(
        cx.read(|cx| panel.read(cx).selected(cx)),
        Some(PathBuf::from("Cargo.toml"))
    );
    cx.simulate_keystrokes("down down down down down enter");
    frame(cx);

    // Right-clicking empty space below the rows clears row selection and opens the trimmed
    // root menu: Reveal in Finder, New File…, New Folder…, Paste, Copy Absolute Path.
    let empty_space = point(px(120.), px(520.));
    right_click(empty_space, cx);
    cx.read(|cx| {
        assert_eq!(panel.read(cx).selected(cx), None);
        assert_eq!(panel.read(cx).selection.count(), 0);
    });
    cx.simulate_keystrokes("down down down down enter");
    frame(cx);

    assert_eq!(
        std::fs::read_to_string(worktree.0.join("Cargo copy.toml")).unwrap(),
        "[package]\n"
    );
    cx.read(|cx| {
        assert_eq!(
            panel.read(cx).edit.as_ref().and_then(|e| e.renaming()),
            Some(Path::new("Cargo copy.toml"))
        );
    });
    // Right-clicking empty space while renaming inline closes the rename, clears selection,
    // and opens the root menu where Copy Absolute Path copies the root without a trailing slash.
    right_click(empty_space, cx);
    cx.read(|cx| {
        assert!(panel.read(cx).edit.is_none());
        assert_eq!(panel.read(cx).selected(cx), None);
    });
    cx.simulate_keystrokes("down down down down down enter");
    frame(cx);
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(worktree.0.display().to_string())
    );
}

#[gpui::test]
fn the_menu_of_several_selected_rows_copies_their_paths_and_deletes_them_together(
    cx: &mut TestAppContext,
) {
    let worktree = TemporaryWorktree::new();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(worktree.0.join(name), name).unwrap();
    }
    let target = Target {
        host: Host::Local,
        project: worktree.0.clone(),
        path: worktree.0.clone(),
    };
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        gpui_kit::init(cx);
    });
    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let files = cx.new(|cx| Files::worktree_for_test(target, cx));
        let view = cx.new(|cx| FilesPanel::new(files, window, cx));
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.simulate_resize(size(px(320.), px(600.)));
    frame(cx);
    let row = |ix: usize, cx: &mut VisualTestContext| {
        cx.debug_bounds(Box::leak(format!("files-row-{ix}").into_boxed_str()))
            .expect("file row")
            .center()
    };
    let right_click = |position, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(position, None, Modifiers::default());
        cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
        frame(cx);
    };
    // A plain click would also open the file in the editor, which needs the whole app.
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.select_row(Path::new("a.txt"), Gesture::Replace, window, cx);
            panel.select_row(Path::new("b.txt"), Gesture::Toggle, window, cx);
        })
    });
    frame(cx);
    let (first, second) = (row(0, cx), row(1, cx));

    // The right click lands on a selected row, so both stay selected for the menu:
    // Copy, Copy Relative Path, Copy Absolute Path, Delete Permanently.
    right_click(second, cx);
    assert_eq!(cx.read(|cx| panel.read(cx).selection.count()), 2);
    cx.simulate_keystrokes("down down enter");
    frame(cx);
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("a.txt\nb.txt".to_owned())
    );

    right_click(first, cx);
    cx.simulate_keystrokes("down down down down enter");
    frame(cx);
    cx.simulate_keystrokes("enter");
    frame(cx);
    assert!(!worktree.0.join("a.txt").exists());
    assert!(!worktree.0.join("b.txt").exists());
    assert!(worktree.0.join("c.txt").exists());

    // A right click outside the group selects that row alone, as before.
    let remaining = row(0, cx);
    right_click(remaining, cx);
    assert_eq!(
        cx.read(|cx| panel.read(cx).selected(cx)),
        Some(PathBuf::from("c.txt"))
    );
}

use super::*;
use crate::state::files::FileOperation;
use gpui_kit::component::menu::PopupMenu;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryAction {
    Open,
    Changes,
    FindInFolder,
    Reveal,
    Download,
    File,
    Folder,
    Copy,
    Paste,
    Rename,
    Move,
    CopyRelative,
    CopyAbsolute,
    Delete,
}

impl EntryAction {
    fn label(self) -> &'static str {
        match self {
            EntryAction::Open => "Open",
            EntryAction::Changes => "Show Changes",
            EntryAction::FindInFolder => "Find in Folder…",
            EntryAction::Reveal => "Reveal in Finder",
            EntryAction::Download => "Download to…",
            EntryAction::File => "New File…",
            EntryAction::Folder => "New Folder…",
            EntryAction::Copy => "Copy",
            EntryAction::Paste => "Paste",
            EntryAction::Rename => "Rename…",
            EntryAction::Move => "Move to Folder…",
            EntryAction::CopyRelative => "Copy Relative Path",
            EntryAction::CopyAbsolute => "Copy Absolute Path",
            EntryAction::Delete => "Delete Permanently…",
        }
    }

    fn icon(self) -> Lucide {
        match self {
            EntryAction::Open => Lucide::FileText,
            EntryAction::Changes => Lucide::FileDiff,
            EntryAction::FindInFolder => Lucide::TextSearch,
            EntryAction::Reveal => Lucide::SquareArrowOutUpRight,
            EntryAction::Download => Lucide::Download,
            EntryAction::File => Lucide::FilePlus,
            EntryAction::Folder => Lucide::FolderPlus,
            EntryAction::Paste => Lucide::ClipboardPaste,
            EntryAction::Rename => Lucide::Pencil,
            EntryAction::Move => Lucide::FolderInput,
            EntryAction::Copy | EntryAction::CopyRelative | EntryAction::CopyAbsolute => {
                Lucide::Copy
            }
            EntryAction::Delete => Lucide::Trash,
        }
    }

    /// The tree's own binding for the same action, so the menu teaches the key as remapped.
    /// The click still runs on the right-clicked row, not the tree's selection.
    fn shortcut(self) -> Option<Box<dyn Action>> {
        match self {
            EntryAction::Open => Some(Box::new(OpenSelectedFile)),
            EntryAction::Copy => Some(Box::new(CopyFiles)),
            EntryAction::Paste => Some(Box::new(PasteFiles)),
            EntryAction::Rename => Some(Box::new(RenameSelectedFile)),
            EntryAction::Delete => Some(Box::new(DeleteSelectedFile)),
            _ => None,
        }
    }
}

/// What the context menu was opened on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    /// Empty space in the tree: actions apply to the worktree root itself.
    Root,
    File,
    Folder,
    /// Listed but not a regular file or folder Hive can open or change.
    Unsupported,
    /// A tracked path deleted on disk, shown so its changes can be reviewed.
    Missing,
}

/// What the entry menu depends on, read once when it opens.
#[derive(Clone, Copy, Debug)]
struct MenuFacts {
    subject: Subject,
    changed: bool,
    local: bool,
    busy: bool,
    can_paste: bool,
}

/// One menu line and whether it can run right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    action: EntryAction,
    enabled: bool,
}

/// Like a macOS context menu, it lists only what applies to the entry instead of dimming the
/// rest. Changes that apply but must wait for a running file operation stay listed, dimmed, so
/// the menu does not reshape while it is open. Groups go from looking at the entry, through
/// adding to and changing it, to the one action that cannot be undone, alone at the end.
fn lines(facts: MenuFacts) -> Vec<Vec<Line>> {
    let root = facts.subject == Subject::Root;
    let on_disk = matches!(facts.subject, Subject::File | Subject::Folder);
    let folder = facts.subject == Subject::Folder;
    let change = |action| Line {
        action,
        enabled: !facts.busy,
    };
    let ready = |action| Line {
        action,
        enabled: true,
    };
    let mut look = Vec::new();
    if facts.subject == Subject::File {
        look.push(ready(EntryAction::Open));
    }
    if facts.changed {
        look.push(ready(EntryAction::Changes));
    }
    if folder {
        look.push(ready(EntryAction::FindInFolder));
    }
    if (on_disk || root) && facts.local {
        look.push(ready(EntryAction::Reveal));
    }
    if on_disk && !facts.local {
        look.push(change(EntryAction::Download));
    }
    let mut add = Vec::new();
    let mut edit = Vec::new();
    let mut remove = Vec::new();
    if on_disk || root {
        add.extend([change(EntryAction::File), change(EntryAction::Folder)]);
        if on_disk {
            add.push(ready(EntryAction::Copy));
        }
        if facts.can_paste {
            add.push(change(EntryAction::Paste));
        }
    }
    if on_disk {
        edit.extend([change(EntryAction::Rename), change(EntryAction::Move)]);
        remove.push(change(EntryAction::Delete));
    }
    let copy = if root {
        vec![ready(EntryAction::CopyAbsolute)]
    } else {
        vec![
            ready(EntryAction::CopyRelative),
            ready(EntryAction::CopyAbsolute),
        ]
    };
    [look, add, edit, copy, remove]
        .into_iter()
        .filter(|group| !group.is_empty())
        .collect()
}

pub(super) fn menu(
    mut menu: PopupMenu,
    panel: Entity<FilesPanel>,
    path: Option<PathBuf>,
    cx: &App,
) -> PopupMenu {
    let panel_state = panel.read(cx);
    let files = panel_state.files.read(cx);
    let Some(target) = files.target() else {
        return menu;
    };
    if files.destination_for().is_some() {
        return menu;
    }
    let (subject, path) = match path {
        None => (Subject::Root, PathBuf::new()),
        Some(path) => {
            let subject = match files.entry(&path) {
                None => Subject::Missing,
                Some(entry) if entry.unsupported => Subject::Unsupported,
                Some(entry) if entry.directory => Subject::Folder,
                Some(_) => Subject::File,
            };
            (subject, path)
        }
    };
    let local = target.host.is_local();
    let facts = MenuFacts {
        subject,
        changed: subject != Subject::Root
            && files
                .decorations
                .get(&path)
                .is_some_and(|d| d.staged.is_some() || d.unstaged.is_some()),
        local,
        busy: files.busy,
        can_paste: matches!(subject, Subject::Root | Subject::File | Subject::Folder)
            && pasting::copied_for(&target.host, cx).is_some(),
    };
    for (ix, group) in lines(facts).into_iter().enumerate() {
        if ix > 0 {
            menu = menu.separator();
        }
        for Line { action, enabled } in group {
            let (panel, path) = (panel.clone(), path.clone());
            let item = PopupMenuItem::new(action.label())
                .icon(action.icon())
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    panel.update(cx, |panel, cx| {
                        panel.entry_action(action, path.clone(), window, cx)
                    });
                });
            menu = menu.item(match action.shortcut() {
                Some(shortcut) => item.action(shortcut),
                None => item,
            });
        }
    }
    menu
}

impl FilesPanel {
    fn entry_action(
        &mut self,
        action: EntryAction,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            EntryAction::Download => self.download(path, window, cx),
            EntryAction::Open => self
                .files
                .update(cx, |files, cx| files.open(path, false, cx)),
            EntryAction::FindInFolder => {
                self.files
                    .update(cx, |files, cx| files.search_folder(Some(path), cx));
                self.focus_search(window, cx);
            }
            EntryAction::Changes => self
                .files
                .update(cx, |files, cx| files.show_changes(&path, cx)),
            EntryAction::Rename => self.start_edit(editing::EditKind::Rename(path), window, cx),
            EntryAction::Move => self.move_picker(path, window, cx),
            EntryAction::Delete => self.confirm_delete(path, window, cx),
            EntryAction::Copy => self.copy_paths(vec![path], cx),
            EntryAction::File | EntryAction::Folder | EntryAction::Paste => {
                let is_folder = path.as_os_str().is_empty()
                    || self
                        .files
                        .read(cx)
                        .entry(&path)
                        .is_some_and(|e| e.directory);
                match action {
                    EntryAction::Paste => self.paste_clipboard_at(&path, is_folder, window, cx),
                    action => self.new_entry(
                        matches!(action, EntryAction::Folder),
                        Some(pasting::folder_for(&path, is_folder)),
                        window,
                        cx,
                    ),
                }
            }
            EntryAction::CopyRelative => cx.write_to_clipboard(ClipboardItem::new_string(
                path.to_string_lossy().into_owned(),
            )),
            EntryAction::CopyAbsolute | EntryAction::Reveal => {
                if let Some(target) = self.files.read(cx).target() {
                    let absolute = if path.as_os_str().is_empty() {
                        target.path.clone()
                    } else {
                        target.path.join(path)
                    };
                    if matches!(action, EntryAction::Reveal) && target.host.is_local() {
                        cx.reveal_path(&absolute);
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            absolute.to_string_lossy().into_owned(),
                        ));
                    }
                }
            }
        }
    }

    pub(super) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected(cx) {
            self.confirm_delete(path, window, cx);
        }
    }

    fn confirm_delete(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.files.read(cx);
        let Some(target) = state.target().cloned() else {
            return;
        };
        let Some(entry) = state.entry(&path) else {
            return;
        };
        if state.busy || entry.unsupported {
            return;
        }
        let documents = AppState::get(cx)
            .documents
            .read(cx)
            .resident_in_path(&target, &path, cx);
        let dirty = documents
            .iter()
            .filter_map(|d| {
                let d = d.read(cx);
                d.dirty.then(|| d.path.display().to_string())
            })
            .collect();
        let deletion = Deletion::new(&target.path.join(&path), entry.directory, dirty);
        let panel = cx.weak_entity();
        ask_to_delete(
            deletion,
            move |window, cx| {
                let Some(panel) = panel.upgrade() else {
                    return;
                };
                let files = panel.read(cx).files.clone();
                let operation = FileOperation::Delete(path.clone());
                files.update(cx, |files, cx| files.perform(operation, window, cx));
            },
            window,
            cx,
        );
    }
}

/// What the confirmation of a permanent delete says about one entry.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Deletion {
    path: SharedString,
    consequence: &'static str,
    /// Open documents under the entry whose unsaved edits go with it.
    unsaved: Vec<SharedString>,
    confirm: &'static str,
}

impl Deletion {
    fn new(absolute: &Path, directory: bool, unsaved: Vec<String>) -> Self {
        Self {
            path: absolute.display().to_string().into(),
            consequence: if directory {
                "The folder and all its contents will be permanently deleted. \
                 This cannot be undone. Nothing will be moved to Trash."
            } else {
                "This file will be permanently deleted. \
                 This cannot be undone. Nothing will be moved to Trash."
            },
            confirm: if unsaved.is_empty() {
                "Delete Permanently"
            } else {
                "Delete and Discard Unsaved Changes"
            },
            unsaved: unsaved.into_iter().map(SharedString::from).collect(),
        }
    }
}

/// Asks before a permanent delete. There is no Trash to recover from, so the question is a
/// destructive confirmation: only its red button runs `delete`, never Enter or Space on a
/// dialog that has just opened.
fn ask_to_delete(
    deletion: Deletion,
    delete: impl Fn(&mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let delete = delete.clone();
        let mut description = v_flex()
            .gap_2()
            .child(div().child(deletion.path.clone()))
            .child(deletion.consequence);
        if !deletion.unsaved.is_empty() {
            description = description.child(
                v_flex()
                    .text_color(cx.theme().danger)
                    .child("Unsaved editor changes will also be discarded:")
                    .children(deletion.unsaved.iter().cloned()),
            );
        }
        crate::ui::destructive::confirmation(
            alert
                .confirm()
                .title("Permanently delete this entry?")
                .description(description),
            deletion.confirm,
            move |window, cx| {
                delete(window, cx);
                true
            },
        )
    });
}

#[cfg(test)]
mod menu_tests {
    use super::{EntryAction, Line, MenuFacts, Subject, lines};
    use EntryAction::*;

    fn facts(subject: Subject) -> MenuFacts {
        MenuFacts {
            subject,
            changed: false,
            local: true,
            busy: false,
            can_paste: false,
        }
    }

    fn actions(facts: MenuFacts) -> Vec<Vec<EntryAction>> {
        lines(facts)
            .into_iter()
            .map(|group| group.into_iter().map(|line| line.action).collect())
            .collect()
    }

    fn line(facts: MenuFacts, action: EntryAction) -> Option<Line> {
        lines(facts)
            .into_iter()
            .flatten()
            .find(|l| l.action == action)
    }

    #[test]
    fn a_clean_folder_offers_no_open_or_changes() {
        assert_eq!(
            actions(facts(Subject::Folder)),
            [
                vec![FindInFolder, Reveal],
                vec![File, Folder, Copy],
                vec![Rename, Move],
                vec![CopyRelative, CopyAbsolute],
                vec![Delete],
            ]
        );
    }

    #[test]
    fn a_file_opens_and_shows_changes_only_when_changed() {
        let clean = facts(Subject::File);
        assert_eq!(actions(clean)[0], [Open, Reveal]);
        let changed = MenuFacts {
            changed: true,
            ..clean
        };
        assert_eq!(actions(changed)[0], [Open, Changes, Reveal]);
    }

    #[test]
    fn paste_appears_only_with_copied_files() {
        let folder = facts(Subject::Folder);
        assert_eq!(line(folder, Paste), None);
        let copied = MenuFacts {
            can_paste: true,
            ..folder
        };
        assert_eq!(actions(copied)[1], [File, Folder, Copy, Paste]);
        assert_eq!(
            line(copied, Paste),
            Some(Line {
                action: Paste,
                enabled: true
            })
        );
    }

    #[test]
    fn ssh_offers_transfer_in_both_directions() {
        let remote = MenuFacts {
            local: false,
            can_paste: true,
            ..facts(Subject::Folder)
        };
        assert!(line(remote, FindInFolder).is_some());
        assert_eq!(line(remote, Reveal), None);
        assert_eq!(line(remote, Paste).map(|l| l.enabled), Some(true));
        assert_eq!(actions(remote)[0], [FindInFolder, Download]);
    }

    #[test]
    fn a_running_operation_dims_changes_but_keeps_them() {
        let busy = MenuFacts {
            busy: true,
            can_paste: true,
            ..facts(Subject::File)
        };
        for action in [File, Folder, Paste, Rename, Move, Delete] {
            assert_eq!(
                line(busy, action).map(|l| l.enabled),
                Some(false),
                "{action:?}"
            );
        }
        for action in [Open, Reveal, Copy, CopyRelative, CopyAbsolute] {
            assert_eq!(
                line(busy, action).map(|l| l.enabled),
                Some(true),
                "{action:?}"
            );
        }
    }

    #[test]
    fn a_deleted_entry_offers_its_changes_and_paths_only() {
        let missing = MenuFacts {
            changed: true,
            can_paste: true,
            ..facts(Subject::Missing)
        };
        assert_eq!(
            actions(missing),
            [vec![Changes], vec![CopyRelative, CopyAbsolute]]
        );
    }

    #[test]
    fn an_unsupported_entry_offers_its_paths_only() {
        assert_eq!(
            actions(facts(Subject::Unsupported)),
            [vec![CopyRelative, CopyAbsolute]]
        );
    }

    #[test]
    fn empty_space_offers_root_actions_without_copy_rename_move_or_delete() {
        let root = facts(Subject::Root);
        assert_eq!(
            actions(root),
            [vec![Reveal], vec![File, Folder], vec![CopyAbsolute]]
        );
        for omitted in [
            Open,
            Changes,
            FindInFolder,
            Download,
            Copy,
            Paste,
            Rename,
            Move,
            CopyRelative,
            Delete,
        ] {
            assert_eq!(line(root, omitted), None, "{omitted:?}");
        }

        let with_paste = MenuFacts {
            can_paste: true,
            ..root
        };
        assert_eq!(
            actions(with_paste),
            [vec![Reveal], vec![File, Folder, Paste], vec![CopyAbsolute]]
        );

        let remote = MenuFacts {
            local: false,
            can_paste: true,
            ..root
        };
        assert_eq!(
            actions(remote),
            [vec![File, Folder, Paste], vec![CopyAbsolute]]
        );

        let busy = MenuFacts {
            busy: true,
            can_paste: true,
            ..root
        };
        for dimmed in [File, Folder, Paste] {
            assert_eq!(line(busy, dimmed).map(|l| l.enabled), Some(false));
        }
        for ready in [Reveal, CopyAbsolute] {
            assert_eq!(line(busy, ready).map(|l| l.enabled), Some(true));
        }
    }

    /// Separators go between groups, so an empty group would draw two in a row.
    #[test]
    fn no_combination_leaves_an_empty_group_and_delete_comes_last() {
        for subject in [
            Subject::Root,
            Subject::File,
            Subject::Folder,
            Subject::Unsupported,
            Subject::Missing,
        ] {
            for bits in 0..16u8 {
                let facts = MenuFacts {
                    subject,
                    changed: bits & 1 != 0,
                    local: bits & 2 != 0,
                    busy: bits & 4 != 0,
                    can_paste: bits & 8 != 0,
                };
                let groups = actions(facts);
                assert!(groups.iter().all(|g| !g.is_empty()), "{facts:?}");
                if let Some(ix) = groups.iter().position(|g| g.contains(&Delete)) {
                    assert_eq!(ix, groups.len() - 1, "{facts:?}");
                    assert_eq!(groups[ix], [Delete], "{facts:?}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Deletion, ask_to_delete};
    use crate::ui::destructive::testing::{is_open, press, settle, window};
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;
    use std::cell::Cell;
    use std::path::Path;
    use std::rc::Rc;

    #[test]
    fn the_confirmation_names_the_entry_what_is_lost_and_unsaved_documents() {
        let file = Deletion::new(Path::new("/repo/src/main.rs"), false, Vec::new());
        assert_eq!(file.path, "/repo/src/main.rs");
        assert!(
            file.consequence
                .starts_with("This file will be permanently deleted.")
        );
        assert!(file.consequence.contains("Nothing will be moved to Trash."));
        assert_eq!(file.confirm, "Delete Permanently");
        assert!(file.unsaved.is_empty());

        let folder = Deletion::new(
            Path::new("/repo/src"),
            true,
            vec!["src/main.rs".into(), "src/lib.rs".into()],
        );
        assert!(
            folder
                .consequence
                .starts_with("The folder and all its contents")
        );
        assert_eq!(folder.confirm, "Delete and Discard Unsaved Changes");
        assert_eq!(folder.unsaved, ["src/main.rs", "src/lib.rs"]);
    }

    #[gpui::test]
    fn neither_space_nor_enter_deletes_when_the_question_opens(cx: &mut TestAppContext) {
        let deleted = Rc::new(Cell::new(0));
        let count = deleted.clone();
        let cx = window(cx);
        cx.update(|window, cx| {
            ask_to_delete(
                Deletion::new(Path::new("/repo/build"), true, Vec::new()),
                move |_, _| count.set(count.get() + 1),
                window,
                cx,
            )
        });
        settle(cx);
        // The native alert this replaces opened with the keyboard focus on its delete button.
        press("space", cx);
        press("enter", cx);
        assert_eq!(deleted.get(), 0);
        assert!(is_open(cx), "the question stays until it is answered");

        cx.simulate_keystrokes("tab tab");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        press("space", cx);
        assert_eq!(deleted.get(), 1);
        assert!(!is_open(cx));
    }
}

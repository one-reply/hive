use super::*;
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
    /// One of several selected entries: actions apply to all of them.
    Selection,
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
    if facts.subject == Subject::Selection {
        return vec![
            vec![Line {
                action: EntryAction::Copy,
                enabled: true,
            }],
            vec![
                Line {
                    action: EntryAction::CopyRelative,
                    enabled: true,
                },
                Line {
                    action: EntryAction::CopyAbsolute,
                    enabled: true,
                },
            ],
            vec![Line {
                action: EntryAction::Delete,
                enabled: !facts.busy,
            }],
        ];
    }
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
    // A right click on one of several selected rows keeps them selected (`select_for_menu`).
    let selected = path
        .as_ref()
        .filter(|path| panel_state.selection.holds_many(path))
        .map(|_| selection::top_level_paths(panel_state.selection.paths()));
    let (subject, path) = match path {
        None => (Subject::Root, PathBuf::new()),
        Some(path) if selected.is_some() => (Subject::Selection, path),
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
            let (panel, path, selected) = (panel.clone(), path.clone(), selected.clone());
            let item = PopupMenuItem::new(action.label())
                .icon(action.icon())
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    panel.update(cx, |panel, cx| match &selected {
                        Some(paths) => panel.selection_action(action, paths.clone(), window, cx),
                        None => panel.entry_action(action, path.clone(), window, cx),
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
            EntryAction::Delete => self.confirm_delete(vec![path], window, cx),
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

    /// What the menu of several selected entries runs on all of them.
    fn selection_action(
        &mut self,
        action: EntryAction,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            EntryAction::Copy => self.copy_paths(paths, cx),
            EntryAction::Delete => self.confirm_delete(paths, window, cx),
            EntryAction::CopyRelative | EntryAction::CopyAbsolute => {
                let Some(root) = self.files.read(cx).target().map(|t| t.path.clone()) else {
                    return;
                };
                let text = paths
                    .iter()
                    .map(|path| match action {
                        EntryAction::CopyAbsolute => root.join(path).to_string_lossy().into_owned(),
                        _ => path.to_string_lossy().into_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            // `lines` offers a selection nothing else.
            _ => {}
        }
    }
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

    #[test]
    fn several_selected_entries_offer_only_what_applies_to_all_of_them() {
        let selection = facts(Subject::Selection);
        assert_eq!(
            actions(selection),
            [vec![Copy], vec![CopyRelative, CopyAbsolute], vec![Delete]]
        );
        let busy = MenuFacts {
            busy: true,
            ..selection
        };
        assert_eq!(line(busy, Delete).map(|l| l.enabled), Some(false));
        assert_eq!(line(busy, Copy).map(|l| l.enabled), Some(true));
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
            Subject::Selection,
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

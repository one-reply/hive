//! Selected paths are independent of the tree's single keyboard cursor.
use super::*;
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Copy)]
pub(super) enum Gesture {
    Replace,
    Toggle,
    Range,
    ExtendRange,
}

impl Gesture {
    pub(super) fn from_modifiers(shift: bool, command: bool) -> Self {
        match (shift, command) {
            (false, false) => Self::Replace,
            (false, true) => Self::Toggle,
            (true, false) => Self::Range,
            (true, true) => Self::ExtendRange,
        }
    }
}

#[derive(Default)]
pub(super) struct Selection {
    paths: BTreeSet<PathBuf>,
    /// One ordered snapshot shared by all selected drag sources, not copied per visible row.
    ordered: Arc<[PathBuf]>,
    anchor: Option<PathBuf>,
    cursor: Option<PathBuf>,
}

impl Selection {
    pub(super) fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }

    pub(super) fn count(&self) -> usize {
        self.paths.len()
    }

    /// Whether `path` is one of several selected entries, which a menu then acts on together.
    pub(super) fn holds_many(&self, path: &Path) -> bool {
        self.count() > 1 && self.contains(path)
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.ordered
    }

    pub(super) fn drag_paths(&self, path: &Path) -> Arc<[PathBuf]> {
        if self.contains(path) {
            self.ordered.clone()
        } else {
            Arc::from([path.to_path_buf()])
        }
    }

    fn click(&mut self, path: &Path, gesture: Gesture, visible: &[PathBuf]) {
        self.cursor = Some(path.to_path_buf());
        let Some(end) = visible.iter().position(|candidate| candidate == path) else {
            self.paths.clear();
            self.anchor = None;
            self.order(visible);
            return;
        };
        match gesture {
            Gesture::Replace => {
                self.paths = BTreeSet::from([path.to_path_buf()]);
                self.anchor = Some(path.to_path_buf());
            }
            Gesture::Toggle => {
                if !self.paths.remove(path) {
                    self.paths.insert(path.to_path_buf());
                }
                self.anchor = Some(path.to_path_buf());
            }
            Gesture::Range | Gesture::ExtendRange => {
                let start = self
                    .anchor
                    .as_ref()
                    .and_then(|anchor| visible.iter().position(|path| path == anchor))
                    .unwrap_or(end);
                if matches!(gesture, Gesture::Range) {
                    self.paths.clear();
                }
                self.paths
                    .extend(visible[start.min(end)..=start.max(end)].iter().cloned());
                self.anchor.get_or_insert_with(|| path.to_path_buf());
            }
        }
        self.order(visible);
        if matches!(gesture, Gesture::Toggle) && !self.contains(path) {
            self.cursor = self.ordered.last().cloned();
        }
    }

    fn sync(&mut self, visible: &[PathBuf], cursor: Option<PathBuf>) -> bool {
        let previous = self.ordered.clone();
        if self.cursor != cursor {
            if let Some(path) = &cursor {
                self.click(path, Gesture::Replace, visible);
            }
            self.cursor = cursor;
        }
        let available: BTreeSet<_> = visible.iter().collect();
        self.paths.retain(|path| available.contains(path));
        if self
            .anchor
            .as_ref()
            .is_some_and(|path| !available.contains(path))
        {
            self.anchor = None;
        }
        self.order(visible);
        self.ordered != previous
    }

    fn order(&mut self, visible: &[PathBuf]) {
        self.ordered = visible
            .iter()
            .filter(|path| self.paths.contains(*path))
            .cloned()
            .collect();
    }
}

/// Drops paths whose ancestor folder is also in `paths`, so copying an open folder and its
/// children copies the folder once.
pub(super) fn top_level_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|path| {
            !paths
                .iter()
                .any(|other| other != *path && path.starts_with(other))
        })
        .cloned()
        .collect()
}

impl FilesPanel {
    pub(super) fn selected_paths(&self, cx: &App) -> Vec<PathBuf> {
        if self.selection.count() > 0 {
            return top_level_paths(self.selection.paths());
        }
        self.selected(cx).into_iter().collect()
    }
    fn selectable_rows(&self, tree: &TreeState, cx: &App) -> Vec<(usize, PathBuf)> {
        let files = self.files.read(cx);
        let mut visible: Vec<_> = (0..)
            .map_while(|ix| tree.entry(ix))
            .enumerate()
            .filter(|(_, entry)| !entry.is_disabled())
            .map(|(ix, entry)| (ix, tree::path(entry.item().id.as_ref())))
            .collect();
        // Read each sibling list once, rather than scanning it for every visible row.
        let directories: BTreeSet<_> = visible
            .iter()
            .filter_map(|(_, path)| path.parent())
            .collect();
        let supported: BTreeSet<_> = directories
            .into_iter()
            .filter_map(|directory| files.listing(directory))
            .flatten()
            .filter(|entry| !entry.unsupported)
            .map(|entry| entry.path.as_path())
            .collect();
        visible.retain(|(_, path)| {
            !files.missing.contains(path) && supported.contains(path.as_path())
        });
        visible
    }

    pub(super) fn sync_selection(&mut self, tree: &TreeState, cx: &App) -> bool {
        #[cfg(test)]
        {
            self.row_scans += 1;
        }
        self.synced_cursor = tree.selected_item().map(|item| item.id.clone());
        if tree
            .selected_entry()
            .is_some_and(|entry| entry.is_disabled())
        {
            // A placeholder's key decodes to its parent, which is independently selectable.
            let changed = self.selection.count() > 0;
            self.selection = Selection::default();
            return changed;
        }
        let path = self
            .synced_cursor
            .as_ref()
            .map(|id| tree::path(id.as_ref()));
        let visible: Vec<_> = self
            .selectable_rows(tree, cx)
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        self.selection.sync(&visible, path)
    }

    pub(super) fn select_row(
        &mut self,
        path: &Path,
        gesture: Gesture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_rename = None;
        let visible: Vec<_> = self
            .selectable_rows(self.tree.read(cx), cx)
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        self.selection.click(path, gesture, &visible);
        let id = self.selection.cursor.as_deref().map(tree::key);
        let index = id.as_ref().and_then(|id| self.tree.read(cx).index_of(id));
        self.set_selection_cursor(index, window, cx);
    }

    /// A right click on `path`: it keeps a selection of several entries that includes
    /// `path`, so the menu acts on all of them, and otherwise selects `path` alone.
    pub(super) fn select_for_menu(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selection.holds_many(path) {
            self.select_row(path, Gesture::Replace, window, cx);
        }
    }

    pub(super) fn extend_selection(
        &mut self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tree = self.tree.read(cx);
        let cursor = tree.selected_index();
        let (indices, visible): (Vec<_>, Vec<_>) =
            self.selectable_rows(tree, cx).into_iter().unzip();
        let next = if down {
            indices
                .iter()
                .position(|&ix| cursor.is_none_or(|cursor| ix > cursor))
        } else {
            indices
                .iter()
                .rposition(|&ix| cursor.is_none_or(|cursor| ix < cursor))
        };
        let Some(next) = next else { return };
        self.selection
            .click(&visible[next], Gesture::Range, &visible);
        let index = indices[next];
        self.tree.update(cx, |tree, _| {
            tree.scroll_to_item(index, ScrollStrategy::Nearest)
        });
        self.set_selection_cursor(Some(index), window, cx);
    }

    pub(super) fn clear_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_rename = None;
        self.selection = Selection::default();
        self.set_selection_cursor(None, window, cx);
    }

    fn set_selection_cursor(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tree.update(cx, |tree, cx| {
            tree.set_selected_index(index, cx);
            tree.focus(window, cx);
        });
        self.synced_cursor = self
            .tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Gesture, Selection, top_level_paths};
    use std::path::{Path, PathBuf};

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn command_click_toggles_files_and_drag_keeps_tree_order() {
        let visible = paths(&["z.rs", "a.rs", "m.rs"]);
        let mut selection = Selection::default();
        selection.click(Path::new("m.rs"), Gesture::Replace, &visible);
        selection.click(Path::new("z.rs"), Gesture::Toggle, &visible);
        assert_eq!(
            selection.drag_paths(Path::new("m.rs")).as_ref(),
            paths(&["z.rs", "m.rs"])
        );
        assert_eq!(
            selection.drag_paths(Path::new("a.rs")).as_ref(),
            paths(&["a.rs"])
        );
        selection.click(Path::new("m.rs"), Gesture::Toggle, &visible);
        assert_eq!(selection.ordered.as_ref(), paths(&["z.rs"]));
        assert_eq!(selection.cursor.as_deref(), Some(Path::new("z.rs")));
        selection.click(Path::new("z.rs"), Gesture::Toggle, &visible);
        assert_eq!(selection.count(), 0);
        assert_eq!(selection.cursor, None);
    }

    #[test]
    fn shift_range_keeps_its_anchor_in_both_directions_and_can_be_extended() {
        let visible = paths(&["a", "b", "c", "d", "e"]);
        let mut selection = Selection::default();
        selection.click(Path::new("c"), Gesture::Replace, &visible);
        selection.click(Path::new("e"), Gesture::Range, &visible);
        assert_eq!(selection.ordered.as_ref(), paths(&["c", "d", "e"]));
        selection.click(Path::new("a"), Gesture::Range, &visible);
        assert_eq!(selection.ordered.as_ref(), paths(&["a", "b", "c"]));
        selection.click(Path::new("e"), Gesture::ExtendRange, &visible);
        assert_eq!(selection.ordered.as_ref(), visible);
        selection.click(Path::new("d"), Gesture::Replace, &visible);
        assert_eq!(selection.ordered.as_ref(), paths(&["d"]));
    }

    #[test]
    fn refresh_preserves_group_but_filtering_removes_stale_paths() {
        let visible = paths(&["a", "b", "c"]);
        let mut selection = Selection::default();
        selection.sync(&visible, None);
        selection.click(Path::new("a"), Gesture::Replace, &visible);
        selection.click(Path::new("c"), Gesture::Toggle, &visible);
        let snapshot = selection.drag_paths(Path::new("a"));
        assert!(!selection.sync(&visible, Some("c".into())));
        assert!(selection.sync(&paths(&["a", "b"]), None));
        assert_eq!(selection.ordered.as_ref(), paths(&["a"]));
        assert_eq!(snapshot.as_ref(), paths(&["a", "c"]));
    }

    #[test]
    fn keyboard_navigation_and_ineligible_rows_end_group_selection() {
        let visible = paths(&["a", "b", "c"]);
        let mut selection = Selection::default();
        selection.sync(&visible, None);
        selection.click(Path::new("a"), Gesture::Replace, &visible);
        selection.click(Path::new("c"), Gesture::Toggle, &visible);
        selection.sync(&visible, Some("b".into()));
        assert_eq!(selection.ordered.as_ref(), paths(&["b"]));
        selection.click(Path::new("folder"), Gesture::Replace, &visible);
        assert_eq!(selection.count(), 0);
        selection.click(Path::new("a"), Gesture::Range, &visible);
        assert_eq!(selection.ordered.as_ref(), paths(&["a"]));
    }

    #[test]
    fn modifier_combinations_map_to_the_expected_selection_gesture() {
        assert!(matches!(
            Gesture::from_modifiers(false, false),
            Gesture::Replace
        ));
        assert!(matches!(
            Gesture::from_modifiers(false, true),
            Gesture::Toggle
        ));
        assert!(matches!(
            Gesture::from_modifiers(true, false),
            Gesture::Range
        ));
        assert!(matches!(
            Gesture::from_modifiers(true, true),
            Gesture::ExtendRange
        ));
    }

    #[test]
    fn top_level_paths_drops_children_of_selected_folders_without_confusing_prefixes() {
        assert_eq!(
            top_level_paths(&paths(&[
                "src",
                "src/lib.rs",
                "src/ui/panel.rs",
                "src_extra/mod.rs",
                "Cargo.toml",
            ])),
            paths(&["src", "src_extra/mod.rs", "Cargo.toml"])
        );
    }
}

//! The Changes list from the keyboard: arrows move between files, Enter opens the diff,
//! Space stages or unstages, Escape clears the selection.
use super::*;
use crate::state::git_diff::catalog::GROUPS;
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};

actions!(source_control, [ToggleStaged]);

/// The key context of the focused Changes list.
pub(crate) const CONTEXT: &str = "GitChanges";

/// Keys that work only while the Changes list has the focus.
pub(crate) fn bindings() -> [KeyBinding; 5] {
    let list = Some(CONTEXT);
    [
        KeyBinding::new("up", SelectUp, list),
        KeyBinding::new("down", SelectDown, list),
        KeyBinding::new("enter", Confirm { secondary: false }, list),
        KeyBinding::new("space", ToggleStaged, list),
        KeyBinding::new("escape", Cancel, list),
    ]
}

/// A selected file row: its group in `GROUPS` and its path, which outlive the row's
/// position when the status refreshes.
pub(super) type Selection = (usize, String);

/// The row `selected` names among `rows` (group, path; `None` for a header). A file that
/// left its group, staged or unstaged, is found in the group it moved to.
pub(super) fn selected_row(
    rows: &[(usize, Option<&str>)],
    selected: Option<(usize, &str)>,
) -> Option<usize> {
    let (group, path) = selected?;
    rows.iter()
        .position(|row| *row == (group, Some(path)))
        .or_else(|| rows.iter().position(|(_, row)| *row == Some(path)))
}

/// The file row an arrow moves to from `current`, skipping group headers: the first or the
/// last file when nothing is selected, and the same row at either end.
pub(super) fn navigate(
    rows: &[(usize, Option<&str>)],
    current: Option<usize>,
    down: bool,
) -> Option<usize> {
    let files: Vec<usize> = (0..rows.len()).filter(|&ix| rows[ix].1.is_some()).collect();
    match (current, down) {
        (None, true) => files.first().copied(),
        (None, false) => files.last().copied(),
        (Some(ix), true) => files.iter().find(|&&file| file > ix).copied().or(Some(ix)),
        (Some(ix), false) => files
            .iter()
            .rev()
            .find(|&&file| file < ix)
            .copied()
            .or(Some(ix)),
    }
}

/// What staging toggles for `file` shown from `source`: Unstage in Staged, Stage in Changes
/// and Untracked, nothing for a conflict or a committed file.
pub(super) fn stage_toggle(file: &FileChange, source: &DiffSource) -> Option<Action> {
    let staged = *source == DiffSource::Staged;
    let change = match source {
        DiffSource::Staged => file.staged,
        DiffSource::WorkingTree | DiffSource::Untracked => file.unstaged,
        DiffSource::Compare(_) | DiffSource::Commit(_) => return None,
    };
    if change == Some(Change::Conflicted) || file.staged == Some(Change::Conflicted) {
        return None;
    }
    let mut paths = vec![file.path.clone()];
    if staged && let Some(old) = &file.old_path {
        paths.push(old.clone());
    }
    Some(if staged {
        Action::Unstage(paths)
    } else {
        Action::Stage(paths)
    })
}

impl GitPanel {
    /// Gives the keyboard to the Changes list, as clicking a row or Show Git does.
    pub(crate) fn focus_changes(&self, window: &mut Window, cx: &mut App) {
        if !self.changes_focus.contains_focused(window, cx) {
            self.changes_focus.focus(window, cx);
        }
    }

    pub(super) fn select_change(&mut self, selection: Selection, cx: &mut Context<Self>) {
        if self.selected_change.as_ref() != Some(&selection) {
            self.selected_change = Some(selection);
            cx.notify();
        }
    }

    /// The row the selection stands on now, with the file and the source it shows.
    fn selected_file(&self) -> Option<(usize, FileChange, DiffSource)> {
        let keys = files::row_keys(&self.change_rows, self.change_files());
        let selected = self.selected_change.as_ref();
        let ix = selected_row(&keys, selected.map(|(group, path)| (*group, path.as_str())))?;
        let (group, file) = self.change_rows[ix];
        let file = self.change_files().get(file?)?.clone();
        Some((ix, file, GROUPS[group].1.clone()))
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let current = self.selected_file().map(|(ix, ..)| ix);
        let keys = files::row_keys(&self.change_rows, self.change_files());
        let Some(ix) = navigate(&keys, current, down) else {
            return;
        };
        let Some((group, Some(path))) = keys.get(ix).copied() else {
            return;
        };
        self.changes_list.scroll_to_reveal_item(ix);
        self.select_change((group, path.to_owned()), cx);
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some((_, file, source)) = self.selected_file() {
            self.git
                .update(cx, |git, cx| git.open_diff(&file, source, cx));
        }
    }

    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        if self.git.read(cx).is_busy() {
            return;
        }
        let action = self
            .selected_file()
            .and_then(|(_, file, source)| stage_toggle(&file, &source));
        if let Some(action) = action {
            self.git.update(cx, |git, cx| git.perform(action, cx));
        }
    }

    /// `list` with the keys of [`bindings`], and the focus a click on a row gives it.
    pub(super) fn keyboard_list(&self, list: AnyElement, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("git-changes")
            .key_context(CONTEXT)
            .track_focus(&self.changes_focus)
            .size_full()
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_selection(false, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.move_selection(true, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.open_selected(cx)))
            .on_action(cx.listener(|this, _: &ToggleStaged, _, cx| this.toggle_selected(cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                if this.selected_change.take().is_some() {
                    cx.notify();
                }
            }))
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the `gpui_kit::*` glob brings in GPUI's own `test` macro.
    use super::{Action, Change, DiffSource, FileChange, navigate, selected_row, stage_toggle};

    const ROWS: [(usize, Option<&str>); 6] = [
        (1, None),
        (1, Some("a.rs")),
        (2, None),
        (2, Some("a.rs")),
        (2, Some("b.rs")),
        (3, None),
    ];

    #[test]
    fn arrows_skip_headers_and_stop_at_either_end() {
        assert_eq!(navigate(&ROWS, None, true), Some(1));
        assert_eq!(navigate(&ROWS, None, false), Some(4));
        assert_eq!(navigate(&ROWS, Some(1), true), Some(3));
        assert_eq!(navigate(&ROWS, Some(3), false), Some(1));
        assert_eq!(navigate(&ROWS, Some(4), true), Some(4));
        assert_eq!(navigate(&ROWS, Some(1), false), Some(1));
        assert_eq!(navigate(&[(0, None)], None, true), None);
        assert_eq!(navigate(&[], None, false), None);
    }

    #[test]
    fn a_selected_file_keeps_its_group_and_follows_the_path_when_it_moves() {
        assert_eq!(selected_row(&ROWS, Some((2, "a.rs"))), Some(3));
        assert_eq!(selected_row(&ROWS, Some((1, "a.rs"))), Some(1));
        // Staged from Untracked: the path is now only in another group.
        assert_eq!(selected_row(&ROWS, Some((3, "b.rs"))), Some(4));
        assert_eq!(selected_row(&ROWS, Some((2, "gone.rs"))), None);
        assert_eq!(selected_row(&ROWS, None), None);
    }

    fn file(staged: Option<Change>, unstaged: Option<Change>) -> FileChange {
        FileChange {
            path: "new.rs".into(),
            old_path: Some("old.rs".into()),
            staged,
            unstaged,
            submodule: false,
            conflict: None,
            staged_stats: None,
            unstaged_stats: None,
        }
    }

    #[test]
    fn space_stages_changes_unstages_staged_and_leaves_conflicts_alone() {
        let renamed = file(Some(Change::Renamed), Some(Change::Modified));
        assert!(matches!(
            stage_toggle(&renamed, &DiffSource::Staged),
            Some(Action::Unstage(paths)) if paths == ["new.rs", "old.rs"]
        ));
        assert!(matches!(
            stage_toggle(&renamed, &DiffSource::WorkingTree),
            Some(Action::Stage(paths)) if paths == ["new.rs"]
        ));
        let untracked = file(None, Some(Change::Untracked));
        assert!(matches!(
            stage_toggle(&untracked, &DiffSource::Untracked),
            Some(Action::Stage(paths)) if paths == ["new.rs"]
        ));
        let conflict = file(Some(Change::Conflicted), Some(Change::Conflicted));
        assert!(stage_toggle(&conflict, &DiffSource::WorkingTree).is_none());
        assert!(stage_toggle(&renamed, &DiffSource::Commit("abc".into())).is_none());
    }
}

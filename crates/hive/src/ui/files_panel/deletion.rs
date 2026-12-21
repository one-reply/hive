//! Permanent delete in Files, of one entry or of every selected one: the question and the
//! operation it starts.
use super::*;
use crate::state::files::FileOperation;
use std::sync::Arc;

/// How many entries the question names before it only counts the rest.
const LISTED: usize = 5;

impl FilesPanel {
    /// ⌘⌫ in the tree: every selected entry, or the one under the cursor.
    pub(super) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths(cx);
        self.confirm_delete(paths, window, cx);
    }

    /// Asks before deleting `paths`, none inside another. Refused while another operation
    /// runs, or when one of them is no longer a regular file or folder.
    pub(super) fn confirm_delete(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.files.read(cx);
        let Some(target) = state.target().cloned() else {
            return;
        };
        if state.busy || paths.is_empty() {
            return;
        }
        let mut entries = Vec::with_capacity(paths.len());
        for path in &paths {
            match state.entry(path) {
                Some(entry) if !entry.unsupported => {
                    entries.push((target.path.join(path), entry.directory));
                }
                _ => return,
            }
        }
        // As in `Files::perform`: without the document registry nothing is open.
        let dirty = cx
            .try_global::<AppState>()
            .map(|app| {
                let documents = app.documents.read(cx);
                paths
                    .iter()
                    .flat_map(|path| documents.resident_in_path(&target, path, cx))
                    .filter_map(|d| {
                        let d = d.read(cx);
                        d.dirty.then(|| d.path.display().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let deletion = Deletion::new(&entries, dirty);
        let paths: Arc<[PathBuf]> = paths.into();
        let panel = cx.weak_entity();
        ask_to_delete(
            deletion,
            move |window, cx| {
                let Some(panel) = panel.upgrade() else {
                    return;
                };
                let files = panel.read(cx).files.clone();
                let operation = FileOperation::Delete(paths.clone());
                files.update(cx, |files, cx| files.perform(operation, window, cx));
            },
            window,
            cx,
        );
    }
}

/// What the confirmation of a permanent delete says.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Deletion {
    title: SharedString,
    /// The first entries by absolute path; `more` counts those not listed.
    paths: Vec<SharedString>,
    more: usize,
    consequence: &'static str,
    /// Open documents under the entries whose unsaved edits go with them.
    unsaved: Vec<SharedString>,
    confirm: &'static str,
}

impl Deletion {
    /// `entries` are absolute paths, each with whether it is a folder.
    fn new(entries: &[(PathBuf, bool)], unsaved: Vec<String>) -> Self {
        let folders = entries.iter().any(|(_, directory)| *directory);
        let (title, consequence) = match (entries.len(), folders) {
            (1, false) => (
                "Permanently delete this entry?".into(),
                "This file will be permanently deleted. \
                 This cannot be undone. Nothing will be moved to Trash.",
            ),
            (1, true) => (
                "Permanently delete this entry?".into(),
                "The folder and all its contents will be permanently deleted. \
                 This cannot be undone. Nothing will be moved to Trash.",
            ),
            (count, false) => (
                format!("Permanently delete {count} entries?").into(),
                "These files will be permanently deleted. \
                 This cannot be undone. Nothing will be moved to Trash.",
            ),
            (count, true) => (
                format!("Permanently delete {count} entries?").into(),
                "These entries, folders with all their contents, will be permanently deleted. \
                 This cannot be undone. Nothing will be moved to Trash.",
            ),
        };
        Self {
            title,
            paths: entries
                .iter()
                .take(LISTED)
                .map(|(path, _)| path.display().to_string().into())
                .collect(),
            more: entries.len().saturating_sub(LISTED),
            consequence,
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
/// destructive confirmation: its red button or Enter runs `delete`, Space on a dialog that
/// has just opened does not.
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
            .child(
                v_flex()
                    .children(deletion.paths.iter().cloned())
                    .when(deletion.more > 0, |paths| {
                        paths.child(format!("and {} more", deletion.more))
                    }),
            )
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
                .title(deletion.title.clone())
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
mod tests {
    use super::{Deletion, ask_to_delete};
    use crate::ui::destructive::testing::{is_open, press, settle, window};
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn entries(paths: &[(&str, bool)]) -> Vec<(PathBuf, bool)> {
        paths
            .iter()
            .map(|(path, directory)| (PathBuf::from(path), *directory))
            .collect()
    }

    #[test]
    fn the_confirmation_names_the_entry_what_is_lost_and_unsaved_documents() {
        let file = Deletion::new(&entries(&[("/repo/src/main.rs", false)]), Vec::new());
        assert_eq!(file.title, "Permanently delete this entry?");
        assert_eq!(file.paths, ["/repo/src/main.rs"]);
        assert_eq!(file.more, 0);
        assert!(
            file.consequence
                .starts_with("This file will be permanently deleted.")
        );
        assert!(file.consequence.contains("Nothing will be moved to Trash."));
        assert_eq!(file.confirm, "Delete Permanently");
        assert!(file.unsaved.is_empty());

        let folder = Deletion::new(
            &entries(&[("/repo/src", true)]),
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

    #[test]
    fn a_selection_is_counted_and_listed_up_to_a_limit() {
        let files = Deletion::new(
            &entries(&[("/a.png", false), ("/b.png", false)]),
            Vec::new(),
        );
        assert_eq!(files.title, "Permanently delete 2 entries?");
        assert_eq!(files.paths, ["/a.png", "/b.png"]);
        assert!(files.consequence.starts_with("These files will be"));

        let many: Vec<_> = (0..7).map(|ix| (format!("/{ix}.png"), ix == 3)).collect();
        let many: Vec<_> = many
            .iter()
            .map(|(path, directory)| (path.as_str(), *directory))
            .collect();
        let mixed = Deletion::new(&entries(&many), Vec::new());
        assert_eq!(mixed.title, "Permanently delete 7 entries?");
        assert_eq!(mixed.paths.len(), 5);
        assert_eq!(mixed.more, 2);
        assert!(
            mixed
                .consequence
                .contains("folders with all their contents")
        );
    }

    #[gpui::test]
    fn enter_deletes_and_space_does_not_when_the_question_opens(cx: &mut TestAppContext) {
        let deleted = Rc::new(Cell::new(0));
        let count = deleted.clone();
        let cx = window(cx);
        cx.update(|window, cx| {
            ask_to_delete(
                Deletion::new(&entries(&[("/repo/build", true)]), Vec::new()),
                move |_, _| count.set(count.get() + 1),
                window,
                cx,
            )
        });
        settle(cx);
        // The native alert this replaces opened with the keyboard focus on its delete button.
        press("space", cx);
        assert_eq!(deleted.get(), 0);
        assert!(is_open(cx), "the question stays until it is answered");

        press("enter", cx);
        assert_eq!(deleted.get(), 1);
        assert!(!is_open(cx));
    }
}

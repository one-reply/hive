//! Paste in Files: ⌘C / Copy records selected entries on the clipboard, ⌘V / Paste copies
//! entries from Hive or Finder (⌘C), and files dragged in from Finder drop into the folder
//! under the pointer. All of them run `FileOperation::Paste`, which never overwrites anything.
use super::*;
use crate::state::files::FileOperation;
use hive_core::{host::Host, projects::Target};
use std::any::Any;

const BUSY: &str = "Another file operation is running. Paste again when it finishes.";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct CopiedFiles {
    host: Host,
    copied_files: Vec<PathBuf>,
}

/// The folder a pasted or new entry goes into for a row: the row itself when it is a folder,
/// otherwise the folder holding it.
pub(super) fn folder_for(path: &Path, is_folder: bool) -> PathBuf {
    if is_folder {
        path.to_owned()
    } else {
        path.parent().unwrap_or(Path::new("")).to_owned()
    }
}

/// The folder a clipboard paste lands in for `row_path`. Pasting onto a folder that is itself
/// being copied places the copy beside it rather than refusing to paste it inside itself.
pub(super) fn paste_folder_for(
    worktree: &Path,
    row_path: &Path,
    is_folder: bool,
    same_host: bool,
    sources: &[PathBuf],
) -> PathBuf {
    let folder = folder_for(row_path, is_folder);
    if is_folder
        && same_host
        && !folder.as_os_str().is_empty()
        && sources
            .iter()
            .any(|source| source == &worktree.join(&folder))
    {
        folder.parent().unwrap_or(Path::new("")).to_owned()
    } else {
        folder
    }
}

/// A single pasted entry that received a `" copy"` suffix so it would not overwrite an
/// existing sibling, ready for the user to type its new name.
pub(super) fn duplicate_to_rename(sources: &[PathBuf], created: &[PathBuf]) -> Option<PathBuf> {
    let ([source], [pasted]) = (sources, created) else {
        return None;
    };
    (pasted.file_name() != source.file_name()).then(|| pasted.clone())
}

/// Whether a folder row or the root header for `directory` accepts what is being dragged:
/// a move of one entry of this worktree, or files from Finder.
pub(super) fn accepts_drop(value: &dyn Any, target: Option<&Target>, directory: &Path) -> bool {
    if let Some(drag) = value.downcast_ref::<DraggedFiles>() {
        return drag.can_move_to(target, directory);
    }
    accepts_finder_drop(value, target)
}

/// Whether files dragged from Finder may drop here. File rows and the empty tree take only
/// these: an internal move still needs a folder row.
pub(super) fn accepts_finder_drop(value: &dyn Any, target: Option<&Target>) -> bool {
    value.is::<ExternalPaths>() && target.is_some()
}

pub(super) fn copy_item(host: Host, sources: Vec<PathBuf>) -> Option<ClipboardItem> {
    if sources.is_empty() {
        return None;
    }
    let text = sources
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let copied = CopiedFiles {
        host,
        copied_files: sources,
    };
    match serde_json::to_string(&copied) {
        Ok(json) => Some(ClipboardItem::new_string_with_metadata(text, json)),
        Err(error) => {
            tracing::warn!(%error, "could not encode copied files for clipboard");
            None
        }
    }
}

pub(super) fn copied_from_item(
    item: &ClipboardItem,
    destination: &Host,
) -> Option<(Host, Vec<PathBuf>)> {
    for entry in item.entries() {
        if let ClipboardEntry::ExternalPaths(paths) = entry
            && !paths.paths().is_empty()
        {
            return Some((Host::Local, paths.paths().to_vec()));
        }
    }
    for entry in item.entries() {
        if let ClipboardEntry::String(string) = entry
            && let Some(copied) = string.metadata_json::<CopiedFiles>()
            && !copied.copied_files.is_empty()
            && (copied.host.is_local() || &copied.host == destination)
        {
            return Some((copied.host, copied.copied_files));
        }
    }
    None
}

/// Files and folders copied in Finder or Hive that can be pasted onto `destination`.
pub(super) fn copied_for(destination: &Host, cx: &App) -> Option<(Host, Vec<PathBuf>)> {
    cx.read_from_clipboard()
        .and_then(|item| copied_from_item(&item, destination))
}

impl FilesPanel {
    pub(super) fn copy_selected(&self, cx: &mut Context<Self>) {
        self.copy_paths(self.selected_paths(cx), cx);
    }

    pub(super) fn copy_paths(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let state = self.files.read(cx);
        let Some(target) = state.target() else {
            return;
        };
        let sources: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| {
                !state.missing.contains(path)
                    && state.entry(path).is_some_and(|entry| !entry.unsupported)
            })
            .map(|path| target.path.join(path))
            .collect();
        if let Some(item) = copy_item(target.host.clone(), sources) {
            cx.write_to_clipboard(item);
        }
    }

    pub(super) fn download(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Download here".into()),
        });
        let files = self.files.clone();
        cx.spawn_in(window, async move |_this, cx| match prompt.await {
            Ok(Ok(Some(paths))) => {
                if let Some(directory) = paths.into_iter().next() {
                    let _ = cx.update(|window, cx| {
                        files.update(cx, |files, cx| {
                            files.perform(FileOperation::Download { path, directory }, window, cx)
                        })
                    });
                }
            }
            Ok(Err(error)) => {
                let _ = _this.update(cx, |this, cx| {
                    this.operation_error = Some(error.to_string());
                    cx.notify();
                });
            }
            _ => {}
        })
        .detach();
    }

    /// ⌘V in the tree: paste into the selected folder, beside the selected file (or copied
    /// folder), or into the root.
    pub(super) fn paste_into_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (row_path, is_folder) = self
            .tree
            .read(cx)
            .selected_entry()
            .filter(|entry| !entry.is_disabled())
            .map(|entry| (tree::path(entry.item().id.as_ref()), entry.is_folder()))
            .unwrap_or_else(|| (PathBuf::new(), true));
        self.paste_clipboard_at(&row_path, is_folder, window, cx);
    }

    /// Paste files copied in Hive or Finder. Plain text on the clipboard, such as a copied
    /// path, is not a file to paste, so it is left alone.
    pub(super) fn paste_clipboard_at(
        &mut self,
        row_path: &Path,
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.files.read(cx).target().cloned() else {
            return;
        };
        let Some((source_host, sources)) = copied_for(&target.host, cx) else {
            return;
        };
        let directory = paste_folder_for(
            &target.path,
            row_path,
            is_folder,
            source_host == target.host,
            &sources,
        );
        self.paste_from(directory, source_host, sources, true, window, cx);
    }

    pub(super) fn paste(
        &mut self,
        directory: PathBuf,
        sources: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paste_from(directory, Host::Local, sources, false, window, cx);
    }

    fn paste_from(
        &mut self,
        directory: PathBuf,
        source_host: Host,
        sources: Vec<PathBuf>,
        rename_duplicate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drag_hover = None;
        self._drag_expand = None;
        self.pending_rename = None;
        let files = self.files.read(cx);
        if files.busy {
            self.operation_error = Some(BUSY.to_owned());
            cx.notify();
            return;
        }
        self.rename_pasted_duplicate = rename_duplicate;
        let operation = FileOperation::Paste {
            directory,
            source_host,
            sources: sources.into(),
        };
        self.files
            .update(cx, |files, cx| files.perform(operation, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DraggedFiles, accepts_drop, accepts_finder_drop, copied_from_item, copy_item,
        duplicate_to_rename, folder_for, paste_folder_for,
    };
    use gpui_kit::{ClipboardEntry, ClipboardItem, ExternalPaths};
    use hive_core::{
        agent::reference::{CodeReference, Version},
        host::Host,
        projects::Target,
    };
    use std::path::{Path, PathBuf};

    fn target(host: Host) -> Target {
        Target {
            project: "/repo".into(),
            path: "/repo".into(),
            host,
        }
    }

    #[test]
    fn folder_for_keeps_a_folder_and_lifts_a_file_to_its_folder() {
        assert_eq!(folder_for(Path::new("src/ui"), true), Path::new("src/ui"));
        assert_eq!(
            folder_for(Path::new("src/main.rs"), false),
            Path::new("src")
        );
        assert_eq!(folder_for(Path::new("README.md"), false), Path::new(""));
    }

    #[test]
    fn finder_drops_need_a_worktree_and_internal_moves_keep_their_rules() {
        let local = target(Host::Local);
        let remote = target(Host::Ssh {
            target: "home".into(),
        });
        let finder = ExternalPaths::default();
        assert!(accepts_drop(&finder, Some(&local), Path::new("src")));
        assert!(accepts_drop(&finder, Some(&remote), Path::new("")));
        assert!(!accepts_drop(&finder, None, Path::new("src")));

        let moved = DraggedFiles {
            target: local.clone(),
            paths: std::sync::Arc::from([PathBuf::from("src")]),
        };
        assert!(accepts_drop(&moved, Some(&local), Path::new("docs")));
        assert!(!accepts_drop(&moved, Some(&local), Path::new("src/inner")));
        assert!(!accepts_drop(&"text", Some(&local), Path::new("src")));
        assert!(accepts_finder_drop(&finder, Some(&local)));
        assert!(!accepts_finder_drop(&finder, None));
        assert!(
            !accepts_finder_drop(&moved, Some(&local)),
            "a move never lands beside a file row"
        );
    }

    #[test]
    fn paste_folder_for_places_a_copied_folder_beside_itself_and_other_entries_inside_it() {
        let worktree = Path::new("/repo");
        assert_eq!(
            paste_folder_for(
                worktree,
                Path::new("Cargo.toml"),
                false,
                true,
                &[PathBuf::from("/repo/Cargo.toml")],
            ),
            Path::new("")
        );
        assert_eq!(
            paste_folder_for(
                worktree,
                Path::new(".claude"),
                true,
                true,
                &[PathBuf::from("/repo/.claude")],
            ),
            Path::new("")
        );
        assert_eq!(
            paste_folder_for(
                worktree,
                Path::new("src/ui"),
                true,
                true,
                &[PathBuf::from("/repo/src/ui")],
            ),
            Path::new("src")
        );
        assert_eq!(
            paste_folder_for(
                worktree,
                Path::new("docs"),
                true,
                true,
                &[PathBuf::from("/repo/.claude")],
            ),
            Path::new("docs")
        );
        assert_eq!(
            paste_folder_for(
                worktree,
                Path::new("src/ui/icons"),
                true,
                true,
                &[PathBuf::from("/repo/src/ui")],
            ),
            Path::new("src/ui/icons")
        );
        assert_eq!(
            paste_folder_for(
                worktree,
                Path::new(".claude"),
                true,
                false,
                &[PathBuf::from("/repo/.claude")],
            ),
            Path::new(".claude")
        );
    }

    #[test]
    fn duplicate_to_rename_picks_only_a_single_pasted_entry_that_received_a_copy_suffix() {
        assert_eq!(
            duplicate_to_rename(
                &[PathBuf::from("/repo/Cargo.toml")],
                &[PathBuf::from("Cargo copy.toml")],
            ),
            Some(PathBuf::from("Cargo copy.toml"))
        );
        assert_eq!(
            duplicate_to_rename(
                &[PathBuf::from("/repo/.claude")],
                &[PathBuf::from(".claude copy")],
            ),
            Some(PathBuf::from(".claude copy"))
        );
        assert_eq!(
            duplicate_to_rename(
                &[PathBuf::from("/repo/Cargo.toml")],
                &[PathBuf::from("crates/Cargo.toml")],
            ),
            None
        );
        assert_eq!(
            duplicate_to_rename(
                &[PathBuf::from("/repo/a.rs"), PathBuf::from("/repo/b.rs")],
                &[PathBuf::from("a copy.rs"), PathBuf::from("b copy.rs")],
            ),
            None
        );
    }

    #[test]
    fn copied_files_roundtrip_on_clipboard_and_respect_host_boundaries() {
        let ssh_a = Host::Ssh {
            target: "box-a".into(),
        };
        let ssh_b = Host::Ssh {
            target: "box-b".into(),
        };
        let local_item = copy_item(Host::Local, vec!["/repo/Cargo.toml".into()]).unwrap();
        assert_eq!(local_item.text().as_deref(), Some("/repo/Cargo.toml"));
        assert_eq!(
            copied_from_item(&local_item, &Host::Local),
            Some((Host::Local, vec!["/repo/Cargo.toml".into()]))
        );
        assert_eq!(
            copied_from_item(&local_item, &ssh_a),
            Some((Host::Local, vec!["/repo/Cargo.toml".into()]))
        );

        let ssh_item = copy_item(ssh_a.clone(), vec!["/srv/app/Cargo.toml".into()]).unwrap();
        assert_eq!(
            copied_from_item(&ssh_item, &ssh_a),
            Some((ssh_a.clone(), vec!["/srv/app/Cargo.toml".into()]))
        );
        assert_eq!(copied_from_item(&ssh_item, &Host::Local), None);
        assert_eq!(copied_from_item(&ssh_item, &ssh_b), None);

        assert_eq!(
            copied_from_item(
                &ClipboardItem::new_string("Cargo.toml".into()),
                &Host::Local
            ),
            None
        );
        let reference = CodeReference::new(
            Host::Local,
            Path::new("/repo"),
            Path::new("Cargo.toml"),
            1..=2,
            Version::Worktree,
        )
        .unwrap();
        let ref_item = ClipboardItem::new_string_with_metadata(
            reference.to_text(),
            serde_json::to_string(&reference).unwrap(),
        );
        assert_eq!(copied_from_item(&ref_item, &Host::Local), None);

        let finder: ClipboardItem = ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![PathBuf::from("/tmp/from-finder.txt")].into(),
        ))
        .into();
        assert_eq!(
            copied_from_item(&finder, &Host::Local),
            Some((Host::Local, vec!["/tmp/from-finder.txt".into()]))
        );
    }
}

//! Edits to several files the user reviewed in a dialog (a rename, a replace in files) reach
//! the buffers together or not at all: every file must still be what the preview was built
//! from. Normal save and recovery own every later disk write.
use super::*;
use crate::state::file_io;
use hive_core::files::{self, Snapshot as Disk};
use std::{ops::Range, path::Path};

/// Files one preview may change.
pub(crate) const FILE_LIMIT: usize = 128;
/// Text one preview may hold, before and after together.
pub(crate) const PREVIEW_BYTES: usize = 16 * 1024 * 1024;
/// Edited ranges one preview may list.
pub(crate) const EDIT_LIMIT: usize = 10_000;

/// One file of a reviewed preview.
#[derive(Debug)]
pub(crate) struct ReviewedFile {
    pub path: PathBuf,
    /// The file on disk when the preview was built.
    pub disk: Disk,
    /// The text the edits apply to: the open buffer, else the file on disk.
    pub before: String,
    pub after: String,
    /// Byte ranges of `before` and their new text, sorted.
    pub edits: Vec<(Range<usize>, String)>,
}

/// Dialog rows: each file, then each edit as `line:column   old → new`.
pub(crate) fn rows(files: &[ReviewedFile]) -> Vec<String> {
    let mut rows = Vec::new();
    for file in files {
        rows.push(file.path.display().to_string());
        let (mut offset, mut line, mut column) = (0, 1usize, 1usize);
        for (range, new) in &file.edits {
            let Some(skipped) = file.before.get(offset..range.start) else {
                continue;
            };
            for ch in skipped.chars() {
                if ch == '\n' {
                    line += 1;
                    column = 1;
                } else {
                    column += 1;
                }
            }
            offset = range.start;
            let old = file.before.get(range.clone()).unwrap_or_default();
            rows.push(format!(
                "  {line}:{column}   {} → {}",
                display_edit(old),
                display_edit(new)
            ));
        }
    }
    rows
}

fn display_edit(text: &str) -> String {
    if text.is_empty() {
        return "∅".into();
    }
    text.replace('\n', "↵")
}

/// Blocking: every file is still on disk as the preview read it.
pub(crate) fn verify_disks(
    target: &Target,
    files: &[ReviewedFile],
    stale: &str,
    cancel: &hive_core::command::Cancellation,
) -> Result<(), String> {
    let access = files::Access::new(&target.host, cancel);
    for file in files {
        let disk = access
            .read(&target.path, &file.path)
            .map_err(|e| e.to_string())?;
        if disk != file.disk {
            return Err(stale.into());
        }
    }
    Ok(())
}

/// Checks the disks off the main thread, then `current` (what else the preview depends on),
/// then replaces every buffer's text.
pub(crate) fn apply(
    target: Target,
    files: Arc<Vec<ReviewedFile>>,
    stale: &'static str,
    focus: Option<PathBuf>,
    current: impl FnOnce(&App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Task<Result<(), String>> {
    let reader = files.clone();
    let checked = target.clone();
    let work = file_io::run(cx.background_executor().clone(), move |cancel| {
        verify_disks(&checked, &reader, stale, cancel)
    });
    window.spawn(cx, async move |cx| {
        work.await?;
        cx.update(|window, cx| {
            if !current(cx) {
                return Err(stale.to_owned());
            }
            let registry = crate::app::AppState::get(cx).documents.clone();
            apply_reviewed(
                &target,
                focus.as_deref(),
                &registry,
                &files,
                stale,
                window,
                cx,
            )
        })
        .map_err(|e| e.to_string())?
    })
}

/// Replaces the text of every file's buffer, opening closed files, or changes nothing when
/// any buffer, recovered draft or disk differs from the preview. The `focus` file's tab is
/// opened last, so it ends up in front.
pub(crate) fn apply_reviewed(
    target: &Target,
    focus: Option<&Path>,
    registry: &Entity<Documents>,
    files: &[ReviewedFile],
    stale: &str,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    let mut documents = Vec::new();
    for file in files {
        let reg = registry.read(cx);
        if reg.mutating_paths.iter().any(|(t, p)| {
            t.host == target.host && t.path == target.path && file.path.starts_with(p)
        }) {
            return Err(stale.into());
        }
        let open = reg
            .resident_in_path(target, &file.path, cx)
            .into_iter()
            .find(|d| d.read(cx).path == file.path);
        if let Some(doc) = &open {
            let d = doc.read(cx);
            let changed = if d.is_open() {
                d.base.as_ref() != Some(&file.disk) || d.text(cx) != file.before
            } else {
                d.dirty
            };
            if d.path_busy || d.saving || d.save_blocker().is_some() || changed {
                return Err(stale.into());
            }
        }
        let open = open.filter(|doc| doc.read(cx).is_open());
        if open.is_none()
            && (file.disk.text() != file.before
                || reg.recovered.iter().any(|r| {
                    r.draft.host == target.host
                        && r.draft.root == target.path
                        && r.draft.path == file.path
                }))
        {
            return Err(stale.into());
        }
        documents.push(open);
    }
    let mut tabs = Vec::new();
    for (file, open) in files.iter().zip(documents) {
        let request = OpenFile {
            target: target.clone(),
            path: file.path.clone(),
            position: None,
            preview: false,
            placement: Default::default(),
        };
        let doc = open.unwrap_or_else(|| {
            let doc = registry.update(cx, |reg, cx| reg.get(&request, window, cx));
            doc.update(cx, |d, cx| {
                d.install_reviewed(file.disk.clone(), window, cx)
            });
            doc
        });
        doc.update(cx, |d, cx| {
            d.pin(cx);
            d.replace_preserving_view(file.after.clone(), window, cx);
        });
        tabs.push((request, doc));
    }
    tabs.sort_by_key(|(tab, _)| Some(tab.path.as_path()) == focus);
    registry.update(cx, |_, cx| cx.emit(DocumentEvent::OpenReviewed(tabs)));
    Ok(())
}

#[cfg(test)]
mod tests;

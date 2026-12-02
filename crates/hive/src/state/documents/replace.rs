//! Replace in files: every match of a finished content search, replaced in the open buffer
//! or the file's text after the user reviews each edit. Applying goes through
//! `reviewed_edit`, so closed files open as unsaved buffers and Save writes them.
use super::*;
use crate::state::documents::reviewed_edit::{
    self, EDIT_LIMIT, FILE_LIMIT, PREVIEW_BYTES, ReviewedFile,
};
use crate::state::file_io;
use hive_core::files::{
    self, Snapshot as Disk,
    content_search::{Matcher, Query, apply_replacements},
};
use std::{collections::BTreeMap, path::Path};

const STALE: &str = "A file changed since the preview. Search again to review the new matches.";

pub(crate) struct ReplacePreview {
    target: Target,
    files: Arc<Vec<ReviewedFile>>,
}

impl ReplacePreview {
    pub(crate) fn rows(&self) -> Vec<String> {
        reviewed_edit::rows(&self.files)
    }

    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn edit_count(&self) -> usize {
        self.files.iter().map(|file| file.edits.len()).sum()
    }

    pub(crate) fn apply(&self, window: &mut Window, cx: &mut App) -> Task<Result<(), String>> {
        let (target, files) = (self.target.clone(), self.files.clone());
        reviewed_edit::apply(target, files, STALE, None, |_| true, window, cx)
    }
}

/// An open buffer's text and the disk version it was loaded from.
struct OpenText {
    text: String,
    disk: Disk,
}

impl Documents {
    /// Reads `paths` of `target` off the main thread and replaces every match of `query`.
    pub(crate) fn preview_replace(
        &self,
        target: Target,
        paths: Vec<PathBuf>,
        query: Query,
        replacement: String,
        cx: &App,
    ) -> Task<Result<Arc<ReplacePreview>, String>> {
        let open: BTreeMap<_, _> = self
            .in_path(&target, Path::new(""), cx)
            .into_iter()
            .filter_map(|doc| {
                let d = doc.read(cx);
                let disk = d.base.clone()?;
                let text = d.editor.read(cx).text().to_string();
                Some((d.path.clone(), OpenText { text, disk }))
            })
            .collect();
        let executor = cx.background_executor().clone();
        cx.background_executor()
            .spawn(file_io::run(executor, move |cancel| {
                let matcher = Matcher::new(&query).map_err(|e| e.to_string())?;
                let access = files::Access::new(&target.host, cancel);
                let read = |path: &Path| access.read(&target.path, path).map_err(|e| e.to_string());
                let files = preview_files(&paths, &open, read, &matcher, &replacement)?;
                Ok(Arc::new(ReplacePreview {
                    target,
                    files: Arc::new(files),
                }))
            }))
    }
}

/// The files of `paths` that change, each from its open buffer when there is one.
fn preview_files(
    paths: &[PathBuf],
    open: &BTreeMap<PathBuf, OpenText>,
    read: impl Fn(&Path) -> Result<Disk, String>,
    matcher: &Matcher,
    replacement: &str,
) -> Result<Vec<ReviewedFile>, String> {
    let mut files = Vec::new();
    let (mut size, mut count) = (0, 0);
    for path in paths {
        let disk = read(path)?;
        let before = match open.get(path) {
            // Saving that buffer would overwrite whatever changed the file underneath it.
            Some(buffer) if buffer.disk != disk => {
                return Err(format!(
                    "{} changed on disk while it is open. Reload or save it, then search again.",
                    path.display()
                ));
            }
            Some(buffer) => buffer.text.clone(),
            None => disk.text(),
        };
        let edits = matcher.replacements(&before, replacement);
        let after = apply_replacements(&before, &edits);
        if after == before {
            continue;
        }
        count += edits.len();
        size += before.len() + after.len();
        if files.len() == FILE_LIMIT || count > EDIT_LIMIT || size > PREVIEW_BYTES {
            return Err("Too many matches to review at once. Narrow the search.".into());
        }
        files.push(ReviewedFile {
            path: path.clone(),
            disk,
            before,
            after,
            edits,
        });
    }
    if files.is_empty() {
        return Err("Nothing to replace: the files no longer match.".into());
    }
    Ok(files)
}

#[cfg(test)]
mod tests;

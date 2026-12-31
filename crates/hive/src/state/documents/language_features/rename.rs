//! A user-requested LSP rename is reviewed against exact buffer and disk snapshots, then
//! applied through `reviewed_edit`.
use super::*;
use crate::state::documents::reviewed_edit::{
    self, EDIT_LIMIT, FILE_LIMIT, PREVIEW_BYTES, ReviewedFile,
};
use crate::state::file_io;
use hive_core::{
    files::{self, Snapshot as Disk},
    language_service::{edits, workspace_edits},
};
use std::{collections::BTreeMap, sync::Arc};

const STALE: &str = "A source file changed. Recalculate the rename to review the new edits.";

pub(crate) struct RenamePreview {
    origin: Snapshot,
    files: Arc<Vec<ReviewedFile>>,
}

impl RenamePreview {
    pub(crate) fn rows(&self) -> Vec<String> {
        reviewed_edit::rows(&self.files)
    }

    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn apply(
        self: &Arc<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        let target = self.origin.source.target.clone();
        let focus = self.origin.source.path.clone();
        let preview = self.clone();
        reviewed_edit::apply(
            target,
            self.files.clone(),
            STALE,
            Some(focus),
            move |cx| preview.origin.current(cx),
            window,
            cx,
        )
    }
}

/// The edits as byte ranges of `before`; `None` when one does not address it.
fn byte_edits(before: &str, edits: &[TextEdit]) -> Option<Vec<(std::ops::Range<usize>, String)>> {
    let lines = position::Lines::new(before);
    let mut ranges = edits
        .iter()
        .map(|edit| {
            let range = lines.offset(edit.range.start)?..lines.offset(edit.range.end)?;
            Some((range, edit.new_text.clone()))
        })
        .collect::<Option<Vec<_>>>()?;
    ranges.sort_by_key(|(range, _)| range.start);
    Some(ranges)
}

fn relative_uri(root: &Path, uri: &Uri) -> Option<PathBuf> {
    let path = position::path(uri)?;
    files::location::relative(root, &path).map(Path::to_owned)
}

struct OpenVersion {
    text: Rope,
    disk: Disk,
    version: Option<i32>,
}

/// A server can only address the unsaved text of buffers synchronized with that server.
fn rename_source(
    disk: &Disk,
    open: Option<&OpenVersion>,
    expected: Option<i32>,
) -> Result<String, String> {
    if expected.is_some() && expected != open.and_then(|source| source.version) {
        return Err(STALE.into());
    }
    let Some(source) = open else {
        return Ok(disk.text());
    };
    if source.disk != *disk {
        return Err(STALE.into());
    }
    let text = source.text.to_string();
    if source.version.is_none() && !disk.matches(&text) {
        return Err("Rename includes unsaved changes unknown to this language server. Save the file and recalculate.".into());
    }
    Ok(text)
}

impl Document {
    pub(crate) fn rename(
        document: &Entity<Self>,
        name: String,
        cx: &mut App,
    ) -> Task<Result<Arc<RenamePreview>, String>> {
        let d = document.read(cx);
        let editor = d.editor.read(cx);
        let (text, offset) = (editor.text().clone(), editor.cursor());
        let Some((origin, client, source)) = Snapshot::capture(
            &document.downgrade(),
            &text,
            offset,
            |c| {
                c.rename_provider
                    .as_ref()
                    .is_some_and(|p| !matches!(p, OneOf::Left(false)))
            },
            cx,
        ) else {
            return Task::ready(Err(
                "Rename is unavailable for this document. Check the language tools.".into(),
            ));
        };
        let target = origin.source.target.clone();
        let mut open = BTreeMap::new();
        let registry = crate::app::AppState::get(cx).documents.clone();
        for doc in registry.read(cx).in_path(&target, Path::new(""), cx) {
            let d = doc.read(cx);
            if let Some(disk) = d.base.clone() {
                let text = d.editor.read(cx).text().clone();
                let session = d
                    .language
                    .clone()
                    .filter(|s| s.entity_id() == origin.source.session);
                let path = d.path.clone();
                if session.is_some()
                    && doc
                        .update(cx, |d, cx| d.language_client(&text, cx))
                        .is_none()
                {
                    return Task::ready(Err(
                        "Language tools are synchronizing. Try Rename again.".into()
                    ));
                }
                let version = position::uri(&target.path.join(&path))
                    .and_then(|u| session.and_then(|s| s.read(cx).document_version(&u)));
                open.insert(
                    path,
                    OpenVersion {
                        text,
                        disk,
                        version,
                    },
                );
            }
        }
        let request = client.request::<request::Rename>(RenameParams {
            text_document_position: source,
            new_name: name,
            work_done_progress_params: Default::default(),
        });
        cx.spawn(async move |cx| {
            let edit = request
                .map_err(|e| e.to_string())?
                .receive()
                .await
                .map_err(|e| e.to_string())?
                .ok_or("The language server returned no rename edits.")?;
            let docs = workspace_edits::documents(edit)?;
            let work = file_io::run(cx.background_executor().clone(), move |cancel| {
                if docs.len() > FILE_LIMIT {
                    return Err("Rename exceeds the file preview limit.".into());
                }
                let mut paths = BTreeMap::new();
                let mut size = 0;
                let mut count = 0;
                let access = files::Access::new(&target.host, cancel);
                for doc in docs {
                    let path = relative_uri(&target.path, &doc.uri)
                        .ok_or("The rename includes a path outside this worktree.")?;
                    let disk = access
                        .read(&target.path, &path)
                        .map_err(|e| e.to_string())?;
                    count += doc.edits.len();
                    if count > EDIT_LIMIT {
                        return Err("Rename exceeds the preview limit.".into());
                    }
                    let before = rename_source(&disk, open.get(&path), doc.version)?;
                    let invalid = "The server returned invalid or overlapping edits.";
                    let after = edits::apply(&before, &doc.edits).ok_or(invalid)?;
                    disk.encode_for_save(&path, &after)
                        .map_err(|e| e.to_string())?;
                    let byte_edits = byte_edits(&before, &doc.edits).ok_or(invalid)?;
                    size += before.len() + after.len();
                    if size > PREVIEW_BYTES {
                        return Err("Rename exceeds the preview limit.".into());
                    }
                    if before != after
                        && paths
                            .insert(
                                path.clone(),
                                ReviewedFile {
                                    path,
                                    disk,
                                    before,
                                    after,
                                    edits: byte_edits,
                                },
                            )
                            .is_some()
                    {
                        return Err("The server repeated a document in this rename.".into());
                    }
                }
                if paths.is_empty() {
                    return Err("No occurrences to rename.".into());
                }
                Ok::<_, String>(paths.into_values().collect::<Vec<_>>())
            });
            let files = work.await?;
            if !cx.update(|cx| origin.current(cx)) {
                return Err(STALE.into());
            }
            Ok(Arc::new(RenamePreview {
                origin,
                files: Arc::new(files),
            }))
        })
    }
}

#[cfg(test)]
mod tests;

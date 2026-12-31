use super::*;
use crate::state::git::{ConflictRequest, DiffRequest};
use hive_core::git::{
    diff::DiffSource,
    status::{self, Change, FileChange},
};
use hive_core::projects::Target;

/// What "Show changes" opens for a document.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Changes {
    /// One diff per side of the index that differs; empty when the file is unchanged.
    Diffs(Vec<DiffRequest>),
    /// The file is unmerged, which has no two-sided diff.
    Conflict(ConflictRequest),
}

impl Changes {
    fn of(target: &Target, file: Option<FileChange>) -> Self {
        let Some(file) = file else {
            return Self::Diffs(Vec::new());
        };
        if file.conflict.is_some() {
            return Self::Conflict(ConflictRequest {
                target: target.clone(),
                path: file.path,
            });
        }
        let mut sources = Vec::new();
        if let Some(change) = file.unstaged {
            sources.push(if change == Change::Untracked {
                DiffSource::Untracked
            } else {
                DiffSource::WorkingTree
            });
        }
        if file.staged.is_some() {
            sources.push(DiffSource::Staged);
        }
        Self::Diffs(
            sources
                .into_iter()
                .map(|source| DiffRequest::for_file(target, &file, source))
                .collect(),
        )
    }
}

/// Why writing this document as it stands cannot succeed. Whoever must not lose the buffer,
/// such as a close guard, says so instead of trying a save that is bound to fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SaveBlocker {
    /// The file changed on disk under unsaved edits; only an explicit overwrite replaces it.
    Conflict,
    /// The last write, or the read that checks the disk, failed with this message.
    Failed(String),
}

fn save_blocker(conflict: bool, error: Option<&DocumentError>) -> Option<SaveBlocker> {
    if conflict {
        return Some(SaveBlocker::Conflict);
    }
    error.map(|error| SaveBlocker::Failed(error.message().to_owned()))
}

impl Document {
    /// What stands in the way of a plain save right now, if anything is known to.
    pub(crate) fn save_blocker(&self) -> Option<SaveBlocker> {
        save_blocker(self.conflict.is_some(), self.error.as_ref())
    }

    pub fn changes(&self, cx: &App) -> Task<Result<Changes, String>> {
        let (target, path) = (
            self.target.clone(),
            self.path.to_string_lossy().into_owned(),
        );
        cx.background_executor().spawn(async move {
            let status = status::read(&target.host, &target.path).map_err(|e| e.to_string())?;
            let file = status.files.into_iter().find(|file| file.path == path);
            Ok(Changes::of(&target, file))
        })
    }

    /// Keep a host notification that arrived during a read, save, or rename until I/O is idle.
    pub(crate) fn external_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_external_refresh = true;
        self.refresh(window, cx);
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.saving || self.path_busy {
            return;
        }
        self.pending_external_refresh = false;
        if self.content.preview().is_some() {
            self.refresh_image(window, cx);
            return;
        }
        self.loading = true;
        let (target, path) = (self.target.clone(), self.path.clone());
        let previous = self.conflict.as_ref().or(self.base.as_ref()).cloned();
        self._read = Some(cx.spawn_in(window, async move |this, cx| {
            let result =
                crate::state::file_io::run(cx.background_executor().clone(), move |cancellation| {
                    files::Access::new(&target.host, cancellation).read_snapshot(
                        &target.path,
                        &path,
                        previous.as_ref(),
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(snapshot) => this.accept_snapshot(snapshot, window, cx),
                    Err(error) => this.read_failed(error, cx),
                }
            });
        }));
    }

    pub(super) fn accept_snapshot(
        &mut self,
        snapshot: Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.missing = false;
        match disk_update(self.base.as_ref(), &snapshot, || {
            self.dirty.then(|| self.text(cx))
        }) {
            DiskUpdate::Reload => self.install(snapshot, window, cx),
            DiskUpdate::MatchesBuffer => {
                self.error = None;
                self.base = Some(snapshot);
                self.dirty = false;
                self.conflict = None;
                self.flush_recovery(cx);
                self.emit(DocumentEvent::Changed(self.target.clone()), cx);
                cx.notify();
            }
            DiskUpdate::Conflict => {
                self.error = None;
                if self.conflict.as_ref() != Some(&snapshot) {
                    self.conflict = Some(snapshot);
                    cx.notify();
                }
            }
            DiskUpdate::Unchanged => {
                let changed = self.conflict.take().is_some();
                // The disk reads again; a failed write keeps its reason until the next save.
                let read_error = matches!(self.error, Some(DocumentError::Read(_)));
                if read_error {
                    self.error = None;
                }
                if changed || read_error {
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn read_failed(&mut self, error: files::FileError, cx: &mut Context<Self>) {
        self.missing = matches!(&error, files::FileError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound);
        let error = DocumentError::Read(error.to_string());
        if self.error.as_ref() != Some(&error) {
            tracing::warn!(error = error.message(), "file refresh failed");
            self.error = Some(error);
            cx.notify();
        }
    }

    pub(super) fn save_on_focus_loss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.saves_on_focus_change(cx) {
            return;
        }
        if self.saving {
            // Even undoing to the previous baseline can leave edits after the write lands.
            self.pending_focus_save = Some(self.revision);
        } else if self.dirty {
            self.start_save(None, self.editor.read(cx).text().clone(), window, cx);
        }
    }

    /// A close guard can join an autosave without requesting another write.
    pub(crate) fn save_for_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> async_channel::Receiver<bool> {
        if self.saving {
            self.wait_for_save()
        } else {
            self.save(None, window, cx)
        }
    }

    fn wait_for_save(&mut self) -> async_channel::Receiver<bool> {
        let (done, receiver) = async_channel::bounded(1);
        self.save_waiters.retain(|waiter| !waiter.is_closed());
        self.save_waiters.push(done);
        receiver
    }

    /// Completion is true only if the editor is clean after the last requested write.
    pub fn save(
        &mut self,
        overwrite: Option<Snapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> async_channel::Receiver<bool> {
        let receiver = self.wait_for_save();
        let text = self.editor.read(cx).text().clone();
        if self.saving {
            self.pending_save = Some(text);
        } else {
            self.start_save(overwrite, text, window, cx);
        }
        receiver
    }

    fn finish_save(&mut self, success: bool) {
        for waiter in self.save_waiters.drain(..) {
            let _ = waiter.try_send(success);
        }
    }

    fn start_save(
        &mut self,
        overwrite: Option<Snapshot>,
        text: Rope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.content.is_raster()
            || (!self.target.host.is_local()
                && match self.error {
                    // A remote file is written again only once a read has checked it.
                    Some(DocumentError::Read(_)) => true,
                    Some(DocumentError::Save(_)) => self.loading,
                    None => false,
                })
            || self.path_busy
            || self.base.is_none()
            || (self.conflict.is_some() && overwrite.is_none())
        {
            self.finish_save(false);
            return;
        }
        let Some(expected) = overwrite.or_else(|| self.base.clone()) else {
            self.finish_save(false);
            return;
        };
        // A pending read must not install an old version after this write completes.
        self._read = None;
        self.loading = false;
        self.saving = true;
        self.error = None;
        let (target, path) = (self.target.clone(), self.path.clone());
        self._save = Some(cx.spawn_in(window, async move |this, cx| {
            let writing = text.clone();
            let result =
                crate::state::file_io::run(cx.background_executor().clone(), move |cancellation| {
                    files::Access::new(&target.host, cancellation)
                        .save(&target.path, &path, &expected, &writing.to_string())
                        .map_err(|e| e.to_string())
                })
                .await;
            let completed = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                cx.notify();
                let focus_revision = this.pending_focus_save.take();
                let pending = this.pending_save.take();
                match result {
                    Ok(snapshot) => {
                        this.base = Some(snapshot);
                        this.conflict = None;
                        this.update_dirty(cx);
                        this._backup = None;
                        this.flush_recovery(cx);
                        this.language_saved(&text, cx);
                        this.emit(DocumentEvent::Saved(this.target.clone()), cx);
                        let next = if focus_revision == Some(this.revision)
                            && this.saves_on_focus_change(cx)
                        {
                            this.dirty.then(|| this.editor.read(cx).text().clone())
                        } else {
                            pending.filter(|next| *next != text)
                        };
                        if let Some(next) = next {
                            this.start_save(None, next, window, cx);
                            return;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "file save failed");
                        this.error = Some(DocumentError::Save(error));
                        this.refresh(window, cx);
                    }
                }
                this.finish_save(!this.dirty && this.error.is_none());
            });
            if completed.is_err() {
                // The window can close while another owner still waits on this document.
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    this.pending_focus_save = None;
                    this.pending_save = None;
                    this.finish_save(false);
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum DiskUpdate {
    Unchanged,
    Reload,
    MatchesBuffer,
    Conflict,
}

fn disk_update(
    base: Option<&Snapshot>,
    disk: &Snapshot,
    dirty_text: impl FnOnce() -> Option<String>,
) -> DiskUpdate {
    if base == Some(disk) {
        return DiskUpdate::Unchanged;
    }
    match dirty_text() {
        None => DiskUpdate::Reload,
        Some(text) if disk.matches(&text) => DiskUpdate::MatchesBuffer,
        Some(_) => DiskUpdate::Conflict,
    }
}

#[cfg(test)]
mod save_tests;

#[cfg(test)]
mod tests {
    use super::{Changes, DiskUpdate, DocumentError, SaveBlocker, Snapshot, disk_update};
    use hive_core::git::conflicts::Conflict;
    use hive_core::git::diff::DiffSource;
    use hive_core::git::status::{Change, FileChange};
    use hive_core::{host::Host, projects::Target};
    use std::path::Path;

    #[test]
    fn show_changes_opens_a_diff_per_changed_side_or_the_resolver() {
        let target = Target {
            host: Host::Local,
            project: "/repo".into(),
            path: "/repo".into(),
        };
        let file = |staged, unstaged, conflict| FileChange {
            path: "src/a.rs".into(),
            old_path: None,
            staged,
            unstaged,
            submodule: false,
            conflict,
            staged_stats: None,
            unstaged_stats: None,
        };
        let sources = |changes: Changes| match changes {
            Changes::Diffs(requests) => requests
                .into_iter()
                .map(|request| request.source)
                .collect::<Vec<_>>(),
            Changes::Conflict(_) => panic!("expected diffs"),
        };
        assert!(sources(Changes::of(&target, None)).is_empty());
        let both = file(Some(Change::Modified), Some(Change::Modified), None);
        assert_eq!(
            sources(Changes::of(&target, Some(both))),
            [DiffSource::WorkingTree, DiffSource::Staged]
        );
        let untracked = file(None, Some(Change::Untracked), None);
        assert_eq!(
            sources(Changes::of(&target, Some(untracked))),
            [DiffSource::Untracked]
        );
        // Git reports an unmerged file as changed on both sides; neither has a plain diff.
        let unmerged = file(
            Some(Change::Conflicted),
            Some(Change::Conflicted),
            Some(Conflict::BothModified),
        );
        let Changes::Conflict(request) = Changes::of(&target, Some(unmerged)) else {
            panic!("expected the resolver");
        };
        assert_eq!(
            (request.target, request.path.as_str()),
            (target, "src/a.rs")
        );
    }

    #[test]
    fn a_conflict_or_a_failed_write_blocks_a_plain_save_and_says_why() {
        use super::save_blocker;
        assert_eq!(save_blocker(false, None), None);
        let denied = DocumentError::Save("Cannot write a.rs: Permission denied".into());
        assert_eq!(
            save_blocker(false, Some(&denied)),
            Some(SaveBlocker::Failed(
                "Cannot write a.rs: Permission denied".into()
            ))
        );
        let unreadable = DocumentError::Read("Cannot read a.rs: No such file".into());
        assert_eq!(
            save_blocker(false, Some(&unreadable)),
            Some(SaveBlocker::Failed("Cannot read a.rs: No such file".into()))
        );
        // The conflict is what the user has to settle, whatever else went wrong.
        assert_eq!(
            save_blocker(true, Some(&denied)),
            Some(SaveBlocker::Conflict)
        );
    }

    #[test]
    fn disk_refresh_preserves_unsaved_svg_and_recognizes_external_save() {
        let old = Snapshot::parse(Path::new("a.svg"), b"<svg/>").unwrap();
        let external = Snapshot::parse(Path::new("a.svg"), b"<svg width=\"10\"/>").unwrap();
        assert_eq!(disk_update(None, &old, || None), DiskUpdate::Reload);
        assert_eq!(
            disk_update(Some(&old), &external, || None),
            DiskUpdate::Reload
        );
        assert_eq!(
            disk_update(Some(&old), &external, || Some("mine".into())),
            DiskUpdate::Conflict
        );
        assert_eq!(
            disk_update(Some(&old), &old, || panic!(
                "unchanged disk should not copy the editor buffer"
            )),
            DiskUpdate::Unchanged
        );
        assert_eq!(
            disk_update(Some(&old), &external, || Some(external.text())),
            DiskUpdate::MatchesBuffer
        );
    }
}

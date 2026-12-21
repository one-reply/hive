use super::*;
use hive_core::{command::Cancellation, host::Host};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub(super) struct Transfer {
    cancel: Arc<Cancellation>,
    bytes: Arc<AtomicU64>,
    _progress: Task<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileOperation {
    CreateFile(PathBuf),
    CreateDirectory(PathBuf),
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    /// Delete each entry, none inside another, in order; the first failure stops the rest.
    Delete(Arc<[PathBuf]>),
    Download {
        path: PathBuf,
        directory: PathBuf,
    },
    /// Copy `sources`, absolute paths on `source_host`, into the worktree folder `directory`.
    Paste {
        directory: PathBuf,
        source_host: Host,
        sources: Arc<[PathBuf]>,
    },
}

impl FileOperation {
    /// The entries whose open documents must hold still while this runs. A paste only adds
    /// entries under names nothing uses yet, so the files of its folder stay editable.
    fn changed_paths(&self) -> &[PathBuf] {
        match self {
            Self::CreateFile(path)
            | Self::CreateDirectory(path)
            | Self::Move { from: path, .. } => std::slice::from_ref(path),
            Self::Delete(paths) => paths,
            Self::Paste { .. } | Self::Download { .. } => &[],
        }
    }

    /// Paths that must not be opened or closed while the operation runs.
    fn locked_paths(&self) -> impl Iterator<Item = &Path> {
        let destination = match self {
            Self::Move { to, .. } => Some(to.as_path()),
            _ => None,
        };
        self.changed_paths()
            .iter()
            .map(PathBuf::as_path)
            .chain(destination)
    }

    /// Runs the operation and returns the entries it created.
    fn run(
        &self,
        target: &Target,
        cancellation: &Cancellation,
        progress: impl FnMut(usize) + Send,
    ) -> Result<Vec<PathBuf>, files::FileError> {
        let access = files::Access::new(&target.host, cancellation);
        match self {
            Self::CreateFile(path) => access
                .create_file(&target.path, path)
                .map(|()| vec![path.clone()]),
            Self::CreateDirectory(path) => access
                .create_directory(&target.path, path)
                .map(|()| vec![path.clone()]),
            Self::Move { from, to } => access
                .move_entry(&target.path, from, to)
                .map(|()| vec![to.clone()]),
            Self::Delete(paths) => {
                for path in paths.iter() {
                    access.delete_entry(&target.path, path)?;
                }
                Ok(Vec::new())
            }
            Self::Download { path, directory } => hive_core::remote::transfer::download(
                &target.host,
                &target.path,
                path,
                directory,
                cancellation,
                progress,
            )
            .map(|_| Vec::new()),
            Self::Paste {
                directory,
                source_host,
                sources,
            } => files::paste_entries_from(
                source_host,
                &target.host,
                &target.path,
                directory,
                sources,
                cancellation,
                progress,
            ),
        }
    }
}

impl Files {
    pub(crate) fn transfer_bytes(&self) -> Option<u64> {
        self.transfer
            .as_ref()
            .map(|t| t.bytes.load(Ordering::Relaxed))
    }

    pub(crate) fn cancel_transfer(&self) {
        if let Some(t) = &self.transfer {
            t.cancel.cancel();
        }
    }

    fn track_transfer(
        &mut self,
        operation: &FileOperation,
        cancellation: &Arc<Cancellation>,
        bytes: &Arc<AtomicU64>,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            operation,
            FileOperation::Paste { .. } | FileOperation::Download { .. }
        ) {
            let progress = cx.spawn(async |this, cx| {
                let mut last = 0;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            if let Some(bytes) = this.transfer_bytes()
                                && last != bytes
                            {
                                last = bytes;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            self.transfer = Some(Transfer {
                cancel: cancellation.clone(),
                bytes: bytes.clone(),
                _progress: progress,
            });
        }
    }

    pub(crate) fn perform(
        &mut self,
        operation: FileOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        let registry = cx.try_global::<AppState>().map(|app| app.documents.clone());
        let documents: Vec<_> = registry
            .as_ref()
            .map(|registry| {
                operation
                    .changed_paths()
                    .iter()
                    .flat_map(|path| registry.read(cx).resident_in_path(&target, path, cx))
                    .collect()
            })
            .unwrap_or_default();
        let conflict = documents
            .iter()
            .any(|d| d.read(cx).saving || d.read(cx).path_busy);
        let destination_open =
            if let (Some(registry), FileOperation::Move { to, .. }) = (&registry, &operation) {
                !registry
                    .read(cx)
                    .resident_in_path(&target, to, cx)
                    .is_empty()
            } else {
                false
            };
        if conflict || destination_open {
            cx.emit(FilesEvent {
                target,
                operation,
                result: Err(if destination_open {
                    "The destination has an open document. Close it before moving a file here."
                } else {
                    "A document is saving or moving. Try again when it finishes."
                }
                .into()),
                warning: None,
            });
            return;
        }
        for (index, document) in documents.iter().enumerate() {
            if let Err(error) = document.update(cx, |d, cx| d.lock_path(cx)) {
                tracing::error!(%error, "file operation could not lock document");
                for locked in &documents[..index] {
                    locked.update(cx, |d, cx| d.unlock_path(cx));
                }
                cx.emit(FilesEvent {
                    target,
                    operation,
                    result: Err(error),
                    warning: None,
                });
                return;
            }
        }
        self._read = None;
        self.generation += 1;
        self.loading = false;
        self.busy = true;
        if let Some(registry) = &registry {
            registry.update(cx, |registry, _| {
                lock_paths(&mut registry.mutating_paths, &target, &operation)
            });
        }
        let cancellation = Arc::new(Cancellation::default());
        let bytes = Arc::new(AtomicU64::default());
        self.track_transfer(&operation, &cancellation, &bytes, cx);
        self._operation = Some(cx.spawn_in(window, async move |this, cx| {
            let (background_operation, background_target) = (operation.clone(), target.clone());
            let result = crate::state::file_io::run_with(cx.background_executor().clone(), cancellation, move |cancellation| {
                background_operation.run(&background_target, cancellation, |count| { bytes.fetch_add(count as u64, Ordering::Relaxed); }).map_err(|e| e.to_string())
            }).await;
            let mut warning = None;
            if result.is_ok() && let FileOperation::Move { from, to } = &operation {
                    for document in &documents {
                        let completion = document.update(cx, |d, cx| {
                            let path = files::relocated_path(&d.path, from, to).expect("documents were selected inside the source path");
                            d.relocate(path, cx)
                        });
                        let outcome = completion.recv().await;
                        if !matches!(outcome, Ok(Ok(()))) {
                            tracing::error!(?outcome, "file recovery relocation failed");
                            warning = Some("File moved, but recovery could not be relocated. The editor text and previous recovery record have been retained.".to_owned());
                        }
                    }
                }
            let _ = this.update_in(cx, |this, window, cx| {
                for document in &documents {
                    document.update(cx, |document, cx| {
                        if result.is_ok() && matches!(operation, FileOperation::Delete(_)) {
                            document.deleted(window, cx);
                        } else { document.unlock_path(cx); }
                    });
                }
                this.transfer = None;
                this.busy = false;
                if let Some(registry) = &registry {
                    registry.update(cx, |registry, _| {
                        unlock_paths(&mut registry.mutating_paths, &target, &operation)
                    });
                }
                if result.is_ok() {
                    update_saved_paths(&target, &operation, cx);
                    if let (Some(registry), FileOperation::Delete(paths)) = (&registry, &operation) {
                        let registry = registry.clone();
                        let (target, paths) = (target.clone(), paths.clone());
                        cx.defer(move |cx| registry.update(cx, |registry, cx| {
                            for path in paths.iter() {
                                registry.emit(DocumentEvent::Deleted(target.clone(), path.clone()), cx);
                            }
                        }));
                    }
                    match &operation {
                        FileOperation::CreateFile(path) => { this.reveal(path.clone(), cx); this.open(path.clone(), false, cx); }
                        FileOperation::CreateDirectory(path) => { this.expand(path.clone(), cx); this.reveal(path.clone(), cx); }
                        FileOperation::Move { from, to } => {
                            this.expanded = this.expanded.iter().map(|path| files::relocated_path(path, from, to).unwrap_or_else(|| path.clone())).collect();
                            this.reveal(to.clone(), cx);
                        }
                        FileOperation::Delete(paths) => this.expanded.retain(|p| !paths.iter().any(|path| p.starts_with(path))),
                        FileOperation::Download { .. } => {}
                        FileOperation::Paste { directory, .. } => {
                            if !directory.as_os_str().is_empty() {
                                this.expand(directory.clone(), cx);
                            }
                            if let Some(first) = result.as_ref().ok().and_then(|created| created.first()) {
                                if !this.search.query.is_empty()
                                    && !files::search::find(
                                        std::slice::from_ref(first),
                                        &this.search.query,
                                        this.settings.show_hidden,
                                    )
                                    .contains(first)
                                {
                                    this.search.reset();
                                }
                                this.reveal(first.clone(), cx);
                            }
                        }
                    }
                } else if let Err(error) = &result {
                    tracing::warn!(%error, path = ?target.path, "file operation failed");
                }
                this.sync_documents(false, cx);
                this.refresh_all(cx);
                // A query typed during the mutation has been waiting for it.
                this.search(cx);
                cx.emit(FilesEvent { target, operation, result, warning });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn lock_paths(locked: &mut Vec<(Target, PathBuf)>, target: &Target, operation: &FileOperation) {
    locked.extend(
        operation
            .locked_paths()
            .map(|path| (target.clone(), path.to_owned())),
    );
}

/// Releases the paths `operation` locked and no others: every worktree has its own
/// navigator, so an operation in another worktree may still be running.
fn unlock_paths(locked: &mut Vec<(Target, PathBuf)>, target: &Target, operation: &FileOperation) {
    locked.retain(|(owner, path)| {
        owner != target || !operation.locked_paths().any(|own| own == path)
    });
}

fn update_saved_paths(target: &Target, operation: &FileOperation, cx: &mut App) {
    use hive_core::state::workspace::Tab;
    if !matches!(
        operation,
        FileOperation::Move { .. } | FileOperation::Delete(_)
    ) {
        return;
    }
    let Some(store) = cx.try_global::<AppState>().map(|app| app.store.clone()) else {
        return;
    };
    let projects = store.read(cx).state.workspace.projects.clone();
    for mut project in projects.into_iter().filter(|p| p.host == target.host) {
        if let Some(layout) = &project.layout {
            project.layout = layout.filter_map(&mut |tabs| {
                let mut tabs = tabs.clone();
                let old_active = tabs.items.get(tabs.active).cloned();
                tabs.items.retain_mut(|tab| {
                    if let Tab::File { worktree, path, .. } = tab
                        && *worktree == target.path
                    {
                        match operation {
                            FileOperation::Move { from, to } => {
                                if let Some(relocated) = files::relocated_path(path, from, to) {
                                    *path = relocated;
                                }
                            }
                            FileOperation::Delete(deleted)
                                if deleted.iter().any(|deleted| path.starts_with(deleted)) =>
                            {
                                return false;
                            }
                            _ => {}
                        }
                    }
                    true
                });
                tabs.active = old_active
                    .and_then(|active| tabs.items.iter().position(|tab| *tab == active))
                    .unwrap_or(tabs.active.min(tabs.items.len().saturating_sub(1)));
                (!tabs.items.is_empty()).then_some(tabs)
            });
            store.update(cx, |store, cx| store.set_project_workspace(project, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileOperation, Files, lock_paths, unlock_paths};
    use gpui_kit as gpui;
    use hive_core::{command::Cancellation, host::Host, projects::Target};
    use std::{fs, path::PathBuf, sync::Arc};

    struct TemporaryDirectory(PathBuf);
    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_paste_locks_no_open_documents_and_reports_the_entries_it_created() {
        let temporary = TemporaryDirectory(
            std::env::temp_dir().join(format!("hive-state-paste-{}", std::process::id())),
        );
        let worktree = temporary.0.join("worktree");
        fs::create_dir_all(worktree.join("src")).unwrap();
        fs::write(worktree.join("src/notes.md"), "mine").unwrap();
        fs::write(temporary.0.join("notes.md"), "copied in Finder").unwrap();
        let target = Target {
            project: worktree.clone(),
            path: worktree.clone(),
            host: Host::Local,
        };
        let paste = FileOperation::Paste {
            directory: "src".into(),
            source_host: Host::Local,
            sources: Arc::from([temporary.0.join("notes.md")]),
        };

        assert!(paste.changed_paths().is_empty());
        let mut locked = Vec::new();
        lock_paths(&mut locked, &target, &paste);
        assert!(locked.is_empty(), "files of the folder stay open to edits");
        let created = paste
            .run(&target, &Cancellation::default(), |_| {})
            .unwrap();

        assert_eq!(created, [PathBuf::from("src/notes copy.md")]);
        assert_eq!(
            fs::read_to_string(worktree.join("src/notes.md")).unwrap(),
            "mine"
        );
        let delete = FileOperation::Delete(Arc::from([PathBuf::from("src")]));
        assert_eq!(delete.changed_paths(), [PathBuf::from("src")]);
    }

    #[test]
    fn a_delete_of_several_entries_removes_each_and_stops_at_the_first_failure() {
        let temporary = TemporaryDirectory(
            std::env::temp_dir().join(format!("hive-state-delete-{}", std::process::id())),
        );
        let worktree = temporary.0.join("worktree");
        fs::create_dir_all(worktree.join("src")).unwrap();
        for name in ["a.txt", "b.txt", "src/c.txt"] {
            fs::write(worktree.join(name), name).unwrap();
        }
        let target = Target {
            project: worktree.clone(),
            path: worktree.clone(),
            host: Host::Local,
        };
        let both = FileOperation::Delete(Arc::from([PathBuf::from("a.txt"), "src".into()]));
        let mut locked = Vec::new();
        lock_paths(&mut locked, &target, &both);
        assert_eq!(
            locked.len(),
            2,
            "open documents under each entry hold still"
        );
        both.run(&target, &Cancellation::default(), |_| {}).unwrap();
        assert!(!worktree.join("a.txt").exists() && !worktree.join("src").exists());

        let missing_first =
            FileOperation::Delete(Arc::from([PathBuf::from("gone.txt"), "b.txt".into()]));
        assert!(
            missing_first
                .run(&target, &Cancellation::default(), |_| {})
                .is_err()
        );
        assert!(worktree.join("b.txt").exists());
    }

    #[test]
    fn cancelling_local_paste_on_progress_keeps_only_completed_entries() {
        let temporary = TemporaryDirectory(
            std::env::temp_dir().join(format!("hive-cancel-local-paste-{}", std::process::id())),
        );
        let root = temporary.0.join("worktree");
        fs::create_dir_all(&root).unwrap();
        let first = temporary.0.join("first");
        fs::write(&first, "done").unwrap();
        let source = temporary.0.join("folder");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("large"), vec![1; 512 * 1024]).unwrap();
        let target = Target {
            host: Host::Local,
            project: root.clone(),
            path: root.clone(),
        };
        let paste = FileOperation::Paste {
            directory: PathBuf::new(),
            source_host: Host::Local,
            sources: Arc::from([first, source]),
        };
        let cancel = Cancellation::default();
        let mut copied = 0;
        let result = paste.run(&target, &cancel, |bytes| {
            copied += bytes;
            if copied > 4 {
                cancel.cancel();
            }
        });
        assert!(matches!(
            result,
            Err(hive_core::files::FileError::PartialPaste {
                pasted: 1,
                total: 2,
                ..
            })
        ));
        assert!(copied > 4 && copied < 4 + 512 * 1024);
        assert_eq!(fs::read(root.join("first")).unwrap(), b"done");
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }

    #[gpui::test]
    fn local_paste_shows_live_progress_and_cancel_stops_its_worker(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use std::sync::atomic::{AtomicU64, Ordering};
        let files = cx.new(|cx| Files::listed_for_test(Default::default(), Default::default(), cx));
        files.update(cx, |files, cx| {
            files.target = Some(worktree("/project"));
            let paste = FileOperation::Paste {
                directory: PathBuf::new(),
                source_host: Host::Local,
                sources: Arc::from([]),
            };
            let cancel = Arc::new(Cancellation::default());
            let bytes = Arc::new(AtomicU64::default());
            files.track_transfer(&paste, &cancel, &bytes, cx);
            bytes.store(128, Ordering::Relaxed);
            assert_eq!(files.transfer_bytes(), Some(128));
            files.cancel_transfer();
            assert!(cancel.is_cancelled());
        });
    }

    fn worktree(path: &str) -> Target {
        Target {
            host: Host::Local,
            project: "/project".into(),
            path: path.into(),
        }
    }

    #[test]
    fn a_finished_operation_releases_only_its_own_paths() {
        let (first, second) = (worktree("/project"), worktree("/worktree"));
        let moving = FileOperation::Move {
            from: "src/a.rs".into(),
            to: "src/b.rs".into(),
        };
        let deleting = FileOperation::Delete(Arc::from([PathBuf::from("src/a.rs")]));
        let mut locked = Vec::new();
        lock_paths(&mut locked, &first, &moving);
        lock_paths(&mut locked, &second, &deleting);
        assert_eq!(locked.len(), 3);

        unlock_paths(&mut locked, &first, &moving);
        // The same relative path is still being deleted in the other worktree.
        assert_eq!(locked, [(second.clone(), PathBuf::from("src/a.rs"))]);

        unlock_paths(&mut locked, &second, &deleting);
        assert!(locked.is_empty());
    }
}

//! Open buffers have independent entities; the registry never owns a second copy of text.
use super::git::DiffRequest;
use super::store::Store;
use gpui_kit::component::input::Position;
use gpui_kit::*;
use hive_core::code_navigation::Navigator;
use hive_core::files::recovery::{self, Record};
use hive_core::projects::Target;
use std::path::PathBuf;
use std::sync::Arc;

mod completions;
mod definitions;
mod document;
#[cfg(test)]
mod first_change_tests;
mod gutter;
pub(crate) mod history;
mod language;
mod language_features;
mod replace;
mod reviewed_edit;
mod source_preview;
mod workspace_symbols;
pub(crate) use document::FormatterSetup;
pub(crate) use document::{
    Changes, Content, Document, Indentation, PackageRow, PreviewMode, PreviewState, SaveBlocker,
    render_image,
};
pub(crate) use document::{STICKY_BORDER_WIDTH, sticky_row_limit};
pub(crate) use gutter::{Change, Gutter};
pub(crate) use language::{InstallOutcome, LanguageStatus};
pub(crate) use language_features::rename::RenamePreview;
pub(crate) use language_features::{CallSignature, Lookup};
pub(crate) use replace::ReplacePreview;
pub(crate) use source_preview::SourcePreview;
pub(crate) use workspace_symbols::SymbolLocation;

#[derive(Clone)]
pub(crate) struct OpenFile {
    pub target: Target,
    pub path: PathBuf,
    /// Applied once the text is loaded.
    pub position: Option<FileLocation>,
    pub preview: bool,
    pub placement: TabPlacement,
}

/// Editor coordinates count zero-based lines and Unicode scalar columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileLocation {
    Cursor(Position),
    Selection(lsp_types::Range),
}

impl From<Position> for FileLocation {
    fn from(position: Position) -> Self {
        Self::Cursor(position)
    }
}

/// Where a newly opened file's tab goes; a file that already has a tab is focused instead.
#[derive(Clone, Default)]
pub(crate) enum TabPlacement {
    /// The dock's default position.
    #[default]
    Default,
    /// Right after the tab showing this document (⌘⇧-click Go to Definition).
    Beside(WeakEntity<Document>),
    /// In place of the tab showing this document, if it has no unsaved edits; beside it
    /// otherwise (⌘-click Go to Definition).
    Replacing(WeakEntity<Document>),
}

pub(crate) enum DocumentEvent {
    Open(OpenFile),
    OpenReviewed(Vec<(OpenFile, Entity<Document>)>),
    AgentDraft(Target, hive_core::agent::AgentKind, String),
    /// Follow agent: show a file an agent changed without taking the keyboard.
    Follow(OpenFile),
    External(Target, PathBuf, Position),
    Activated(Target, PathBuf),
    /// The editor itself received keyboard focus, including an already visible split.
    Focused(Target, PathBuf),
    Changed(Target),
    Edited(OpenFile),
    Closed(OpenFile),
    Saved(Target),
    Deleted(Target, PathBuf),
}

pub(crate) struct Documents {
    pub recovered: Vec<Record>,
    pub recovery_errors: Vec<String>,
    /// One identity per host, worktree and path, even while a closed tab is finishing a save
    /// or a window still holds its last frame. Use `in_path` for logically open buffers.
    open: Vec<WeakEntity<Document>>,
    pub(crate) mutating_paths: Vec<(Target, PathBuf)>,
    store: Entity<Store>,
    /// Shared by every document so `package.json`/`tsconfig` parses are reused.
    navigator: Arc<Navigator>,
    language_sessions: Vec<(
        hive_core::host::Host,
        PathBuf,
        hive_core::language_service::Family,
        WeakEntity<language::LanguageSession>,
    )>,
    /// The language-tools setting the open documents were last attached under.
    language_tools: bool,
    /// An open waiting for its patch; a newer one replaces it, so the last click wins.
    opening: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<DocumentEvent> for Documents {}

impl Documents {
    pub(crate) fn in_path(
        &self,
        target: &Target,
        path: &std::path::Path,
        cx: &App,
    ) -> Vec<Entity<Document>> {
        let mut documents = self.resident_in_path(target, path, cx);
        documents.retain(|document| document.read(cx).is_open());
        documents
    }

    /// Includes logically closed buffers whose reads, writes or recovery keys must still
    /// participate in a path mutation.
    pub(crate) fn resident_in_path(
        &self,
        target: &Target,
        path: &std::path::Path,
        cx: &App,
    ) -> Vec<Entity<Document>> {
        self.open
            .iter()
            .filter_map(WeakEntity::upgrade)
            .filter(|document| {
                let document = document.read(cx);
                document.target.host == target.host
                    && document.target.path == target.path
                    && document.path.starts_with(path)
            })
            .collect()
    }

    pub(crate) fn emit(&self, event: DocumentEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }
    pub fn new(
        store: Entity<Store>,
        (records, errors): (Vec<Record>, Vec<String>),
        cx: &mut Context<Self>,
    ) -> Self {
        let language_tools = store.read(cx).state.settings.files.language_tools;
        Self {
            open: Vec::new(),
            mutating_paths: Vec::new(),
            recovered: records,
            recovery_errors: errors,
            _subscriptions: vec![cx.observe(&store, |this, _, cx| this.apply_language_tools(cx))],
            store,
            navigator: Arc::default(),
            language_sessions: Vec::new(),
            language_tools,
            opening: None,
        }
    }

    pub fn request(&self, mut request: OpenFile, cx: &mut Context<Self>) {
        if self.mutating_paths.iter().any(|(target, path)| {
            target.host == request.target.host
                && target.path == request.target.path
                && request.path.starts_with(path)
        }) {
            tracing::warn!(path = ?request.path, "cannot open a document while its path is being modified");
            return;
        }
        if let Some(document) = self.open.iter().filter_map(WeakEntity::upgrade).find(|d| {
            let d = d.read(cx);
            d.target.host == request.target.host
                && d.target.path == request.target.path
                && d.path == request.path
        }) {
            request.target.project = document.read(cx).target.project.clone();
        }
        cx.emit(DocumentEvent::Open(request));
    }

    /// Opens the working copy at the first line `diff` changes, or at the top when the patch
    /// cannot be read.
    pub(crate) fn open_at_first_change(&mut self, diff: DiffRequest, cx: &mut Context<Self>) {
        let read = diff.clone();
        let patch = cx.background_executor().spawn(async move {
            hive_core::git::diff::read(
                &read.target.host,
                &read.target.path,
                &read.path,
                &read.source,
                read.old_path.as_deref(),
            )
        });
        self.opening = Some(cx.spawn(async move |this, cx| {
            let line = patch
                .await
                .inspect_err(|e| tracing::warn!(path = %diff.path, %e, "first change unavailable"))
                .ok()
                .and_then(|patch| patch.first_change())
                .and_then(|line| u32::try_from(line).ok());
            let _ = this.update(cx, |this, cx| {
                this.request(
                    OpenFile {
                        target: diff.target,
                        path: diff.path.into(),
                        position: line.map(|line| Position::new(line, 0).into()),
                        preview: false,
                        placement: Default::default(),
                    },
                    cx,
                )
            });
        }));
    }

    pub fn get(
        &mut self,
        request: &OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Document> {
        self.open.retain(|document| document.upgrade().is_some());
        if let Some(document) = self.open.iter().filter_map(WeakEntity::upgrade).find(|d| {
            let d = d.read(cx);
            d.target.host == request.target.host
                && d.target.path == request.target.path
                && d.path == request.path
        }) {
            if let Some(position) = request.position {
                document.update(cx, |document, cx| document.goto(position, window, cx));
            }
            if !document.read(cx).is_open() {
                document.update(cx, |d, _| d.reopen(request.preview));
                self.attach_language(&document, cx);
            }
            return document;
        }
        let recovered = self
            .recovered
            .iter()
            .position(|r| {
                r.draft.host == request.target.host
                    && r.draft.root == request.target.path
                    && r.draft.path == request.path
            })
            .map(|index| self.recovered.remove(index));
        let (store, navigator, registry) =
            (self.store.clone(), self.navigator.clone(), cx.weak_entity());
        let document = cx.new(|cx| {
            Document::new(
                request.clone(),
                recovered,
                store,
                registry,
                navigator,
                window,
                cx,
            )
        });
        self.attach_language(&document, cx);
        definitions::install(&document, cx.weak_entity(), self.navigator.clone(), cx);
        language_features::install(&document, cx.weak_entity(), cx);
        self.open.push(document.downgrade());
        document
    }

    /// Registers a document read as `base` and edited to `text`, as an open tab holds it.
    #[cfg(test)]
    pub(crate) fn open_edited_for_test(
        &mut self,
        request: OpenFile,
        base: hive_core::files::Snapshot,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Document> {
        let (store, registry) = (self.store.clone(), cx.weak_entity());
        let document = cx
            .new(|cx| Document::edited_for_test(request, base, text, store, registry, window, cx));
        self.open.push(document.downgrade());
        document
    }

    pub fn dirty(&self, cx: &App) -> Vec<Entity<Document>> {
        self.open
            .iter()
            .filter_map(WeakEntity::upgrade)
            .filter(|d| d.read(cx).dirty)
            .collect()
    }

    pub fn flush(&self, cx: &mut App) {
        for document in self.dirty(cx) {
            document.update(cx, |d, cx| d.flush_recovery(cx));
        }
        let documents: Vec<_> = self.open.iter().filter_map(WeakEntity::upgrade).collect();
        let projects = self.store.read(cx).state.workspace.projects.clone();
        for mut project in projects {
            if let Some(layout) = &project.layout {
                project.layout = layout.filter_map(&mut |tabs| {
                    let mut tabs = tabs.clone();
                    for tab in &mut tabs.items {
                        if let hive_core::state::workspace::Tab::File {
                            worktree,
                            path,
                            cursor,
                            scroll,
                        } = tab
                            && let Some(document) = documents.iter().find(|d| {
                                let d = d.read(cx);
                                d.target.host == project.host
                                    && d.target.path == *worktree
                                    && d.path == *path
                            })
                        {
                            (*cursor, *scroll) = document.read(cx).saved_position(cx);
                        }
                    }
                    Some(tabs)
                });
                self.store
                    .update(cx, |store, cx| store.set_project_workspace(project, cx));
            }
        }
    }
}

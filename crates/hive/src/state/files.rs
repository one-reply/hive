//! The Files navigator's model: the listed worktree, what is open, what Git says about it.
//! Holds no widget and no window: the panel projects `nodes()` into its own tree state.
//! One navigator lists one worktree for its whole life, so the expanded folders and the
//! search of a worktree survive while another one is shown.
use super::{
    documents::{DocumentEvent, FileLocation, OpenFile},
    git::GitEvent,
};
use crate::app::AppState;
use hive_core::{
    files::{decorations::Decoration, tree::Node},
    settings::FilesSettings,
};
mod agent_touched;
pub(crate) mod content_search;
mod listing;
mod mutations;
mod recent;
mod search;
mod tracking;
mod tree;
pub(crate) use agent_touched::TouchSource;
pub(crate) use content_search::{ContentStatus, SearchMode, SearchOption};
pub(crate) use mutations::FileOperation;

/// A finished file operation. `warning` reports a secondary failure after success, such as
/// editor recovery that could not follow a moved file.
pub(crate) struct FilesEvent {
    pub target: Target,
    pub operation: FileOperation,
    pub result: Result<Vec<PathBuf>, String>,
    pub warning: Option<String>,
}
impl EventEmitter<FilesEvent> for Files {}
use gpui_kit::*;
use hive_core::files::{self, Entry, FileIndex};
use hive_core::projects::Target;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

/// How often a visible navigator re-lists its open directories.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) struct Files {
    /// Fixed at creation; `None` is the navigator shown while nothing is selected.
    target: Option<Target>,
    pub error: Option<String>,
    visible: bool,
    window_active: bool,
    entries: BTreeMap<PathBuf, Vec<Entry>>,
    expanded: HashSet<PathBuf>,
    /// The tree as last built from the model; `tree_generation` changes with it.
    nodes: Vec<Node>,
    tree_generation: u64,
    pub loading: bool,
    pub busy: bool,
    pub settings: FilesSettings,
    pub decorations: BTreeMap<PathBuf, Decoration>,
    pub ignored: HashSet<PathBuf>,
    pub dirty: HashSet<PathBuf>,
    pub missing: HashSet<PathBuf>,
    pub active: Option<PathBuf>,
    /// Files of this worktree opened last, newest first; search ranks them higher.
    recent: Vec<PathBuf>,
    destination_for: Option<PathBuf>,
    pending_reveal: Option<PathBuf>,
    pending_refresh: bool,
    search: search::Search,
    search_mode: SearchMode,
    content: content_search::ContentSearch,
    generation: u64,
    _operation: Option<Task<()>>,
    transfer: Option<mutations::Transfer>,
    _read: Option<Task<()>>,
    /// Re-lists the open directories; runs only while the navigator is on screen.
    _poll: Option<Task<()>>,
    agent: agent_touched::AgentActivity,
    _subscriptions: Vec<Subscription>,
}

impl Files {
    /// A navigator for `target`, or, with `destination_for`, the folder picker for moving
    /// that path.
    pub fn new(
        target: Option<Target>,
        destination_for: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppState::get(cx);
        let (store, git, documents) = (app.store.clone(), app.git.clone(), app.documents.clone());
        let agents = app.agents.clone();
        let settings = store.read(cx).state.settings.files.clone();
        // A status already read for this worktree will not be announced again.
        let tracking = git.read(cx).tracking(target.as_ref());
        let decorations = tracking::badges(&tracking).unwrap_or_default();
        // The agent may already be working when we first visit this worktree.
        let agent = match &target {
            Some(target) if destination_for.is_none() => {
                agent_touched::AgentActivity::for_sessions(
                    agents.read(cx).sessions(&target.host, &target.path),
                    matches!(tracking, super::git::Tracking::Status(_)).then_some(&decorations),
                )
            }
            _ => Default::default(),
        };
        let subscriptions = vec![
            // The store notifies on every layout and cursor change; clone only a real change.
            cx.observe(&store, |this, store, cx| {
                let settings = &store.read(cx).state.settings.files;
                if *settings != this.settings {
                    let reveal = settings.auto_reveal && !this.settings.auto_reveal;
                    let scope_changed = settings.search_exclude != this.settings.search_exclude
                        || settings.search_ignored != this.settings.search_ignored;
                    this.settings = settings.clone();
                    if scope_changed {
                        this.reindex_name_search(cx);
                        this.restart_content_search(cx);
                    }
                    if reveal && let Some(path) = this.active.clone() {
                        this.follow_file(path, cx);
                    }
                    this.rebuild(cx);
                    // A hidden navigator reads the disk again when it is shown.
                    if this.visible {
                        this.search(cx);
                        this.refresh(cx);
                    }
                    cx.notify();
                }
            }),
            cx.observe(&git, |this, git, cx| {
                // Badges stay as they were until this worktree's own status arrives.
                let tracking = git.read(cx).tracking(this.target.as_ref());
                let Some(decorations) = tracking::badges(&tracking) else {
                    return;
                };
                if decorations != this.decorations {
                    this.decorations = decorations;
                    this.rebuild(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&git, |this, git, event, cx| {
                let GitEvent::Refreshed { target, changed } = event else {
                    return;
                };
                if this.target.as_ref() != Some(target) {
                    return;
                }
                // Emitted before the observer above runs, so the badges are read here.
                if let Some(badges) = tracking::badges(&git.read(cx).tracking(Some(target))) {
                    this.git_answered(&badges, cx);
                }
                // An unchanged status leaves the listing to Files' own poll.
                if *changed && this.visible {
                    this.refresh(cx);
                }
            }),
            cx.subscribe(&agents, |this, _, event, cx| this.agents_event(event, cx)),
            cx.observe(&agents, |this, agents, cx| this.agents_changed(&agents, cx)),
            cx.subscribe(&documents, |this, documents, event, cx| {
                if this.destination_for.is_some() {
                    return;
                }
                let target = match event {
                    DocumentEvent::Open(request)
                        if request.preview && this.search_mode == SearchMode::Content =>
                    {
                        // Opening a hit in the already displayed editor doesn't activate its tab again.
                        if this.settings.auto_reveal
                            && this.target.as_ref() == Some(&request.target)
                        {
                            this.content.file_to_reveal = Some(request.path.clone());
                        }
                        return;
                    }
                    DocumentEvent::Activated(target, path)
                    | DocumentEvent::Focused(target, path) => {
                        if this.target.as_ref() == Some(target) {
                            // Focus, not a tab switch: Follow itself switches tabs.
                            if matches!(event, DocumentEvent::Focused(..)) {
                                this.seen(path);
                            }
                            recent::remember(&mut this.recent, path);
                            this.active = Some(path.clone());
                            if this.settings.auto_reveal {
                                this.follow_file(path.clone(), cx);
                                if matches!(event, DocumentEvent::Focused(..)) {
                                    this.set_search_mode(SearchMode::Names, cx);
                                }
                            }
                        }
                        target
                    }
                    DocumentEvent::Closed(_) => return,
                    DocumentEvent::Edited(file) => &file.target,
                    DocumentEvent::Changed(target)
                    | DocumentEvent::Saved(target)
                    | DocumentEvent::Deleted(target, _) => target,
                    DocumentEvent::OpenReviewed(_)
                    | DocumentEvent::Open(_)
                    | DocumentEvent::External(_, _, _)
                    | DocumentEvent::AgentDraft(_, _, _)
                    | DocumentEvent::Follow(_) => return,
                };
                if this.target.as_ref() != Some(target) {
                    return;
                }
                this.dirty = documents
                    .read(cx)
                    .dirty(cx)
                    .into_iter()
                    .filter_map(|document| {
                        let document = document.read(cx);
                        (document.target == *target).then(|| document.path.clone())
                    })
                    .collect();
                if matches!(event, DocumentEvent::Saved(_)) {
                    this.refresh(cx);
                    let git = AppState::get(cx).git.clone();
                    cx.defer(move |cx| git.update(cx, |git, cx| git.refresh(false, cx)));
                }
                cx.notify();
            }),
        ];
        let mut this = Self {
            target,
            error: None,
            visible: false,
            window_active: true,
            entries: BTreeMap::new(),
            expanded: HashSet::new(),
            nodes: Vec::new(),
            tree_generation: 0,
            loading: false,
            busy: false,
            settings,
            decorations,
            ignored: HashSet::new(),
            dirty: HashSet::new(),
            missing: HashSet::new(),
            active: None,
            recent: Vec::new(),
            destination_for,
            pending_reveal: None,
            pending_refresh: false,
            search: search::Search::default(),
            search_mode: SearchMode::default(),
            content: content_search::ContentSearch::default(),
            generation: 0,
            _operation: None,
            transfer: None,
            _read: None,
            _poll: None,
            agent,
            _subscriptions: subscriptions,
        };
        if this.destination_for.is_none() {
            this.sync_documents(true, cx);
            if let Some(path) = this.active.clone() {
                recent::remember(&mut this.recent, &path);
            }
        }
        // Revealing the active file has already listed the tree with its folders open.
        if !this.loading {
            this.refresh(cx);
        }
        this
    }

    /// A navigator that has listed `entries` (by folder) with `expanded` folders open, bound
    /// to no worktree: nothing reads the disk or the app's other state.
    #[cfg(test)]
    pub(crate) fn listed_for_test(
        entries: BTreeMap<PathBuf, Vec<Entry>>,
        expanded: HashSet<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            target: None,
            error: None,
            visible: false,
            window_active: true,
            entries,
            expanded,
            nodes: Vec::new(),
            tree_generation: 0,
            loading: false,
            busy: false,
            settings: FilesSettings::default(),
            decorations: BTreeMap::new(),
            ignored: HashSet::new(),
            dirty: HashSet::new(),
            missing: HashSet::new(),
            active: None,
            recent: Vec::new(),
            destination_for: None,
            pending_reveal: None,
            pending_refresh: false,
            search: search::Search::default(),
            search_mode: SearchMode::Names,
            content: content_search::ContentSearch::default(),
            generation: 0,
            _operation: None,
            transfer: None,
            _read: None,
            _poll: None,
            agent: Default::default(),
            _subscriptions: Vec::new(),
        };
        this.rebuild(cx);
        this
    }

    #[cfg(test)]
    pub(crate) fn worktree_for_test(target: Target, cx: &mut Context<Self>) -> Self {
        let mut this = Self::listed_for_test(BTreeMap::new(), HashSet::new(), cx);
        this.target = Some(target);
        this.visible = true;
        this.refresh(cx);
        this
    }

    /// Whether the navigator is on screen; a visible one keeps its listing fresh, a hidden
    /// one stops polling.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let was_visible = std::mem::replace(&mut self.visible, visible);
        if !visible {
            self._poll = None;
            self.content.pending_open = None;
            return;
        }
        if self._poll.is_none() {
            self._poll = Some(Self::poll(cx));
        }
        if !was_visible {
            // Files changed while the navigator was hidden are missing from its index.
            self.refresh_search(cx);
        }
        // A listing already on its way is as fresh as a new one.
        if !self.loading {
            self.refresh(cx);
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }

    /// The worktree this navigator lists, the same for its whole life.
    pub(crate) fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    pub(crate) fn external_change(&mut self, cx: &mut Context<Self>) {
        self.refresh_search(cx);
        if self.visible {
            self.refresh(cx);
        }
    }

    fn poll(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                if this
                    .update(cx, |this, cx| {
                        if this.window_active
                            && !this
                                .target
                                .as_ref()
                                .is_some_and(|t| super::remote_changes::watching(t, cx))
                        {
                            this.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Tracks the window the navigator lives in, so a hidden window stops polling and a
    /// returning one re-lists at once.
    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.window_active = active;
        if active && self.visible {
            self.refresh_all(cx);
        }
    }

    /// The path this instance picks a destination folder for, if it is that picker.
    pub fn destination_for(&self) -> Option<&Path> {
        self.destination_for.as_deref()
    }

    fn sync_documents(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let Some(target) = &self.target else { return };
        let Some(app) = cx.try_global::<AppState>() else {
            return;
        };
        let documents = app.documents.read(cx).in_path(target, Path::new(""), cx);
        self.dirty = documents
            .iter()
            .filter_map(|document| {
                let document = document.read(cx);
                document.dirty.then(|| document.path.clone())
            })
            .collect();
        self.active = documents.iter().find_map(|document| {
            let document = document.read(cx);
            document.visible.then(|| document.path.clone())
        });
        if reveal
            && self.settings.auto_reveal
            && let Some(path) = self.active.clone()
        {
            self.follow_file(path, cx);
        }
    }

    pub fn open(&self, path: PathBuf, preview: bool, cx: &mut Context<Self>) {
        let position = self.search_location().map(|location| {
            gpui_kit::component::input::Position::new(location.line, location.column).into()
        });
        self.request_open(path, position, preview, cx);
    }

    fn request_open(
        &self,
        path: PathBuf,
        position: Option<FileLocation>,
        preview: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy || (self.missing.contains(&path) && !self.dirty.contains(&path)) {
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        let documents = crate::app::AppState::get(cx).documents.clone();
        documents.update(cx, |documents, cx| {
            documents.request(
                OpenFile {
                    target,
                    path,
                    position,
                    preview,
                    placement: Default::default(),
                },
                cx,
            )
        });
    }
}

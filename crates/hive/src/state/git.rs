//! Active worktree source control. All Git IO runs off the foreground thread.
use super::projects::{Projects, WorktreeRemoved};
use super::worktree_memory::WorktreeMemory;
use gpui_kit::*;
use hive_core::git::{
    self,
    branches::Branch,
    changes::Action,
    diff::{DiffSource, FileDiff},
    history::Commit,
    status::{FileChange, Status},
};
use hive_core::projects::Target;
use std::collections::HashMap;
use std::time::Duration;

mod background_fetch;
mod conflicts;
mod generation;
mod mutations;
mod preparation;
mod remote;
mod review;
mod verification;

pub(crate) use conflicts::{ConflictRequest, ConflictState};
pub(crate) use remote::RemoteOperation;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DiffRequest {
    pub target: Target,
    pub path: String,
    pub old_path: Option<String>,
    pub source: DiffSource,
    pub whole_file_only: bool,
}

impl DiffRequest {
    pub(crate) fn for_file(target: &Target, file: &FileChange, source: DiffSource) -> Self {
        Self {
            target: target.clone(),
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            source,
            whole_file_only: file.submodule || file.old_path.is_some(),
        }
    }
}

pub(crate) enum GitEvent {
    OpenDiff(DiffRequest),
    OpenConflict(ConflictRequest),
    Activate(Target),
    Terminal(Target),
    AgentDraft(Target, hive_core::agent::AgentKind, String),
    /// A status read finished; `changed` when the status differs from the last one or the
    /// refresh was forced, so listeners that only follow the status can skip the rest.
    Refreshed {
        target: Target,
        changed: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Section {
    #[default]
    Changes,
    Compare,
    History,
}

/// What the cached `git status` says about one file, as far as the editor toolbar cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileChanges {
    /// The cached status belongs to another worktree or has not loaded yet.
    Unknown,
    Clean,
    /// Changed in exactly one of the index and the working tree.
    One,
    /// Both staged and unstaged changes, so the viewer can choose a side.
    StagedAndUnstaged,
}

/// What the cached `git status` can say about one worktree's files.
#[derive(Debug, PartialEq)]
pub(crate) enum Tracking<'a> {
    /// Another worktree is shown, or this one's status is still loading: whatever was known
    /// about its files before still stands.
    Unknown,
    /// The folder is not a Git repository.
    NoRepository,
    /// Git could not read this worktree's status, so nothing is known about its files and
    /// what an earlier visit showed would mislead.
    Unreadable,
    Status(&'a Status),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Repository {
    #[default]
    Unknown,
    Available,
    Absent,
    /// The status read failed for another reason and no earlier status is left to show.
    Unreadable,
}

pub(crate) struct Git {
    repository: Repository,
    pub target: Option<Target>,
    pub status: Option<std::sync::Arc<Status>>,
    /// The unfinished operation of `target`, with branch/commit labels, as of the last refresh
    /// that looked for one.
    operation_context: Option<git::conflicts::OperationContext>,
    pub branches: Vec<Branch>,
    pub remotes: Vec<String>,
    pub remote: Option<String>,
    pub upstream_remote: Option<String>,
    pub base: Option<String>,
    pub section: Section,
    pub commits: Vec<Commit>,
    pub history_more: bool,
    pub files: Vec<FileChange>,
    pub selected_commit: Option<Commit>,
    /// Section, base and open commit of the worktrees that are not shown.
    review_views: WorktreeMemory<review::ReviewView>,
    pub loading: bool,
    pub review_loading: bool,
    pub error: Option<String>,
    pub panel_visible: bool,
    pub files_visible: bool,
    pub diff_visible: bool,
    pub window_active: bool,
    drafts: HashMap<Target, String>,
    review_notes: HashMap<Target, Vec<git::review_notes::Note>>,
    failures: HashMap<Target, String>,
    operations: HashMap<Target, Task<()>>,
    /// Worktrees a confirmation is being prepared for.
    preparing: std::collections::HashSet<Target>,
    unverified: std::collections::HashSet<Target>,
    inspected: std::collections::HashSet<Target>,
    interrupted_actions: HashMap<Target, Option<Action>>,
    remote_operations: HashMap<Target, RemoteOperation>,
    /// Who waits to hear whether the mutation running on a worktree succeeded.
    outcomes: HashMap<Target, async_channel::Sender<bool>>,
    synced: Option<(Target, git::changes::Synced)>,
    generations: HashMap<Target, std::sync::Arc<hive_core::commit_message::cli::Cancellation>>,
    /// Stop switches of the running mutations that can take minutes, one per worktree.
    stops: HashMap<Target, std::sync::Arc<hive_core::command::Cancellation>>,
    visible_diffs: HashMap<EntityId, Target>,
    projects: Entity<Projects>,
    query_generation: u64,
    pending_refresh: Option<bool>,
    refresh_generation: u64,
    _subscriptions: Vec<Subscription>,
    /// When each worktree last fetched, from a command or in the background.
    fetched: HashMap<Target, std::time::Instant>,
    background_fetch: Option<background_fetch::BackgroundFetch>,
    _poll: Option<Task<()>>,
    _refresh: Option<Task<()>>,
    _review: Option<Task<()>>,
    _synced_timeout: Option<Task<()>>,
}

impl EventEmitter<GitEvent> for Git {}

impl Git {
    /// `path` is relative to `target`, matching the paths `git status` reports.
    pub(crate) fn file_changes(&self, target: &Target, path: &std::path::Path) -> FileChanges {
        let Some(status) = self
            .status
            .as_ref()
            .filter(|_| self.target.as_ref() == Some(target))
        else {
            return FileChanges::Unknown;
        };
        let path = path.to_string_lossy();
        match status.files.iter().find(|file| file.path == path) {
            None => FileChanges::Clean,
            Some(file) if file.staged.is_some() && file.unstaged.is_some() => {
                FileChanges::StagedAndUnstaged
            }
            Some(_) => FileChanges::One,
        }
    }

    pub fn new(projects: Entity<Projects>, cx: &mut Context<Self>) -> Self {
        let observer = cx.observe(&projects, |this, _, cx| this.sync_target(cx));
        let removals = cx.subscribe(&projects, |this, _, WorktreeRemoved { target, .. }, cx| {
            this.stop_generation(target, cx);
            this.review_views.forget(target);
            this.drafts.remove(target);
            this.review_notes.remove(target);
            // The verification prompt is the only way to clear an interrupted write.
            if !this.unverified.contains(target) {
                this.failures.remove(target);
            }
            this.fetched.remove(target);
        });
        Self {
            repository: Repository::Unknown,
            target: None,
            status: None,
            operation_context: None,
            branches: vec![],
            remotes: vec![],
            remote: None,
            upstream_remote: None,
            base: None,
            section: Section::Changes,
            commits: vec![],
            history_more: false,
            files: vec![],
            selected_commit: None,
            review_views: WorktreeMemory::default(),
            loading: false,
            review_loading: false,
            error: None,
            panel_visible: true,
            files_visible: false,
            diff_visible: false,
            window_active: true,
            drafts: HashMap::new(),
            review_notes: HashMap::new(),
            failures: HashMap::new(),
            operations: HashMap::new(),
            preparing: Default::default(),
            unverified: Default::default(),
            inspected: Default::default(),
            interrupted_actions: HashMap::new(),
            remote_operations: HashMap::new(),
            outcomes: HashMap::new(),
            synced: None,
            generations: HashMap::new(),
            stops: HashMap::new(),
            visible_diffs: Default::default(),
            projects,
            query_generation: 0,
            pending_refresh: None,
            refresh_generation: 0,
            _subscriptions: vec![observer, removals],
            fetched: HashMap::new(),
            background_fetch: None,
            _poll: None,
            _refresh: None,
            _review: None,
            _synced_timeout: None,
        }
    }

    pub(crate) fn has_no_repository(&self) -> bool {
        self.repository == Repository::Absent
    }

    pub(crate) fn tracking(&self, target: Option<&Target>) -> Tracking<'_> {
        if target.is_none() || self.target.as_ref() != target {
            return Tracking::Unknown;
        }
        match &self.status {
            Some(status) => Tracking::Status(status),
            None => match self.repository {
                Repository::Absent => Tracking::NoRepository,
                Repository::Unreadable => Tracking::Unreadable,
                Repository::Unknown | Repository::Available => Tracking::Unknown,
            },
        }
    }

    fn start_poll(&mut self, cx: &mut Context<Self>) {
        if self._poll.is_some() || self.target.is_none() || self.has_no_repository() {
            return;
        }
        self._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.window_active
                            && !this
                                .target
                                .as_ref()
                                .is_some_and(|t| super::remote_changes::watching(t, cx))
                            && (this.panel_visible || this.diff_visible || this.files_visible)
                        {
                            this.refresh(false, cx);
                            this.fetch_if_due(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn stop_repository(&mut self, cx: &mut Context<Self>) {
        self.repository = Repository::Absent;
        self._poll = None;
        self.pending_refresh = None;
        self._review = None;
        self.query_generation += 1;
        self.review_loading = false;
        self.status = None;
        self.operation_context = None;
        self.branches.clear();
        self.remotes.clear();
        self.remote = None;
        self.upstream_remote = None;
        self.base = None;
        self.commits.clear();
        self.history_more = false;
        self.files.clear();
        self.selected_commit = None;
        if let Some(target) = &self.target {
            self.failures.remove(target);
        }
        self.error = None;
        cx.notify();
    }

    fn sync_target(&mut self, cx: &mut Context<Self>) {
        let target = self.projects.read(cx).target();
        if target == self.target {
            return;
        }
        self._poll = None;
        self.repository = Repository::Unknown;
        let previous = std::mem::replace(&mut self.target, target);
        if let Some(previous) = &previous {
            // Dropping the task leaves the fetch of a worktree nobody looks at to stop.
            drop(self.stop_background_fetch(previous));
        }
        self.follow_review(previous.as_ref());
        self.sync_diff_visibility();
        self.status = None;
        self.operation_context = None;
        self.branches.clear();
        self.remotes.clear();
        self.remote = None;
        self.upstream_remote = None;
        self.commits.clear();
        self.history_more = false;
        self.files.clear();
        self._refresh = None;
        self.refresh_generation += 1;
        self._review = None;
        self.loading = false;
        self.review_loading = false;
        self.query_generation += 1;
        self.pending_refresh = None;
        self.error = self
            .target
            .as_ref()
            .and_then(|t| self.failures.get(t).cloned());
        self.start_poll(cx);
        self.refresh(true, cx);
        cx.notify();
    }

    pub(crate) fn is_running(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(|t| self.operations.contains_key(t))
    }

    /// Whether what runs on the active worktree is something the user can stop: a mutation
    /// that may take minutes, or the generation of a commit message.
    pub(crate) fn can_stop(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(|t| self.stops.contains_key(t) || self.generations.contains_key(t))
    }

    /// Ends what runs on the active worktree, whichever of the two it is.
    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        match self.target.clone() {
            Some(target) if self.generations.contains_key(&target) => {
                self.stop_generation(&target, cx)
            }
            _ => self.stop_mutation(),
        }
    }

    /// Ends the mutation running on the active worktree. Git is killed mid-command, so it
    /// reports an unknown outcome and the panel asks to verify the result.
    pub(crate) fn stop_mutation(&self) {
        if let Some(stop) = self.target.as_ref().and_then(|t| self.stops.get(t)) {
            tracing::info!("source control mutation stopped by the user");
            stop.cancel();
        }
    }

    pub fn is_busy(&self) -> bool {
        self.target.as_ref().is_some_and(|t| self.is_busy_at(t))
    }
    pub(crate) fn is_busy_at(&self, target: &Target) -> bool {
        self.operations.contains_key(target)
            || self.unverified.contains(target)
            || self.preparing.contains(target)
    }
    pub(crate) fn is_generating(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(|t| self.generations.contains_key(t))
    }
    pub fn draft(&self, target: &Target) -> &str {
        self.drafts
            .get(target)
            .map(String::as_str)
            .unwrap_or_default()
    }
    pub fn set_draft(&mut self, target: Target, message: String, cx: &mut Context<Self>) {
        if self.generations.contains_key(&target) {
            return;
        }
        if self.draft(&target) != message {
            self.drafts.insert(target, message);
            cx.notify();
        }
    }

    pub fn activate(&mut self, target: Target, cx: &mut Context<Self>) {
        cx.emit(GitEvent::Activate(target));
    }
    pub fn terminal_at(&self, target: Target, cx: &mut Context<Self>) {
        cx.emit(GitEvent::Terminal(target));
    }
    pub fn activate_path(
        &self,
        host: &hive_core::host::Host,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = target_for_worktree(&self.projects.read(cx).items, host, path) {
            cx.emit(GitEvent::Activate(target));
        }
    }
    pub fn set_diff_visible(&mut self, id: EntityId, target: Option<Target>) {
        if let Some(target) = target {
            self.visible_diffs.insert(id, target);
        } else {
            self.visible_diffs.remove(&id);
        }
        self.sync_diff_visibility();
    }
    fn sync_diff_visibility(&mut self) {
        self.diff_visible = self
            .visible_diffs
            .values()
            .any(|t| self.target.as_ref() == Some(t));
    }

    pub(crate) fn prepare_error_draft(&self, target: Target, error: &str, cx: &mut Context<Self>) {
        let agent = crate::app::AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .default_cli_agent();
        let prompt = hive_core::agent::draft::git_error(&target.path, error);
        cx.emit(GitEvent::AgentDraft(target, agent, prompt));
    }
    /// Opens the review of `file`; an unmerged file has no diff and opens its resolver.
    pub fn open_diff(&self, file: &FileChange, source: DiffSource, cx: &mut Context<Self>) {
        if file.conflict.is_some() {
            return self.open_conflict(&file.path, cx);
        }
        if let Some(target) = &self.target {
            cx.emit(GitEvent::OpenDiff(DiffRequest::for_file(
                target, file, source,
            )));
        }
    }

    pub fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.has_no_repository() {
            return;
        }
        if self.loading || self.is_running() {
            self.pending_refresh = Some(self.pending_refresh.unwrap_or(false) || force);
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        let old_head = self
            .status
            .as_ref()
            .map(|s| (s.oid.clone(), s.branch.clone(), s.upstream.clone()));
        self.loading = true;
        self.refresh_generation += 1;
        let generation = self.refresh_generation;
        let with_stats = self.panel_visible || self.diff_visible;
        let previous = self.status.clone();
        let known_operation = self.operation();
        let known_context = self.operation_context.clone();
        self._refresh = Some(cx.spawn(async move |this, cx| {
            let query_target = target.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let t = &query_target;
                    let status = if with_stats {
                        git::status::read_with_stats(&t.host, &t.path)?
                    } else {
                        git::status::read(&t.host, &t.path)?
                    };
                    let metadata = if force
                        || old_head
                            != Some((
                                status.oid.clone(),
                                status.branch.clone(),
                                status.upstream.clone(),
                            )) {
                        let branches = git::branches::list(&t.host, &t.path)?;
                        let base = git::branches::default_base(&t.host, &t.path)?;
                        let remotes = git::changes::remotes(&t.host, &t.path)?;
                        let upstream = status
                            .branch
                            .as_deref()
                            .map(|b| git::changes::upstream_remote(&t.host, &t.path, b))
                            .transpose()?
                            .flatten();
                        Some((branches, base, remotes, upstream))
                    } else {
                        None
                    };
                    let operation_context = if conflicts::inspects_operation(
                        force,
                        previous.as_deref(),
                        &status,
                        known_operation,
                    ) {
                        // The file list is still worth showing when only this probe fails.
                        git::conflicts::operation_context(&t.host, &t.path).unwrap_or_else(
                            |error| {
                                tracing::warn!(path = ?t.path, %error, "operation probe failed");
                                known_context
                            },
                        )
                    } else {
                        None
                    };
                    // Compare the large file lists here and share the old snapshot on an unchanged poll.
                    let (status, changed) = match previous {
                        Some(old) if *old == status => (old, false),
                        _ => (status.into(), true),
                    };
                    Ok::<_, git::GitError>((status, changed, metadata, operation_context))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target.as_ref() != Some(&target) || this.refresh_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((status, changed, metadata, operation_context)) => {
                        this.repository = Repository::Available;
                        let operation_changed = this.operation_context != operation_context;
                        this.operation_context = operation_context;
                        let head_changed = this.status.as_ref().is_none_or(|s| s.oid != status.oid);
                        let branch_changed = this
                            .status
                            .as_ref()
                            .is_some_and(|s| s.branch != status.branch);
                        this.status = Some(status);
                        if let Some((branches, base, remotes, upstream)) = metadata {
                            this.base = review::resolve_base(this.base.take(), base, &branches);
                            this.branches = branches;
                            this.remotes = remotes;
                            this.upstream_remote = upstream;
                            if this
                                .remote
                                .as_ref()
                                .is_none_or(|r| !this.remotes.contains(r))
                            {
                                this.remote = this.upstream_remote.clone().or_else(|| {
                                    (this.remotes.len() == 1).then(|| this.remotes[0].clone())
                                });
                            }
                        }
                        cx.emit(GitEvent::Refreshed {
                            target: target.clone(),
                            changed: changed || force,
                        });
                        if branch_changed {
                            this.projects.update(cx, |p, cx| p.rescan(cx)).detach();
                        }
                        if (head_changed || force) && with_stats {
                            this.load_review(false, cx);
                        }
                        if changed || force || head_changed || operation_changed {
                            cx.notify();
                        }
                    }
                    Err(error) if error.is_not_repository() => this.stop_repository(cx),
                    Err(error) => {
                        if this.status.is_none() {
                            this.repository = Repository::Unreadable;
                        }
                        this.report(&target, error, cx);
                    }
                }
                if let Some(force) = this.pending_refresh.take() {
                    this.refresh(force, cx);
                }
            });
        }));
    }

    fn report(&mut self, target: &Target, error: git::GitError, cx: &mut Context<Self>) {
        tracing::error!(kind = error.log_kind(), "source control failed");
        self.report_message(target, error.to_string(), cx);
    }

    /// Shows `message` as what failed on `target`, for a step that is not a mutation run
    /// through [`Git::perform`]: a read made for a confirmation, or a request to the hosting
    /// service.
    pub(crate) fn report_message(
        &mut self,
        target: &Target,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.failures.insert(target.clone(), message.clone());
        if self.target.as_ref() == Some(target) {
            self.error = Some(message);
            cx.notify();
        }
    }

    /// What failed last on `target`, also while another worktree is on screen.
    pub(crate) fn failure(&self, target: &Target) -> Option<&str> {
        self.failures.get(target).map(String::as_str)
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.needs_verification() {
            return;
        }
        if let Some(target) = &self.target {
            self.failures.remove(target);
        }
        if self.error.take().is_some() {
            cx.notify();
        }
    }
}

fn target_for_worktree(
    projects: &[hive_core::projects::Project],
    host: &hive_core::host::Host,
    path: &std::path::Path,
) -> Option<Target> {
    let project = projects
        .iter()
        .find(|p| p.host == *host && p.worktrees.iter().any(|w| w.path == path))?;
    Some(Target {
        project: project.path.clone(),
        path: path.to_path_buf(),
        host: project.host.clone(),
    })
}

#[cfg(test)]
pub(in crate::state) mod tests {
    use super::{Git, Repository};
    use crate::state::{projects::Projects, store::Store};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext, Entity, TestAppContext};
    use hive_core::{git::status::Status, host::Host, projects::Target, state::StateError};

    /// An empty repository in its own temporary directory, ready for commits.
    pub(in crate::state) fn repository(name: &str) -> std::path::PathBuf {
        let repo = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();
        hive_core::git::testing::init(&repo);
        repo
    }

    /// `Git` over a project list whose store never touches the disk.
    pub(in crate::state) fn source_control(
        cx: &mut TestAppContext,
    ) -> (Entity<Projects>, Entity<Git>) {
        let store = cx.new(|cx| {
            Store::new(
                Err(StateError::Io {
                    operation: "test",
                    path: "/unused".into(),
                    source: std::io::Error::other("persistence disabled for test"),
                }),
                hive_core::state::Access::Held,
                cx,
            )
        });
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let git = cx.new(|cx| Git::new(projects.clone(), cx));
        (projects, git)
    }

    #[gpui::test]
    fn removal_stops_draft_generation_but_keeps_interrupted_write_guidance(
        cx: &mut TestAppContext,
    ) {
        let (projects, git) = source_control(cx);
        cx.run_until_parked();
        let target = |path: &str| Target {
            host: Host::Local,
            project: "/unused".into(),
            path: path.into(),
        };
        let writing = target("/unused/writing");
        let generating = target("/unused/generating");
        git.update(cx, |git, _| {
            git.unverified.insert(writing.clone());
            git.failures
                .insert(writing.clone(), "Verify the push".into());
            git.generations
                .insert(generating.clone(), Default::default());
            git.operations
                .insert(generating.clone(), gpui::Task::ready(()));
            git.drafts.insert(generating.clone(), "old draft".into());
        });
        projects.update(cx, |_, cx| {
            for target in [writing.clone(), generating.clone()] {
                cx.emit(super::WorktreeRemoved {
                    target,
                    last_owner: true,
                });
            }
        });
        git.read_with(cx, |git, _| {
            assert!(git.is_busy_at(&writing));
            assert_eq!(git.failures[&writing], "Verify the push");
            assert!(!git.is_busy_at(&generating));
            assert!(!git.generations.contains_key(&generating));
            assert!(git.draft(&generating).is_empty());
        });
    }

    #[gpui::test]
    fn finished_worktrees_release_their_mutation_tasks(cx: &mut TestAppContext) {
        let (_, git) = source_control(cx);
        git.update(cx, |git, cx| {
            for i in 0..128 {
                let target = Target {
                    host: Host::Local,
                    project: "/unused".into(),
                    path: format!("/unused/{i}").into(),
                };
                // Empty staging completes without spawning Git.
                git.perform_at(target, hive_core::git::changes::Action::Stage(vec![]), cx);
            }
            assert_eq!(git.operations.len(), 128);
        });
        cx.run_until_parked();
        git.read_with(cx, |git, _| assert_eq!(git.operations.len(), 0));
    }

    #[gpui::test]
    fn absent_repository_stops_queries_and_preserves_drafts(cx: &mut TestAppContext) {
        let (_, git) = source_control(cx);
        git.update(cx, |git, cx| {
            let target = Target {
                host: Host::Local,
                project: "/unused".into(),
                path: "/unused".into(),
            };
            git.target = Some(target.clone());
            git.repository = Repository::Available;
            git.status = Some(Status::default().into());
            git.error = Some("old failure".into());
            git.drafts.insert(target.clone(), "keep draft".into());
            git.pending_refresh = Some(true);
            git.start_poll(cx);
            assert!(git._poll.is_some());

            git.stop_repository(cx);
            assert!(git.has_no_repository());
            assert!(git._poll.is_none());
            assert!(git.pending_refresh.is_none());
            assert!(git.status.is_none());
            assert!(git.error.is_none());
            assert_eq!(git.draft(&target), "keep draft");
            let generation = git.refresh_generation;
            git.refresh(false, cx);
            git.refresh(true, cx);
            git.start_poll(cx);
            assert_eq!(git.refresh_generation, generation);
            assert!(git._refresh.is_none());
            assert!(git._poll.is_none());

            // Clearing the selection resets absence and leaves no polling task.
            git.sync_target(cx);
            assert!(!git.has_no_repository());
            assert!(git.target.is_none());
            assert!(git._poll.is_none());
            git.target = Some(target);
            git.start_poll(cx);
            assert!(git._poll.is_some());
            git._poll = None;
        });
    }

    #[gpui::test]
    fn tracking_is_unknown_until_the_shown_worktree_has_a_status(cx: &mut TestAppContext) {
        use super::Tracking;

        let (_, git) = source_control(cx);
        let worktree = |path: &str| Target {
            host: Host::Local,
            project: "/project".into(),
            path: path.into(),
        };
        let (shown, hidden) = (worktree("/project"), worktree("/worktree"));
        git.update(cx, |git, _| {
            assert_eq!(git.tracking(None), Tracking::Unknown);
            git.target = Some(shown.clone());
            // Selected a moment ago: the status has not been read yet.
            assert_eq!(git.tracking(Some(&shown)), Tracking::Unknown);
            git.status = Some(Status::default().into());
            assert_eq!(
                git.tracking(Some(&shown)),
                Tracking::Status(&Status::default())
            );
            assert_eq!(git.tracking(Some(&hidden)), Tracking::Unknown);
            git.status = None;
            git.repository = Repository::Absent;
            assert_eq!(git.tracking(Some(&shown)), Tracking::NoRepository);
            assert_eq!(git.tracking(Some(&hidden)), Tracking::Unknown);
        });
    }

    #[gpui::test]
    fn a_failed_first_status_read_says_the_files_are_unreadable(cx: &mut TestAppContext) {
        use super::Tracking;

        let (_, git) = source_control(cx);
        // Git cannot start in a folder that does not exist, which is not "no repository".
        let missing = std::env::temp_dir().join(format!("hive-git-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        let target = Target {
            host: Host::Local,
            project: missing.clone(),
            path: missing,
        };
        // The empty project list settles first; its notification would clear the target.
        cx.run_until_parked();
        git.update(cx, |git, cx| {
            git.target = Some(target.clone());
            git.refresh(false, cx);
            assert_eq!(git.tracking(Some(&target)), Tracking::Unknown);
        });
        cx.run_until_parked();
        git.update(cx, |git, _| {
            assert!(!git.has_no_repository());
            assert!(git.error.is_some());
            assert_eq!(git.tracking(Some(&target)), Tracking::Unreadable);

            // A status read earlier outlives a later failure.
            git.status = Some(Status::default().into());
            assert_eq!(
                git.tracking(Some(&target)),
                Tracking::Status(&Status::default())
            );
        });
    }

    #[gpui::test]
    fn review_choices_stay_with_their_worktree(cx: &mut TestAppContext) {
        use super::Section;
        use hive_core::git::history::Commit;
        use hive_core::projects::{Head, Project, Worktree};

        let (projects, git) = source_control(cx);
        let (first, second) = ("/unused/project", "/unused/worktree");
        projects.update(cx, |projects, _| {
            projects.items = vec![Project {
                name: "project".into(),
                path: first.into(),
                host: Host::Local,
                filter: Default::default(),
                identity: Default::default(),
                worktrees: [first, second]
                    .into_iter()
                    .map(|path| Worktree {
                        path: path.into(),
                        head: Head::Branch("main".into()),
                    })
                    .collect(),
            }];
        });
        // Selecting notifies `Projects`; `Git` follows through its own observer.
        let select = |path: &'static str, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.select(
                    &Host::Local,
                    std::path::Path::new(first),
                    Some(std::path::Path::new(path)),
                    cx,
                )
            });
        };
        let commit = Commit {
            oid: "0123456789abcdef".into(),
            subject: "subject".into(),
            author: "author".into(),
            date: "2026-11-17T00:00:00Z".into(),
        };

        select(first, cx);
        git.update(cx, |git, _| {
            assert_eq!(
                git.target.as_ref().map(|t| t.path.as_path()),
                Some(first.as_ref())
            );
            git.section = Section::History;
            git.base = Some("refs/heads/release".into());
            git.selected_commit = Some(commit.clone());
        });

        select(second, cx);
        git.update(cx, |git, _| {
            assert_eq!(git.section, Section::Changes);
            assert_eq!(git.base, None);
            assert_eq!(git.selected_commit, None);
            git.section = Section::Compare;
        });

        select(first, cx);
        git.read_with(cx, |git, _| {
            assert_eq!(git.section, Section::History);
            assert_eq!(git.base.as_deref(), Some("refs/heads/release"));
            assert_eq!(git.selected_commit, Some(commit));
        });

        select(second, cx);
        git.read_with(cx, |git, _| {
            assert_eq!(git.section, Section::Compare);
            assert_eq!(git.selected_commit, None);
        });
    }

    /// A repository with `a.txt` staged, selected in a fresh `Git`.
    fn staged(name: &str, cx: &mut TestAppContext) -> (std::path::PathBuf, Target, Entity<Git>) {
        use hive_core::git::changes::Action;

        let repo = repository(name);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        let (_, git) = source_control(cx);
        let target = Target {
            host: Host::Local,
            project: repo.clone(),
            path: repo.clone(),
        };
        git.update(cx, |git, cx| {
            git.perform_at(target.clone(), Action::Stage(vec!["a.txt".into()]), cx);
            git.target = Some(target.clone());
            // A local mutation ends at once and offers no Stop.
            assert!(git.is_running());
            assert!(!git.can_stop());
        });
        cx.run_until_parked();
        // The fixture's initial project scan can clear the manually selected target.
        git.update(cx, |git, _| {
            assert!(!git.is_running());
            git.target = Some(target.clone());
        });
        (repo, target, git)
    }

    #[gpui::test]
    fn a_commit_stopped_before_git_started_leaves_nothing_to_verify(cx: &mut TestAppContext) {
        use hive_core::git::changes::Action;

        let (repo, _, git) = staged("hive-git-stop-early", cx);
        git.update(cx, |git, cx| {
            git.perform(Action::Commit("add a".into()), cx);
            assert!(git.can_stop());
            git.stop_mutation();
        });
        cx.run_until_parked();
        git.read_with(cx, |git, _| {
            assert!(!git.is_running());
            assert!(!git.can_stop());
            // Git never ran: the worktree is not held back for an inspection of nothing.
            assert!(!git.needs_verification());
            let error = git.error.as_deref().unwrap_or_default();
            assert!(error.contains("changed nothing"), "{error}");
        });
        let head = hive_core::git::run(&Host::Local, &repo, &["rev-parse", "--verify", "HEAD"]);
        assert!(head.is_err(), "no commit was made");
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[gpui::test]
    fn a_commit_stopped_while_its_hook_runs_frees_the_worktree_and_asks_to_verify(
        cx: &mut TestAppContext,
    ) {
        use hive_core::git::changes::Action;

        let (repo, target, git) = staged("hive-git-stop-midway", cx);
        let started = hive_core::git::testing::stalling_hook(&repo, "pre-commit");
        let stop = git.update(cx, |git, cx| {
            git.perform(Action::Commit("add a".into()), cx);
            assert!(git.can_stop());
            git.stops.get(&target).cloned().expect("a commit can stop")
        });
        // The mutation runs on this thread once the executor is driven, so the stop the user
        // would press comes from another one, as soon as the hook says it is running.
        let presses_stop = std::thread::spawn(move || {
            started
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("the hook runs");
            stop.cancel();
        });
        cx.run_until_parked();
        presses_stop.join().unwrap();
        git.read_with(cx, |git, _| {
            assert!(!git.is_running());
            assert!(!git.can_stop());
            assert!(git.needs_verification());
        });
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[gpui::test]
    fn an_interrupted_sync_can_be_verified_and_acknowledged_mid_rebase(cx: &mut TestAppContext) {
        use hive_core::git::changes::Action;

        let repo = repository("hive-git-verify-rebase");
        let run = |args: &[&str]| hive_core::git::run(&Host::Local, &repo, args);
        let commit = |content: &str| {
            std::fs::write(repo.join("a.txt"), content).unwrap();
            run(&["commit", "-am", "change"]).unwrap();
        };
        std::fs::write(repo.join("a.txt"), "base\n").unwrap();
        run(&["add", "a.txt"]).unwrap();
        run(&["commit", "-m", "base"]).unwrap();
        run(&["switch", "-c", "other"]).unwrap();
        commit("theirs\n");
        run(&["switch", "main"]).unwrap();
        commit("ours\n");
        // What a sync stopped during its replay leaves: a paused rebase and a detached HEAD.
        assert!(run(&["rebase", "other"]).is_err());

        let (_, git) = source_control(cx);
        let target = Target {
            host: Host::Local,
            project: repo.clone(),
            path: repo.clone(),
        };
        let sync = Action::Sync {
            remote: "origin".into(),
        };
        // The empty project list settles first; its notification would clear the target.
        cx.run_until_parked();
        git.update(cx, |git, cx| {
            git.target = Some(target.clone());
            git.unverified.insert(target.clone());
            git.interrupted_actions.insert(target.clone(), Some(sync));
            // Quarantined: not even Abort may run before the result is inspected.
            git.perform(Action::AbortOperation, cx);
            assert!(!git.is_running());
            git.verify_result(cx);
        });
        cx.run_until_parked();
        git.update(cx, |git, cx| {
            let report = git.error.clone().unwrap_or_default();
            assert!(git.result_inspected(), "{report}");
            assert!(git.operations.is_empty());
            assert!(report.contains("A rebase is unfinished"), "{report}");
            git.acknowledge_outcome(cx);
            assert!(!git.needs_verification());
            git.perform(Action::AbortOperation, cx);
            assert!(git.is_running());
        });
        cx.run_until_parked();
        assert_eq!(run(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(), "main");
        assert!(run(&["rev-parse", "--verify", "--quiet", "REBASE_HEAD"]).is_err());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn worktree_lookup_matches_both_host_and_path() {
        use hive_core::projects::{Head, Project, Worktree};
        use std::path::{Path, PathBuf};

        let project = |host: Host| Project {
            name: "app".into(),
            path: PathBuf::from("/srv/app"),
            host,
            identity: Default::default(),
            filter: Default::default(),
            worktrees: vec![Worktree {
                path: PathBuf::from("/srv/app-worktrees/task"),
                head: Head::Branch("task".into()),
            }],
        };
        let first = Host::Ssh {
            target: "first".into(),
        };
        let second = Host::Ssh {
            target: "second".into(),
        };
        let projects = [project(first), project(second.clone())];
        let found =
            super::target_for_worktree(&projects, &second, Path::new("/srv/app-worktrees/task"));
        assert_eq!(
            found,
            Some(Target {
                host: second,
                project: "/srv/app".into(),
                path: "/srv/app-worktrees/task".into(),
            })
        );
        assert_eq!(
            super::target_for_worktree(
                &projects,
                &Host::Local,
                Path::new("/srv/app-worktrees/task")
            ),
            None
        );
    }
}

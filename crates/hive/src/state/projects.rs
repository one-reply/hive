use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::*;
use hive_core::host::Host;
use hive_core::projects::{self, Project, Target, Worktree};
use hive_core::state::ProjectRef;
use hive_core::worktree::{self, Removal, WorktreeError};

use super::store::Store;
use hive_core::agent::launch::Launch;
use hive_core::git::pull_request::task;

mod creating;

pub(crate) use hive_core::state::workspace::Selection;

/// Where a new worktree starts.
pub enum Origin {
    /// On a new branch off this base; an empty one takes the repository's default.
    Base(String),
    /// On the branch of a pull or merge request.
    Request(task::RequestHead),
}

impl From<String> for Origin {
    fn from(base: String) -> Self {
        Self::Base(base)
    }
}

/// Scanned projects (git worktrees etc.), the current selection and worktree lifecycle.
/// Rescans whenever the [`Store`]'s project list changes and after creating/removing a worktree.
pub struct Projects {
    pub(crate) errors: HashMap<(Host, PathBuf), String>,
    pub items: Vec<Project>,
    selected: Option<Selection>,
    pending_selection: Option<Selection>,
    scan_generation: u64,
    /// Worktree paths with an open terminal: the sidebar lights their status dot.
    active: HashSet<(Host, PathBuf)>,
    /// The worktrees being created.
    creating: creating::Creations,
    store: Entity<Store>,
    _store_observer: Subscription,
}

/// A scan confirmed that a previously listed checkout is gone.
pub(crate) struct WorktreeRemoved {
    pub target: Target,
    /// Another registered project may still list the same linked worktree.
    pub last_owner: bool,
}

impl EventEmitter<WorktreeRemoved> for Projects {}

impl Projects {
    /// The settings in effect, for state that follows a project but obeys a preference.
    pub(crate) fn settings<'a>(&self, cx: &'a App) -> &'a hive_core::settings::Settings {
        &self.store.read(cx).state.settings
    }

    pub fn new(store: &Entity<Store>, cx: &mut Context<Self>) -> Self {
        let mut previous = store.read(cx).state.projects.clone();
        let observer = cx.observe(store, move |this, store, cx| {
            let current = &store.read(cx).state.projects;
            if *current == previous {
                return;
            }
            let rescan = current.len() != previous.len()
                || current
                    .iter()
                    .zip(&previous)
                    .any(|(a, b)| !a.has_same_scan_settings(b));
            previous.clone_from(current);
            if rescan {
                this.rescan(cx).detach();
            } else if sync_identities(&mut this.items, &previous) {
                cx.notify();
            }
        });
        let mut this = Self {
            errors: HashMap::new(),
            items: vec![],
            selected: None,
            pending_selection: store.read(cx).state.workspace.selection.clone(),
            scan_generation: 0,
            active: HashSet::new(),
            creating: creating::Creations::default(),
            store: store.clone(),
            _store_observer: observer,
        };
        this.rescan(cx).detach();
        this
    }

    pub fn select(
        &mut self,
        host: &Host,
        project: &Path,
        worktree: Option<&Path>,
        cx: &mut Context<Self>,
    ) {
        if self.is_selected(host, project, worktree) {
            return;
        }
        self.pending_selection = None;
        self.selected = Some(Selection {
            host: host.clone(),
            project: project.to_path_buf(),
            worktree: worktree.map(Path::to_path_buf),
        });
        self.save_selection(cx);
        cx.notify();
    }

    /// Keeps the current worktree when active; otherwise selects the project's primary worktree.
    pub(crate) fn select_project(&mut self, host: &Host, path: &Path, cx: &mut Context<Self>) {
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| selected.host == *host && selected.project == path)
        {
            return;
        }
        let Some(project) = self.project(host, path) else {
            return;
        };
        let worktree = project
            .worktrees
            .first()
            .map(|worktree| worktree.path.clone());
        self.select(host, path, worktree.as_deref(), cx);
    }

    fn save_selection(&self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.set_selection(self.selected.clone(), cx)
        });
    }

    pub fn selection(&self) -> Option<(&Project, Option<&Worktree>)> {
        let selected = self.selected.as_ref()?;
        let project = self.project(&selected.host, &selected.project)?;
        let worktree = selected
            .worktree
            .as_ref()
            .and_then(|path| project.worktrees.iter().find(|w| &w.path == path));
        Some((project, worktree))
    }

    /// What the selection points at, by the one rule in [`Target::of`].
    pub fn target(&self) -> Option<Target> {
        let selected = self.selected.as_ref()?;
        let project = self.project(&selected.host, &selected.project)?;
        Some(Target {
            host: project.host.clone(),
            project: project.path.clone(),
            path: selected
                .worktree
                .clone()
                .unwrap_or_else(|| project.path.clone()),
        })
    }

    /// Whether `target` is still a checkout of a listed project. Per-worktree state of
    /// anything else can be dropped.
    pub(crate) fn contains_target(&self, target: &Target) -> bool {
        contains_target(&self.items, target)
    }

    pub fn is_selected(&self, host: &Host, project: &Path, worktree: Option<&Path>) -> bool {
        self.selected.as_ref().is_some_and(|s| {
            s.host == *host && s.project == project && s.worktree.as_deref() == worktree
        })
    }

    pub fn is_active(&self, host: &Host, worktree: &Path) -> bool {
        self.active
            .contains(&(host.clone(), worktree.to_path_buf()))
    }

    /// Replaces the set of worktrees that have an open terminal.
    pub fn set_active(&mut self, paths: HashSet<(Host, PathBuf)>, cx: &mut Context<Self>) {
        if self.active != paths {
            self.active = paths;
            cx.notify();
        }
    }

    pub fn creating_count(&self, host: &Host, project: &Path) -> usize {
        self.creating.count(host, project)
    }

    /// Ends Git for the worktrees `project` is creating. [`Self::create_worktree`] then
    /// reports that the worktree may be partly there.
    pub(crate) fn stop_creating(&self, host: &Host, project: &Path) {
        tracing::info!(?project, "worktree creation stopped by the user");
        self.creating.stop(host, project);
    }

    pub(crate) fn bases(
        &self,
        host: &Host,
        project: &Path,
        cx: &App,
    ) -> Task<Result<Vec<String>, String>> {
        let project = self.project(host, project).cloned();
        cx.background_executor().spawn(async move {
            let project = project.ok_or("Project is no longer available")?;
            hive_core::git::branches::list(&project.host, &project.path)
                .map(|branches| branches.into_iter().map(|branch| branch.name).collect())
                .map_err(|error| error.to_string())
        })
    }

    /// Reads the issue or pull / merge request at `link` with the CLI on the project's host.
    pub(crate) fn task_source(
        &self,
        host: &Host,
        project: &Path,
        link: task::Link,
        cx: &App,
    ) -> Task<Result<task::Source, String>> {
        let project = self.project(host, project).cloned();
        cx.background_executor().spawn(async move {
            let project = project.ok_or("Project is no longer available")?;
            task::fetch(&project.host, &project.path, &link).map_err(|error| error.to_string())
        })
    }

    /// Creates a worktree (generated name when `name` is blank), copies the ignored files the
    /// project's `.worktreeinclude` names into a local one, rescans and returns its path.
    pub fn create_worktree(
        &mut self,
        host: &Host,
        project: &Path,
        name: String,
        origin: impl Into<Origin>,
        launch: Option<Launch>,
        cx: &mut Context<Self>,
    ) -> Task<Result<PathBuf, String>> {
        let Some(project) = self.project(host, project).cloned() else {
            return Task::ready(Err("Project is no longer available".into()));
        };
        let origin = origin.into();
        let stop = self.creating.begin(&project.host, &project.path);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let created = cx
                .background_executor()
                .spawn({
                    let launch = launch.clone();
                    let stop = stop.clone();
                    async move {
                        if let Some(launch) = launch {
                            launch
                                .check_task()
                                .and_then(|()| launch.check_executable(&project.host))
                                .map_err(|error| error.to_string())?;
                        }
                        let created = match &origin {
                            Origin::Base(base) => {
                                worktree::create(&project, Some(&name), Some(base), &stop)
                            }
                            Origin::Request(head) => {
                                worktree::create_for_request(&project, Some(&name), head, &stop)
                            }
                        }
                        .map_err(creating::failure)?;
                        // shortcut: `.worktreeinclude` is copied with local file I/O; copy over
                        // the host when SSH projects ask for it.
                        if project.host.is_local() {
                            worktree::copy_included(&project.path, &created.path, &stop)
                                .map_err(|error| creating::copy_failure(&created.path, &error))?;
                        }
                        Ok(created)
                    }
                })
                .await;
            let rescan = this.update(cx, |this, cx| {
                this.creating.finish(&stop);
                this.rescan(cx)
            });
            if let Ok(rescan) = rescan {
                rescan.await;
            }
            created.map(|worktree| worktree.path)
        })
    }

    /// Removes a worktree and its folder (see [`worktree::remove`]), then rescans.
    pub fn delete_worktree(
        &mut self,
        host: &Host,
        project: &Path,
        worktree: &Path,
        removal: Removal,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), WorktreeError>> {
        let Some(project) = self.project(host, project).cloned() else {
            return Task::ready(Ok(()));
        };
        let Some(worktree) = project
            .worktrees
            .iter()
            .find(|w| w.path == worktree)
            .cloned()
        else {
            return Task::ready(Ok(()));
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { worktree::remove(&project, &worktree, removal) })
                .await;
            // An SSH failure may arrive after removal; inspect before offering another action.
            if let Ok(rescan) = this.update(cx, |this, cx| this.rescan(cx)) {
                rescan.await;
            }
            result
        })
    }

    pub(crate) fn project(&self, host: &Host, path: &Path) -> Option<&Project> {
        self.items
            .iter()
            .find(|p| p.host == *host && p.path == path)
    }

    /// The open project that is, or holds the worktree, `path` on `host`.
    pub(crate) fn owner(&self, host: &Host, path: &Path) -> Option<&Project> {
        self.items.iter().find(|project| {
            project.host == *host
                && (project.path == path
                    || project
                        .worktrees
                        .iter()
                        .any(|worktree| worktree.path == path))
        })
    }

    pub(crate) fn rescan(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.scan_generation += 1;
        let generation = self.scan_generation;
        let refs = self.store.read(cx).state.projects.clone();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move {
                    refs.into_iter()
                        .map(|reference| {
                            let result =
                                projects::scan(&reference).map_err(|error| error.to_string());
                            (reference, result)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                if generation != this.scan_generation {
                    return;
                }
                let (mut items, errors) = merge_scans(&this.items, items);
                let removed = removed_targets(&this.items, &items);
                // The picker can change identity while this scan is in flight.
                sync_identities(&mut items, &this.store.read(cx).state.projects);
                let retained_selection = this
                    .pending_selection
                    .as_ref()
                    .or(this.selected.as_ref())
                    .filter(|s| errors.contains_key(&(s.host.clone(), s.project.clone())))
                    .cloned();
                this.errors = errors;
                if apply_scan(
                    this.scan_generation,
                    generation,
                    &mut this.items,
                    &mut this.selected,
                    &mut this.pending_selection,
                    items,
                ) {
                    if let Some(selection) = retained_selection {
                        this.selected = Some(selection);
                    }
                    this.save_selection(cx);
                    cx.notify();
                    if !removed.is_empty() {
                        // The selection change notifies Git, which in turn parks the old
                        // panel's filters. Deliver removals after those notifications.
                        let projects = cx.entity();
                        cx.defer(move |cx| {
                            projects.update(cx, |_, cx| {
                                for event in removed {
                                    cx.emit(event);
                                }
                            })
                        });
                    }
                }
            })
            .ok();
        })
    }
}

fn sync_identities(items: &mut [Project], refs: &[ProjectRef]) -> bool {
    let mut changed = false;
    for (index, project) in items.iter_mut().enumerate() {
        // The order only differs while a scan for an added, moved or removed project is pending.
        let same_folder = |r: &&ProjectRef| r.host == project.host && r.path == project.path;
        if let Some(reference) = refs
            .get(index)
            .filter(same_folder)
            .or_else(|| refs.iter().find(same_folder))
            && reference.identity != project.identity
        {
            *project = Project {
                worktrees: std::mem::take(&mut project.worktrees),
                ..Project::from(reference)
            };
            changed = true;
        }
    }
    changed
}

fn merge_scans(
    previous: &[Project],
    scanned: Vec<(hive_core::state::ProjectRef, Result<Project, String>)>,
) -> (Vec<Project>, HashMap<(Host, PathBuf), String>) {
    let mut errors = HashMap::new();
    let items = scanned.into_iter().map(|(reference, result)| match result {
        Ok(project) => project,
        Err(error) => {
            tracing::warn!(host = ?reference.host, path = ?reference.path, %error, "project scan failed; retaining worktrees");
            errors.insert((reference.host.clone(), reference.path.clone()), error);
            let mut project = Project::from(&reference);
            if let Some(old) = previous.iter().find(|old| old.host == reference.host && old.path == reference.path) {
                project.worktrees.clone_from(&old.worktrees);
            }
            project
        }
    }).collect();
    (items, errors)
}

/// Failed scans already carry their previous worktrees forward.
fn removed_targets(previous: &[Project], current: &[Project]) -> Vec<WorktreeRemoved> {
    fn checkouts(items: &[Project]) -> impl Iterator<Item = (&Host, &Path, &Path)> {
        items.iter().flat_map(|project| {
            let root = project.path.as_path();
            let paths = project
                .worktrees
                .iter()
                .map(|w| w.path.as_path())
                .filter(move |path| *path != root);
            std::iter::once(root)
                .chain(paths)
                .map(move |path| (&project.host, root, path))
        })
    }
    let live: HashSet<_> = checkouts(current).collect();
    let missing = checkouts(previous).filter(|key| !live.contains(key));
    let mut missing = missing.peekable();
    if missing.peek().is_none() {
        return Vec::new();
    }
    let owners: HashSet<_> = live.iter().map(|&(host, _, path)| (host, path)).collect();
    missing
        .map(|(host, project, path)| WorktreeRemoved {
            last_owner: !owners.contains(&(host, path)),
            target: Target {
                host: host.clone(),
                project: project.into(),
                path: path.into(),
            },
        })
        .collect()
}

/// Accept a complete scan atomically, before notifying views that may close project tabs.
fn apply_scan(
    current: u64,
    generation: u64,
    items: &mut Vec<Project>,
    selected: &mut Option<Selection>,
    pending: &mut Option<Selection>,
    scanned: Vec<Project>,
) -> bool {
    if generation != current {
        return false;
    }
    *items = scanned;
    *selected = pending
        .take()
        .or_else(|| selected.take())
        .and_then(|selection| {
            let project = items.iter().find(|project| {
                project.host == selection.host && project.path == selection.project
            })?;
            let worktree = match selection.worktree {
                Some(path) if project.worktrees.iter().any(|w| w.path == path) => Some(path),
                _ => project
                    .worktrees
                    .first()
                    .map(|primary| primary.path.clone()),
            };
            Some(Selection {
                worktree,
                ..selection
            })
        });
    true
}

/// The project folder itself is a target even when it is not a Git repository and lists
/// no worktrees.
fn contains_target(items: &[Project], target: &Target) -> bool {
    items.iter().any(|project| {
        project.host == target.host
            && project.path == target.project
            && (project.path == target.path
                || project
                    .worktrees
                    .iter()
                    .any(|worktree| worktree.path == target.path))
    })
}

#[cfg(test)]
mod tests {
    use super::{Project, Selection, Target, Worktree, apply_scan, contains_target};
    use gpui_kit as gpui;
    use hive_core::{host::Host, identity::ProjectIdentity, projects::Head, state::WorktreeFilter};

    #[gpui::test]
    fn identity_changes_survive_inflight_scans_without_starting_another(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::state::store::Store;
        use gpui_kit::AppContext as _;
        use hive_core::state::ProjectRef;

        let path =
            std::env::temp_dir().join(format!("hive-project-identity-{}", std::process::id()));
        hive_core::git::testing::init(&path);
        let store = cx.new(Store::with_held_recovery);
        store.update(cx, |store, _| {
            store
                .state
                .projects
                .push(ProjectRef::new(path.clone(), Host::Local));
        });
        let projects = cx.new(|cx| super::Projects::new(&store, cx));
        cx.run_until_parked();

        let generation = projects.update(cx, |projects, cx| {
            projects.rescan(cx).detach();
            projects.scan_generation
        });
        store.update(cx, |store, cx| {
            store.update_identity(
                &Host::Local,
                &path,
                |id| {
                    id.set_color(0x123456);
                    id.set_name("Renamed");
                    id.set_emoji("🐝");
                },
                cx,
            );
        });
        cx.run_until_parked();
        projects.update(cx, |projects, cx| {
            assert_eq!(projects.scan_generation, generation);
            let project = &projects.items[0];
            assert_eq!(project.name, "Renamed");
            assert_eq!(project.identity, store.read(cx).state.projects[0].identity);
            assert_eq!(project.worktrees.len(), 1);
        });

        store.update(cx, |store, cx| {
            store.update_identity(&Host::Local, &path, |id| *id = Default::default(), cx);
        });
        cx.run_until_parked();
        projects.update(cx, |projects, _| {
            assert_eq!(projects.scan_generation, generation);
            assert_eq!(
                projects.items[0].name,
                path.file_name().unwrap().to_string_lossy()
            );
            assert!(projects.items[0].identity.is_default());
        });
        std::fs::remove_dir_all(path).unwrap();
    }

    #[gpui::test]
    fn a_created_worktree_gets_the_ignored_files_worktreeinclude_names(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::state::store::Store;
        use gpui_kit::AppContext as _;
        use hive_core::git::testing;
        use hive_core::state::ProjectRef;

        let scratch = std::env::temp_dir().join(format!(
            "hive-create-worktree-include-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&scratch).unwrap();
        // Git reports resolved paths: /var is /private/var on macOS.
        let scratch = scratch.canonicalize().unwrap();
        let repo = scratch.join("app");
        testing::init(&repo);
        std::fs::write(repo.join(".gitignore"), ".env\nbuild/\n").unwrap();
        std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
        std::fs::write(repo.join(".env"), "TOKEN=local\n").unwrap();
        std::fs::create_dir(repo.join("build")).unwrap();
        std::fs::write(repo.join("build/cache"), "large").unwrap();
        testing::run(&repo, &["add", ".gitignore", ".worktreeinclude"]);
        testing::run(&repo, &["commit", "-q", "-m", "init"]);
        let store = cx.new(Store::with_held_recovery);
        store.update(cx, |store, _| {
            store
                .state
                .projects
                .push(ProjectRef::new(repo.clone(), Host::Local));
        });
        let projects = cx.new(|cx| super::Projects::new(&store, cx));
        cx.run_until_parked();

        let created = projects.update(cx, |projects, cx| {
            projects.create_worktree(
                &Host::Local,
                &repo,
                "helper".into(),
                String::new(),
                None,
                cx,
            )
        });
        let path = cx.foreground_executor().block_test(created).unwrap();
        assert_eq!(path, scratch.join("app-worktrees/helper"));
        assert_eq!(
            std::fs::read_to_string(path.join(".env")).unwrap(),
            "TOKEN=local\n"
        );
        assert!(
            !path.join("build").exists(),
            "only what .worktreeinclude names"
        );
        projects.read_with(cx, |projects, _| {
            let owner = projects.owner(&Host::Local, &path).unwrap();
            assert_eq!(owner.path, repo);
            assert!(projects.owner(&Host::Local, &scratch).is_none());
        });
        std::fs::remove_dir_all(scratch).unwrap();
    }

    #[gpui::test]
    fn project_selection_handles_hosts_folders_and_removed_projects(cx: &mut gpui::TestAppContext) {
        use crate::state::store::Store;
        use gpui_kit::AppContext as _;
        use hive_core::state::StateError;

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
        let projects = cx.new(|cx| super::Projects::new(&store, cx));
        cx.run_until_parked();
        projects.update(cx, |projects, cx| {
            let mut remote = project();
            remote.host = Host::Ssh {
                target: "remote".into(),
            };
            remote.worktrees[0].path = "/remote-primary".into();
            let mut folder = project();
            folder.path = "/folder".into();
            folder.worktrees.clear();
            projects.items = vec![project(), remote.clone(), folder];

            projects.select_project(&Host::Local, "/project".as_ref(), cx);
            projects.select_project(&remote.host, &remote.path, cx);
            assert_eq!(projects.target().unwrap().host, remote.host);
            assert_eq!(
                projects.target().unwrap().path,
                std::path::Path::new("/remote-primary")
            );
            projects.select(
                &remote.host,
                &remote.path,
                Some("/new-worktree".as_ref()),
                cx,
            );
            projects.select_project(&remote.host, &remote.path, cx);
            projects.select_project(&Host::Local, "/removed".as_ref(), cx);
            assert!(projects.is_selected(
                &remote.host,
                &remote.path,
                Some("/new-worktree".as_ref())
            ));

            projects.select_project(&Host::Local, "/folder".as_ref(), cx);
            assert!(projects.is_selected(&Host::Local, "/folder".as_ref(), None));
            assert_eq!(
                projects.target().unwrap().path,
                std::path::Path::new("/folder")
            );
            assert_eq!(store.read(cx).state.workspace.selection, projects.selected);
        });
    }

    #[test]
    fn failed_remote_scan_keeps_only_that_hosts_worktrees() {
        let local = project();
        let mut remote = project();
        remote.host = Host::Ssh {
            target: "home".into(),
        };
        remote.worktrees[1].path = "/remote-worktree".into();
        let reference = hive_core::state::ProjectRef::new(remote.path.clone(), remote.host.clone());
        let (items, errors) = super::merge_scans(
            &[local, remote.clone()],
            vec![(reference, Err("offline".into()))],
        );
        assert!(super::removed_targets(std::slice::from_ref(&remote), &items).is_empty());
        assert_eq!(items[0].host, remote.host);
        assert_eq!(items[0].worktrees[1].path, remote.worktrees[1].path);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn a_successful_scan_only_forgets_deleted_checkouts_on_that_host() {
        let local = project();
        let mut remote = local.clone();
        remote.host = Host::Ssh {
            target: "test".into(),
        };
        let gone = Target::of(&remote, remote.worktrees.last());
        let before = [local.clone(), remote.clone()];
        remote.worktrees.pop();
        let removed = super::removed_targets(&before, &[local, remote]);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].target, gone);
        assert!(removed[0].last_owner);
        assert_eq!(super::removed_targets(&before, &[]).len(), 4);
    }

    #[test]
    fn unregistering_a_linked_project_keeps_shared_checkout_state() {
        let main = project();
        let mut linked = main.clone();
        linked.path = main.worktrees[1].path.clone();
        let previous = [main.clone(), linked.clone()];
        let removed = super::removed_targets(&previous, &[main]);
        assert_eq!(removed.len(), 2);
        for event in removed {
            assert_eq!(event.target.project, linked.path);
            assert!(!event.last_owner);
        }
        let removed = super::removed_targets(&[linked], &[]);
        assert!(removed.iter().all(|event| event.last_owner));
    }

    #[test]
    fn selection_distinguishes_equal_paths_on_different_hosts() {
        let local = project();
        let mut remote = project();
        remote.host = Host::Ssh {
            target: "home".into(),
        };
        remote.worktrees[1].path = "/remote-worktree".into();
        let mut selected = Some(Selection {
            host: remote.host.clone(),
            project: remote.path.clone(),
            worktree: Some("/remote-worktree".into()),
        });
        let mut items = Vec::new();
        assert!(apply_scan(
            1,
            1,
            &mut items,
            &mut selected,
            &mut None,
            vec![local, remote]
        ));
        assert_eq!(
            selected.unwrap().worktree.unwrap(),
            std::path::Path::new("/remote-worktree")
        );
    }

    #[test]
    fn a_target_exists_while_its_project_lists_the_checkout() {
        let items = vec![project()];
        let target = |project: &str, path: &str| Target {
            host: Host::Local,
            project: project.into(),
            path: path.into(),
        };
        assert!(contains_target(&items, &target("/project", "/project")));
        assert!(contains_target(
            &items,
            &target("/project", "/new-worktree")
        ));
        assert!(!contains_target(&items, &target("/project", "/removed")));
        assert!(!contains_target(&items, &target("/other", "/new-worktree")));
        let remote = Target {
            host: Host::Ssh {
                target: "home".into(),
            },
            ..target("/project", "/project")
        };
        assert!(!contains_target(&items, &remote));
        assert!(!contains_target(&[], &target("/project", "/project")));
    }

    #[test]
    fn a_plain_folder_project_is_its_own_target() {
        let mut folder = project();
        folder.worktrees.clear();
        let target = Target {
            host: Host::Local,
            project: "/project".into(),
            path: "/project".into(),
        };
        assert!(contains_target(&[folder], &target));
    }

    fn project() -> Project {
        Project {
            name: "project".into(),
            path: "/project".into(),
            host: Host::Local,
            filter: WorktreeFilter::All,
            identity: ProjectIdentity::default(),
            worktrees: vec!["/project", "/new-worktree"]
                .into_iter()
                .map(|path| Worktree {
                    path: path.into(),
                    head: Head::Branch("main".into()),
                })
                .collect(),
        }
    }

    #[test]
    fn delayed_scan_cannot_change_projects_selection_or_consume_created_worktree() {
        let mut items = vec![project()];
        let selected_worktree = Selection {
            host: Host::Local,
            project: "/project".into(),
            worktree: Some("/project".into()),
        };
        let created = Selection {
            host: Host::Local,
            project: "/project".into(),
            worktree: Some("/new-worktree".into()),
        };
        let mut selected = Some(selected_worktree.clone());
        let mut pending = Some(created.clone());
        assert!(!apply_scan(
            3,
            2,
            &mut items,
            &mut selected,
            &mut pending,
            vec![]
        ));
        assert_eq!(selected, Some(selected_worktree));
        assert_eq!(pending, Some(created.clone()));
        assert_eq!(items.len(), 1);
        assert!(apply_scan(
            3,
            3,
            &mut items,
            &mut selected,
            &mut pending,
            vec![project()]
        ));
        assert_eq!(selected, Some(created.clone()));
        assert!(pending.is_none());
        // The oldest scan completes last, reporting that every project was removed.
        assert!(!apply_scan(
            3,
            1,
            &mut items,
            &mut selected,
            &mut pending,
            vec![]
        ));
        assert_eq!(selected, Some(created));
        assert_eq!(items[0].worktrees.len(), 2);
    }

    #[test]
    fn saved_selection_is_restored_and_missing_worktrees_fall_back_to_primary() {
        let mut items = Vec::new();
        let mut selected = None;
        let mut pending = Some(Selection {
            host: Host::Local,
            project: "/project".into(),
            worktree: Some("/new-worktree".into()),
        });
        assert!(apply_scan(
            1,
            1,
            &mut items,
            &mut selected,
            &mut pending,
            vec![project()]
        ));
        assert_eq!(
            selected.as_ref().unwrap().worktree.as_deref(),
            Some(std::path::Path::new("/new-worktree"))
        );
        pending = Some(Selection {
            host: Host::Local,
            project: "/project".into(),
            worktree: Some("/removed".into()),
        });
        apply_scan(
            2,
            2,
            &mut items,
            &mut selected,
            &mut pending,
            vec![project()],
        );
        assert_eq!(
            selected.as_ref().unwrap().worktree.as_deref(),
            Some(std::path::Path::new("/project"))
        );
        apply_scan(3, 3, &mut items, &mut selected, &mut pending, vec![]);
        assert!(selected.is_none());
    }
}

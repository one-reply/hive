//! One repository of the run: where its lane commits, what must pass and how its worktree
//! is prepared.
use super::*;
use hive_core::git::branches::short_name;

mod branch;
mod card;
use hive_core::pipeline::draft::{DraftCheck as Check, DraftLane, WorkBranch};

pub(super) struct Binding {
    host: Host,
    pub preset: LanePreset,
    pub project: Option<PathBuf>,
    preview: Option<Entity<crate::state::pipelines::RepositoryPreview>>,
    checkout: Option<PathBuf>,
    /// The base ref being previewed: the chosen branch itself, or where a new one starts.
    reference: String,
    /// Where a new branch starts unless the user picks another base: their checkout's branch.
    default_reference: String,
    ref_input: Option<Entity<InputState>>,
    branch: WorkBranch,
    branch_query: Entity<InputState>,
    branch_open: bool,
    check: Check,
    custom_command: Entity<InputState>,
    /// Runs once in the new worktree; starts as the command this project used last time.
    setup: Entity<InputState>,
    /// The setup field is drawn only for a command or once the user asks for it: most
    /// worktrees need none.
    setup_open: bool,
    _subscriptions: Vec<Subscription>,
}

/// The branch a full ref names, local or remote-tracking; `None` for a tag, a commit or `HEAD`.
fn branch_of(reference: &str) -> Option<&str> {
    if let Some(local) = reference.strip_prefix("refs/heads/") {
        return Some(local);
    }
    let (_remote, branch) = reference.strip_prefix("refs/remotes/")?.split_once('/')?;
    Some(branch)
}

/// The setup command the project's last run used, to offer it again.
fn remembered_setup(host: &Host, project: Option<&Path>, cx: &App) -> String {
    let projects = &AppState::get(cx).store.read(cx).state.projects;
    project
        .and_then(|path| projects.iter().find(|p| &p.host == host && p.path == path))
        .map(|p| p.setup.clone())
        .unwrap_or_default()
}

impl Binding {
    pub(super) fn new(
        host: Host,
        preset: LanePreset,
        project: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<LaunchForm>,
    ) -> Self {
        let custom_command = input("", "Shell command", window, cx);
        let remembered = remembered_setup(&host, project.as_deref(), cx);
        let setup = input(&remembered, "npm ci, bundle install…", window, cx);
        let branch_query = input("", "Search or name a new branch", window, cx);
        let subscriptions = vec![
            cx.subscribe(&setup, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&custom_command, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&branch_query, |this, query, event, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.submit_branch_query(&query, cx),
                _ => {}
            }),
        ];
        let (checkout, reference) = initial_ref(&host, project.as_deref(), cx);
        Self {
            host,
            preset,
            project,
            checkout,
            preview: None,
            default_reference: reference.clone(),
            reference,
            ref_input: None,
            branch: WorkBranch::Unchosen,
            branch_query,
            branch_open: false,
            check: Check::Suggested,
            custom_command,
            setup,
            setup_open: !remembered.trim().is_empty(),
            _subscriptions: subscriptions,
        }
    }
    pub(super) fn draft(&self, cx: &App) -> DraftLane {
        DraftLane {
            preset: self.preset.clone(),
            project: self.project.clone(),
            reference: self.reference.clone(),
            branch: self.branch.clone(),
            check: self.check.clone(),
            custom_command: self.custom_command.read(cx).value().to_string(),
            setup: self.setup.read(cx).value().to_string(),
        }
    }
    pub(super) fn from_draft(
        host: Host,
        draft: DraftLane,
        window: &mut Window,
        cx: &mut Context<LaunchForm>,
    ) -> Self {
        let mut binding = Self::new(host, draft.preset, draft.project, window, cx);
        binding.reference = draft.reference;
        binding.branch = draft.branch;
        binding.check = draft.check;
        binding
            .custom_command
            .update(cx, |i, cx| i.set_value(draft.custom_command, window, cx));
        binding.set_setup(draft.setup, window, cx);
        binding.read(cx);
        binding
    }
    pub(super) fn bind(
        &mut self,
        project: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<LaunchForm>,
    ) {
        (self.checkout, self.reference) = initial_ref(&self.host, project.as_deref(), cx);
        self.default_reference.clone_from(&self.reference);
        let setup = remembered_setup(&self.host, project.as_deref(), cx);
        self.set_setup(setup, window, cx);
        self.project = project;
        self.ref_input = None;
        self.branch = WorkBranch::Unchosen;
        self.check = Check::Suggested;
        self.read(cx);
    }
    pub(super) fn branch_menu_open(&self) -> bool {
        self.branch_open
    }
    /// The branch the lane commits to, once the user has chosen or named one.
    pub(super) fn branch_name(&self) -> Option<&str> {
        self.branch.name()
    }
    /// What Git is asked about this repository, `None` until one is bound.
    fn preview_key(&self) -> Option<PreviewKey> {
        let project = self.project.as_ref()?;
        Some(PreviewKey {
            host: self.host.clone(),
            project: project.clone(),
            checkout: self.checkout.as_ref().unwrap_or(project).clone(),
            reference: self.reference.clone(),
        })
    }
    /// Asks Git about the repository again: its base commit, branches and local changes.
    pub(super) fn read(&mut self, cx: &mut Context<LaunchForm>) {
        self.preview = self.preview_key().map(|key| {
            AppState::get(cx)
                .pipelines
                .clone()
                .update(cx, |pipelines, cx| pipelines.refresh_preview(key, cx))
        });
    }
    /// Where the read of the repository stands; reading until one is bound.
    pub(super) fn base<'a>(&self, cx: &'a App) -> Preview<'a> {
        self.preview
            .as_ref()
            .map_or(Preview::Reading, |preview| preview.read(cx).status())
    }
    /// What Git answered, once the repository is read.
    pub(super) fn ready<'a>(&self, cx: &'a App) -> Option<&'a BasePreview> {
        match self.base(cx) {
            Preview::Ready(preview) => Some(preview),
            Preview::Reading | Preview::Failed(_) => None,
        }
    }
    /// Whether an answer from Git is still on its way, also behind an earlier one.
    pub(super) fn is_reading(&self, cx: &App) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| preview.read(cx).is_reading())
    }
    /// `None` for an optional lane the user left without a repository.
    pub(super) fn state(&self, cx: &App) -> Option<LaneState> {
        self.project.as_ref()?;
        let missing_command = matches!(self.check, Check::Custom)
            && self.custom_command.read(cx).value().trim().is_empty();
        Some(lane_state(
            self.ref_input.is_some(),
            &self.branch,
            self.base(cx),
            missing_command,
        ))
    }
    /// What this repository's card says that decides what the run does.
    pub(super) fn shown(&self, preview: &BasePreview, cx: &App) -> Shown {
        Shown {
            // Only a new branch starts from the user's checkout; a chosen branch is not open.
            local_changes: preview.dirty && matches!(self.branch, WorkBranch::New(_)),
            check: self.command(preview, cx),
            setup: self.setup_command(preview, cx),
        }
    }
    pub(super) fn command(&self, preview: &BasePreview, cx: &App) -> String {
        match &self.check {
            Check::Suggested if !self.preset.command.trim().is_empty() => {
                self.preset.command.trim().to_owned()
            }
            Check::Suggested => preview
                .checks
                .first()
                .map(|check| check.command.clone())
                .unwrap_or_default(),
            Check::Command(s) => s.clone(),
            Check::Custom => self.custom_command.read(cx).value().trim().to_owned(),
        }
    }
    /// The branch a new work branch starts from, as the target of its pull request.
    pub(super) fn base_branch(&self) -> String {
        match self.branch {
            WorkBranch::New(_) => branch_of(&self.reference).unwrap_or_default().to_owned(),
            WorkBranch::Unchosen | WorkBranch::Existing(_) => String::new(),
        }
    }
    /// Binds the repository of an earlier run's `lane` with its check and setup commands.
    pub(super) fn restore(
        &mut self,
        lane: &Lane,
        window: &mut Window,
        cx: &mut Context<LaunchForm>,
    ) {
        self.bind(Some(lane.project.clone()), window, cx);
        self.check = Check::Command(lane.command.clone());
        self.set_setup(lane.setup.clone(), window, cx);
    }
    /// Replaces the setup command; its field stays in view exactly when there is one.
    fn set_setup(&mut self, command: String, window: &mut Window, cx: &mut Context<LaunchForm>) {
        self.setup_open = !command.trim().is_empty();
        self.setup
            .update(cx, |input, cx| input.set_value(command, window, cx));
    }
    /// The command to run once in the new worktree, empty for none: what the user has in the
    /// field or, while there is no field, what the check needs to pass in a new worktree.
    pub(super) fn setup_command(&self, preview: &BasePreview, cx: &App) -> String {
        if self.setup_open {
            return self.setup.read(cx).value().trim().to_owned();
        }
        preview.setup_for(&self.command(preview, cx)).to_owned()
    }
    /// Brings the setup field in, filled with the command the card offered until now.
    fn open_setup(&mut self, offered: String, window: &mut Window, cx: &mut Context<LaunchForm>) {
        self.set_setup(offered, window, cx);
        self.setup_open = true;
        self.setup.focus_handle(cx).focus(window, cx);
    }
}

fn initial_ref(host: &Host, project: Option<&Path>, cx: &App) -> (Option<PathBuf>, String) {
    let projects = AppState::get(cx).projects.read(cx);
    let Some(repo) = project.and_then(|p| projects.project(host, p)) else {
        return (None, "HEAD".into());
    };
    let (path, reference) = checkout_ref(repo, projects.target().as_ref());
    (Some(path), reference)
}

fn checkout_ref(repo: &Project, selected: Option<&Target>) -> (PathBuf, String) {
    let path = selected
        .filter(|t| t.project == repo.path && t.host == repo.host)
        .map_or(&repo.path, |t| &t.path);
    let branch = repo
        .worktrees
        .iter()
        .find(|w| w.path == *path)
        .and_then(Worktree::branch);
    (
        path.clone(),
        branch.map_or_else(|| "HEAD".into(), |b| format!("refs/heads/{b}")),
    )
}

pub(super) fn repositories(host: &Host, cx: &App) -> Vec<(PathBuf, String)> {
    let projects: Vec<_> = AppState::get(cx)
        .projects
        .read(cx)
        .items
        .iter()
        .filter(|p| &p.host == host && !p.worktrees.is_empty())
        .collect();
    projects
        .iter()
        .map(|p| {
            let name = if projects
                .iter()
                .any(|other| other.path != p.path && other.name == p.name)
            {
                format!("{} · {}", p.name, p.path.display())
            } else {
                p.name.clone()
            };
            (p.path.clone(), name)
        })
        .collect()
}

pub(super) fn dropdown(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
) -> Button {
    choice_trigger(id, label).icon(icon)
}

#[cfg(test)]
mod tests {
    use super::{Host, Project, Target, Worktree, branch_of, checkout_ref};
    use hive_core::{projects::Head, state::ProjectRef};
    #[test]
    fn only_a_branch_ref_names_the_target_of_a_pull_request() {
        assert_eq!(branch_of("refs/heads/develop"), Some("develop"));
        assert_eq!(branch_of("refs/heads/feature/login"), Some("feature/login"));
        assert_eq!(
            branch_of("refs/remotes/origin/release/2"),
            Some("release/2")
        );
        for other in [
            "HEAD",
            "refs/tags/v1.0.27",
            "4f2c9d1",
            "refs/remotes/origin",
        ] {
            assert_eq!(branch_of(other), None, "{other}");
        }
    }
    #[test]
    fn a_detached_selection_keeps_its_own_head_in_the_preview_key() {
        let mut repo = Project::from(&ProjectRef::new("/project".into(), Host::Local));
        repo.worktrees = vec![
            Worktree {
                path: repo.path.clone(),
                head: Head::Branch("main".into()),
            },
            Worktree {
                path: "/detached".into(),
                head: Head::Detached,
            },
        ];
        let selected = Target::of(&repo, Some(&repo.worktrees[1]));
        assert_eq!(
            checkout_ref(&repo, Some(&selected)),
            (selected.path, "HEAD".into())
        );
        assert_eq!(
            checkout_ref(&repo, None),
            (repo.path, "refs/heads/main".into())
        );
    }
}

//! Task execution lives above the window so switching projects never suspends a run.
use std::collections::{HashMap, HashSet, hash_map::RandomState};
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::store::{Checkpoint, Store};
use super::terminal_session::TerminalSession;
use crate::app::AppState;
use gpui_kit::*;
use hive_core::agent::launch::ResumeSession;
use hive_core::command::Cancellation;
use hive_core::host::Host;
use hive_core::pipeline::{Lane, Phase, Report, Run, Template, Ticket, now_ms, workspace};

mod delivery;
mod execution;
mod images;
mod models;
mod overview;
mod previews;
mod prompts;
mod remote;
mod reports;
mod review;
mod runs;
mod runtime;
mod sessions;
mod status;
mod templates;
mod testing;
mod watch;

pub(crate) use delivery::{Delivery, PublishStep};
pub(crate) use images::save_task_image;
pub(crate) use overview::{Entry, Group, ListedRun, Overview};
pub(crate) use previews::{Failure, Preview, PreviewKey, RepositoryPreview};
pub(crate) use review::Review;
pub(crate) use status::{RunStatus, Waiting};
pub(crate) use testing::TestLaunch;
pub(crate) use workspace::ReviewRepo;

#[derive(Default)]
pub(crate) struct LaunchOptions {
    pub(crate) host: Host,
    pub(crate) frozen: bool,
    pub(crate) regression: bool,
    pub(crate) direct_criteria: Option<String>,
}

type PatchPreview = (
    usize,
    String,
    Result<Vec<gpui_kit::component::diff::DiffFile>, String>,
);

pub(crate) struct RevealRun(pub u64);
impl EventEmitter<RevealRun> for Pipelines {}

pub(crate) struct RunCleanupFailed(pub String);
impl EventEmitter<RunCleanupFailed> for Pipelines {}

/// Asks the windows to show the unsubmitted launch form of the project at this path.
pub(crate) struct RevealDraft(pub Host, pub PathBuf);
impl EventEmitter<RevealDraft> for Pipelines {}

/// A run stopped for the user while they may be elsewhere: an agent's report or a check
/// brought it to a gate, or a step failed. Windows turn it into a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunWaits {
    pub(crate) run: u64,
    pub(crate) reason: Waiting,
}
impl EventEmitter<RunWaits> for Pipelines {}

struct Live {
    phase: Phase,
    session: Entity<TerminalSession>,
    _subscriptions: Vec<Subscription>,
}

pub(crate) struct Pipelines {
    store: Entity<Store>,
    pub(crate) models: models::Models,
    live: HashMap<Ticket, Live>,
    /// Only a user's explicit recovery action populates this map.
    resumes: HashMap<Ticket, ResumeSession>,
    suspended: HashSet<Ticket>,
    session_errors: HashMap<Ticket, String>,
    /// Attempts already announced as running past their time budget.
    overdue: HashSet<Ticket>,
    _watchdog: Task<()>,
    runtime: HashMap<u64, runtime::RunRuntime>,
    reviews: HashMap<u64, WeakEntity<review::Review>>,
    next_job: u64,
    agents: Entity<super::agents::Agents>,
    _agent_status: Vec<Subscription>,
    previews: previews::Previews,
    remote: HashMap<u64, remote::RemoteRun>,
    _remote_poll: Task<()>,
    stopped: bool,
}

impl Pipelines {
    pub(crate) fn new(
        store: Entity<Store>,
        agents: &Entity<super::agents::Agents>,
        cx: &mut Context<Self>,
    ) -> Self {
        use super::agents::AgentsEvent;
        use sessions::{TurnOutcome, turn_outcome};
        let agent_status = vec![
            cx.subscribe(agents, |pipelines: &mut Self, _, event, cx| {
                let AgentsEvent::Attention(id, status) = event else {
                    return;
                };
                let Some(ticket) = pipelines.ticket_for_session(*id) else {
                    return;
                };
                match turn_outcome(*status) {
                    TurnOutcome::Failed => {
                        pipelines.session_failed(
                            ticket,
                            "The agent reported a failed turn. Open the session to continue or retry the step.".into(),
                            cx,
                        );
                    }
                    // The live session shows the request; the attempt is still in progress.
                    TurnOutcome::AwaitsUser => cx.notify(),
                    TurnOutcome::InProgress => {}
                }
            }),
            cx.observe(agents, |pipelines: &mut Self, _, cx| {
                pipelines.clear_recovered_sessions(cx);
            }),
        ];
        if store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .any(|run| run.host().is_local() && run.is_interruptible())
        {
            store.update(cx, |s, cx| {
                s.edit_pipelines(cx, |l| {
                    for run in l
                        .runs
                        .iter_mut()
                        .filter(|run| run.host().is_local() && run.is_interruptible())
                    {
                        Arc::make_mut(run).interrupt_timings(None);
                    }
                })
            });
        }
        let suspended = store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .filter(|r| r.host().is_local())
            .flat_map(|run| run.pending())
            .collect();
        let runtime = store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .filter(|run| run.host().is_local() && run.has_command_work())
            .map(|run| {
                let error = "Hive restarted during a check. Retry to run the command again.";
                let runtime = runtime::RunRuntime {
                    error: Some(runtime::Failure::Step(error.into())),
                    ..Default::default()
                };
                (run.id(), runtime)
            })
            .collect();
        Self {
            store,
            models: Default::default(),
            suspended,
            live: HashMap::new(),
            resumes: HashMap::new(),
            session_errors: HashMap::new(),
            overdue: HashSet::new(),
            _watchdog: Self::watch(cx),
            runtime,
            reviews: HashMap::new(),
            next_job: 0,
            agents: agents.clone(),
            _agent_status: agent_status,
            previews: Default::default(),
            remote: Default::default(),
            _remote_poll: Self::poll_remote(cx),
            stopped: false,
        }
    }

    pub(crate) fn run<'a>(&self, id: u64, cx: &'a App) -> Result<&'a Run, String> {
        self.run_snapshot(id, cx).map(Arc::as_ref)
    }

    pub(crate) fn run_snapshot<'a>(&self, id: u64, cx: &'a App) -> Result<&'a Arc<Run>, String> {
        self.store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .find(|run| run.id() == id)
            .ok_or_else(|| "Pipeline run no longer exists.".into())
    }

    pub(crate) fn reveal(&mut self, id: u64, cx: &mut Context<Self>) {
        cx.emit(RevealRun(id));
    }

    pub(crate) fn reveal_draft(&mut self, host: Host, owner: PathBuf, cx: &mut Context<Self>) {
        cx.emit(RevealDraft(host, owner));
    }

    pub(crate) fn error(&self, id: u64) -> Option<&str> {
        if let Some(message) = self
            .remote
            .get(&id)
            .and_then(|state| state.error.as_deref())
        {
            return Some(message);
        }
        if let Some(failure) = self.runtime(id).and_then(|r| r.error.as_ref()) {
            return Some(failure.message());
        }
        if let Some((_, message)) = self
            .session_errors
            .iter()
            .find(|(ticket, _)| ticket.run == id)
        {
            return Some(message);
        }
        self.suspended.iter().any(|ticket| ticket.run == id)
            .then_some("Hive restarted during this step. Resume a saved session or retry interrupted work.")
    }

    pub(crate) fn attention(&self, cx: &App) -> Vec<(u64, (Host, PathBuf), String)> {
        self.store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .filter_map(|run| {
                let status = self
                    .error(run.id())
                    .or(self.agent_request(run, cx))
                    .or(status::Gate::of(run).map(status::Gate::action))?;
                Some((
                    run.id(),
                    (run.host().clone(), run.owner().to_path_buf()),
                    format!("{} · {status}", run.task()),
                ))
            })
            .collect()
    }

    fn registered(&self, project: &Path, cx: &App) -> bool {
        self.registered_on(&Host::Local, project, cx)
    }

    fn registered_on(&self, host: &Host, project: &Path, cx: &App) -> bool {
        self.store
            .read(cx)
            .state
            .projects
            .iter()
            .any(|p| &p.host == host && p.path == project)
    }

    pub(crate) fn start(
        &mut self,
        owner: PathBuf,
        task: String,
        template: Template,
        mut lanes: Vec<Lane>,
        options: LaunchOptions,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        self.check_can_start(&options.host, &owner, cx)?;
        let mut repository_bases = HashMap::new();
        let mut repositories = Vec::with_capacity(lanes.len());
        for lane in &mut lanes {
            if !self.registered_on(&options.host, &lane.project, cx) {
                return Err(format!(
                    "{} is not a registered project.",
                    lane.project.display()
                ));
            }
            let preview = self
                .previews
                .resolved(&options.host, &lane.project, &lane.base, cx)
                .ok_or_else(|| {
                    format!(
                        "Preview the base revision for {} before starting.",
                        lane.name
                    )
                })?;
            if repository_bases
                .insert(&preview.worktrees_dir, &preview.commit)
                .is_some_and(|previous| previous != &preview.commit)
            {
                return Err(format!(
                    "Choose the same base commit for all lanes in {}.",
                    lane.project.display()
                ));
            }
            repositories.push(preview.worktrees_dir.clone());
            lane.base.clone_from(&preview.commit);
            lane.worktree.clear();
        }
        check_branches(repositories.iter().map(PathBuf::as_path).zip(&lanes))?;
        let id = self.new_run_id(&owner, &task, cx)?;
        let template = self.launch_recipe(template, options.frozen, cx);
        let setups: Vec<_> = lanes
            .iter()
            .map(|lane| (lane.project.clone(), lane.setup.clone()))
            .collect();
        let mut run = Run::new(id, owner, task, template, lanes)?.on_host(options.host.clone());
        let pending = (!options.host.is_local()).then(|| {
            run.clone()
                .awaiting_submission(hive_core::pipeline::draft::PendingLaunch {
                    direct_criteria: options.direct_criteria.clone(),
                    regression: options.regression,
                })
        });
        if options.regression {
            run.enable_regression()?;
        }
        if let Some(criteria) = options.direct_criteria {
            run.start_direct(&criteria)?;
        }
        if let Some(pristine) = pending {
            run = pristine;
        } else {
            run.record_stage(None, now_ms());
        }
        self.store.update(cx, |store, cx| {
            for (project, setup) in &setups {
                store.set_project_setup(&options.host, project, setup, cx);
            }
        });
        let saved = self.save_new_run(run, cx);
        if !options.host.is_local() {
            self.submit_remote(id, saved, cx)?;
        } else {
            self.schedule(id, saved, cx);
        }
        Ok(id)
    }

    /// What every new run needs: a state file it can checkpoint to, a registered owner and,
    /// on this Mac, the endpoint its agents report to.
    fn check_can_start(&self, host: &Host, owner: &Path, cx: &App) -> Result<(), String> {
        // Every stage waits for a checkpoint, so an unsaved run could only fail.
        if !self.store.read(cx).can_save() {
            return Err(
                "Workspace state cannot be saved. Restart Hive before starting pipelines.".into(),
            );
        }
        if !self.registered_on(host, owner, cx) {
            return Err("Choose a registered project.".into());
        }
        if host.is_local()
            && AppState::get(cx)
                .agents
                .read(cx)
                .endpoint()
                .and_then(|end| end.api)
                .is_none()
        {
            return Err(
                "The Hive agent endpoint is unavailable. Restart Hive before starting pipelines."
                    .into(),
            );
        }
        Ok(())
    }

    fn new_run_id(&self, owner: &Path, task: &str, cx: &App) -> Result<u64, String> {
        // JavaScript MCP clients preserve integer identities only within 53 bits.
        let id = RandomState::new().hash_one((owner, task)) & ((1_u64 << 53) - 1);
        if id == 0 || self.run(id, cx).is_ok() {
            return Err("Run ID collision. Start again.".into());
        }
        Ok(id)
    }

    /// The launch form holds its own copy of the recipe, taken before any later prompt edit;
    /// unless the user froze the earlier run's wording, it follows the library's prompts.
    fn launch_recipe(&self, mut template: Template, frozen: bool, cx: &App) -> Template {
        if !frozen {
            template.sync_prompts(self.store.read(cx).state.pipelines.prompts());
        }
        template
    }

    /// Saves a new run in place of its owner's launch form.
    fn save_new_run(&mut self, run: Run, cx: &mut Context<Self>) -> Checkpoint {
        self.store.update(cx, |s, cx| {
            s.checkpoint_pipelines(cx, |l| {
                l.drafts
                    .retain(|d| d.host != *run.host() || d.owner != run.owner());
                l.runs.push(run.into());
            })
        })
    }

    /// Apply a user decision atomically; an invalid edit cannot leave half its fields changed.
    pub(crate) fn edit(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Run) -> Result<(), String>,
    ) -> Result<(), String> {
        self.ensure_reports_saved(id)?;
        let before = self.run(id, cx)?.phase();
        let saved = self.apply_change(id, cx, change)?;
        let run = self.run(id, cx)?;
        if execution::replaces_failure(before, run.phase(), execution::has_work(run)) {
            self.clear_error(id);
        }
        self.schedule(id, saved, cx);
        Ok(())
    }

    fn apply_change(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Run) -> Result<(), String>,
    ) -> Result<Checkpoint, String> {
        let mut run = self.run(id, cx)?.clone();
        if !run.host().is_local() {
            return Err("Remote changes require a decision acknowledged by the SSH host.".into());
        }
        let previous = run.phase();
        if let Err(error) = change(&mut run) {
            tracing::warn!(run = id, phase = ?previous, %error, "pipeline transition rejected");
            return Err(error);
        }
        run.record_stage(Some(previous), now_ms());
        if run.phase() != Phase::Accepted
            && !(previous == Phase::Acceptance && run.phase() == previous)
        {
            self.clear_review(id, cx);
        }
        Ok(self.store.update(cx, |s, cx| {
            s.checkpoint_pipelines(cx, |l| {
                if let Some(record) = l.runs.iter_mut().find(|r| r.id() == id) {
                    *record = run.into();
                }
            })
        }))
    }

    pub(crate) fn cancel(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.run(id, cx)?.host().is_local() {
            return self.decide(id, hive_core::remote::pipelines::Decision::Cancel, cx);
        }
        self.apply_change(id, cx, |r| Ok(r.cancel()?))?;
        self.settle_reports(id, Err("The pipeline was cancelled.".into()), cx);
        self.suspended.retain(|t| t.run != id);
        self.session_errors.retain(|t, _| t.run != id);
        self.resumes.retain(|t, _| t.run != id);
        let tickets: Vec<_> = self.live.keys().copied().filter(|t| t.run == id).collect();
        for ticket in tickets {
            self.stop_session(&ticket, cx);
        }
        self.drop_runtime(id, cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        self.stopped = true;
        if self
            .store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .any(|run| run.host().is_local() && run.is_interruptible())
        {
            let at = now_ms();
            self.store.update(cx, |s, cx| {
                s.edit_pipelines(cx, |l| {
                    for run in l
                        .runs
                        .iter_mut()
                        .filter(|run| run.host().is_local() && run.is_interruptible())
                    {
                        Arc::make_mut(run).interrupt_timings(Some(at));
                    }
                })
            });
        }
        for runtime in self.runtime.values_mut() {
            // Dropping unanswered API requests tells their socket callers Hive is shutting down.
            runtime.reports.clear();
            if let Some(worker) = runtime.worker.take() {
                worker.cancel();
            }
        }
    }
}

/// Every lane of a new run names a branch Git accepts, and lanes in one repository name the
/// same one, because they share that repository's checkout.
fn check_branches<'a>(lanes: impl IntoIterator<Item = (&'a Path, &'a Lane)>) -> Result<(), String> {
    let mut chosen: HashMap<&Path, &str> = HashMap::new();
    for (repository, lane) in lanes {
        let branch = lane.branch.trim();
        if !hive_core::git::branches::is_valid_name(branch) {
            return Err(format!("Choose or create a branch for {}.", lane.name));
        }
        if chosen
            .insert(repository, branch)
            .is_some_and(|previous| previous != branch)
        {
            return Err(format!(
                "Choose the same branch for all lanes in {}.",
                lane.project.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

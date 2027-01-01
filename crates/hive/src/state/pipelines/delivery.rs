//! Taking an accepted run's branches to the hosting service, one explicit request at a time.
use super::*;
use crate::state::git::Git;
use hive_core::git::changes::{self, Action};
use hive_core::git::pull_request::{self, Draft, PublishedBranch};
use hive_core::projects::Target;

/// Current publication/read status. The run keeps the permanent URL separately.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Delivery {
    Checking,
    Ready,
    Existing(pull_request::PullRequest),
    /// Hive is committing or pushing the accepted changes.
    Publishing,
    Opening,
    /// A known request whose current checks are unavailable.
    Opened(String),
    /// What the user still has to do in the worktree before a request can be opened.
    Unpublished(String),
    /// The hosting CLI's error.
    Failed(String),
}

/// What keeps an accepted branch from being on its remote, in the order Hive does it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublishStep {
    Commit,
    Push,
}

impl PublishStep {
    /// Reads the step from what `workspace::publication` asks for, which is also all an SSH
    /// host answers with. `None` for a problem Hive cannot solve by publishing.
    fn from_request(request: &str) -> Option<Self> {
        if request.starts_with("Commit ") {
            Some(Self::Commit)
        } else if request.starts_with("Push ") {
            Some(Self::Push)
        } else {
            None
        }
    }
}

impl Delivery {
    pub(crate) fn next_step(&self) -> Option<PublishStep> {
        match self {
            Self::Unpublished(request) => PublishStep::from_request(request),
            _ => None,
        }
    }
}

/// Blocking: the published branch of `lane`, or what is still to do before there is one.
fn published(run: &Run, lane: usize) -> Result<PublishedBranch, String> {
    if run.host().is_local() {
        return workspace::publication(run, lane).map_err(|e| e.to_string());
    }
    hive_core::remote::pipelines::publication(run.host(), run.id(), lane, &Default::default())
        .map_err(|e| e.to_string())
}

/// Blocking: every changed path of the worktree, once it still holds exactly the accepted
/// files. An SSH host's files are compared after the commit instead, before the push.
fn accepted_paths(run: &Run, lane: usize) -> Result<Vec<String>, String> {
    let accepted = &run.lanes()[lane];
    if run.host().is_local()
        && let Some(tree) = run.review_trees().get(lane)
    {
        let (_, now) = workspace::reviewed_trees(
            run.id(),
            std::slice::from_ref(accepted),
            &Cancellation::default(),
        )
        .map_err(|e| e.to_string())?;
        if now.first() != Some(tree) {
            return Err("The files changed after you accepted them. Open the worktree and check them before committing.".into());
        }
    }
    let status =
        hive_core::git::status::read(run.host(), &accepted.worktree).map_err(|e| e.to_string())?;
    Ok(status.files.into_iter().map(|file| file.path).collect())
}

/// Blocking: the push that takes the checked-out branch to its upstream, or to `origin` when
/// it has none, which is where `workspace::publication` then looks for it.
fn push_action(host: &Host, worktree: &Path) -> Result<Action, String> {
    let status = hive_core::git::status::read(host, worktree).map_err(|e| e.to_string())?;
    let branch = status
        .branch
        .clone()
        .ok_or("The worktree is on no branch.")?;
    let tracked = status.tracked_upstream().is_some();
    let upstream = if tracked {
        changes::upstream_remote(host, worktree, &branch).map_err(|e| e.to_string())?
    } else {
        None
    };
    Ok(Action::Push {
        publish: upstream.is_none(),
        remote: upstream.unwrap_or_else(|| "origin".into()),
        branch,
    })
}

/// Runs one Git action on `target` and waits for it.
async fn perform(
    git: &Entity<Git>,
    target: &Target,
    action: Action,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<(), String> {
    let started = git.update(cx, |git, cx| {
        git.perform_awaited(target.clone(), action, cx)
    });
    let Some(done) = started else {
        return Err("Git is busy in this worktree. Try again when it has finished.".into());
    };
    if done.recv().await.unwrap_or(false) {
        return Ok(());
    }
    Err(git
        .read_with(cx, |git, _| git.failure(target).map(str::to_owned))
        .unwrap_or_else(|| "Git did not finish.".into()))
}

/// Commits the accepted files of `lane` under `message`, if they are not committed yet, and
/// pushes the branch. Hooks may rewrite files while committing, so the commit is compared
/// with the accepted review before anything leaves this machine.
async fn publish(
    run: Arc<Run>,
    lane: usize,
    step: PublishStep,
    message: String,
    git: Entity<Git>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<(), String> {
    let accepted = &run.lanes()[lane];
    let target = Target {
        host: run.host().clone(),
        project: accepted.project.clone(),
        path: accepted.worktree.clone(),
    };
    if step == PublishStep::Commit {
        let read = run.clone();
        let paths = cx
            .background_executor()
            .spawn(async move { accepted_paths(&read, lane) })
            .await?;
        perform(&git, &target, Action::Stage(paths), cx).await?;
        perform(&git, &target, Action::Commit(message), cx).await?;
    }
    let push = cx
        .background_executor()
        .spawn(async move {
            match published(&run, lane) {
                Ok(_) => Ok(None),
                Err(request) if PublishStep::from_request(&request) == Some(PublishStep::Push) => {
                    push_action(run.host(), &run.lanes()[lane].worktree).map(Some)
                }
                Err(reason) => Err(reason),
            }
        })
        .await?;
    match push {
        Some(push) => perform(&git, &target, push, cx).await,
        None => Ok(()),
    }
}

impl Pipelines {
    pub(crate) fn delivery(&self, id: u64, lane: usize) -> Option<&Delivery> {
        self.runtime(id)?.deliveries.get(&lane)
    }

    fn remember_request(&mut self, id: u64, lane: usize, url: &str, cx: &mut Context<Self>) {
        if self
            .run(id, cx)
            .is_ok_and(|r| r.host().is_local() && r.request_url(lane) != Some(url))
        {
            self.store.update(cx, |s, cx| {
                s.edit_pipelines(cx, |lib| {
                    if let Some(r) = lib.run_mut(id) {
                        r.record_request(lane, url);
                    }
                })
            });
        }
    }

    pub(crate) fn refresh_delivery(&mut self, id: u64, cx: &mut Context<Self>) {
        let Ok(run) = self.run(id, cx).cloned() else {
            return;
        };
        if run.phase() != Phase::Accepted {
            return;
        }
        let run = Arc::new(run);
        for ix in run.delivery_lanes() {
            if matches!(
                self.delivery(id, ix),
                Some(Delivery::Opening | Delivery::Publishing | Delivery::Checking)
            ) {
                continue;
            }
            self.runtime_mut(id)
                .deliveries
                .insert(ix, Delivery::Checking);
            let run = run.clone();
            let work = cx.background_executor().spawn(async move {
                if let Some(url) = run.request_url(ix) {
                    match pull_request::read_link(run.host(), &run.lanes()[ix].project, url) {
                        // A request closed without merging no longer delivers this branch.
                        Ok(pr) if pr.is_abandoned() => {}
                        Ok(pr) => return Delivery::Existing(pr),
                        Err(error) => {
                            tracing::warn!(%error,run=id,"could not refresh request checks");
                            return Delivery::Opened(url.to_owned());
                        }
                    }
                }
                let source = match published(&run, ix) {
                    Ok(source) => source,
                    Err(error) => return Delivery::Unpublished(error),
                };
                match pull_request::read_published(
                    run.host(),
                    &run.lanes()[ix].worktree,
                    &source.repository,
                    &source.branch,
                    &source.commit,
                ) {
                    Ok(snapshot) => snapshot
                        .request()
                        .cloned()
                        .map_or(Delivery::Ready, Delivery::Existing),
                    Err(error) => {
                        tracing::warn!(%error, run = id, lane = ix, "could not read the published request");
                        Delivery::Failed(error.to_string())
                    }
                }
            });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |p, cx| {
                    if let Some(runtime) = p.runtime.get_mut(&id)
                        && runtime.deliveries.get(&ix) == Some(&Delivery::Checking)
                    {
                        let url = match &result {
                            Delivery::Existing(pr) => pr.web_url().map(str::to_owned),
                            _ => None,
                        };
                        runtime.deliveries.insert(ix, result);
                        if let Some(url) = url {
                            p.remember_request(id, ix, &url, cx);
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Takes the accepted changes of `lane` to its remote branch: commits them under `message`
    /// where that is still to do, then pushes.
    pub(crate) fn publish_changes(
        &mut self,
        id: u64,
        lane: usize,
        message: String,
        git: Entity<Git>,
        cx: &mut Context<Self>,
    ) {
        let Some(step) = self.delivery(id, lane).and_then(Delivery::next_step) else {
            return;
        };
        let Ok(run) = self.run_snapshot(id, cx).cloned() else {
            return;
        };
        self.runtime_mut(id)
            .deliveries
            .insert(lane, Delivery::Publishing);
        cx.spawn(async move |this, cx| {
            let result = publish(run, lane, step, message, git, cx).await;
            let _ = this.update(cx, |pipelines, cx| {
                let Some(runtime) = pipelines.runtime.get_mut(&id) else {
                    return;
                };
                if let Err(error) = result {
                    tracing::warn!(run = id, lane, %error, "accepted changes were not published");
                    runtime.deliveries.insert(lane, Delivery::Failed(error));
                } else {
                    runtime.deliveries.remove(&lane);
                    pipelines.refresh_delivery(id, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens a pull or merge request for the branch in `lane`'s worktree, unless the published
    /// branch already has one. This never pushes: the accepted commit has to be on the remote
    /// branch already.
    pub(crate) fn open_pull_request(
        &mut self,
        id: u64,
        lane: usize,
        draft: Draft,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let run = self.run(id, cx)?;
        if run.phase() != Phase::Accepted {
            return Err("Accept the changes before opening a pull request.".into());
        }
        if !run.host().is_local() {
            return self.decide(
                id,
                hive_core::remote::pipelines::Decision::Publish(lane, draft),
                cx,
            );
        }
        let worktree = run
            .lanes()
            .get(lane)
            .map(|lane| lane.worktree.clone())
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or("This lane has no worktree.")?;
        let run = run.clone();
        if self.delivery(id, lane) == Some(&Delivery::Opening) {
            return Ok(());
        }
        self.runtime_mut(id)
            .deliveries
            .insert(lane, Delivery::Opening);
        let work = cx.background_executor().spawn(async move {
            let source = workspace::publication(&run, lane).map_err(|e| e.to_string())?;
            let snapshot = pull_request::read_published(
                &Host::Local,
                &worktree,
                &source.repository,
                &source.branch,
                &source.commit,
            )
            .map_err(|e| e.to_string())?;
            if let Some(url) = snapshot.request().and_then(|pr| pr.web_url()) {
                return Ok(url.to_owned());
            }
            if workspace::publication(&run, lane).map_err(|e| e.to_string())? != source {
                return Err("The publishing remote changed. Refresh delivery.".into());
            }
            let provider = snapshot.provider();
            pull_request::create(
                provider,
                &Host::Local,
                &worktree,
                &source.repository,
                &source.branch,
                &draft,
            )
            .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |pipelines, cx| {
                pipelines.finish_pull_request(id, lane, result, cx)
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    pub(super) fn finish_pull_request(
        &mut self,
        id: u64,
        lane: usize,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        // A deleted run dropped its runtime; its late answer has nowhere to go.
        let Some(runtime) = self.runtime.get_mut(&id) else {
            return;
        };
        if let Err(error) = &result {
            tracing::warn!(run = id, lane, %error, "pull request was not opened");
        }
        let url = result.as_ref().ok().cloned();
        runtime.deliveries.insert(
            lane,
            match result {
                Ok(url) => Delivery::Opened(url),
                Err(error) => Delivery::Failed(error),
            },
        );
        if let Some(url) = url {
            self.remember_request(id, lane, &url, cx);
        }
        cx.notify();
    }
}

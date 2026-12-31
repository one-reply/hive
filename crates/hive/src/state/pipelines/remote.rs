//! The Mac caches acknowledged host checkpoints. A lost reply triggers a read before another
//! decision can be sent; the local executor never drives or retries a remote attempt.
use super::*;
use hive_core::remote::{
    pipelines::{self as rpc, Decision, Snapshot, Submission},
    pty,
};
use std::time::Duration;

#[derive(Default)]
pub(super) struct RemoteRun {
    revision: Option<u64>,
    reconcile: bool,
    writing: bool,
    reading: bool,
    generation: u64,
    pub(super) error: Option<String>,
    sessions: Vec<(Ticket, pty::Id)>,
}

impl RemoteRun {
    fn finish_read(&mut self, generation: u64) -> bool {
        self.reading = false;
        !self.writing && self.generation == generation
    }

    fn begin_write(&mut self) -> Result<(), String> {
        if self.writing {
            return Err("The previous decision is awaiting confirmation from the SSH host.".into());
        }
        self.generation = self.generation.wrapping_add(1);
        self.writing = true;
        Ok(())
    }
}

/// Outside the final gates a preview reads live files, even if an earlier review pinned trees.
fn same_immutable_review(before: &Run, after: &Run) -> bool {
    matches!(before.phase(), Phase::Acceptance | Phase::Accepted)
        && before.phase() == after.phase()
        && !before.review_trees().is_empty()
        && before.review_trees() == after.review_trees()
        && before.feedback_trees() == after.feedback_trees()
        && before.lanes() == after.lanes()
}

impl Pipelines {
    pub(super) fn poll_remote(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async |this, cx| {
            loop {
                if this
                    .update(cx, |p, cx| {
                        if p.stopped {
                            return;
                        }
                        let reads: Vec<_> = p
                            .store
                            .read(cx)
                            .state
                            .pipelines
                            .runs
                            .iter()
                            .filter(|r| {
                                !r.host().is_local() && p.registered_on(r.host(), r.owner(), cx)
                            })
                            .filter(|r| !matches!(r.phase(), Phase::Accepted | Phase::Cancelled))
                            .map(|r| (r.id(), r.host().clone()))
                            .collect();
                        for (id, host) in reads {
                            p.inspect_remote(id, host, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
    }

    pub(crate) fn refresh_remote(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Ok(run) = self.run(id, cx)
            && !run.host().is_local()
            && self.registered_on(run.host(), run.owner(), cx)
        {
            self.inspect_remote(id, run.host().clone(), cx);
        }
    }

    fn inspect_remote(&mut self, id: u64, host: Host, cx: &mut Context<Self>) {
        let state = self.remote.entry(id).or_default();
        if state.writing || state.reading {
            return;
        }
        state.reading = true;
        let generation = state.generation;
        let work = cx.background_executor().spawn(async move {
            rpc::inspect(&host, id, &Cancellation::default()).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |p, cx| {
                let Some(state) = p.remote.get_mut(&id) else {
                    return;
                };
                if state.finish_read(generation) {
                    if result.is_err()
                        && state.error.is_some()
                        && p.run(id, cx).is_ok_and(|r| r.pending_launch().is_some())
                    {
                        return;
                    }
                    let before = p.run(id, cx).map(Run::phase).ok();
                    p.apply_remote(id, result, cx);
                    if let Some(before) = before {
                        p.announce_gate(id, before, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn submit_remote(
        &mut self,
        id: u64,
        saved: Checkpoint,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let run = self.run(id, cx)?;
        let launch = run
            .pending_launch()
            .ok_or("The SSH host has already acknowledged this submission.")?;
        if run.host().is_local() || !self.registered_on(run.host(), run.owner(), cx) {
            return Err("Choose a registered SSH project.".into());
        }
        let mut submission = Submission {
            id,
            host: run.host().clone(),
            owner: run.owner().into(),
            task: run.task().into(),
            template: run.template().clone(),
            lanes: run.lanes().to_vec(),
            direct_criteria: launch.direct_criteria.clone(),
            regression: launch.regression,
            images: Default::default(),
        };
        self.remote.entry(id).or_default().begin_write()?;
        let work = cx.background_executor().spawn(async move {
            saved
                .recv()
                .await
                .map_err(|_| "State writer stopped.".to_owned())??;
            submission.load_images()?;
            let host = submission.host.clone();
            rpc::start(&host, submission, &Cancellation::default()).map_err(|e| e.to_string())
        });
        self.finish_remote_write(id, work, cx);
        Ok(())
    }

    pub(super) fn remote_writing(&self, id: u64) -> bool {
        self.remote.get(&id).is_some_and(|state| state.writing)
    }

    /// Keep the local entry until the host confirms deletion of this exact checkpoint.
    pub(crate) fn delete_on_host(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        let run = self.run_snapshot(id, cx)?;
        if !self.store.read(cx).can_save() {
            return Err("Hive cannot save changes on this Mac. Nothing was deleted.".into());
        }
        if run.host().is_local()
            || !self.registered_on(run.host(), run.owner(), cx)
            || !matches!(run.phase(), Phase::Accepted | Phase::Cancelled)
        {
            return Err("Select a finished run on a registered SSH host.".into());
        }
        let expected = run.clone();
        self.remote.entry(id).or_default().begin_write()?;
        let work = cx.background_executor().spawn(async move {
            rpc::delete(
                std::sync::Arc::unwrap_or_clone(expected),
                &Cancellation::default(),
            )
            .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |p, cx| {
                let Some(state) = p.remote.get_mut(&id) else { return };
                state.writing = false;
                if let Err(error) = result.and_then(|()| p.delete_run(id, cx)) {
                    tracing::warn!(id, %error, "SSH run deletion not confirmed");
                    cx.emit(RunCleanupFailed(format!("Could not confirm deletion on the SSH host. The local record was kept. {error}")));
                }
            });
        }).detach();
        Ok(())
    }

    pub(crate) fn decide(
        &mut self,
        id: u64,
        decision: Decision,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let host = self.run(id, cx)?.host().clone();
        if host.is_local() {
            if matches!(
                decision,
                Decision::AddComment(..)
                    | Decision::RemoveComment(..)
                    | Decision::SetReviewMinutes(..)
            ) {
                return self.store.update(cx, |s, cx| {
                    s.try_edit_pipelines(cx, |lib| {
                        let run = lib.run_mut(id).ok_or("Run unavailable")?;
                        decision.apply_edit(run)
                    })
                });
            }
            return self.edit(id, cx, move |r| decision.apply_edit(r));
        }
        let state = self.remote.entry(id).or_default();
        if state.writing {
            return Err("The previous decision is awaiting confirmation from the SSH host.".into());
        }
        let Some(revision) = state.revision.filter(|_| !state.reconcile) else {
            self.inspect_remote(id, host, cx);
            return Err(
                "Reading the SSH checkpoint. Review the current run before retrying.".into(),
            );
        };
        state.begin_write()?;
        let work = cx.background_executor().spawn(async move {
            rpc::decide(&host, id, revision, decision, &Cancellation::default())
                .map_err(|e| e.to_string())
        });
        self.finish_remote_write(id, work, cx);
        Ok(())
    }

    fn finish_remote_write(
        &mut self,
        id: u64,
        work: Task<Result<Snapshot, String>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |p, cx| {
                let Some(state) = p.remote.get_mut(&id) else {
                    return;
                };
                state.writing = false;
                p.apply_remote(id, result, cx);
            });
        })
        .detach();
    }

    pub(super) fn apply_remote(
        &mut self,
        id: u64,
        result: Result<Snapshot, String>,
        cx: &mut Context<Self>,
    ) {
        if self.stopped {
            return;
        }
        let Ok(current) = self.run(id, cx) else {
            return;
        };
        let result = result.and_then(|s| {
            if !current.host().is_local()
                && s.run.id() == id
                && s.run.host() == current.host()
                && s.run.owner() == current.owner()
            {
                Ok(s)
            } else {
                Err("The SSH checkpoint belongs to a different run.".into())
            }
        });
        let state = self.remote.entry(id).or_default();
        let snapshot = match result {
            Ok(s) if state.revision.is_some_and(|r| s.revision < r) => return,
            Ok(s) => s,
            Err(error) => {
                if !state.reconcile || state.error.as_deref() != Some(&error) {
                    state.reconcile = true;
                    tracing::warn!(id, %error, "remote pipeline request failed");
                    state.error = Some(error);
                    cx.notify();
                }
                return;
            }
        };
        let changed = &snapshot.run != current;
        let clear_review = changed && !same_immutable_review(current, &snapshot.run);
        let notify = changed
            || state.revision != Some(snapshot.revision)
            || state.error != snapshot.error
            || state.sessions != snapshot.sessions;
        state.reconcile = false;
        state.revision = Some(snapshot.revision);
        state.error = snapshot.error;
        state.sessions = snapshot.sessions;
        self.live
            .retain(|t, _| t.run != id || state.sessions.iter().any(|(present, _)| present == t));
        if clear_review {
            self.clear_review(id, cx);
        }
        if changed {
            self.store.update(cx, |store, cx| {
                store.edit_pipelines(cx, |lib| {
                    if let Some(run) = lib.runs.iter_mut().find(|r| r.id() == id) {
                        *run = snapshot.run.into();
                    }
                });
            });
        }
        if notify {
            cx.notify();
        }
    }

    pub(crate) fn remote_attempts(&self, id: u64) -> impl Iterator<Item = Ticket> + '_ {
        self.remote
            .get(&id)
            .into_iter()
            .flat_map(|s| s.sessions.iter().map(|(ticket, _)| *ticket))
    }

    pub(crate) fn attach_attempt(
        &mut self,
        ticket: Ticket,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TerminalSession>> {
        let id = self
            .remote
            .get(&ticket.run)
            .and_then(|s| s.sessions.iter().find(|(t, _)| *t == ticket))?
            .1
            .clone();
        if let Some(session) = self.session(&ticket)
            && !session.read(cx).exited
        {
            return Some(session);
        }
        let run = self.run(ticket.run, cx).ok()?;
        let (host, phase) = (run.host().clone(), run.ticket_phase(&ticket));
        let agent = run.profile(&ticket).map(|p| p.agent);
        let cwd = ticket
            .lane
            .and_then(|i| run.lanes().get(i))
            .map(|l| &l.worktree)
            .filter(|p| !p.as_os_str().is_empty())
            .cloned()
            .unwrap_or_else(|| run.owner().into());
        let session = cx.new(|cx| {
            let mut s = TerminalSession::attach_remote(host, Some(cwd.clone()), Some(cwd), id, cx);
            s.launched_agent = agent;
            s
        });
        self.live.insert(
            ticket,
            Live {
                phase,
                session: session.clone(),
                _subscriptions: Vec::new(),
            },
        );
        cx.notify();
        Some(session)
    }
}

#[cfg(test)]
mod tests;

use super::*;
use hive_core::pipeline::execution::Interruption;

/// Shared by the open run views. Execution and delivery can outlive every viewer.
#[derive(Default)]
pub(crate) struct Review {
    repos: Option<Result<Vec<ReviewRepo>, String>>,
    patch: Option<PatchPreview>,
    since_feedback: bool,
    review_job: Option<u64>,
    patch_job: Option<u64>,
}

impl Review {
    pub(crate) fn repos(&self) -> Option<&Result<Vec<ReviewRepo>, String>> {
        self.repos.as_ref()
    }

    pub(crate) fn patch(&self) -> Option<&PatchPreview> {
        self.patch.as_ref()
    }
}

impl Pipelines {
    /// Each run view owns the preview it can show. A late read holds only a weak handle.
    pub(crate) fn open_review(&mut self, id: u64, cx: &mut App) -> Entity<Review> {
        if let Some(review) = self.reviews.get(&id).and_then(WeakEntity::upgrade) {
            return review;
        }
        self.reviews.retain(|_, slot| slot.upgrade().is_some());
        let review = cx.new(|_| Review::default());
        self.reviews.insert(id, review.downgrade());
        review
    }

    pub(super) fn clear_review(&mut self, id: u64, cx: &mut App) {
        if let Some(review) = self.reviews.get(&id).and_then(WeakEntity::upgrade) {
            review.update(cx, |review, _| *review = Review::default());
        }
    }

    pub(crate) fn load_review(&mut self, id: u64, since_feedback: bool, cx: &mut Context<Self>) {
        let Some(slot) = self.reviews.get(&id).and_then(WeakEntity::upgrade) else {
            return;
        };
        let review = slot.read(cx);
        if review.review_job.is_some() && review.since_feedback == since_feedback {
            return;
        }
        let Ok(run) = self.run(id, cx) else { return };
        // A test run changes no repository: there is no diff to read.
        if run.is_test() {
            return;
        }
        let run = run.clone();
        let read = self.next_job();
        slot.update(cx, |review, _| {
            *review = Review {
                since_feedback,
                review_job: Some(read),
                ..Review::default()
            }
        });
        let pending = slot.downgrade();
        let work = cx.background_executor().spawn(async move {
            if run.host().is_local() {
                workspace::review_round(&run, since_feedback).map_err(Interruption::from)
            } else {
                hive_core::remote::pipelines::review_repos(
                    run.host(),
                    &run,
                    since_feedback,
                    &Default::default(),
                )
                .map_err(|e| Interruption::Step(e.to_string()))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |p, cx| {
                if let Some(slot) = pending.upgrade()
                    && slot.read(cx).review_job == Some(read)
                {
                    if let Err(Interruption::Checkout(reason)) = &result {
                        p.note_lost_worktree(id, reason, cx);
                    }
                    slot.update(cx, |review, _| {
                        review.review_job = None;
                        review.repos = Some(result.map_err(|e| e.to_string()));
                    });
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The run cannot be accepted without its files, so a worktree found missing while they
    /// are read is offered back at once. In other phases the next step finds it itself, and a
    /// finished run needs none.
    fn note_lost_worktree(&mut self, id: u64, reason: &str, cx: &App) {
        if self
            .run(id, cx)
            .is_ok_and(|run| run.phase() == Phase::Acceptance)
        {
            self.runtime_mut(id)
                .error
                .get_or_insert_with(|| runtime::Failure::Checkout(reason.to_owned()));
        }
    }

    /// Reads the changes again for whoever shows them, after the files on disk came back.
    pub(super) fn reload_review(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(review) = self.reviews.get(&id).and_then(WeakEntity::upgrade) {
            let since_feedback = review.read(cx).since_feedback;
            self.load_review(id, since_feedback, cx);
        }
    }

    pub(crate) fn load_patch(
        &mut self,
        id: u64,
        lane: usize,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.reviews.get(&id).and_then(WeakEntity::upgrade) else {
            return;
        };
        let review = slot.read(cx);
        let since = review.since_feedback;
        let file = review
            .repos()
            .and_then(|r| r.as_ref().ok())
            .and_then(|repos| repos.iter().find(|r| r.lane == lane))
            .and_then(|repo| repo.files.iter().find(|f| f.path == path))
            .cloned();
        let host = self.run(id, cx).map(|r| r.host().clone()).ok();
        let binding = self
            .run(id, cx)
            .ok()
            .and_then(|r| r.lanes().get(lane))
            .cloned();
        let read = self.next_job();
        slot.update(cx, |review, _| {
            review.patch_job = Some(read);
            review.patch = None;
        });
        let pending = slot.downgrade();
        let work = cx.background_executor().spawn(async move {
            let host = host.ok_or("Run unavailable.")?;
            let lane_ix = lane;
            let (lane, file) = binding
                .zip(file)
                .ok_or("The file list changed. Refresh the review.")?;
            let patch = if host.is_local() {
                workspace::patch(id, &lane, &file).map_err(|e| e.to_string())?
            } else {
                hive_core::remote::pipelines::patch(
                    &host,
                    id,
                    since,
                    lane_ix,
                    file.path,
                    &Default::default(),
                )
                .map_err(|e| e.to_string())?
            };
            if patch
                .lines()
                .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch")
            {
                return Err("Binary file changed. Text preview is unavailable.".into());
            }
            crate::state::git_diff::parse_patch(&patch)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |_, cx| {
                if let Some(slot) = pending.upgrade()
                    && slot.read(cx).patch_job == Some(read)
                {
                    slot.update(cx, |review, _| {
                        review.patch_job = None;
                        review.patch = Some((lane, path, result));
                    });
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn send_comments(
        &mut self,
        id: u64,
        lane: usize,
        tree: String,
        batch: Vec<hive_core::git::review_notes::Note>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Ok(run) = self.run(id, cx) else {
            return Task::ready(Err("Run is unavailable".into()));
        };
        if !run.host().is_local() {
            return Task::ready(self.decide(
                id,
                hive_core::remote::pipelines::Decision::SendComments(lane, tree, batch),
                cx,
            ));
        }
        let expected = run.review_revision().map(str::to_owned);
        let lanes = run.lanes().to_vec();
        let work = cx.background_executor().spawn(async move {
            workspace::revision(id, &lanes, &Cancellation::default()).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this,cx| {
            let actual = work.await?;
            this.update(cx,|p,cx| {
                if p.run(id,cx)?.review_revision() != expected.as_deref() {return Err("Outdated position. Review the current diff.".into());}
                if expected.as_deref() != Some(&actual) {
                    p.edit(id,cx,|r| Ok(r.recheck()?))?;
                    return Err("Outdated comment position. The files changed and QA is checking them again.".into());
                }
                p.edit(id,cx,|r| Ok(r.submit_comments(lane,&tree,&batch)?))
            }).map_err(|e|e.to_string())?
        })
    }

    pub(crate) fn accepting(&self, id: u64) -> bool {
        self.runtime(id).is_some_and(|r| r.accept_job.is_some())
    }

    /// Accept only the worktree contents that entered this QA pass. A manual edit returns
    /// all participating repositories to QA before another acceptance decision.
    pub(crate) fn accept(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        self.ensure_reports_saved(id)?;
        let run = self.run(id, cx)?;
        run.can_accept().map_err(|e| e.to_string())?;
        if !run.host().is_local() {
            return self.decide(id, hive_core::remote::pipelines::Decision::Accept, cx);
        }
        // Test results hold no worktree content that could have changed since they came in.
        if run.is_test() {
            return self.edit(id, cx, |run| Ok(run.accept()?));
        }
        if self.accepting(id) {
            return Ok(());
        }
        let lanes = run.lanes().to_vec();
        let stop = Arc::new(Cancellation::default());
        let runtime = self.runtime_mut(id);
        let generation = runtime.generation;
        runtime.accept_job = Some(generation);
        runtime.error = None;
        if let Some(previous) = runtime.worker.replace(stop.clone()) {
            previous.cancel();
        }

        let work = cx.background_executor().spawn(async move {
            workspace::revision(id, &lanes, &stop).map_err(|e| match e.into() {
                Interruption::Checkout(reason) => runtime::Failure::Checkout(reason),
                Interruption::Step(reason) => runtime::Failure::Acceptance(reason),
            })
        });
        cx.spawn(async move |this, cx| {
            let revision = work.await;
            let _ = this.update(cx, |p, cx| {
                p.finish_acceptance(id, generation, revision, cx)
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    pub(super) fn finish_acceptance(
        &mut self,
        id: u64,
        generation: u64,
        revision: Result<String, runtime::Failure>,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtime.get_mut(&id) else {
            return;
        };
        if runtime.accept_job != Some(generation) {
            return;
        }
        runtime.accept_job = None;
        cx.notify();
        if self.stopped || runtime.generation != generation {
            return;
        }
        runtime.worker = None;
        let result = revision.and_then(|revision| {
            self.edit(id, cx, |run| {
                if run.review_revision() == Some(revision.as_str()) {
                    Ok(run.accept()?)
                } else {
                    Ok(run.recheck()?)
                }
            })
            .map_err(runtime::Failure::Acceptance)
        });
        if let Err(failure) = result {
            self.stop_for(id, failure, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;
    use hive_core::{host::Host, pipeline::Run, remote::pipelines::Snapshot};

    #[gpui::test]
    fn editing_previous_review_effort_preserves_the_current_immutable_remote_diff(
        cx: &mut TestAppContext,
    ) {
        let pipelines = super::super::tests::recovering(cx);
        pipelines.update(cx, |p, cx| {
            let ready = |run: &Run, tree: &str| {
                let mut saved = serde_json::to_value(run).unwrap();
                saved["phase"] = "acceptance".into();
                saved["review_trees"] = serde_json::json!([tree.repeat(40)]);
                serde_json::from_value::<Run>(saved).unwrap()
            };
            let mut first = ready(p.run(42, cx).unwrap(), "a").on_host(Host::Ssh {
                target: "build".into(),
            });
            first.request_changes("Restore draft").unwrap();
            let mut current = ready(&first, "b");
            p.store.update(cx, |s, _| {
                s.state.pipelines.runs[0] = current.clone().into()
            });
            let review = p.open_review(42, cx);
            review.update(cx, |r, _| {
                r.repos = Some(Ok(vec![]));
                r.patch = Some((0, "draft.rs".into(), Ok(vec![])));
            });
            let snapshot = |revision, run| {
                Ok(Snapshot {
                    revision,
                    run,
                    error: None,
                    sessions: vec![],
                })
            };
            let id = current.review_decisions()[0].id;
            current.set_review_minutes(id, Some(4)).unwrap();
            p.apply_remote(42, snapshot(2, current.clone()), cx);
            assert_eq!(
                p.run(42, cx).unwrap().review_decisions()[0].attention_minutes,
                Some(4)
            );
            assert!(review.read(cx).repos().is_some_and(Result::is_ok));
            assert_eq!(review.read(cx).patch().unwrap().1, "draft.rs");

            p.apply_remote(42, snapshot(3, ready(&current, "c")), cx);
            assert!(review.read(cx).repos().is_none());
            assert!(review.read(cx).patch().is_none());

            let mut developing = ready(&current, "c");
            developing.request_changes("Recheck restart").unwrap();
            p.apply_remote(42, snapshot(4, developing.clone()), cx);
            review.update(cx, |r, _| r.repos = Some(Ok(vec![])));
            developing.set_review_minutes(id, Some(5)).unwrap();
            p.apply_remote(42, snapshot(5, developing), cx);
            assert!(review.read(cx).repos().is_none());
        });
    }

    #[gpui::test]
    fn only_the_last_view_releases_the_review_and_late_reads_cannot_restore_it(
        cx: &mut TestAppContext,
    ) {
        let pipelines = super::super::tests::recovering(cx);
        let open = |cx: &mut TestAppContext| pipelines.update(cx, |p, cx| p.open_review(42, cx));
        let first = open(cx);
        let second = open(cx);
        assert_eq!(first, second);
        first.update(cx, |review, _| {
            review.repos = Some(Ok(Vec::new()));
            review.patch = Some((0, "old".into(), Ok(Vec::new())));
        });
        drop(first);
        cx.run_until_parked();
        pipelines.update(cx, |p, cx| {
            assert!(second.read(cx).repos().unwrap().is_ok());
            assert_eq!(second.read(cx).patch().unwrap().1, "old");
            p.load_review(42, false, cx);
            p.load_patch(42, 0, "missing".into(), cx);
        });
        drop(second);
        let reopened = open(cx);
        cx.run_until_parked();
        reopened.read_with(cx, |review, _| {
            assert!(review.repos().is_none());
            assert!(review.patch().is_none());
        });
        drop(reopened);
        cx.run_until_parked();
        pipelines.update(cx, |p, cx| {
            p.load_review(42, false, cx);
            p.load_patch(42, 0, "missing".into(), cx);
            assert!(p.reviews[&42].upgrade().is_none());
            assert!(p.run(42, cx).is_ok());
        });
    }
}

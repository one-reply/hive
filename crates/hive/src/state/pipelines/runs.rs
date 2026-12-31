//! Which saved runs the library keeps.
use super::*;

impl Pipelines {
    /// Removes a finished run from the library. Its worktrees and branches stay where they
    /// are: the run is a record of the work, not the work. A test run's folder goes with it.
    pub(crate) fn delete_run(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        let (position, run) = self
            .store
            .read(cx)
            .state
            .pipelines
            .runs
            .iter()
            .enumerate()
            .find(|(_, r)| r.id() == id)
            .ok_or("Pipeline run no longer exists.")?;
        let run = run.clone();
        if !matches!(run.phase(), Phase::Accepted | Phase::Cancelled) {
            return Err("Stop the run before deleting it.".into());
        }
        if self.remote_writing(id) {
            return Err("Wait for the SSH host to confirm the previous action.".into());
        }
        let local = run.host().is_local();
        let is_test = run.is_test();
        if is_test && run.test_folder() != Some(hive_core::pipeline::run_folder(id).as_path()) {
            return Err(
                "The evidence folder belongs to a different profile. Nothing was deleted.".into(),
            );
        }
        let saved = self.store.update(cx, |store, cx| {
            store.checkpoint_pipelines(cx, |library| {
                library.runs.remove(position);
            })
        });
        cx.spawn(async move |this, cx| {
            // A failed save leaves the run on disk. Its evidence must survive too.
            if !matches!(saved.recv().await, Ok(Ok(()))) {
                let _ = this.update(cx, |p, cx| {
                    if p.run(id, cx).is_err() {
                        p.store.update(cx, |s, cx| s.edit_pipelines(cx, |library| {
                            library.runs.insert(position.min(library.runs.len()), run);
                        }));
                    }
                    cx.emit(RunCleanupFailed("Hive could not save the removal on this Mac. The local record was restored.".into()));
                });
                return;
            }
            if !local {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    if is_test {
                        hive_core::pipeline::remove_test_folder(id).map_err(|e| e.to_string())
                    } else {
                        workspace::release_trees(id, run.lanes()).map_err(|e| e.to_string())
                    }
                })
                .await;
            if let Err(error) = result {
                tracing::warn!(%error,run=id,"could not finish cleaning up a deleted run");
                let _ = this.update(cx, |_, cx| cx.emit(RunCleanupFailed(error)));
            }
        })
        .detach();
        self.suspended.retain(|ticket| ticket.run != id);
        self.session_errors.retain(|ticket, _| ticket.run != id);
        self.resumes.retain(|ticket, _| ticket.run != id);
        self.drop_runtime(id, cx);
        self.remote.remove(&id);
        cx.notify();
        Ok(())
    }
}

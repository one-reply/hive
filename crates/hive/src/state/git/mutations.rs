//! Serializes user mutations per worktree and preserves drafts on failure.
use super::*;

/// The message of the commit `action` created, which its draft no longer has to hold: also
/// when the push or sync that followed the commit failed, since the commit itself stays.
fn committed_message<'a>(
    action: Option<&'a Action>,
    result: &Result<(), git::GitError>,
) -> Option<&'a str> {
    use git::GitError::{PushAfterCommit, SyncAfterCommit};
    match action? {
        Action::Commit(message) | Action::Amend { message, .. } if result.is_ok() => Some(message),
        Action::CommitAndPush { message, .. }
            if result.is_ok() || matches!(result, Err(PushAfterCommit { .. })) =>
        {
            Some(message)
        }
        Action::CommitAndSync { message, .. }
            if result.is_ok() || matches!(result, Err(SyncAfterCommit { .. })) =>
        {
            Some(message)
        }
        _ => None,
    }
}

/// Whether `action` brings the remote's branches up to date, as a background fetch would.
fn fetches(action: &Action) -> bool {
    matches!(
        action,
        Action::Fetch(_) | Action::Pull | Action::Sync { .. } | Action::CommitAndSync { .. }
    )
}

/// What a hunk's button does to it.
#[derive(Clone, Copy, Debug)]
enum HunkEdit {
    /// Stage it from the working tree or unstage it from the index, by its diff's source.
    Toggle,
    /// Undo it in the file.
    Discard,
}

/// The draft an undone commit leaves: its message, for the user to fix and commit again,
/// unless they had already started writing another one.
fn uncommitted_draft(synced: Option<&git::changes::Synced>, draft: &str) -> Option<String> {
    match synced? {
        git::changes::Synced::Uncommitted { message } if draft.trim().is_empty() => {
            Some(message.clone())
        }
        _ => None,
    }
}

impl Git {
    pub(crate) fn push_action(&self) -> Option<Action> {
        let status = self.status.as_ref()?;
        let branch = status.branch.clone()?;
        // An upstream whose remote-tracking ref is gone has nothing to push to until the
        // branch is published again; Git counts no commits ahead of it either.
        let publish = status.tracked_upstream().is_none();
        let remote = if publish {
            self.remote.as_ref()?
        } else {
            self.upstream_remote.as_ref()?
        };
        Some(Action::Push {
            remote: remote.clone(),
            publish,
            branch,
        })
    }

    pub fn perform(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        self.mutate(target, Some(action), None, cx);
    }

    /// Returns whether the worktree admitted the mutation.
    pub fn perform_at(&mut self, target: Target, action: Action, cx: &mut Context<Self>) -> bool {
        self.mutate(target, Some(action), None, cx)
    }

    /// Runs `action` like [`Git::perform_at`] for a caller that continues once it is done:
    /// the receiver gets whether it succeeded. A failure is reported to the user as usual.
    ///
    /// `None` when nothing was started, because the worktree is busy or awaits verification.
    pub(crate) fn perform_awaited(
        &mut self,
        target: Target,
        action: Action,
        cx: &mut Context<Self>,
    ) -> Option<async_channel::Receiver<bool>> {
        if !self.perform_at(target.clone(), action, cx) {
            return None;
        }
        let (done, outcome) = async_channel::bounded(1);
        self.outcomes.insert(target, done);
        Some(outcome)
    }

    pub fn apply_hunk(
        &mut self,
        request: DiffRequest,
        diff: std::sync::Arc<FileDiff>,
        hunk: usize,
        cx: &mut Context<Self>,
    ) {
        let target = request.target.clone();
        self.mutate(
            target,
            None,
            Some((request, diff, hunk, HunkEdit::Toggle)),
            cx,
        );
    }

    /// Undoes one unstaged hunk in its file; the caller has asked the user first.
    pub fn discard_hunk(
        &mut self,
        request: DiffRequest,
        diff: std::sync::Arc<FileDiff>,
        hunk: usize,
        cx: &mut Context<Self>,
    ) {
        let target = request.target.clone();
        self.mutate(
            target,
            None,
            Some((request, diff, hunk, HunkEdit::Discard)),
            cx,
        );
    }

    /// Starts the mutation unless the worktree is busy or awaits verification; says whether
    /// it started.
    fn mutate(
        &mut self,
        target: Target,
        action: Option<Action>,
        hunk: Option<(DiffRequest, std::sync::Arc<FileDiff>, usize, HunkEdit)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.unverified.contains(&target) || self.operations.contains_key(&target) {
            return false;
        }
        if self.target.as_ref() == Some(&target) {
            self._refresh = None;
            self.refresh_generation += 1;
            self.loading = false;
            self.error = None;
        }
        self.failures.remove(&target);
        let stop = std::sync::Arc::new(hive_core::command::Cancellation::default());
        if action.as_ref().is_some_and(Action::is_stoppable) {
            self.stops.insert(target.clone(), stop.clone());
        }
        self.start_remote_operation(&target, action.as_ref());
        let background_fetch = self.stop_background_fetch(&target);
        cx.notify();
        let key = target.clone();
        let task = cx.spawn(async move |this, cx| {
            if let Some(fetch) = background_fetch {
                fetch.await;
            }
            let t = target.clone();
            let (result, action) = cx
                .background_executor()
                .spawn(async move {
                    let started = std::time::Instant::now();
                    let edit = hunk.as_ref().map(|(_, _, _, edit)| *edit);
                    let result = if let Some(action) = &action {
                        git::changes::execute(&t.host, &t.path, action, &stop)
                    } else if let Some((request, diff, index, edit)) = hunk {
                        match edit {
                            HunkEdit::Toggle => git::diff::apply_hunk(
                                &t.host,
                                &t.path,
                                &request.path,
                                &request.source,
                                &diff,
                                index,
                            ),
                            HunkEdit::Discard => git::diff::discard_hunk(
                                &t.host,
                                &t.path,
                                &request.path,
                                &diff,
                                index,
                            ),
                        }
                        .map(|()| None)
                    } else {
                        Ok(None)
                    };
                    tracing::info!(
                        operation = ?action,
                        hunk = ?edit,
                        success = result.is_ok(),
                        elapsed_ms = started.elapsed().as_millis(),
                        "source control mutation"
                    );
                    (result, action)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.operations.remove(&target);
                this.stops.remove(&target);
                if result.is_ok() && action.as_ref().is_some_and(fetches) {
                    this.record_fetch(&target);
                }
                let (result, synced) = match result {
                    Ok(synced) => (Ok(()), synced),
                    Err(error) => (Err(error), None),
                };
                if let Some(done) = this.outcomes.remove(&target) {
                    // The waiting side may have gone away; then nobody needs the answer.
                    let _ = done.try_send(result.is_ok());
                }
                if let Some(message) = uncommitted_draft(synced.as_ref(), this.draft(&target)) {
                    this.drafts.insert(target.clone(), message);
                }
                this.finish_remote_operation(&target, synced, cx);
                let message = committed_message(action.as_ref(), &result);
                if let Some(message) = message
                    && this.draft(&target) == message
                {
                    this.drafts.remove(&target);
                }
                // A checkout or rebase can change HEAD even if a hook fails or the user
                // selects another worktree before its status refresh completes.
                if matches!(
                    action,
                    Some(
                        Action::Switch(_)
                            | Action::CreateBranch { .. }
                            | Action::Rebase { .. }
                            | Action::Sync { .. }
                            | Action::CommitAndSync { .. }
                            | Action::AbortOperation
                            | Action::ContinueOperation
                    )
                ) {
                    this.projects.update(cx, |p, cx| p.rescan(cx)).detach();
                }
                if let Err(error) = result {
                    if error.outcome_unknown() {
                        this.unverified.insert(target.clone());
                        this.interrupted_actions.insert(target.clone(), action);
                    }
                    this.report(&target, error, cx);
                }
                if this.target.as_ref() == Some(&target) {
                    this.refresh(true, cx);
                }
                cx.notify();
            });
        });
        self.operations.insert(key, task);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{committed_message, uncommitted_draft};
    use crate::state::git::tests::{repository, source_control};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Task, TestAppContext};
    use hive_core::git::{GitError, changes::Action, status::Status};
    use hive_core::{git::testing, host::Host, projects::Target};

    #[gpui::test]
    fn a_saved_resolution_reports_refused_staging_and_can_be_retried(cx: &mut TestAppContext) {
        use crate::state::git_conflict::{GitConflict, tests::Fixture};

        let fixture = Fixture::new("base\n", "ours\n", "theirs\n");
        let request = fixture.request();
        let target = request.target.clone();
        let repo = &target.path;
        let (_, git) = source_control(cx);
        let conflict = cx.new(|cx| GitConflict::new(request, git.clone(), cx));
        cx.run_until_parked();

        conflict.update(cx, |conflict, cx| conflict.apply("resolved\n".into(), cx));
        // Take the mutation slot between Apply's async write and its staging request.
        git.update(cx, |git, _| {
            git.operations.insert(target.clone(), Task::ready(()))
        });
        cx.run_until_parked();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "resolved\n"
        );
        assert!(!testing::run(repo, &["ls-files", "-u"]).is_empty());
        conflict.read_with(cx, |conflict, _| {
            let message = conflict
                .error
                .as_deref()
                .expect("show why staging was refused");
            assert!(
                message.contains("saved") && message.contains("not staged"),
                "{message}"
            );
        });

        git.update(cx, |git, _| git.operations.remove(&target));
        conflict.update(cx, |conflict, cx| conflict.mark_resolved(cx));
        cx.run_until_parked();
        assert!(testing::run(repo, &["ls-files", "-u"]).is_empty());
        assert_eq!(testing::run(repo, &["show", ":a.txt"]), "resolved");
        conflict.read_with(cx, |conflict, _| assert!(conflict.error.is_none()));
    }

    #[gpui::test]
    fn staging_and_committing_do_not_rescan_projects_but_a_background_switch_does(
        cx: &mut TestAppContext,
    ) {
        let repo = repository("hive-git-mutation-scans");
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        let target = Target {
            host: Host::Local,
            project: repo.clone(),
            path: repo.clone(),
        };
        let (projects, git) = source_control(cx);
        cx.run_until_parked();
        let (scanned, scans) = std::sync::mpsc::channel();
        let _observer =
            cx.update(|cx| cx.observe(&projects, move |_, _| scanned.send(()).unwrap()));

        git.update(cx, |git, cx| {
            git.target = Some(target.clone());
            git.perform(Action::Stage(vec!["a.txt".into()]), cx);
        });
        cx.run_until_parked();
        assert!(
            scans.try_recv().is_err(),
            "staging triggered a project scan"
        );
        git.update(cx, |git, cx| {
            git.perform(Action::Commit("first".into()), cx)
        });
        cx.run_until_parked();
        assert_eq!(testing::run(&repo, &["log", "-1", "--format=%s"]), "first");
        assert!(
            scans.try_recv().is_err(),
            "committing triggered a project scan"
        );

        testing::run(&repo, &["branch", "topic"]);
        git.update(cx, |git, cx| {
            git.perform(Action::Switch("topic".into()), cx);
            git.target = None;
        });
        cx.run_until_parked();
        assert_eq!(testing::run(&repo, &["branch", "--show-current"]), "topic");
        assert!(
            scans.try_recv().is_ok(),
            "the background checkout must update Projects"
        );
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[gpui::test]
    fn a_push_publishes_a_branch_whose_upstream_is_missing_or_gone(cx: &mut TestAppContext) {
        let (_, git) = source_control(cx);
        git.update(cx, |git, _| {
            git.remote = Some("origin".into());
            git.upstream_remote = Some("origin".into());
            let mut status = Status {
                oid: Some("head".into()),
                branch: Some("feature".into()),
                upstream: Some("origin/feature".into()),
                ..Status::default()
            };
            let mut publishes = |status: &Status| {
                git.status = Some(status.clone().into());
                match git.push_action() {
                    Some(Action::Push {
                        remote, publish, ..
                    }) if remote == "origin" => publish,
                    other => panic!("unexpected push action: {other:?}"),
                }
            };
            assert!(!publishes(&status));
            // Deleted on the remote and pruned here: the configuration still names it.
            status.upstream_gone = true;
            assert!(publishes(&status));
            status.upstream = None;
            assert!(publishes(&status));
        });
    }

    fn failed() -> GitError {
        GitError::Invalid("the hook refused".into())
    }

    #[test]
    fn an_undone_commit_returns_its_message_to_an_empty_draft_only() {
        use hive_core::git::changes::Synced;
        let undone = Synced::Uncommitted {
            message: "feat: x\n\nbody".into(),
        };
        assert_eq!(
            uncommitted_draft(Some(&undone), ""),
            Some("feat: x\n\nbody".into())
        );
        assert_eq!(
            uncommitted_draft(Some(&undone), " \n"),
            Some("feat: x\n\nbody".into())
        );
        // What the user is writing stays theirs.
        assert_eq!(uncommitted_draft(Some(&undone), "my words"), None);
        assert_eq!(uncommitted_draft(Some(&Synced::Committed), ""), None);
        assert_eq!(uncommitted_draft(None, ""), None);
    }

    #[test]
    fn a_draft_is_spent_once_its_commit_exists_whatever_followed_it() {
        let commit = Action::Commit("message".into());
        let push = Action::CommitAndPush {
            branch: "main".into(),
            message: "message".into(),
            remote: "origin".into(),
            publish: false,
        };
        let sync = Action::CommitAndSync {
            branch: "main".into(),
            message: "message".into(),
            remote: "origin".into(),
        };
        let amend = Action::Amend {
            message: "message".into(),
            head: "0123abcd".into(),
        };
        for action in [&commit, &push, &sync, &amend] {
            assert_eq!(committed_message(Some(action), &Ok(())), Some("message"));
            // The commit itself failed: the text is still the user's draft.
            assert_eq!(committed_message(Some(action), &Err(failed())), None);
        }
        let after_commit = |wrap: fn(Box<GitError>) -> GitError| Err(wrap(Box::new(failed())));
        let pushed = after_commit(|source| GitError::PushAfterCommit {
            branch: "main".into(),
            source,
        });
        let synced = after_commit(|source| GitError::SyncAfterCommit {
            branch: "main".into(),
            source,
        });
        assert_eq!(committed_message(Some(&push), &pushed), Some("message"));
        assert_eq!(committed_message(Some(&sync), &synced), Some("message"));
        // Each wrapper belongs to its own action.
        assert_eq!(committed_message(Some(&push), &synced), None);
        assert_eq!(committed_message(Some(&commit), &pushed), None);
    }

    #[test]
    fn mutations_that_commit_nothing_leave_the_draft() {
        let sync = Action::Sync {
            remote: "origin".into(),
        };
        for action in [Some(&sync), Some(&Action::Pull), None] {
            assert_eq!(committed_message(action, &Ok(())), None);
        }
    }
}

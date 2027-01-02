//! What an open request waits for, read as a prompt the user can hand to an agent.
use super::{PullRequestEvent, PullRequests, open::key};
use crate::state::file_io;
use gpui_kit::*;
use hive_core::{
    commit_message::{self, Recipe},
    git::pull_request,
    host::Host,
    projects::Target,
};
use std::path::Path;

/// Which part of a request an agent is asked to work on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Feedback {
    FailingChecks,
    ReviewComments,
}

impl Feedback {
    /// Blocking: asks the hosting service of the request at `url`.
    fn read(self, target: &Target, url: &str) -> Result<Option<String>, String> {
        let (host, path) = (&target.host, target.path.as_path());
        match self {
            Self::FailingChecks => pull_request::failing_checks(host, path, url),
            Self::ReviewComments => pull_request::review_comments(host, path, url),
        }
        .map_err(|error| error.to_string())
    }
}

impl PullRequests {
    pub(crate) fn is_reading_feedback(&self, host: &Host, path: &Path) -> bool {
        self.feedback.contains_key(&(host.clone(), path.to_owned()))
    }

    /// Reads `kind` of the request at `url` for `target`, unless a read is under way there.
    /// [`PullRequestEvent::Feedback`] brings the answer.
    pub(crate) fn read_feedback(
        &mut self,
        target: Target,
        url: String,
        kind: Feedback,
        cx: &mut Context<Self>,
    ) {
        self.read_feedback_with(target, kind, cx, move |target| kind.read(target, &url));
    }

    /// [`PullRequests::read_feedback`] with the call to the hosting service given by the caller.
    fn read_feedback_with(
        &mut self,
        target: Target,
        kind: Feedback,
        cx: &mut Context<Self>,
        read: impl FnOnce(&Target) -> Result<Option<String>, String> + Send + 'static,
    ) {
        let key = key(&target);
        if self.feedback.contains_key(&key) {
            return;
        }
        let asked = target.clone();
        let answer = cx.background_executor().spawn(async move { read(&asked) });
        let read = cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.feedback.remove(&self::key(&target));
                if let Err(error) = &result {
                    tracing::warn!(path = ?target.path, ?kind, %error, "request feedback unavailable");
                }
                cx.emit(PullRequestEvent::Feedback {
                    target,
                    kind,
                    result,
                });
                cx.notify();
            });
        });
        self.feedback.insert(key, read);
        cx.notify();
    }

    /// Writes a description of what `target` adds to `base` with the generator of `recipe`.
    /// Dropping the task ends the generator.
    pub(crate) fn describe(
        &self,
        target: &Target,
        remote: String,
        base: String,
        recipe: Recipe,
        cx: &App,
    ) -> Task<Result<String, String>> {
        let (host, path) = (target.host.clone(), target.path.clone());
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_| {
            file_io::run(executor, move |cancelled| {
                commit_message::describe_request(&host, &path, &recipe, &remote, &base, cancelled)
                    .map_err(|error| {
                        tracing::warn!(?path, "request description was not generated");
                        error.to_string()
                    })
            })
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::open::tests::{events, states, worktree};
    use super::{Feedback, PullRequestEvent};
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn feedback_is_read_once_at_a_time_and_every_answer_arrives(cx: &mut TestAppContext) {
        let (_git, requests) = states(cx);
        let seen = events(&requests, cx);
        let target = worktree("/unused/worktree");
        let kind = Feedback::ReviewComments;
        for answer in [
            Ok(Some("Fix it".to_owned())),
            Ok(None),
            Err("offline".to_owned()),
        ] {
            requests.update(cx, |requests, cx| {
                let first = answer.clone();
                requests.read_feedback_with(target.clone(), kind, cx, move |_| first);
                assert!(requests.is_reading_feedback(&target.host, &target.path));
                // A second click while the first read is on its way asks for nothing more.
                requests.read_feedback_with(
                    target.clone(),
                    kind,
                    cx,
                    |_| Err("asked twice".into()),
                );
            });
            cx.run_until_parked();
            requests.read_with(cx, |requests, _| {
                assert!(!requests.is_reading_feedback(&target.host, &target.path));
            });
            let arrived = std::mem::take(&mut *seen.lock().unwrap());
            let expected = PullRequestEvent::Feedback {
                target: target.clone(),
                kind,
                result: answer,
            };
            assert_eq!(arrived, [expected]);
        }
    }

    #[gpui::test]
    fn a_removed_worktree_gets_no_answer(cx: &mut TestAppContext) {
        let (_git, requests) = states(cx);
        let seen = events(&requests, cx);
        let target = worktree("/unused/worktree");
        requests.update(cx, |requests, cx| {
            requests.read_feedback_with(target.clone(), Feedback::FailingChecks, cx, |_| Ok(None));
            requests.forget(&target);
        });
        cx.run_until_parked();
        assert!(seen.lock().unwrap().is_empty());
    }
}

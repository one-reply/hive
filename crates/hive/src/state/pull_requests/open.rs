//! Opening a request for the branch a worktree has checked out, once the user asks for it.
use super::{Feedback, Key, PullRequests};
use crate::state::git::Git;
use gpui_kit::*;
use hive_core::git::{
    changes::Action,
    pull_request::{self, Draft},
};
use hive_core::projects::Target;

/// What became of something the user asked of a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PullRequestEvent {
    /// `branch` has a request at `url`: created now, or the one it already had.
    Opened { branch: String, url: String },
    /// The prompt that hands `kind` of the request of `target` to an agent; `None` when
    /// nothing of it waits for work.
    Feedback {
        target: Target,
        kind: Feedback,
        result: Result<Option<String>, String>,
    },
}

impl EventEmitter<PullRequestEvent> for PullRequests {}

/// The request a branch ended up with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Opened {
    /// The branch as the remote names it.
    branch: String,
    url: String,
}

pub(super) fn key(target: &Target) -> Key {
    (target.host.clone(), target.path.clone())
}

/// Blocking: opens a request for `branch`, checked out at `target`, or finds the one it
/// already has, so asking twice never opens two.
fn request(target: &Target, branch: &str, draft: &Draft) -> Result<Opened, String> {
    let (host, path) = (&target.host, target.path.as_path());
    let source =
        pull_request::published_branch(host, path, branch).map_err(|error| error.to_string())?;
    let existing = pull_request::read_published(
        host,
        path,
        &source.repository,
        &source.branch,
        &source.commit,
    )
    .map_err(|error| error.to_string())?;
    let url = match existing.request().and_then(|request| request.web_url()) {
        Some(url) => url.to_owned(),
        None => pull_request::create(
            existing.provider(),
            host,
            path,
            &source.repository,
            &source.branch,
            draft,
        )
        .map_err(|error| creation_failure(&error))?,
    };
    Ok(Opened {
        branch: source.branch,
        url,
    })
}

/// What to tell the user when the hosting CLI did not open the request.
fn creation_failure(error: &pull_request::Error) -> String {
    match error {
        // The CLI never ran, so the service was never asked.
        pull_request::Error::Command(command) if command.never_started() => {
            format!("{error}\nThe hosting CLI did not start, so no request was created.")
        }
        // The CLI was cut short; whether the service acted is not known.
        pull_request::Error::Command(_) => format!(
            "{error}\nThe request may have been created anyway; Create PR again finds it instead of opening a second one."
        ),
        error => error.to_string(),
    }
}

impl PullRequests {
    /// A later checkout at the same path must not inherit the removed worktree's drafts, nor
    /// what is still being read for it.
    pub(crate) fn forget(&mut self, target: &Target) {
        let deleted = key(target);
        self.drafts.retain(|(worktree, _), _| *worktree != deleted);
        self.feedback.remove(&deleted);
    }

    pub(crate) fn is_opening(&self, target: &Target) -> bool {
        self.requests.contains_key(&key(target))
    }

    /// What the request dialog starts from: the text of an attempt that did not go through,
    /// or the subject of the checked-out commit with `base` to merge into.
    pub(crate) fn prefill(
        &self,
        target: &Target,
        branch: &str,
        base: String,
        cx: &App,
    ) -> Task<Draft> {
        if let Some(draft) = self.drafts.get(&(key(target), branch.to_owned())) {
            return Task::ready(draft.clone());
        }
        let (host, path) = (target.host.clone(), target.path.clone());
        cx.background_executor().spawn(async move {
            let title = pull_request::suggested_title(&host, &path).unwrap_or_else(|error| {
                tracing::warn!(%error, ?path, "no commit subject for the request title");
                String::new()
            });
            Draft {
                title,
                base,
                ..Draft::default()
            }
        })
    }

    /// Opens a request for `branch`, checked out at `target`, after `push` when one is given;
    /// refused once the worktree has another branch checked out. A failed push is reported by
    /// `git` like any other; a failed request lands in the same place, where its text can be
    /// copied.
    pub(crate) fn open(
        &mut self,
        git: Entity<Git>,
        target: Target,
        branch: String,
        draft: Draft,
        push: Option<Action>,
        cx: &mut Context<Self>,
    ) {
        self.open_with(git, (target, branch), draft, push, request, cx);
    }

    /// [`PullRequests::open`] with the call to the hosting service given by the caller.
    fn open_with(
        &mut self,
        git: Entity<Git>,
        (target, branch): (Target, String),
        draft: Draft,
        push: Option<Action>,
        request: impl Fn(&Target, &str, &Draft) -> Result<Opened, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let key = key(&target);
        if self.requests.contains_key(&key) {
            return;
        }
        // Kept until the request exists, so a failure does not cost the user their text.
        self.drafts
            .insert((key.clone(), branch.clone()), draft.clone());
        let pushed = match push {
            Some(push) => {
                let started =
                    git.update(cx, |git, cx| git.perform_awaited(target.clone(), push, cx));
                let Some(pushed) = started else {
                    // Another mutation holds the worktree; nothing was started.
                    return;
                };
                Some(pushed)
            }
            None if git.read(cx).is_busy_at(&target) => return,
            None => None,
        };
        let work = cx.spawn(async move |this, cx| {
            let result = match pushed {
                // `git` has already told the user why the push failed.
                Some(pushed) if !pushed.recv().await.unwrap_or(false) => None,
                _ => {
                    let target = target.clone();
                    let branch = branch.clone();
                    let asked = cx
                        .background_executor()
                        .spawn(async move { request(&target, &branch, &draft) });
                    Some(asked.await)
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.finish(&git, &target, branch, result, cx)
            });
        });
        self.requests.insert(key, work);
        cx.notify();
    }

    /// `result` is `None` when the push the request waited for failed.
    fn finish(
        &mut self,
        git: &Entity<Git>,
        target: &Target,
        source: String,
        result: Option<Result<Opened, String>>,
        cx: &mut Context<Self>,
    ) {
        let key = key(target);
        self.requests.remove(&key);
        match result {
            None => {}
            Some(Ok(Opened { branch, url })) => {
                self.drafts.remove(&(key.clone(), source));
                // Read the card now rather than at the next minute.
                self.retry.insert(key);
                cx.emit(PullRequestEvent::Opened { branch, url });
            }
            Some(Err(message)) => {
                tracing::warn!(path = ?target.path, error = %message, "request was not opened");
                // A request cut short may exist all the same.
                self.retry.insert(key);
                git.update(cx, |git, cx| git.report_message(target, message, cx));
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
pub(super) mod tests;

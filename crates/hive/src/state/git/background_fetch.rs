//! Fetching the shown worktree's remote every few minutes, so behind counts and pull requests
//! do not go stale. It stays out of the way: no spinner, no Stop, no error in the panel, and a
//! command the user starts stops it first.
use super::*;
use hive_core::command::Cancellation;
use hive_core::host::Host;
use std::sync::Arc;
use std::time::Instant;

/// How long after a worktree's last fetch the next one starts.
const INTERVAL: Duration = Duration::from_secs(5 * 60);

/// The quiet fetch running now.
pub(super) struct BackgroundFetch {
    target: Target,
    stop: Arc<Cancellation>,
    task: Task<()>,
}

/// Whether a background fetch is due: the setting is on, the worktree is on this Mac (an SSH
/// host may ask for credentials nobody is there to type), and its last fetch is old enough.
fn due(enabled: bool, host: &Host, last: Option<Instant>, now: Instant) -> bool {
    enabled
        && matches!(host, Host::Local)
        && last.is_none_or(|last| now.saturating_duration_since(last) >= INTERVAL)
}

impl Git {
    /// Starts a fetch of the shown worktree when one is due and nothing else runs on it.
    pub(super) fn fetch_if_due(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let enabled = self.projects.read(cx).settings(cx).background_fetch;
        let last = self.fetched.get(&target).copied();
        if self.background_fetch.is_some()
            || self.status.is_none()
            || self.is_busy_at(&target)
            || self.unverified.contains(&target)
            || !due(enabled, &target.host, last, Instant::now())
        {
            return;
        }
        let Some(remote) = self.upstream_remote.clone().or_else(|| self.remote.clone()) else {
            return;
        };
        // Counted from the start, so a fetch that keeps failing is tried once per interval.
        self.fetched.insert(target.clone(), Instant::now());
        let stop = Arc::new(Cancellation::default());
        let task = cx.spawn({
            let (target, stop) = (target.clone(), stop.clone());
            async move |this, cx| {
                let (host, path) = (target.host.clone(), target.path.clone());
                let cancelled = stop.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        git::changes::execute(&host, &path, &Action::Fetch(remote), &stop)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this
                        .background_fetch
                        .as_ref()
                        .is_some_and(|fetch| fetch.target == target)
                    {
                        this.background_fetch = None;
                    }
                    match result {
                        // Not forced: the review the user is reading keeps its pages.
                        Ok(_) if this.target.as_ref() == Some(&target) => this.refresh(false, cx),
                        Ok(_) => {}
                        Err(error) if cancelled.is_cancelled() => {
                            tracing::debug!(path = ?target.path, kind = error.log_kind(), "background fetch cancelled");
                        }
                        Err(error) => {
                            tracing::warn!(path = ?target.path, kind = error.log_kind(), "background fetch failed");
                        }
                    }
                });
            }
        });
        self.background_fetch = Some(BackgroundFetch { target, stop, task });
    }

    /// Stops the background fetch of `target` and hands back its task, so a command the user
    /// starts waits for it instead of racing it for Git's locks.
    pub(super) fn stop_background_fetch(&mut self, target: &Target) -> Option<Task<()>> {
        if self.background_fetch.as_ref()?.target != *target {
            return None;
        }
        let fetch = self.background_fetch.take()?;
        fetch.stop.cancel();
        Some(fetch.task)
    }

    /// Notes that `target` just fetched, so the next background fetch waits a full interval.
    pub(super) fn record_fetch(&mut self, target: &Target) {
        self.fetched.insert(target.clone(), Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{repository, source_control};
    use super::{Action, Git, Host, INTERVAL, Instant, Target, due};
    use gpui_kit as gpui;
    use gpui_kit::{Entity, TestAppContext};
    use hive_core::git::testing::run;
    use std::path::PathBuf;
    use std::time::Duration;

    /// A worktree one commit behind its bare remote, with the remote's commit not fetched yet,
    /// shown in `Git` with its status read.
    fn behind(name: &str, cx: &mut TestAppContext) -> (Entity<Git>, Target, PathBuf) {
        let repo = repository(name);
        let remote = repo.with_extension("remote.git");
        let other = repo.with_extension("other");
        for dir in [&remote, &other] {
            let _ = std::fs::remove_dir_all(dir);
        }
        run(&repo, &["init", "--bare", "-q", remote.to_str().unwrap()]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        run(&repo, &["add", "a.txt"]);
        run(&repo, &["commit", "-qm", "one"]);
        run(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        run(&repo, &["push", "-qu", "origin", "HEAD"]);
        run(
            &repo,
            &[
                "clone",
                "-q",
                "--branch",
                "main",
                remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        std::fs::write(other.join("b.txt"), "two\n").unwrap();
        run(&other, &["add", "b.txt"]);
        run(
            &other,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "two",
            ],
        );
        run(&other, &["push", "-q", "origin", "HEAD:main"]);
        let target = Target {
            host: Host::Local,
            project: repo.clone(),
            path: repo.clone(),
        };
        let (_, git) = source_control(cx);
        cx.run_until_parked();
        git.update(cx, |git, cx| {
            git.target = Some(target.clone());
            git.refresh(true, cx);
        });
        cx.run_until_parked();
        git.read_with(cx, |git, _| {
            assert_eq!(git.status.as_ref().map(|s| s.behind), Some(0));
            assert_eq!(git.upstream_remote.as_deref(), Some("origin"));
        });
        (git, target, repo)
    }

    #[gpui::test]
    fn a_background_fetch_updates_behind_without_a_spinner_or_an_error(cx: &mut TestAppContext) {
        let (git, target, _) = behind("hive-background-fetch", cx);
        git.update(cx, |git, cx| {
            git.fetch_if_due(cx);
            assert!(git.background_fetch.is_some());
            assert!(!git.is_busy_at(&target));
        });
        cx.run_until_parked();
        git.update(cx, |git, cx| {
            assert_eq!(git.status.as_ref().map(|s| s.behind), Some(1));
            assert!(git.error.is_none());
            assert!(git.background_fetch.is_none());
            // Not again until the interval passes.
            git.fetch_if_due(cx);
            assert!(git.background_fetch.is_none());
        });
    }

    #[gpui::test]
    fn a_command_stops_the_background_fetch_and_runs_after_it(cx: &mut TestAppContext) {
        let (git, _, repo) = behind("hive-background-fetch-command", cx);
        std::fs::write(repo.join("a.txt"), "edited\n").unwrap();
        git.update(cx, |git, cx| {
            git.fetch_if_due(cx);
            git.perform(Action::Stage(vec!["a.txt".into()]), cx);
            assert!(git.background_fetch.is_none());
        });
        cx.run_until_parked();
        assert_eq!(run(&repo, &["diff", "--cached", "--name-only"]), "a.txt");
        git.read_with(cx, |git, _| assert!(git.error.is_none()));
    }

    #[test]
    fn a_fetch_is_due_on_a_local_worktree_once_the_interval_passed() {
        let now = Instant::now();
        let ssh = Host::Ssh {
            target: "server".into(),
        };
        assert!(due(true, &Host::Local, None, now));
        assert!(due(true, &Host::Local, Some(now - INTERVAL), now));
        assert!(!due(
            true,
            &Host::Local,
            Some(now - Duration::from_secs(60)),
            now
        ));
        assert!(!due(false, &Host::Local, None, now));
        assert!(!due(true, &ssh, None, now));
        // A fetch stamped after `now` counts as just done.
        assert!(!due(
            true,
            &Host::Local,
            Some(now + Duration::from_secs(1)),
            now
        ));
    }
}

//! Periodic PR/MR cards, separate from the frequently refreshed local Git panel.
use super::git::Git;
use super::projects::{Projects, WorktreeRemoved};
use gpui_kit::*;
use hive_core::{
    git::pull_request::{self, Draft, Provider, Snapshot},
    host::Host,
    projects::Head,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How often a worktree's PR is read again: its checks change while it is open.
const RECHECK: Duration = Duration::from_secs(60);
/// The longest pause between reads of a worktree whose reads keep failing.
const FAILURE_RECHECK_CAP: Duration = Duration::from_secs(30 * 60);

mod feedback;
mod open;
pub(crate) use feedback::Feedback;
pub(crate) use open::PullRequestEvent;

/// A worktree, as this entity keys what it knows about its request.
type Key = (Host, PathBuf);

/// How a checked-out branch is remembered next to its card, so a card read for another
/// branch of the same worktree is not shown.
fn head_key(head: &Head) -> String {
    format!("{head:?}")
}

/// Only worktrees checked out on a branch can have a PR/MR: detached HEADs always fail
/// `gh`/`glab` with "not on any branch".
fn pollable_targets(projects: &[hive_core::projects::Project]) -> Vec<(Key, String)> {
    projects
        .iter()
        .flat_map(|p| {
            p.worktrees
                .iter()
                .filter(|w| matches!(w.head, Head::Branch(_)))
                .map(move |w| ((p.host.clone(), w.path.clone()), head_key(&w.head)))
        })
        .collect()
}

/// Blocking: reads one target's PR/MR, or `None` when a local worktree folder has vanished
/// before the next project scan.
fn read_target(host: &Host, path: &Path) -> Option<(Result<Snapshot, pull_request::Error>, bool)> {
    if host.is_local() && !path.is_dir() {
        return None;
    }
    let result = pull_request::read(host, path);
    // An installed CLI can also return 127 for a repository-specific failure.
    let missing = host.is_local()
        && matches!(result, Err(pull_request::Error::Missing))
        && Provider::ALL.into_iter().all(|p| p.executable().is_none());
    Some((result, missing))
}

/// The last read of one worktree's PR.
struct Attempt {
    head: String,
    at: Instant,
    /// Failed reads in a row on this `head`.
    failures: u32,
}

/// The pause after `failures` failed reads in a row. An unavailable hosting service
/// fails the same way every time, so each further failure doubles the pause up to the cap;
/// the first one retries as soon as a success would, in case it was a network blip.
fn recheck_after(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(u32::BITS - 1);
    RECHECK
        .saturating_mul(1 << doublings)
        .min(FAILURE_RECHECK_CAP)
}

/// Whether the worktree's PR should be read now. A new `head` is read at once.
fn is_due(attempt: Option<&Attempt>, head: &str, now: Instant) -> bool {
    attempt.is_none_or(|attempt| {
        attempt.head != head
            || now.saturating_duration_since(attempt.at) >= recheck_after(attempt.failures)
    })
}

/// Whether a read failed in a way that repeating it soon will not fix. Missing hosting CLIs
/// are checked again within a minute of installation; no PR/MR is a normal answer.
fn backs_off(result: &Result<Snapshot, pull_request::Error>) -> bool {
    matches!(
        result,
        Err(pull_request::Error::Command(_)
            | pull_request::Error::Response(_)
            | pull_request::Error::Authentication { .. })
    )
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Status {
    Ready(Snapshot),
    Unavailable {
        message: String,
        authentication: Option<Provider>,
    },
}

pub(crate) struct PullRequests {
    cards: HashMap<Key, (String, Status)>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
    refresh_generations: HashMap<Provider, u64>,
    retry: HashSet<Key>,
    /// What the user wrote for a request that has not been opened yet.
    drafts: HashMap<(Key, String), Draft>,
    /// One task per worktree while its request is being opened.
    requests: HashMap<Key, Task<()>>,
    /// One task per worktree while its request's checks or comments are being read.
    feedback: HashMap<Key, Task<()>>,
}
impl PullRequests {
    /// Polls only while the main window is active, like `Git`: nobody sees the cards
    /// otherwise, and each check runs `gh`/`glab` (over `ssh` for remote projects). A worktree whose
    /// reads keep failing is asked ever more rarely, see `recheck_after`.
    pub(crate) fn new(
        projects: Entity<Projects>,
        git: Entity<Git>,
        cx: &mut Context<Self>,
    ) -> Self {
        let removals = cx.subscribe(&projects, |this, _, event: &WorktreeRemoved, _| {
            if event.last_owner {
                this.forget(&event.target);
            }
        });
        let poll = cx.spawn(async move |this, cx| {
            let mut attempted = HashMap::<(Host, PathBuf), Attempt>::new();
            loop {
                let Ok(generations) =
                    this.read_with(cx, |this, _| this.refresh_generations.clone())
                else {
                    return;
                };
                let retry = this
                    .update(cx, |this, _| std::mem::take(&mut this.retry))
                    .unwrap_or_default();
                for key in retry {
                    attempted.remove(&key);
                }
                let targets =
                    projects.read_with(cx, |projects, _| pollable_targets(&projects.items));
                let live: HashSet<_> = targets.iter().map(|(key, _)| key).collect();
                let _ = this.update(cx, |this, cx| {
                    let count = this.cards.len();
                    this.cards.retain(|key, _| live.contains(key));
                    if this.cards.len() != count {
                        cx.notify();
                    }
                });
                attempted.retain(|key, _| live.contains(key));
                let window_active = git.read_with(cx, |git, _| git.window_active);
                let mut local_cards_handled = false;
                for (key, head) in targets.iter().filter(|_| window_active) {
                    let now = Instant::now();
                    if (local_cards_handled && key.0.is_local())
                        || !is_due(attempted.get(key), head, now)
                    {
                        continue;
                    }
                    let failures = attempted
                        .get(key)
                        .filter(|attempt| attempt.head == *head)
                        .map_or(0, |attempt| attempt.failures);
                    let (host, path) = key.clone();
                    let read = cx
                        .background_executor()
                        .spawn(async move { read_target(&host, &path) })
                        .await;
                    let Some((result, local_tools_missing)) = read else {
                        attempted.insert(
                            key.clone(),
                            Attempt {
                                head: head.clone(),
                                at: now,
                                failures: failures.saturating_add(1),
                            },
                        );
                        if this
                            .update(cx, |this, cx| {
                                if this.cards.remove(key).is_some() {
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                        continue;
                    };
                    if local_tools_missing {
                        local_cards_handled = true;
                        if this
                            .update(cx, |this, cx| {
                                this.record_missing_local_tools(&targets, &mut attempted, now, cx)
                            })
                            .is_err()
                        {
                            return;
                        }
                        continue;
                    }
                    let stale = key.0.is_local()
                        && result
                            .as_ref()
                            .err()
                            .and_then(pull_request::Error::authentication_provider)
                            .is_some_and(|provider| {
                                this.read_with(cx, |this, _| {
                                    this.refresh_generations.get(&provider)
                                        != generations.get(&provider)
                                })
                                .unwrap_or(true)
                            });
                    if stale {
                        continue;
                    }
                    let failures = if backs_off(&result) {
                        failures.saturating_add(1)
                    } else {
                        0
                    };
                    let attempt = Attempt {
                        head: head.clone(),
                        at: now,
                        failures,
                    };
                    attempted.insert(key.clone(), attempt);
                    let status = match result {
                        Ok(pr) => Status::Ready(pr),
                        Err(error) => Status::Unavailable {
                            message: error.to_string(),
                            authentication: error.authentication_provider(),
                        },
                    };
                    if this
                        .update(cx, |this, cx| {
                            if this.card_changed(key, head, &status) {
                                if let Status::Unavailable { message: error, .. } = &status {
                                    tracing::warn!(?key, %error, "PR/MR metadata unavailable");
                                }
                                this.cards.insert(key.clone(), (head.clone(), status));
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        });
        Self {
            cards: HashMap::new(),
            _poll: poll,
            _subscriptions: vec![removals],
            refresh_generations: HashMap::new(),
            retry: HashSet::new(),
            drafts: HashMap::new(),
            requests: HashMap::new(),
            feedback: HashMap::new(),
        }
    }
    fn card_changed(&self, key: &Key, head: &str, status: &Status) -> bool {
        self.cards
            .get(key)
            .is_none_or(|(previous_head, previous_status)| {
                previous_head != head || previous_status != status
            })
    }

    /// Missing local executables are shared by all local repositories for this poll.
    fn record_missing_local_tools(
        &mut self,
        targets: &[(Key, String)],
        attempted: &mut HashMap<Key, Attempt>,
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        let error = pull_request::Error::Missing;
        let status = Status::Unavailable {
            message: error.to_string(),
            authentication: None,
        };
        let mut changed = 0;
        for (key, head) in targets {
            if !key.0.is_local() || !is_due(attempted.get(key), head, now) {
                continue;
            }
            attempted.insert(
                key.clone(),
                Attempt {
                    head: head.clone(),
                    at: now,
                    failures: 0,
                },
            );
            if self.card_changed(key, head, &status) {
                self.cards
                    .insert(key.clone(), (head.clone(), status.clone()));
                changed += 1;
            }
        }
        if changed != 0 {
            tracing::warn!(worktrees = changed, %error, "PR/MR metadata unavailable");
            cx.notify();
        }
    }

    pub(crate) fn refresh(&mut self, provider: Provider, _: &mut Context<Self>) {
        let generation = self.refresh_generations.entry(provider).or_default();
        *generation = generation.wrapping_add(1);
        self.retry
            .extend(self.cards.iter().filter_map(|(key, (_, status))| {
                can_connect(&key.0, status)
                    .filter(|p| *p == provider)
                    .map(|_| key.clone())
            }));
    }
    /// The last read of the request for what `path` has checked out, unless it was read for
    /// another branch.
    pub(crate) fn status(&self, host: &Host, path: &Path, head: &Head) -> Option<&Status> {
        let head = head_key(head);
        self.cards
            .get(&(host.clone(), path.to_owned()))
            .filter(|(h, _)| *h == head)
            .map(|(_, status)| status)
    }
}

pub(crate) fn can_connect(host: &Host, status: &Status) -> Option<Provider> {
    match (host, status) {
        (Host::Local, Status::Unavailable { authentication, .. }) => *authentication,
        _ => None,
    }
}

#[cfg(test)]
mod missing_tests;

#[cfg(test)]
mod tests {
    use super::{Attempt, FAILURE_RECHECK_CAP, RECHECK, backs_off, is_due, recheck_after};
    use hive_core::git::pull_request::Error;
    use std::time::{Duration, Instant};

    #[gpui::test]
    fn reconnect_retries_only_local_provider_errors_and_keeps_all_cards_visible(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::{Host, Provider, PullRequests, Status};
        use gpui_kit::AppContext as _;
        let failure = |provider| Status::Unavailable {
            message: "signed out".into(),
            authentication: Some(provider),
        };
        let local = Host::Local;
        let remote = Host::Ssh {
            target: "test-host".into(),
        };
        let state = cx.new(|_| PullRequests {
            cards: [
                (
                    (local.clone(), "/github".into()),
                    ("main".into(), failure(Provider::GitHub)),
                ),
                (
                    (local.clone(), "/gitlab".into()),
                    ("main".into(), failure(Provider::GitLab)),
                ),
                (
                    (remote.clone(), "/ssh".into()),
                    ("main".into(), failure(Provider::GitHub)),
                ),
                (
                    (local.clone(), "/timeout".into()),
                    (
                        "main".into(),
                        Status::Unavailable {
                            message: "timeout".into(),
                            authentication: None,
                        },
                    ),
                ),
            ]
            .into(),
            _poll: gpui_kit::Task::ready(()),
            _subscriptions: vec![],
            refresh_generations: Default::default(),
            retry: Default::default(),
            drafts: Default::default(),
            requests: Default::default(),
            feedback: Default::default(),
        });
        state.update(cx, |state, cx| {
            state.refresh(Provider::GitHub, cx);
            assert_eq!(state.cards.len(), 4);
            assert_eq!(state.retry, [(local.clone(), "/github".into())].into());
            assert_eq!(state.refresh_generations.get(&Provider::GitHub), Some(&1));
            assert_eq!(state.refresh_generations.get(&Provider::GitLab), None);
            assert_eq!(
                super::can_connect(&remote, &failure(Provider::GitHub)),
                None
            );
            assert_eq!(
                super::can_connect(
                    &local,
                    &Status::Unavailable {
                        message: "ambiguous MR".into(),
                        authentication: None
                    }
                ),
                None
            );
        });
    }

    fn attempt(failures: u32) -> Attempt {
        Attempt {
            head: "main".into(),
            at: Instant::now(),
            failures,
        }
    }

    #[test]
    fn successful_read_is_rechecked_after_a_minute() {
        let read = attempt(0);
        assert!(!is_due(Some(&read), "main", read.at));
        assert!(!is_due(
            Some(&read),
            "main",
            read.at + RECHECK - Duration::from_secs(1)
        ));
        assert!(is_due(Some(&read), "main", read.at + RECHECK));
    }

    #[test]
    fn first_failure_retries_after_a_minute_then_the_wait_doubles() {
        let waits: Vec<_> = (0..=5).map(|n| recheck_after(n).as_secs()).collect();
        assert_eq!(waits, [60, 60, 120, 240, 480, 960]);
        let failed = attempt(3);
        assert!(!is_due(Some(&failed), "main", failed.at + RECHECK * 3));
        assert!(is_due(Some(&failed), "main", failed.at + RECHECK * 4));
    }

    #[test]
    fn failure_wait_is_capped_at_thirty_minutes_without_overflow() {
        assert_eq!(recheck_after(6), FAILURE_RECHECK_CAP);
        assert_eq!(recheck_after(40), FAILURE_RECHECK_CAP);
        assert_eq!(recheck_after(u32::MAX), FAILURE_RECHECK_CAP);
    }

    #[test]
    fn worktree_never_read_and_changed_head_are_due_at_once() {
        let failed = attempt(9);
        assert!(is_due(None, "main", failed.at));
        assert!(is_due(Some(&failed), "feature", failed.at));
    }

    #[test]
    fn only_failed_commands_and_responses_back_off() {
        assert!(backs_off(&Err(Error::Response("no GitHub remote".into()))));
        assert!(backs_off(&Err(Error::Command(
            hive_core::command::Error::TimedOut
        ))));
        assert!(!backs_off(&Err(Error::Missing)));
    }

    #[test]
    fn detached_worktrees_are_not_polled_for_pull_requests() {
        use hive_core::host::Host;
        use hive_core::projects::{Head, Project, Worktree};
        use std::path::PathBuf;

        let projects = [Project {
            host: Host::Local,
            name: "app".into(),
            path: PathBuf::from("/repo"),
            filter: Default::default(),
            identity: Default::default(),
            worktrees: vec![
                Worktree {
                    path: PathBuf::from("/repo"),
                    head: Head::Branch("main".into()),
                },
                Worktree {
                    path: PathBuf::from("/repo-detached"),
                    head: Head::Detached,
                },
            ],
        }];
        let targets = super::pollable_targets(&projects);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].0, (Host::Local, PathBuf::from("/repo")));
    }

    #[test]
    fn missing_local_worktree_is_skipped_without_invoking_hosting_cli() {
        use hive_core::host::Host;

        let missing = std::env::temp_dir().join(format!("hive-pr-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        assert!(super::read_target(&Host::Local, &missing).is_none());
    }
}

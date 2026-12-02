//! What the launch form shows of a repository at a base ref: the commit a run would start
//! from, its branches and whether the checkout has local changes. Git is read in the
//! background, and an answer is kept only while no newer read of the same thing has been
//! started, so a slow read cannot put back what a later one replaced.
use super::*;
use hive_core::git::GitError;
use workspace::BasePreview;

/// One thing to read: a registered project, the checkout whose local changes matter, and the
/// base ref.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PreviewKey {
    pub(crate) host: Host,
    pub(crate) project: PathBuf,
    pub(crate) checkout: PathBuf,
    pub(crate) reference: String,
}

/// Why a base could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    /// One line: the first that Git printed, or the whole error when Git never answered.
    pub(crate) summary: String,
    /// The command, its folder and everything Git printed.
    pub(crate) detail: String,
}

impl Failure {
    /// A failure that one line says in full.
    pub(crate) fn plain(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            summary: message.clone(),
            detail: message,
        }
    }
}

impl From<&GitError> for Failure {
    fn from(error: &GitError) -> Self {
        let printed = error
            .stderr()
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty());
        let detail = error.to_string();
        Self {
            summary: printed.map_or_else(|| detail.clone(), str::to_owned),
            detail,
        }
    }
}

/// Where the read of one base stands.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Preview<'a> {
    /// No answer yet. A base that was read before keeps showing that answer instead.
    Reading,
    Failed(&'a Failure),
    Ready(&'a BasePreview),
}

/// Shared by the lanes showing this base. Closing or rebinding the last lane drops its data.
#[derive(Default)]
pub(crate) struct RepositoryPreview {
    answer: Option<Result<BasePreview, Failure>>,
    reading: Option<u64>,
}

impl RepositoryPreview {
    fn begin(&mut self, job: u64) {
        self.reading = Some(job);
        if matches!(self.answer, Some(Err(_))) {
            self.answer = None;
        }
    }

    fn finish(&mut self, job: u64, answer: Result<BasePreview, Failure>) -> bool {
        if self.reading != Some(job) {
            return false;
        }
        self.reading = None;
        self.answer = Some(answer);
        true
    }

    fn fail(&mut self, failure: Failure) {
        self.reading = None;
        self.answer = Some(Err(failure));
    }

    pub(crate) fn status(&self) -> Preview<'_> {
        match self.answer.as_ref() {
            Some(Ok(preview)) => Preview::Ready(preview),
            Some(Err(error)) => Preview::Failed(error),
            None => Preview::Reading,
        }
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }
}

#[derive(Default)]
pub(super) struct Previews {
    slots: HashMap<PreviewKey, WeakEntity<RepositoryPreview>>,
}

impl Previews {
    fn open(&mut self, key: PreviewKey, cx: &mut App) -> Entity<RepositoryPreview> {
        if let Some(slot) = self.slots.get(&key).and_then(WeakEntity::upgrade) {
            return slot;
        }
        self.slots.retain(|_, slot| slot.upgrade().is_some());
        let slot = cx.new(|_| RepositoryPreview::default());
        self.slots.insert(key, slot.downgrade());
        slot
    }

    /// Only a live lane can vouch for a base commit that Hive read for this project.
    pub(super) fn resolved<'a>(
        &self,
        host: &Host,
        project: &Path,
        commit: &str,
        cx: &'a App,
    ) -> Option<&'a BasePreview> {
        self.slots.iter().find_map(|(key, slot)| {
            if &key.host != host || key.project != project {
                return None;
            }
            let preview = slot.upgrade()?.read(cx).answer.as_ref()?.as_ref().ok()?;
            (preview.commit == commit).then_some(preview)
        })
    }
}

impl Pipelines {
    /// Reads the base again, whatever is already known about it. A project removed from Hive
    /// fails at once instead of staying unread.
    pub(crate) fn refresh_preview(
        &mut self,
        key: PreviewKey,
        cx: &mut Context<Self>,
    ) -> Entity<RepositoryPreview> {
        let slot = self.previews.open(key.clone(), cx);
        if !self.registered_on(&key.host, &key.project, cx) {
            let failure = Failure::plain(format!(
                "{} is no longer a project in Hive. Choose another repository.",
                key.project.display()
            ));
            slot.update(cx, |preview, _| preview.fail(failure));
            cx.notify();
            return slot;
        }
        let job = self.next_job();
        slot.update(cx, |preview, _| preview.begin(job));
        cx.notify();
        let pending = slot.downgrade();
        let work = cx.background_executor().spawn(async move {
            workspace::preview_on(&key.host, &key.checkout, &key.reference)
                .map_err(|error| Failure::from(&error))
        });
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |_, cx| {
                if pending
                    .update(cx, |preview, _| preview.finish(job, answer))
                    .unwrap_or(false)
                {
                    cx.notify();
                }
            });
        })
        .detach();
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::{BasePreview, Failure, GitError, Preview, PreviewKey, Previews, RepositoryPreview};
    use gpui_kit as gpui;
    use hive_core::{git::branches::Branch, host::Host};

    fn key() -> PreviewKey {
        PreviewKey {
            host: Host::Local,
            project: "/repo".into(),
            checkout: "/repo".into(),
            reference: "refs/heads/develop".into(),
        }
    }

    fn at(commit: &str) -> Result<BasePreview, Failure> {
        Ok(BasePreview {
            worktrees_dir: "/repo-worktrees".into(),
            commit: commit.into(),
            dirty: false,
            branches: Vec::new(),
            checks: Vec::new(),
        })
    }

    fn commit(previews: &RepositoryPreview) -> Option<&str> {
        match previews.status() {
            Preview::Ready(preview) => Some(&preview.commit),
            _ => None,
        }
    }

    #[test]
    fn a_slow_read_does_not_replace_the_answer_of_a_newer_one() {
        let mut previews = RepositoryPreview::default();
        previews.begin(1);
        previews.begin(2);
        assert!(!previews.finish(1, at("old")));
        assert!(matches!(previews.status(), Preview::Reading));
        assert!(previews.is_reading());
        assert!(previews.finish(2, at("new")));
        assert_eq!(commit(&previews), Some("new"));
        assert!(!previews.is_reading());
        // The same holds when the slow answer arrives last.
        assert!(!previews.finish(1, at("old")));
        assert_eq!(commit(&previews), Some("new"));
    }

    #[test]
    fn a_good_answer_stays_while_it_is_read_again_and_a_failure_does_not() {
        let mut previews = RepositoryPreview::default();
        previews.begin(1);
        previews.finish(1, at("first"));
        previews.begin(2);
        assert_eq!(commit(&previews), Some("first"));
        assert!(previews.is_reading());
        previews.finish(2, Err(Failure::plain("fatal: bad revision")));
        assert!(matches!(
            previews.status(),
            Preview::Failed(failure) if failure.summary == "fatal: bad revision"
        ));
        assert!(!previews.is_reading());
        previews.begin(3);
        assert!(matches!(previews.status(), Preview::Reading));
    }

    #[test]
    fn a_failure_known_without_reading_outlives_the_read_it_interrupts() {
        let mut previews = RepositoryPreview::default();
        previews.begin(1);
        previews.fail(Failure::plain("gone"));
        assert!(!previews.is_reading());
        assert!(!previews.finish(1, at("late")));
        assert!(matches!(
            previews.status(),
            Preview::Failed(failure) if failure.summary == "gone"
        ));
    }

    #[test]
    fn a_git_failure_is_summed_up_by_what_git_printed_and_keeps_the_command_as_detail() {
        let error = GitError::Failed {
            command: "rev-parse --verify refs/heads/nope^{commit}".into(),
            host: Host::Local,
            cwd: "/repo".into(),
            code: Some(128),
            stderr: "\nfatal: Needed a single revision\nhint: check the name\n".into(),
        };
        let failure = Failure::from(&error);
        assert_eq!(failure.summary, "fatal: Needed a single revision");
        assert!(failure.detail.contains("rev-parse --verify"));
        assert!(failure.detail.contains("/repo"));
        // An error Git never answered has nothing shorter than itself.
        let unreadable = GitError::Invalid("No Git repository at /repo".into());
        let failure = Failure::from(&unreadable);
        assert_eq!(failure.summary, "No Git repository at /repo");
        assert_eq!(failure.summary, failure.detail);
    }

    #[gpui::test]
    fn a_run_starts_only_from_a_commit_read_for_its_own_project(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut previews = Previews::default();
            let slot = previews.open(key(), cx);
            slot.update(cx, |slot, _| {
                slot.begin(1);
                slot.finish(1, at("abc"));
            });
            assert!(
                previews
                    .resolved(&Host::Local, "/repo".as_ref(), "abc", cx)
                    .is_some()
            );
            assert!(
                previews
                    .resolved(&Host::Local, "/repo".as_ref(), "def", cx)
                    .is_none()
            );
            assert!(
                previews
                    .resolved(
                        &Host::Ssh {
                            target: "builder".into()
                        },
                        "/repo".as_ref(),
                        "abc",
                        cx
                    )
                    .is_none()
            );
            assert!(
                previews
                    .resolved(&Host::Local, "/other".as_ref(), "abc", cx)
                    .is_none()
            );
        });
    }

    #[gpui::test]
    fn switching_between_refs_only_keeps_the_selected_branch_catalog(
        cx: &mut gpui::TestAppContext,
    ) {
        let branches: Vec<_> = (0..128)
            .map(|i| Branch {
                reference: format!("refs/heads/topic-{i}"),
                name: format!("topic-{i}"),
                remote: false,
                worktree: None,
            })
            .collect();
        let mut previews = Previews::default();
        let mut selected = None;
        for branch in &branches {
            selected = Some(cx.update(|cx| {
                let slot = previews.open(
                    PreviewKey {
                        reference: branch.reference.clone(),
                        ..key()
                    },
                    cx,
                );
                slot.update(cx, |preview, _| {
                    let mut answer = at(&branch.name).unwrap();
                    answer.branches.clone_from(&branches);
                    preview.begin(1);
                    assert!(preview.finish(1, Ok(answer)));
                });
                slot
            }));
        }
        let retained_branches = |cx: &gpui::App| {
            previews
                .slots
                .values()
                .filter_map(gpui::WeakEntity::upgrade)
                .map(|slot| match slot.read(cx).status() {
                    Preview::Ready(base) => base.branches.len(),
                    _ => 0,
                })
                .sum::<usize>()
        };
        assert_eq!(cx.read(retained_branches), branches.len());
        drop(selected);
        assert_eq!(cx.read(retained_branches), 0);
    }
}

//! On-demand branch comparisons and paged commit history.
use super::*;

/// What the review sections show for one worktree: the user's choices, not the Git data
/// behind them, which is read again when the worktree is selected.
#[derive(Debug, Default, PartialEq)]
pub(super) struct ReviewView {
    section: Section,
    base: Option<String>,
    selected_commit: Option<Commit>,
}

/// The base to compare with once the branch list is known: the chosen one while its branch
/// still exists, otherwise the repository's default.
pub(super) fn resolve_base(
    chosen: Option<String>,
    default: Option<String>,
    branches: &[Branch],
) -> Option<String> {
    chosen
        .filter(|base| branches.iter().any(|branch| branch.reference == *base))
        .or(default)
}

/// The commit a page of history starts from, and how many commits before it are already
/// listed. The first page reads from `live_head`; "Load more" stays on the commit that
/// started the list, so commits added while the user reads do not shift the next page.
fn history_page(more: bool, commits: &[Commit], live_head: &str) -> (String, usize) {
    match commits.first().filter(|_| more) {
        Some(first) => (first.oid.clone(), commits.len()),
        None => (live_head.to_owned(), 0),
    }
}

impl Git {
    /// Parks the review choices of `previous` and shows the ones `target` had; a worktree
    /// seen for the first time starts in Changes.
    pub(super) fn follow_review(&mut self, previous: Option<&Target>) {
        let shown = ReviewView {
            section: self.section,
            base: self.base.take(),
            selected_commit: self.selected_commit.take(),
        };
        let view = self
            .review_views
            .switch(previous, self.target.as_ref(), shown);
        self.section = view.section;
        self.base = view.base;
        self.selected_commit = view.selected_commit;
    }

    pub fn set_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self._review = None;
        self.review_loading = false;
        self.query_generation += 1;
        self.section = section;
        self.selected_commit = None;
        self.files.clear();
        self.load_review(false, cx);
        cx.notify();
    }

    pub fn set_base(&mut self, base: String, cx: &mut Context<Self>) {
        self.files.clear();
        self.base = Some(base);
        self.section = Section::Compare;
        self.selected_commit = None;
        self.load_review(false, cx);
        cx.notify();
    }

    /// Show the files of `commit` in History, from the list or from elsewhere (inline blame).
    pub fn select_commit(&mut self, commit: Commit, cx: &mut Context<Self>) {
        self.files.clear();
        self.section = Section::History;
        self.selected_commit = Some(commit);
        self.load_review(false, cx);
        cx.notify();
    }

    pub fn load_review(&mut self, more: bool, cx: &mut Context<Self>) {
        self._review = None;
        self.review_loading = false;
        self.query_generation += 1;
        let Some(target) = self.target.clone() else {
            return;
        };
        let Some(live_head) = self.status.as_ref().and_then(|s| s.oid.as_deref()) else {
            self.commits.clear();
            self.history_more = false;
            self.files.clear();
            return;
        };
        if self.section == Section::Changes {
            return;
        }
        let generation = self.query_generation;
        let section = self.section;
        let base = self.base.clone();
        let commit = self.selected_commit.as_ref().map(|c| c.oid.clone());
        let (head, skip) = history_page(more, &self.commits, live_head);
        self.review_loading = true;
        self._review = Some(cx.spawn(async move |this, cx| {
            let t = target.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if section == Section::Compare {
                        let files = base
                            .map(|b| git::history::compare_files(&t.host, &t.path, &b))
                            .transpose()?
                            .unwrap_or_default();
                        Ok::<_, git::GitError>((None, files))
                    } else if let Some(commit) = commit {
                        Ok((None, git::history::commit_files(&t.host, &t.path, &commit)?))
                    } else {
                        Ok((
                            Some(git::history::read(&t.host, &t.path, &head, skip)?),
                            vec![],
                        ))
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target.as_ref() != Some(&target) || generation != this.query_generation {
                    return;
                }
                this.review_loading = false;
                match result {
                    Ok((commits, files)) => {
                        this.files = files;
                        if let Some(commits) = commits {
                            this.history_more = commits.len() == 50;
                            if !more {
                                this.commits.clear();
                            }
                            this.commits.extend(commits);
                        }
                    }
                    Err(error) => {
                        this.files.clear();
                        this.report(&target, error, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
}

impl Git {
    pub(crate) fn add_note(
        &mut self,
        target: Target,
        note: git::review_notes::Note,
        cx: &mut Context<Self>,
    ) {
        if !note.text.trim().is_empty() {
            self.review_notes.entry(target).or_default().push(note);
            cx.notify();
        }
    }

    pub(crate) fn notes(&self, target: &Target) -> &[git::review_notes::Note] {
        self.review_notes.get(target).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn remove_note(&mut self, target: &Target, index: usize, cx: &mut Context<Self>) {
        if remove_note_at(&mut self.review_notes, target, index) {
            cx.notify();
        }
    }

    pub(crate) fn clear_notes(&mut self, target: &Target, cx: &mut Context<Self>) {
        if self.review_notes.remove(target).is_some() {
            cx.notify();
        }
    }
}

fn remove_note_at(
    notes_by_target: &mut HashMap<Target, Vec<git::review_notes::Note>>,
    target: &Target,
    index: usize,
) -> bool {
    let Some(notes) = notes_by_target.get_mut(target) else {
        return false;
    };
    if index >= notes.len() {
        return false;
    }
    notes.remove(index);
    if notes.is_empty() {
        notes_by_target.remove(target);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{remove_note_at, resolve_base};
    use hive_core::git::branches::Branch;

    #[test]
    fn removing_a_note_drops_only_that_entry_and_cleans_up_the_last_one() {
        use hive_core::{
            git::{
                diff::DiffSource,
                review_notes::{Line, Note},
            },
            host::Host,
            projects::Target,
        };
        use std::collections::HashMap;

        let target = Target {
            host: Host::Local,
            project: "/p".into(),
            path: "/p".into(),
        };
        let note = |text: &str| Note {
            path: "a.rs".into(),
            source: DiffSource::WorkingTree,
            start: Line::Modified(1),
            end: Line::Modified(1),
            text: text.into(),
        };
        let mut store = HashMap::from([(target.clone(), vec![note("first"), note("second")])]);
        assert!(!remove_note_at(&mut store, &target, 5));
        assert!(remove_note_at(&mut store, &target, 0));
        assert_eq!(store[&target], [note("second")]);
        assert!(remove_note_at(&mut store, &target, 0));
        assert!(!store.contains_key(&target));
        assert!(!remove_note_at(&mut store, &target, 0));
    }

    fn branch(reference: &str) -> Branch {
        Branch {
            reference: reference.into(),
            name: reference.rsplit('/').next().unwrap_or(reference).into(),
            remote: reference.starts_with("refs/remotes/"),
            worktree: None,
        }
    }

    #[test]
    fn a_chosen_base_is_kept_while_its_branch_exists() {
        let branches = [branch("refs/heads/release"), branch("refs/heads/main")];
        assert_eq!(
            resolve_base(
                Some("refs/heads/release".into()),
                Some("refs/heads/main".into()),
                &branches
            )
            .as_deref(),
            Some("refs/heads/release")
        );
    }

    #[test]
    fn a_base_whose_branch_is_gone_gives_way_to_the_default() {
        let branches = [branch("refs/heads/main")];
        assert_eq!(
            resolve_base(
                Some("refs/heads/release".into()),
                Some("refs/heads/main".into()),
                &branches
            )
            .as_deref(),
            Some("refs/heads/main")
        );
        assert_eq!(
            resolve_base(Some("refs/heads/release".into()), None, &[]),
            None
        );
    }

    #[test]
    fn no_choice_takes_the_default() {
        let branches = [branch("refs/heads/main")];
        assert_eq!(
            resolve_base(None, Some("refs/heads/main".into()), &branches).as_deref(),
            Some("refs/heads/main")
        );
    }

    #[test]
    fn loading_more_history_stays_on_the_first_page_head_when_live_head_moves() {
        use super::{Commit, history_page};
        use hive_core::{git, host::Host};

        let commit = |oid: &str| Commit {
            oid: oid.into(),
            subject: String::new(),
            author: String::new(),
            date: String::new(),
        };
        assert_eq!(history_page(false, &[], "live"), ("live".into(), 0));
        assert_eq!(history_page(true, &[], "live"), ("live".into(), 0));
        let listed = [commit("page-one-head"), commit("older")];
        assert_eq!(history_page(false, &listed, "moved"), ("moved".into(), 0));
        assert_eq!(
            history_page(true, &listed, "moved"),
            ("page-one-head".into(), 2)
        );

        let dir = std::env::temp_dir().join(format!(
            "hive-history-pagination-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        git::testing::init(&dir);
        for ix in 0..55 {
            std::fs::write(dir.join("log.txt"), format!("{ix}\n")).unwrap();
            git::testing::run(&dir, &["add", "log.txt"]);
            git::testing::run(&dir, &["commit", "-m", &format!("c-{ix:02}")]);
        }
        let first_head = git::branches::resolve(&Host::Local, &dir, "HEAD").unwrap();
        let (head, skip) = history_page(false, &[], &first_head);
        let mut commits = git::history::read(&Host::Local, &dir, &head, skip).unwrap();
        assert_eq!(commits.len(), 50);
        assert_eq!(commits[0].subject, "c-54");
        assert_eq!(commits[49].subject, "c-05");

        // An agent adds two commits before the user asks for the second page.
        for ix in 55..57 {
            std::fs::write(dir.join("log.txt"), format!("{ix}\n")).unwrap();
            git::testing::run(&dir, &["commit", "-am", &format!("c-{ix:02}")]);
        }
        let moved_head = git::branches::resolve(&Host::Local, &dir, "HEAD").unwrap();
        assert_ne!(moved_head, first_head);
        let (head, skip) = history_page(true, &commits, &moved_head);
        let next = git::history::read(&Host::Local, &dir, &head, skip).unwrap();
        commits.extend(next);
        let subjects: Vec<_> = commits.iter().map(|c| c.subject.as_str()).collect();
        let expected: Vec<_> = (0..55).rev().map(|ix| format!("c-{ix:02}")).collect();
        assert_eq!(subjects, expected);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

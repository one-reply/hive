//! Compare and History sections: committed changes against a base or a selected commit.
use super::*;
use crate::ui::copied::Copied;
use hive_core::git::history::{Commit, relative_date};

const SHORT_OID: usize = 7;
const COMMIT_HIGHLIGHT_OPACITY: f32 = 0.08;

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(SHORT_OID)]
}

/// Whether the History filter keeps `commit`: `query`, lowercased, is in its subject or
/// author, or starts its object ID.
// shortcut: only the loaded pages are searched; ask Git (`log --grep`) once whole-history
// search is needed.
fn commit_matches(commit: &Commit, query: &str) -> bool {
    commit.subject.to_lowercase().contains(query)
        || commit.author.to_lowercase().contains(query)
        || commit.oid.starts_with(query)
}

impl GitPanel {
    pub(super) fn compare(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let base_hover = Hover::new("compare-base", window, cx);
        let state = self.git.read(cx);
        let base = state.base.clone();
        let loading = state.review_loading;
        let failed = state.error.is_some();
        let files = state.files.clone();
        let muted = cx.theme().muted_foreground;
        let mut content = v_flex().gap_1().child(
            v_flex()
                .mt_2()
                .gap_1()
                .min_w_0()
                .child(
                    Button::new("compare-base")
                        .cursor_pointer()
                        .w_full()
                        .min_w_0()
                        .icon(Lucide::GitCompareArrows)
                        .label(base.as_deref().map_or_else(
                            || "Choose base…".to_string(),
                            |reference| hive_core::git::branches::short_name(reference).to_string(),
                        ))
                        .dropdown_caret(true)
                        .tooltip("Compare against another branch")
                        .on_click(cx.listener(|this, _, window, cx| {
                            git_controls::branches(this.git.clone(), true, window, cx)
                        }))
                        .smooth_hover(ButtonLook::Outline, &base_hover, cx)
                        .debug_selector(|| "compare-base".into()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(META_TEXT)
                        .text_color(muted)
                        .child("Base → HEAD · commits only"),
                ),
        );
        if let Some(base) = base.clone() {
            content = content.children(self.review_files(
                &files,
                DiffSource::Compare(base),
                "git-compare-files",
                window,
                cx,
            ));
        }
        if loading {
            content = content.child(loading_row("Comparing…", window, cx));
        } else if files.is_empty() && !failed {
            content = content.child(if base.is_none() {
                empty_state(
                    Lucide::GitCompareArrows,
                    "No base branch",
                    "Choose a branch to compare HEAD with.",
                    cx,
                )
            } else {
                empty_state(
                    Lucide::CircleCheck,
                    "Nothing to compare",
                    "No committed differences from this base.",
                    cx,
                )
            });
        }
        content.into_any_element()
    }

    pub(super) fn history(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let back_hover = Hover::new("history-back", window, cx);
        let more_hover = Hover::new("history-more", window, cx);
        let commit_count = self.git.read(cx).commits.len();
        let commit_hovers: Vec<Hover> = (0..commit_count)
            .map(|i| Hover::new(("commit", i), window, cx))
            .collect();
        let state = self.git.read(cx);
        let loading = state.review_loading;
        let files = state.files.clone();
        let muted = cx.theme().muted_foreground;
        let mut content = v_flex().gap_0p5();
        if let Some(commit) = state.selected_commit.clone() {
            let oid = commit.oid.clone();
            content = content
                .child(
                    Button::new("history-back")
                        .cursor_pointer()
                        .xsmall()
                        .mt_3()
                        .icon(Lucide::ArrowLeft)
                        .label("All commits")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git
                                .update(cx, |g, cx| g.set_section(Section::History, cx))
                        }))
                        .smooth_hover(ButtonLook::Ghost, &back_hover, cx),
                )
                .child(
                    v_flex()
                        .mx_1()
                        .mb_1()
                        .p_2()
                        .gap_0p5()
                        .rounded_md()
                        .border_l_2()
                        .border_color(cx.theme().info)
                        .bg(cx.theme().info.opacity(COMMIT_HIGHLIGHT_OPACITY))
                        .child(div().text_size(TITLE_TEXT).child(commit.subject.clone()))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .text_size(META_TEXT)
                                .text_color(muted)
                                .child(
                                    div()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(cx.theme().warning)
                                        .child(short(&oid).to_string()),
                                )
                                .child("· against first parent"),
                        )
                        .child(self.history_commit_actions(&commit, window, cx)),
                )
                .children(self.review_files(
                    &files,
                    DiffSource::Commit(oid),
                    "git-commit-files",
                    window,
                    cx,
                ));
            if loading {
                content = content.child(loading_row("Loading files…", window, cx));
            }
            return content.into_any_element();
        }
        let commits = state.commits.clone();
        let more = state.history_more;
        let arrival = Arrival::of("git-history-commits", !commits.is_empty(), window, cx);
        let query = self.commit_filter.read(cx).value().trim().to_lowercase();
        let shown: Vec<_> = commits
            .into_iter()
            .zip(commit_hovers)
            .enumerate()
            .filter(|(_, (commit, _))| commit_matches(commit, &query))
            .collect();
        if shown.is_empty() && !query.is_empty() && !loading {
            content = content.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(META_TEXT)
                    .text_color(muted)
                    .child("No loaded commit matches"),
            );
        }
        content = content.children(shown.into_iter().map(|(i, (commit, hover))| {
            let selected = commit.clone();
            let button = Button::new(("commit", i))
                .accessibility_label(format!(
                    "Open commit {}: {}",
                    short(&commit.oid),
                    commit.subject
                ))
                .w_full()
                .h_auto()
                .justify_start()
                .px_2()
                .py_1()
                .gap_0p5()
                .rounded_md()
                .cursor_pointer()
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .child(
                            div()
                                .text_size(META_TEXT + px(1.))
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(commit.subject.clone()),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .text_size(META_TEXT)
                                .text_color(muted)
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(cx.theme().warning)
                                        .child(short(&commit.oid).to_string()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(cx.theme().info)
                                        .child(commit.author.clone()),
                                )
                                .child(div().flex_none().child(relative_date(&commit.date))),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git
                        .update(cx, |g, cx| g.select_commit(selected.clone(), cx))
                }))
                .smooth_hover(ButtonLook::Ghost, &hover, cx);
            risen(button, arrival.row(i))
        }));
        if loading {
            content = content.child(loading_row("Loading commits…", window, cx));
        } else if more {
            content = content.child(
                h_flex().justify_center().py_2().child(
                    Button::new("history-more")
                        .cursor_pointer()
                        .label("Load 50 more")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.update(cx, |g, cx| g.load_review(true, cx))
                        }))
                        .smooth_hover(ButtonLook::Outline, &more_hover, cx),
                ),
            );
        }
        content.into_any_element()
    }

    /// What the user can do with the commit open in History: copy its ID, start a branch
    /// from it, or undo it with a new commit.
    fn history_commit_actions(
        &self,
        commit: &Commit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let copied = Copied::new("history-copy-sha", window, cx);
        let copy_hover = Hover::new("history-copy-sha", window, cx);
        let branch_hover = Hover::new("history-branch", window, cx);
        let revert_hover = Hover::new("history-revert", window, cx);
        let busy = self.git.read(cx).is_busy();
        let revert_blocker = self.with_facts(cx, availability::revert);
        let label = format!("{} {}", short(&commit.oid), commit.subject);
        let (oid, branch_oid, revert_oid) =
            (commit.oid.clone(), commit.oid.clone(), commit.oid.clone());
        let revert_label = label.clone();
        h_flex()
            .pt_1()
            .gap_1()
            .child(
                Button::new("history-copy-sha")
                    .cursor_pointer()
                    .xsmall()
                    .icon(copied.icon())
                    .label("Copy SHA")
                    .on_click(move |_, _, cx| copied.copy(oid.clone(), cx))
                    .smooth_hover(ButtonLook::Ghost, &copy_hover, cx),
            )
            .child(
                Button::new("history-branch")
                    .cursor_pointer()
                    .xsmall()
                    .icon(Lucide::GitBranchPlus)
                    .label("Branch from here…")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(target) = this.git.read(cx).target.clone() else {
                            return;
                        };
                        let start = git_controls::Start::Commit {
                            oid: branch_oid.clone(),
                            label: label.clone(),
                        };
                        git_controls::create_branch(this.git.clone(), target, start, window, cx);
                    }))
                    .smooth_hover(ButtonLook::Ghost, &branch_hover, cx),
            )
            .child(
                Button::new("history-revert")
                    .cursor_pointer()
                    .xsmall()
                    .icon(Lucide::Undo2)
                    .label("Revert…")
                    .disabled(busy || revert_blocker.is_some())
                    .tooltip(revert_blocker.map_or(
                        "Add a commit that undoes this one",
                        Blocker::explanation,
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        git_controls::confirm(
                            this.git.clone(),
                            Action::Revert {
                                commit: revert_oid.clone(),
                            },
                            git_controls::Confirmation {
                                title: "Revert Commit",
                                description: format!(
                                    "A new commit on this branch will undo {revert_label}. Nothing is pushed."
                                ),
                                ok_text: "Revert",
                                risk: git_controls::Risk::Reversible,
                            },
                            window,
                            cx,
                        );
                    }))
                    .smooth_hover(ButtonLook::Ghost, &revert_hover, cx),
            )
    }

    fn review_files(
        &self,
        files: &[FileChange],
        source: DiffSource,
        list: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let arrival = Arrival::of(list, !files.is_empty(), window, cx);
        let filter = self.filter.read(cx).value().to_lowercase();
        files
            .iter()
            .filter(|f| f.path.to_lowercase().contains(&filter))
            .enumerate()
            .map(|(i, f)| {
                let row = self.file_row(f, source.clone(), i, false, window, cx);
                risen(div().child(row), arrival.row(i)).into_any_element()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Commit, commit_matches};

    #[test]
    fn the_history_filter_matches_subject_author_or_an_id_prefix() {
        let commit = Commit {
            oid: "b4eb94f00ec0aaa2554e0307c2d8f85833458738".into(),
            subject: "Fix the Parser".into(),
            author: "Ada Lovelace".into(),
            date: "2026-12-21T10:00:00+02:00".into(),
        };
        for query in ["", "parser", "fix the", "ada", "b4eb94f"] {
            assert!(commit_matches(&commit, query), "{query}");
        }
        // The ID matches from its start only, so a short query does not hit every commit.
        for query in ["94f00", "grace", "merge"] {
            assert!(!commit_matches(&commit, query), "{query}");
        }
    }
}

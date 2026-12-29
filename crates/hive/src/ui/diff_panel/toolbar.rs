//! Review source, changed lines, hunk navigation and view mode.
use super::*;
use hive_core::git::status::LineStats;

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Summary {
    files: usize,
    lines: Option<(usize, usize)>,
}

/// A partially staged path has two blocks. Missing or overflowing stats give no total.
pub(super) fn summary<'a>(entries: impl Iterator<Item = (&'a str, Option<LineStats>)>) -> Summary {
    let mut paths = std::collections::HashSet::new();
    let mut counts = Some((0usize, 0usize));
    for (path, stats) in entries {
        paths.insert(path);
        counts = counts.zip(stats).and_then(|((added, removed), lines)| {
            Some((
                added.checked_add(lines.added)?,
                removed.checked_add(lines.removed)?,
            ))
        });
    }
    Summary {
        files: paths.len(),
        lines: counts.filter(|_| !paths.is_empty()),
    }
}

impl DiffPanel {
    pub(super) fn toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let [prev_hover, next_hover, refresh_hover] =
            ["diff-prev", "diff-next", "diff-refresh"].map(|id| Hover::new(id, window, cx));
        let notes_hover = Hover::new("review-notes", window, cx);
        let review = self.review.read(cx);
        let request = &review.request;
        let note_count = self.git.read(cx).notes(&request.target).len();
        let source = match &request.source {
            DiffSource::WorkingTree | DiffSource::Staged | DiffSource::Untracked => {
                "Files changed".into()
            }
            DiffSource::Commit(oid) => {
                format!(
                    "Commit {} · first parent",
                    oid.chars().take(7).collect::<String>()
                )
            }
            DiffSource::Compare(base) => format!("{base} … HEAD · committed"),
        };
        let store = self.store.clone();
        let split = store.read(cx).state.settings.diff_split;
        let mode = crate::ui::segmented::icon_segmented(
            "diff-mode",
            [
                (false, Lucide::Rows2, "Unified"),
                (true, Lucide::Columns2, "Split"),
            ],
            split,
            move |value, _, cx| {
                if value != split {
                    store.update(cx, |s, cx| s.set_diff_split(value, cx));
                }
            },
            window,
            cx,
        );

        let files = self.summary.files;
        h_flex()
            .px_3()
            .py_2()
            .gap_1()
            .flex_wrap()
            .items_center()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(source),
            )
            .when(files > 0, |row| {
                row.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(cx.theme().secondary)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(files.to_string()),
                )
            })
            .when_some(self.summary.lines, |row, (added, removed)| {
                row.child(
                    crate::ui::git_panel::line_counts(added, removed, cx.theme().background, cx)
                        .ml_2(),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("review-notes")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::MessageSquareText)
                    .label(note_count.to_string())
                    .accessibility_label(format!("Review notes · {note_count}"))
                    .tooltip("Review notes")
                    .disabled(note_count == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.review_prompt(window, cx)))
                    .smooth_hover(ButtonLook::Ghost, &notes_hover, cx),
            )
            .child(
                Button::new("diff-prev")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::ArrowUp)
                    .accessibility_label("Previous hunk")
                    .tooltip("Previous hunk")
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(false, cx)))
                    .smooth_hover(ButtonLook::Ghost, &prev_hover, cx),
            )
            .child(
                Button::new("diff-next")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::ArrowDown)
                    .accessibility_label("Next hunk")
                    .tooltip("Next hunk")
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(true, cx)))
                    .smooth_hover(ButtonLook::Ghost, &next_hover, cx),
            )
            .child(
                Button::new("diff-refresh")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::RefreshCw)
                    .accessibility_label("Refresh diff")
                    .tooltip("Refresh diff")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.review.update(cx, |r, cx| r.reload(cx));
                    }))
                    .smooth_hover(ButtonLook::Ghost, &refresh_hover, cx),
            )
            .child(mode)
    }
}

#[cfg(test)]
mod tests {
    use super::{LineStats, Summary, summary};

    #[test]
    fn counts_a_partially_staged_path_once_and_never_shows_partial_totals() {
        let first = Some(LineStats {
            added: 5,
            removed: 2,
        });
        let second = Some(LineStats {
            added: 2,
            removed: 1,
        });
        assert_eq!(
            summary([("a", first), ("b", second), ("a", second)].into_iter()),
            Summary {
                files: 2,
                lines: Some((9, 4))
            }
        );
        assert_eq!(summary([("a", first), ("b", None)].into_iter()).lines, None);
        let huge = Some(LineStats {
            added: usize::MAX,
            removed: 0,
        });
        assert_eq!(summary([("a", first), ("b", huge)].into_iter()).lines, None);
        assert_eq!(summary(std::iter::empty()), Summary::default());
    }
}

//! The run's title, status, measurements and recovery notices above the tabs.
use super::*;
use crate::ui::disclosure::{inline_error, openness, reveal_after_gap};

/// Longest task title shown on one line before it is cut with an ellipsis.
const TITLE_CHARS: usize = 110;
const HEADER_GAP: Rems = rems(0.5);
/// Stage clocks show whole seconds.
const CLOCK_TICK: Duration = Duration::from_secs(1);

impl RunView {
    /// Repaints once a second while a stage is being timed, so its clock moves.
    pub(super) fn tick_while(&mut self, recording: bool, cx: &mut Context<Self>) {
        if !recording {
            self.timer = None;
            return;
        }
        if self.timer.is_none() {
            self.timer = Some(cx.spawn(async |view, cx| {
                cx.background_executor().timer(CLOCK_TICK).await;
                let _ = view.update(cx, |this, cx| {
                    this.timer.take();
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn header(
        &mut self,
        run: &Run,
        sessions: &[LiveSession],
        range: Option<(u64, u64)>,
        stopped: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let pipelines = AppState::get(cx).pipelines.clone();
        let request = sessions
            .iter()
            .find(|s| s.request_action().is_some())
            .and_then(|s| s.status);
        let mut phase = if run.pending_launch().is_some() {
            "Awaiting SSH confirmation".to_owned()
        } else {
            phase_label(run)
        };
        if let Some(status) = request {
            phase = format!("{phase} · {}", status.label());
        }
        let status = RunStatus::of(
            run.phase(),
            pipelines.read(cx).error(run.id()).is_some(),
            request.is_some(),
        );
        let mut top = v_flex().px_5().pt_4().pb_3().gap(HEADER_GAP);
        let mut title = h_flex().gap_2().items_start().child(
            div()
                .flex_1()
                .min_w_0()
                .text_lg()
                .font_weight(FontWeight::MEDIUM)
                .child(task_title(run.task())),
        );
        if run.task().lines().count() > 1 || run.task().chars().count() > TITLE_CHARS {
            title = title.child(button(
                "task-description",
                if self.description_open {
                    "Hide task"
                } else {
                    "Full task"
                },
                ButtonLook::Ghost,
                w,
                cx,
                |v, _, cx| {
                    v.description_open = !v.description_open;
                    cx.notify();
                },
            ));
        }
        top = top.child(title);
        let unfolded = openness("task-unfold", self.description_open, w, cx);
        if unfolded > 0. {
            let task = div()
                .id("task-scroll")
                .max_h(rems(6.))
                .overflow_y_scroll()
                .text_sm()
                .child(SelectableText::new("full-task", run.task().to_owned()));
            top = top.child(reveal_after_gap("task-fold", unfolded, HEADER_GAP, task));
        }
        let mut meta = h_flex()
            .gap_x_4()
            .gap_y_1()
            .flex_wrap()
            .child(status_pill(
                phase,
                status_color(status, cx.theme().background, cx),
            ))
            .child(meta_fact(Lucide::Workflow, run.template().name.clone(), cx))
            .children(Self::scope_facts(run, cx));
        if let Some((start, end)) = range {
            meta = meta.child(meta_fact(
                Lucide::Timer,
                format!("{} elapsed", elapsed::duration(end.saturating_sub(start))),
                cx,
            ));
            let invocations = run
                .timings()
                .iter()
                .filter(|row| row.attempt.is_some())
                .count();
            if invocations > 0 {
                meta = meta.child(meta_fact(
                    Lucide::Bot,
                    count(invocations, "agent session", "agent sessions"),
                    cx,
                ));
            }
        }
        if self.tab != RunTab::Activity && !run.review_decisions().is_empty() {
            meta = meta.child(button(
                "show-review-decisions",
                "Review decisions",
                ButtonLook::Ghost,
                w,
                cx,
                |view, _, cx| {
                    view.tab = RunTab::Activity;
                    cx.notify();
                },
            ));
        }
        top = top.child(meta);
        if !stopped {
            top = top.children(self.checkpoint_actions(run, sessions, w, cx));
        }
        top = top.children(inline_error(
            "run-error",
            self.error.clone().map(Into::into),
            HEADER_GAP,
            w,
            cx,
        ));
        if let Some(error) = pipelines.read(cx).error(self.id).map(str::to_owned) {
            let restore = pipelines
                .read(cx)
                .lost_worktree(self.id)
                .then(|| self.restore_button(pipelines.read(cx).is_restoring(self.id), w, cx));
            top = top.child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        // A path in the reason is long: it wraps beside the icon.
                        h_flex()
                            .max_w_full()
                            .min_w_0()
                            .items_start()
                            .gap_2()
                            .child(
                                Icon::new(Lucide::CircleAlert)
                                    .flex_none()
                                    .size_4()
                                    .mt_0p5()
                                    .text_color(cx.theme().warning),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .child(SelectableText::new("pipeline-failure", error)),
                            ),
                    )
                    .children(restore)
                    .child(button(
                        "retry-run",
                        if run.pending_launch().is_some() {
                            "Retry submission"
                        } else {
                            "Retry interrupted work"
                        },
                        ButtonLook::Outline,
                        w,
                        cx,
                        |v, _, cx| v.retry(cx),
                    )),
            );
        }
        top
    }

    fn restore_button(
        &self,
        restoring: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = ElementId::from("restore-worktrees");
        let hover = Hover::new(id.clone(), w, cx);
        Button::new(id)
            .cursor_pointer()
            .small()
            .icon(Lucide::FolderGit2)
            .label("Restore worktree")
            .tooltip("Put the worktree back on its branch with the files of the last review")
            .loading(restoring)
            .on_click(cx.listener(|view, _, _, cx| {
                AppState::get(cx)
                    .pipelines
                    .clone()
                    .update(cx, |p, cx| p.restore_worktrees(view.id, cx));
            }))
            .smooth_hover(ButtonLook::Primary, &hover, cx)
            .into_any_element()
    }

    /// What the run works on: the repositories it changes, or the repositories a test run's
    /// testers may read. A test run's target is in its task.
    fn scope_facts(run: &Run, cx: &App) -> Vec<Div> {
        if !run.is_test() {
            let repos = run
                .lanes()
                .iter()
                .map(|l| &l.project)
                .collect::<HashSet<_>>()
                .len();
            return vec![meta_fact(
                Lucide::FolderGit2,
                count(repos, "repository", "repositories"),
                cx,
            )];
        }
        if run.context().is_empty() {
            return vec![];
        }
        vec![meta_fact(
            Lucide::FolderGit2,
            count(
                run.context().len(),
                "context repository",
                "context repositories",
            ),
            cx,
        )]
    }

    pub(super) fn navigation(
        &self,
        sessions: &[LiveSession],
        stopped: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = RunTab::shown(self.run.as_deref());
        let tabs = TabBar::new("pipeline-run-tabs")
            .segmented()
            .selected_index(
                shown
                    .iter()
                    .position(|t| *t == self.tab)
                    .unwrap_or_default(),
            )
            .children(shown.iter().map(|tab| {
                // `Tab::icon` would drop the label, so the icon goes in as content.
                // Without its own color it follows the tab's selected and idle text.
                Tab::new()
                    .hover_key(*tab as u64)
                    .aria_label(tab.label())
                    .cursor_pointer()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(Icon::new(tab.icon()).size_3p5())
                            .child(tab.label()),
                    )
            }))
            .on_click(cx.listener(move |this, ix: &usize, _, cx| {
                if let Some(tab) = shown.get(*ix) {
                    this.tab = *tab;
                }
                if this.tab == RunTab::Changes && this.review.read(cx).repos().is_none() {
                    this.refresh_changes(cx);
                }
                cx.notify();
            }));
        let mut navigation = h_flex()
            .px_5()
            .pb_2()
            .gap_2()
            .flex_wrap()
            .flex_none()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(tabs);
        if !stopped {
            let mut actions = h_flex().ml_auto().gap_2();
            if let [session] = sessions
                && session.request_action().is_none()
            {
                let ticket = session.ticket;
                actions = actions.child(button_with_size(
                    "open-active-session",
                    "Open agent session",
                    ButtonLook::Outline,
                    ButtonSize::Medium,
                    w,
                    cx,
                    move |v, w, cx| v.terminal(ticket, w, cx),
                ));
            }
            navigation = navigation.child(actions.child(button_with_size(
                "cancel-pipeline",
                "Stop run",
                ButtonLook::Danger,
                ButtonSize::Medium,
                w,
                cx,
                |v, w, cx| v.stop(w, cx),
            )));
        }
        navigation
    }
}

pub(in crate::ui::workspace::pipelines) fn task_title(task: &str) -> String {
    let full = task.trim().lines().next().unwrap_or_default();
    if full.chars().count() > TITLE_CHARS {
        let cut: String = full.chars().take(TITLE_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        full.to_owned()
    }
}

/// A neutral fact about the run, shaped like the status pill so the row reads as one set.
/// A read-only fact about the run: icon and muted text, with no outline that would read as a
/// button.
fn meta_fact(icon: Lucide, text: impl Into<SharedString>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .flex_none()
        .gap_1p5()
        .text_xs()
        .text_color(muted)
        .child(Icon::new(icon).size_3().text_color(muted))
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::task_title;

    #[test]
    fn task_title_shows_the_first_line_and_cuts_long_ones_on_characters() {
        assert_eq!(task_title("  Fix login\nwith details"), "Fix login");
        let long = "я".repeat(200);
        let title = task_title(&long);
        assert_eq!(title.chars().count(), 110);
        assert!(title.ends_with('…'));
    }
}

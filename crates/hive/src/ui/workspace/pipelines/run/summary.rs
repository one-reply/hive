//! An inline completion card with an at-a-glance scorecard, per-repository delivery tracks,
//! and an expandable digest of acceptance proof, reviewer notes, and Markdown stage reports.
use super::acceptance::bug_report;
use super::*;
use crate::ui::copied::Copied;
use crate::ui::hover::SmoothHoverBg as _;
use gpui_kit::base::{
    MotionReveal,
    motion::{Transition, transition},
};

mod reports;
mod scorecard;
use reports::reports_text;
pub(super) use scorecard::DiffSummary;
use scorecard::{ChipTarget, ScoreChip, Scorecard};

const REVEAL_DURATION: Duration = Duration::from_millis(260);
const REPORTS_UNFOLD_DURATION: Duration = Duration::from_millis(220);

fn reveal_progress(phase: Phase, window: &mut Window, cx: &mut App) -> Option<f32> {
    let accepted = phase == Phase::Accepted;
    let progress = transition(
        "pipeline-completion-progress",
        if accepted { 1.0_f32 } else { 0.0 },
        Transition::new(REVEAL_DURATION).ease(ease_in_out),
        window,
        cx,
    );
    accepted.then_some(progress)
}

impl RunView {
    pub(super) fn completion_summary(
        &self,
        run: &Run,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let progress = reveal_progress(run.phase(), w, cx)?;
        let (scorecard, repo_diffs) = {
            let repos = self
                .review
                .read(cx)
                .repos()
                .and_then(|r| r.as_ref().ok())
                .map(Vec::as_slice);
            let scorecard = Scorecard::of(run, repos, self.since_feedback);
            let diffs: Vec<(usize, DiffSummary)> = repos
                .into_iter()
                .flatten()
                .filter_map(|repo| Some((repo.lane, DiffSummary::of_files(&repo.files)?)))
                .collect();
            (scorecard, diffs)
        };
        let delivery = self.delivery(run, &repo_diffs, w, cx);
        let test_summary = run
            .is_test()
            .then(|| self.completed_test_artifacts(run, w, cx))
            .flatten();
        let success = cx.theme().success;
        let readable_success = theme::readable(success, cx.theme().secondary);
        let unfolded = transition(
            ("completion-reports-unfold", "progress"),
            if self.summary_expanded { 1.0_f32 } else { 0. },
            Transition::new(REPORTS_UNFOLD_DURATION).ease(ease_in_out),
            w,
            cx,
        );
        let toggle_label = if self.summary_expanded {
            "Hide reports"
        } else {
            "Show reports"
        };
        let toggle = button_with_icon(
            "completion-reports",
            toggle_label,
            Icon::new(Lucide::ChevronDown).rotate(radians(std::f32::consts::PI * unfolded)),
            ButtonLook::Outline,
            w,
            cx,
            |view, _, cx| {
                view.summary_expanded = !view.summary_expanded;
                cx.notify();
            },
        );
        let copied = Copied::new("copy-completion-reports", w, cx);
        let copy = button_with_icon(
            "copy-completion-reports",
            "Copy reports",
            copied.icon(),
            ButtonLook::Outline,
            w,
            cx,
            move |view, _, cx| view.copy_reports(&copied, cx),
        );
        let header = h_flex()
            .gap_2p5()
            .flex_wrap()
            .items_center()
            .child(crate::ui::stage_role::tile(
                Lucide::CircleCheck,
                readable_success,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(heading(scorecard.title))
                    .child(subtle(scorecard.subtitle, cx)),
            )
            .child(h_flex().gap_1().child(copy).child(toggle));

        let strip = Self::render_scorecard(&scorecard.chips, scorecard.diff, w, cx);

        // No card gap: inner spacing unfolds smoothly with the report digest instead of jumping.
        let card = card(cx)
            .gap_0()
            .border_1()
            .border_color(success.opacity(0.32))
            .child(header)
            .child(div().pt_2p5().child(strip))
            .children(delivery.map(|rows| div().pt_2p5().child(rows)))
            .children(test_summary.map(|summary| div().pt_2p5().child(summary)))
            .when(self.summary_expanded || unfolded > 0., |card| {
                let digest = div()
                    .pt_3()
                    .opacity(unfolded)
                    .child(self.reports_digest(run, w, cx))
                    .into_any_element();
                card.child(MotionReveal::new(
                    "completion-reports-reveal",
                    unfolded,
                    digest,
                ))
            });
        let block = div()
            .px_5()
            .pt_3()
            .child(card)
            .opacity(progress)
            .into_any_element();
        Some(if progress < 1.0 {
            MotionReveal::new("pipeline-completion-reveal", progress, block).into_any_element()
        } else {
            block
        })
    }

    fn render_scorecard(
        chips: &[ScoreChip],
        diff: Option<(DiffSummary, bool)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let surface = cx.theme().secondary;
        let mut row = h_flex().gap_1p5().flex_wrap();
        for (ix, chip) in chips.iter().enumerate() {
            let ink = theme::readable(chip.tone.color(cx), surface);
            let tint = chip.tone.color(cx).opacity(STATUS_TINT_OPACITY);
            let content = h_flex()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_md()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .child(Icon::new(chip.icon).size_3().text_color(ink))
                .child(chip.label.clone());
            if let Some(target) = chip.target {
                let id = ElementId::from(("scorecard-chip", ix));
                let hover = Hover::new(id.clone(), w, cx);
                let interactive = content.id(id).cursor_pointer().hover_bg(
                    &hover,
                    tint,
                    chip.tone.color(cx).opacity(0.22),
                );
                row = row.child(on_activate(
                    interactive,
                    cx,
                    move |view, _, cx| match target {
                        ChipTarget::Checks => view.open_checks(cx),
                        ChipTarget::Reports => {
                            view.summary_expanded = !view.summary_expanded;
                            cx.notify();
                        }
                    },
                ));
            } else {
                row = row.child(content.bg(tint));
            }
        }
        if let Some((stats, since_feedback)) = diff {
            let id = ElementId::from("scorecard-diff-chip");
            let hover = Hover::new(id.clone(), w, cx);
            let bg = cx.theme().background;
            let muted = cx.theme().muted_foreground;
            let label = if since_feedback {
                format!("{} since feedback", count(stats.files, "file", "files"))
            } else {
                count(stats.files, "file", "files")
            };
            let mut pill = h_flex()
                .id(id)
                .cursor_pointer()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .hover_bg(&hover, bg, cx.theme().button_hover)
                .child(Icon::new(Lucide::FileDiff).size_3().text_color(muted))
                .child(div().child(label));
            if let Some((added, removed)) = stats.lines {
                pill = pill
                    .child(
                        div()
                            .text_color(theme::readable(cx.theme().success, bg))
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .text_color(theme::readable(cx.theme().danger, bg))
                            .child(format!("−{removed}")),
                    );
            }
            row = row.child(on_activate(pill, cx, |view, _, cx| view.open_changes(cx)));
        }
        row
    }

    fn completed_test_artifacts(
        &self,
        run: &Run,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let report = bug_report(run, cx);
        let folder = run.test_folder().map(Path::to_path_buf);
        if report.is_none() && folder.is_none() {
            return None;
        }
        let mut box_card = v_flex()
            .p_3()
            .gap_2()
            .rounded_md()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border);
        if let Some(report) = report {
            box_card = box_card.child(report);
        }
        if let Some(folder) = folder {
            box_card = box_card.child(h_flex().child(button_with_icon(
                "open-completed-test-evidence",
                "Open evidence folder",
                Lucide::FolderOpen,
                ButtonLook::Outline,
                w,
                cx,
                move |_, _, cx| cx.reveal_path(&folder),
            )));
        }
        Some(box_card)
    }

    fn copy_reports(&self, copied: &Copied, cx: &mut Context<Self>) {
        if let Some(run) = &self.run {
            copied.copy(reports_text(run), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, REVEAL_DURATION, reveal_progress};
    use gpui_kit as gpui;

    #[gpui::test]
    fn accepting_reveals_the_block_once(cx: &mut gpui::TestAppContext) {
        use gpui::prelude::*;
        struct Notice(Phase, Option<f32>);
        impl Render for Notice {
            fn render(
                &mut self,
                w: &mut gpui::Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                self.1 = reveal_progress(self.0, w, cx);
                gpui::div()
            }
        }
        cx.update(gpui_kit::init);
        let (notice, cx) = cx.add_window_view(|_, _| Notice(Phase::Acceptance, None));
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert!(notice.read_with(cx, |n, _| n.1).is_none());
        notice.update(cx, |n, cx| {
            n.0 = Phase::Accepted;
            cx.notify();
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(notice.read_with(cx, |n, _| n.1), Some(0.));
        cx.background_executor.advance_clock(REVEAL_DURATION / 2);
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert!(notice.read_with(cx, |n, _| n.1.is_some_and(|p| p > 0. && p < 1.)));
        cx.background_executor.advance_clock(REVEAL_DURATION);
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(notice.read_with(cx, |n, _| n.1), Some(1.));
    }
}

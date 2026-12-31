//! An inline completion notice keeps the current tab and reveals its saved reports on demand.
use super::*;
use crate::ui::copied::Copied;
use gpui_kit::base::{
    MotionReveal,
    motion::{Transition, transition},
};
use hive_core::pipeline::{CheckTally, Report};

const REVEAL_DURATION: Duration = Duration::from_millis(260);
const REPORTS_UNFOLD_DURATION: Duration = Duration::from_millis(220);
const REPORTS_MAX_HEIGHT: f32 = 12.;

fn check_outcome(tally: CheckTally) -> String {
    match tally.required {
        0 => "No required commands".into(),
        1 => format!("{}/1 required check passed", tally.passed),
        n => format!("{}/{n} required checks passed", tally.passed),
    }
}

/// Scenarios confirmed and findings left, the outcome of a test run.
fn test_outcome(run: &Run) -> String {
    let (confirmed, total) = run.confirmed_scenarios();
    let findings = run.notes().len();
    format!(
        "{confirmed}/{total} scenarios confirmed   ·   {}",
        count(findings, "finding", "findings")
    )
}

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
        let delivery = self.delivery(run, w, cx);
        let repairs = run.repair_rounds();
        let success = cx.theme().success;
        // Sampled every frame, so the reports keep their progress while they fold away.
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
        let (title, outcome) = if run.is_test() {
            ("Testing complete", test_outcome(run))
        } else {
            (
                "Run complete",
                format!(
                    "{}   ·   {repairs} automatic repair {}",
                    check_outcome(run.check_tally()),
                    if repairs == 1 { "round" } else { "rounds" }
                ),
            )
        };
        let header = h_flex()
            .gap_2()
            .flex_wrap()
            .child(Icon::new(Lucide::CircleCheck).text_color(success))
            .child(heading(title))
            .child(subtle(outcome, cx))
            .child(div().flex_1())
            .child(h_flex().gap_1().child(copy).child(toggle));
        // No card gap: the spacing above the reports unfolds with them instead of jumping.
        let card = card(cx)
            .gap_0()
            .border_color(success.opacity(0.35))
            .child(header)
            .children(delivery)
            .when(self.summary_expanded || unfolded > 0., |card| {
                let reports = div()
                    .pt_2()
                    .opacity(unfolded)
                    .child(
                        div()
                            .id("completion-reports-scroll")
                            .max_h(rems(REPORTS_MAX_HEIGHT))
                            .overflow_y_scroll()
                            .child(reports(run, cx)),
                    )
                    .into_any_element();
                card.child(MotionReveal::new(
                    "completion-reports-reveal",
                    unfolded,
                    reports,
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

    /// Puts every listed report on the clipboard as Markdown and says so on the button.
    fn copy_reports(&self, copied: &Copied, cx: &mut Context<Self>) {
        if let Some(run) = &self.run {
            copied.copy(reports_text(run), cx);
        }
    }
}

/// The stages whose latest report the card lists, in order, with that report: every lane
/// that was given work, then every review.
fn listed_reports(run: &Run) -> impl Iterator<Item = (Stage, Option<(Ticket, &Report)>)> {
    // A test run's lane is its target, which has no development report.
    let developed = if run.is_test() { 0 } else { run.lanes().len() };
    (0..developed)
        .map(Stage::Develop)
        .chain((0..run.template().reviews.len()).map(Stage::Review))
        .map(|stage| (stage, run.stage_reports(stage).next_back()))
        .filter(|(stage, report)| match stage {
            Stage::Develop(i) => run.lanes()[*i].is_assigned() || report.is_some(),
            _ => true,
        })
}

fn report_title(run: &Run, stage: Stage, report: Option<(Ticket, &Report)>) -> String {
    let mut title = stage.title(run);
    if let Some((ticket, Report::Review { .. })) = report
        && run.is_earlier_review(ticket)
    {
        title.push_str(" (before later fixes)");
    }
    title
}

/// The listed reports as Markdown, one section per stage, as the card shows them.
fn reports_text(run: &Run) -> String {
    let mut sections = Vec::new();
    for (stage, report) in listed_reports(run) {
        let mut section = format!("## {}", report_title(run, stage, report));
        if let Stage::Develop(i) = stage
            && !run.lanes()[i].worktree.as_os_str().is_empty()
        {
            section += &format!("\n\n{}", run.lanes()[i].worktree.display());
        }
        let body = report.map_or_else(
            || "No report saved for this stage.".to_owned(),
            |(_, report)| report_text(report, run),
        );
        section += &format!("\n\n{body}");
        sections.push(section);
    }
    sections.join("\n\n")
}

fn report_text(report: &Report, run: &Run) -> String {
    let lane_name = |lane: usize| run.lanes().get(lane).map_or("", |l| l.name.as_str());
    match report {
        Report::Regression { test } => format!("{} · {}", test.path, test.name),
        Report::Plan {
            assignments,
            contract,
        } => {
            let mut parts = Vec::new();
            if !contract.is_empty() {
                parts.push(format!("### Shared contract\n\n{contract}"));
            }
            for assignment in assignments {
                parts.push(format!(
                    "### {}\n\n{}\n\nAcceptance criteria:\n\n{}",
                    lane_name(assignment.lane),
                    assignment.task,
                    assignment.criteria
                ));
            }
            parts.join("\n\n")
        }
        Report::Developed { summary } => summary.clone(),
        Report::Review {
            summary, findings, ..
        } => {
            let mut text = summary.clone();
            if findings.is_empty() {
                text += "\n\nNo findings reported.";
            }
            for finding in findings {
                text += &format!(
                    "\n\n### {} · {}\n\n{}",
                    lane_name(finding.lane),
                    finding.severity.label(),
                    finding.description
                );
            }
            text
        }
    }
}

fn reports(run: &Run, cx: &App) -> Div {
    let mut body = v_flex().gap_3();
    for (stage, report) in listed_reports(run) {
        let mut section = v_flex()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(heading(report_title(run, stage, report)));
        if let Stage::Develop(i) = stage {
            let lane = &run.lanes()[i];
            if !lane.worktree.as_os_str().is_empty() {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(SelectableText::new(
                            ("summary-worktree", i),
                            lane.worktree.display().to_string(),
                        )),
                );
            }
        }
        section = match report {
            Some((ticket, report)) => section.child(handoff::report_body(ticket, report, run, cx)),
            None => section.child(subtle(
                "No report saved for this stage. See Activity for recorded handoffs.",
                cx,
            )),
        };
        body = body.child(section);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{CheckTally, check_outcome, reports_text};
    use gpui_kit as gpui;
    use hive_core::pipeline::{Assignment, Finding, Lane, Report, Run, Severity, Template};

    #[gpui::test]
    fn accepting_reveals_the_block_once(cx: &mut gpui::TestAppContext) {
        use super::{Phase, REVEAL_DURATION, reveal_progress};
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

    fn run_with_default_reviews() -> Run {
        let lane = Lane {
            name: "Web".into(),
            project: "/unused-pipeline-test-project".into(),
            base: "HEAD".into(),
            ..Lane::default()
        };
        let owner = lane.project.clone();
        Run::new(7, owner, "Task".into(), Template::default(), vec![lane]).unwrap()
    }

    fn report(run: &mut Run, report: Report) {
        let ticket = run.pending()[0];
        run.report(&ticket, report).unwrap();
    }

    #[test]
    fn copied_reports_list_each_stage_with_its_findings() {
        let mut run = run_with_default_reviews();
        let assignments = vec![Assignment {
            lane: 0,
            task: "Implement".into(),
            criteria: "Tests pass".into(),
        }];
        let plan = Report::Plan {
            assignments,
            contract: String::new(),
        };
        report(&mut run, plan);
        run.approve().unwrap();
        let developed = Report::Developed {
            summary: "Added the cart.".into(),
        };
        report(&mut run, developed);
        let finding = Finding {
            lane: 0,
            severity: Severity::Minor,
            description: "Rename `total`.".into(),
        };
        let review = Report::Review {
            summary: "Checked the diff.".into(),
            evidence: vec![],
            findings: vec![finding],
        };
        report(&mut run, review);
        assert_eq!(
            reports_text(&run),
            "## Web\n\nAdded the cart.\n\n\
             ## Code review\n\nChecked the diff.\n\n### Web · minor\n\nRename `total`.\n\n\
             ## QA\n\nNo report saved for this stage.\n\n\
             ## Security & performance\n\nNo report saved for this stage."
        );
    }

    #[test]
    fn after_a_qa_repair_only_the_code_review_is_marked_as_earlier() {
        let mut run = run_with_default_reviews();
        run.start_direct("Tests pass").unwrap();
        let developed = Report::Developed {
            summary: "Done".into(),
        };
        let reviewed = |findings| Report::Review {
            summary: "Checked".into(),
            evidence: vec![],
            findings,
        };
        report(&mut run, developed.clone());
        report(&mut run, reviewed(vec![]));
        report(
            &mut run,
            reviewed(vec![Finding {
                lane: 0,
                severity: Severity::Major,
                description: "Cart total is wrong.".into(),
            }]),
        );
        report(&mut run, developed);
        report(&mut run, reviewed(vec![]));
        let text = reports_text(&run);
        assert!(text.contains("## Code review (before later fixes)\n\nChecked"));
        assert!(text.contains("## QA\n\nChecked"));
        assert_eq!(text.matches("before later fixes").count(), 1);
    }

    #[test]
    fn copied_reports_skip_idle_lanes_and_name_missing_reports() {
        let run = run_with_default_reviews();
        assert_eq!(
            reports_text(&run),
            "## Code review\n\nNo report saved for this stage.\n\n\
             ## QA\n\nNo report saved for this stage.\n\n\
             ## Security & performance\n\nNo report saved for this stage."
        );
    }

    #[test]
    fn check_summary_counts_passed_against_required() {
        let tally = |passed, required| check_outcome(CheckTally { required, passed });
        assert_eq!(tally(0, 0), "No required commands");
        assert_eq!(tally(1, 1), "1/1 required check passed");
        assert_eq!(tally(1, 3), "1/3 required checks passed");
    }
}

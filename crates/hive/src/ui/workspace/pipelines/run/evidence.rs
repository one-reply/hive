//! User-configured checks and chronological evidence, with long output disclosed on demand.
use super::*;
use crate::ui::disclosure::{openness, reveal_after_gap};
use crate::ui::hover::SmoothHoverBg as _;
use hive_core::pipeline::{CheckOutcome, Finding, readable_history};

/// Lines of a running check's output shown under its row: its newest, as a terminal shows.
const LIVE_OUTPUT_LINES: usize = 12;
/// Space between the rows of a list; an unfolding detail carries it so it grows with it.
const LIST_GAP: Rems = rems(0.25);

/// Where a required check stands, as its row in the Checks tab shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckState {
    /// Hive is executing it now.
    Running,
    Passed,
    Failed,
    /// The user stopped it before it ended.
    Skipped,
    /// Not run yet in this pass.
    Pending,
}

impl CheckState {
    /// A check running again after a repair is running, whatever its last pass left.
    fn of(running: bool, outcome: Option<CheckOutcome>) -> Self {
        match (running, outcome) {
            (true, _) => Self::Running,
            (false, Some(CheckOutcome::Passed)) => Self::Passed,
            (false, Some(CheckOutcome::Failed)) => Self::Failed,
            (false, Some(CheckOutcome::Skipped)) => Self::Skipped,
            (false, None) => Self::Pending,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::Skipped => "Skipped",
            Self::Pending => "Pending",
        }
    }
}

/// The newest `count` lines of `output`, without the line break that ends it.
fn last_lines(output: &str, count: usize) -> &str {
    if count == 0 {
        return "";
    }
    let output = output.trim_end_matches('\n');
    let start = output
        .rmatch_indices('\n')
        .nth(count - 1)
        .map_or(0, |(at, _)| at + 1);
    &output[start..]
}

/// The newest output of the check running in `lane`, under its row while it runs. A command
/// that never ends shows here what it waits for, such as a test runner in watch mode.
fn live_output(lane: usize, output: &str, cx: &App) -> Stateful<Div> {
    let text = match last_lines(output, LIVE_OUTPUT_LINES) {
        "" => "No output yet".to_owned(),
        lines => lines.to_owned(),
    };
    div()
        .id(("live-check-output", lane))
        .rounded_md()
        .p_2()
        .bg(cx.theme().muted)
        .text_xs()
        .child(SelectableText::new(("live-check-log", lane), text))
}

/// A review's result as the Checks tab words it, and whether it let the run continue: only
/// blocking findings hold a run, the rest are notes for the user.
fn review_outcome(findings: &[Finding]) -> (String, bool) {
    let blocking = findings.iter().filter(|f| f.severity.blocks()).count();
    let notes = findings.len() - blocking;
    match (blocking, notes) {
        (0, 0) => ("Passed".into(), true),
        (0, _) => (format!("Passed · {}", count(notes, "note", "notes")), true),
        _ => (count(blocking, "finding", "findings"), false),
    }
}

impl RunView {
    pub(super) fn checks(&self, r: &Run, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex().gap(LIST_GAP).child(heading("Required checks"));
        if let Some((lane, test)) = &self.selected_test
            && let Some(check) = r
                .commands()
                .iter()
                .find(|c| c.lane == *lane && c.passed_test(test))
        {
            list = list.child(subtle(format!("{} · {test} · passed", check.command), cx));
        }
        if let Some(regression) = r.regression() {
            list = list
                .child(heading("Independent regression test"))
                .child(subtle(regression.description(), cx));
        }
        let running = AppState::get(cx).pipelines.read(cx).running_check(self.id);
        let mut count = 0;
        for (i, lane) in r
            .lanes()
            .iter()
            .enumerate()
            .filter(|(_, l)| r.shows_check(l))
        {
            count += 1;
            let live = running.as_ref().filter(|check| check.lane == i);
            // While the check runs again, the result of its last pass no longer stands.
            let result = r
                .commands()
                .iter()
                .find(|c| c.lane == i && c.command == lane.command)
                .filter(|_| live.is_none());
            let state = CheckState::of(live.is_some(), result.map(|c| c.outcome()));
            let label = state.label();
            let color = match state {
                CheckState::Running => cx.theme().ring,
                CheckState::Passed => cx.theme().success,
                CheckState::Failed => cx.theme().danger,
                CheckState::Skipped | CheckState::Pending => cx.theme().muted_foreground,
            };
            let color = theme::readable(color, cx.theme().background);
            let still = |icon: Lucide| Icon::new(icon).size_4().text_color(color);
            let icon = match state {
                CheckState::Running => {
                    super::timeline::working_icon(("working-check-icon", i), w, cx)
                }
                CheckState::Passed => still(Lucide::CircleCheck).into_any_element(),
                CheckState::Failed => still(Lucide::CircleX).into_any_element(),
                CheckState::Skipped => still(Lucide::CircleSlash).into_any_element(),
                CheckState::Pending => still(Lucide::Clock).into_any_element(),
            };
            let open = self.expanded_checks.contains(&i);
            let unfolded = openness(ElementId::from(("check-unfold", i)), open, w, cx);
            let hover = Hover::new(("check-hover", i), w, cx);
            let mut row = h_flex()
                .id(("pipeline-check", i))
                .px_2()
                .py_2()
                .gap_3()
                .rounded_md()
                .child(icon)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().truncate().child(lane.command.clone()))
                        .child(subtle(path_name(&lane.project), cx)),
                )
                .child(div().text_xs().text_color(color).child(label));
            if live.is_some() {
                let id = self.id;
                row = row.child(button_with_icon(
                    ("skip-check", i),
                    "Skip",
                    Lucide::SkipForward,
                    ButtonLook::Outline,
                    w,
                    cx,
                    move |_, _, cx| {
                        AppState::get(cx).pipelines.read(cx).skip_check(id, i);
                    },
                ));
            }
            if let Some(check) = result {
                if let Some(code) = check.exit_code {
                    row = row.child(subtle(format!("exit {code}"), cx));
                }
                row = row
                    .cursor_pointer()
                    .hover_bg(&hover, cx.theme().background, cx.theme().list_hover)
                    .child(
                        Icon::new(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size_3(),
                    )
                    .map(|row| {
                        actionable(
                            row,
                            format!("{} · {label} · {}", lane.command, path_name(&lane.project)),
                            Some(open),
                            cx,
                            move |v, cx| {
                                toggle(&mut v.expanded_checks, i);
                                cx.notify();
                            },
                        )
                    });
            }
            list = list.child(row);
            if let Some(check) = live {
                list = list.child(live_output(i, &check.output, cx));
            }
            if unfolded > 0.
                && let Some(check) = result
            {
                let output = div()
                    .id(("check-output", i))
                    .max_h(rems(12.))
                    .overflow_y_scroll()
                    .rounded_md()
                    .p_2()
                    .bg(cx.theme().muted)
                    .text_xs()
                    .child(SelectableText::new(
                        ("check-log", i),
                        if check.output.is_empty() {
                            "No output".into()
                        } else {
                            check.output.clone()
                        },
                    ));
                list = list.child(reveal_after_gap(
                    ("check-fold", i),
                    unfolded,
                    LIST_GAP,
                    output,
                ));
            }
        }
        if count == 0 {
            list =
                list.child(subtle("No required commands were configured for this run.", cx).py_3());
        }
        list = list.child(heading("Agent reviews").mt_3());
        for (i, review) in r.template().reviews.iter().enumerate() {
            let stage = Stage::Review(i);
            let state = stage.status(r, &stage.observations(r));
            let latest = r.stage_reports(stage).next_back();
            let mut label = state.label().to_owned();
            let mut color = match state {
                StageStatus::Complete => cx.theme().success,
                StageStatus::Failed | StageStatus::Interrupted => cx.theme().danger,
                StageStatus::InProgress => cx.theme().ring,
                _ => cx.theme().muted_foreground,
            };
            if !matches!(state, StageStatus::InProgress | StageStatus::Interrupted)
                && let Some((ticket, hive_core::pipeline::Report::Review { findings, .. })) = latest
            {
                if r.is_earlier_review(ticket) {
                    label = "Before later fixes".into();
                    color = cx.theme().muted_foreground;
                } else {
                    let passed;
                    (label, passed) = review_outcome(findings);
                    color = if passed {
                        cx.theme().success
                    } else {
                        cx.theme().warning
                    };
                }
            }
            let accessible = format!("{} · {label}", review.name);
            let color = theme::readable(color, cx.theme().background);
            let expanded = self.expanded_reviews.contains(&i);
            let unfolded = openness(ElementId::from(("review-unfold", i)), expanded, w, cx);
            let hover = Hover::new(("review-check-hover", i), w, cx);
            list = list.child(
                h_flex()
                    .id(("agent-check", i))
                    .px_2()
                    .py_2()
                    .gap_3()
                    .rounded_md()
                    .cursor_pointer()
                    .hover_bg(&hover, cx.theme().background, cx.theme().list_hover)
                    .child(
                        Icon::new(super::super::map::RoleKind::review(r.template(), i).icon())
                            .size_4()
                            .text_color(color),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(review.name.clone()))
                            .child(subtle(review.profile.agent.name(), cx)),
                    )
                    .child(div().text_xs().text_color(color).child(label))
                    .child(
                        Icon::new(if expanded {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size_3(),
                    )
                    .map(|row| {
                        actionable(row, accessible, Some(expanded), cx, move |v, cx| {
                            toggle(&mut v.expanded_reviews, i);
                            cx.notify();
                        })
                    }),
            );
            if unfolded > 0. {
                let mut evidence = v_flex()
                    .pl_4()
                    .py_2()
                    .gap_1()
                    .border_l_1()
                    .border_color(cx.theme().border);
                if latest.is_some() {
                    evidence = evidence.child(self.handoffs(stage, r, w, cx));
                } else {
                    evidence = evidence.child(subtle(
                        "No structured report is available for this stage.",
                        cx,
                    ));
                }
                list = list.child(reveal_after_gap(
                    ("review-fold", i),
                    unfolded,
                    LIST_GAP,
                    evidence,
                ));
            }
        }
        tab_body(list)
    }
    pub(super) fn activity(&self, r: &Run, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex()
            .gap(LIST_GAP)
            .children(self.review_decisions(r, w, cx))
            .child(heading("Activity"));
        if r.history().is_empty() {
            list = list.child(subtle("No handoffs have been recorded yet.", cx).py_3());
        }
        for (i, event) in r.history().iter().enumerate() {
            let text = event.trim();
            let first = text.lines().next().unwrap_or_default();
            let open = self.expanded_events.contains(&i);
            let unfolded = openness(ElementId::from(("event-unfold", i)), open, w, cx);
            let expandable = first.len() != text.len() || first.chars().count() > 85;
            let hover = Hover::new(("event-hover", i), w, cx);
            let label = readable_history(first);
            let mut row = h_flex()
                .id(("activity-entry", i))
                .gap_2()
                .px_2()
                .py_2()
                .child(
                    div()
                        .size_1p5()
                        .rounded_full()
                        .bg(cx.theme().muted_foreground),
                )
                .child(div().flex_1().min_w_0().text_sm().truncate().child(label));
            if expandable {
                row = row
                    .cursor_pointer()
                    .rounded_md()
                    .hover_bg(&hover, cx.theme().background, cx.theme().list_hover)
                    .child(
                        Icon::new(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size_3(),
                    )
                    .map(|row| {
                        actionable(row, first.to_owned(), Some(open), cx, move |v, cx| {
                            toggle(&mut v.expanded_events, i);
                            cx.notify();
                        })
                    });
            }
            list = list.child(row);
            if unfolded > 0. {
                let output = div()
                    .id(("history-output", i))
                    .p_2()
                    .ml_4()
                    .max_h(rems(12.))
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .child(SelectableText::new(
                        ("history-text", i),
                        readable_history(text),
                    ));
                list = list.child(reveal_after_gap(
                    ("event-fold", i),
                    unfolded,
                    LIST_GAP,
                    output,
                ));
            }
        }
        tab_body(list)
    }
}

#[cfg(test)]
mod tests {
    // Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
    use super::{CheckOutcome, CheckState, last_lines, review_outcome};
    use hive_core::pipeline::{Finding, Severity};

    #[test]
    fn a_check_running_again_shows_as_running_not_as_its_last_result() {
        assert_eq!(CheckState::of(true, None), CheckState::Running);
        for outcome in [
            CheckOutcome::Passed,
            CheckOutcome::Failed,
            CheckOutcome::Skipped,
        ] {
            assert_eq!(CheckState::of(true, Some(outcome)), CheckState::Running);
        }
        let ended = |outcome| CheckState::of(false, Some(outcome));
        assert_eq!(ended(CheckOutcome::Passed), CheckState::Passed);
        assert_eq!(ended(CheckOutcome::Failed), CheckState::Failed);
        assert_eq!(ended(CheckOutcome::Skipped), CheckState::Skipped);
        assert_eq!(CheckState::of(false, None), CheckState::Pending);
    }

    #[test]
    fn live_output_shows_the_newest_lines() {
        let output = "PASS a\nPASS b\nPASS c\n\nWatch Usage\n";
        assert_eq!(last_lines(output, 2), "\nWatch Usage");
        assert_eq!(last_lines(output, 3), "PASS c\n\nWatch Usage");
        assert_eq!(
            last_lines(output, 9),
            "PASS a\nPASS b\nPASS c\n\nWatch Usage"
        );
        assert_eq!(last_lines("one line", 3), "one line");
        assert_eq!(last_lines("", 3), "");
        assert_eq!(last_lines("\n\n", 3), "");
        assert_eq!(last_lines(output, 0), "");
    }

    fn finding(severity: Severity) -> Finding {
        Finding {
            lane: 0,
            severity,
            description: "Something".into(),
        }
    }

    #[test]
    fn a_review_with_only_notes_passed_and_blocking_findings_are_counted_alone() {
        assert_eq!(review_outcome(&[]), ("Passed".into(), true));
        let notes = [finding(Severity::Minor), finding(Severity::Minor)];
        assert_eq!(review_outcome(&notes), ("Passed · 2 notes".into(), true));
        let mixed = [finding(Severity::Blocker), finding(Severity::Minor)];
        assert_eq!(review_outcome(&mixed), ("1 finding".into(), false));
        let blocking = [finding(Severity::Major), finding(Severity::Blocker)];
        assert_eq!(review_outcome(&blocking), ("2 findings".into(), false));
    }
}

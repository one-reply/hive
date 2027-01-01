//! Explicit user decisions at a repair limit or cancellation.
use super::*;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::{AlertDialog, DialogFooter};
use hive_core::pipeline::{Resolution, ReviewRole, Severity, Step};

mod answers;
use answers::{Answers, apply_label, consequence, controls};

/// Wide enough for a finding to read as a paragraph, not a column of words.
const DIALOG_WIDTH: Pixels = px(560.);
/// Lines of a failed check's output the dialog shows; the Checks tab has all of it.
const OUTPUT_TAIL_LINES: usize = 12;

/// Applies the resolution and says whether the dialog closes.
type Apply = Rc<dyn Fn(Resolution, &mut App) -> bool>;

struct FindingCard {
    title: String,
    severity: Severity,
    description: String,
}

/// The heading of a finding: its number in the list, the review that raised it when the
/// gate holds findings of several, the lane it is about and how severe it is.
fn finding_title(number: usize, reviewer: Option<&str>, lane: &str, severity: &str) -> String {
    match reviewer {
        Some(reviewer) => format!("{number} · {reviewer} · {lane} · {severity}"),
        None => format!("{number} · {lane} · {severity}"),
    }
}

struct FailedCheck {
    command: String,
    /// Repository and exit status.
    origin: String,
    output: String,
    /// Whether `output` leaves out earlier lines.
    clipped: bool,
}

/// The gate as the dialog shows it, read from the run when the dialog opens.
struct Brief {
    summary: String,
    findings: Vec<FindingCard>,
    failed: Vec<FailedCheck>,
}

impl Brief {
    fn read(run: &Run, review: usize) -> Self {
        let lane = |ix: usize| run.lanes().get(ix);
        // Reviews that ran together bring their findings to one gate: say whose each is.
        let reviewers: Vec<_> = run.findings().iter().map(|f| run.reviewer(f)).collect();
        let several = reviewers.iter().any(|reviewer| *reviewer != reviewers[0]);
        let reviewer = |i: usize| {
            let step = reviewers[i].and_then(|review| run.template().reviews.get(review));
            step.filter(|_| several).map(|step| step.name.as_str())
        };
        let findings: Vec<_> = run
            .findings()
            .iter()
            .enumerate()
            .map(|(i, f)| FindingCard {
                title: finding_title(
                    i + 1,
                    reviewer(i),
                    lane(f.lane).map_or("Unknown lane", |l| &l.name),
                    f.severity.label(),
                ),
                severity: f.severity,
                description: f.description.clone(),
            })
            .collect();
        let failed: Vec<_> = run
            .commands()
            .iter()
            .filter(|c| c.failed())
            .map(|c| {
                let (output, clipped) = tail(&c.output, OUTPUT_TAIL_LINES);
                let mut origin = lane(c.lane).map_or_else(String::new, |l| path_name(&l.project));
                if let Some(code) = c.exit_code {
                    origin = format!("{origin} · exit {code}");
                }
                FailedCheck {
                    command: c.command.clone(),
                    origin,
                    output: output.to_owned(),
                    clipped,
                }
            })
            .collect();
        let step = run.template().reviews.get(review);
        Self {
            summary: summary(
                step,
                findings.len(),
                failed.len(),
                run.spent_repairs(review),
            ),
            findings,
            failed,
        }
    }
}

/// Why the run stopped here and who checks the next fix.
fn summary(step: Option<&Step>, findings: usize, failed: usize, rounds: u8) -> String {
    let limit = step.map_or(0, |s| s.limit);
    let repairs = count(usize::from(limit), "automatic repair", "automatic repairs");
    if findings == 0 && failed > 0 {
        let checks = if failed == 1 {
            "A required check still fails".to_owned()
        } else {
            format!("{failed} required checks still fail")
        };
        return format!("{checks} after {rounds} of {repairs}. Decide what happens next.");
    }
    let mut open = Vec::new();
    if findings > 0 {
        open.push(count(findings, "open finding", "open findings"));
    }
    if failed > 0 {
        open.push(count(failed, "failed check", "failed checks"));
    }
    if open.is_empty() {
        open.push("open issues".into());
    }
    let open = open.join(" and ");
    let review = step.map_or("The review", |s| &s.name);
    if step.is_some_and(|s| s.review_role == ReviewRole::Code) {
        return format!(
            "{review} has {open} after {}. QA will check any further fixes.",
            count(usize::from(limit), "round", "rounds")
        );
    }
    if limit == 0 {
        return format!("{review} has {open}. Decide what happens next.");
    }
    format!("{review} still has {open} after {rounds} of {repairs}. Decide what happens next.")
}

/// The last `lines` lines of `output`, and whether anything above them was left out. Bounded
/// by lines alone: one very long line shows whole, and the dialog scrolls.
fn tail(output: &str, lines: usize) -> (&str, bool) {
    let output = output.trim_end();
    let start = output
        .rmatch_indices('\n')
        .nth(lines.saturating_sub(1))
        .map_or(0, |(newline, _)| newline + 1);
    (&output[start..], start > 0)
}

/// The findings and failed checks, one card each, with the choice for each under it.
fn evidence(brief: &Brief, answers: &Entity<Answers>, w: &mut Window, cx: &mut App) -> Div {
    // The dialog's body is the only scroller. A scroller nested in it is a flex child that
    // shrinks below its text, which then paints over whatever follows; this column keeps
    // its height and overflows the body instead (`wiki/gotchas/gpui-scroll-content-shrink`).
    let mut column = v_flex().flex_shrink_0().gap_2();
    for (i, finding) in brief.findings.iter().enumerate() {
        let tint = if finding.severity == Severity::Blocker {
            cx.theme().danger
        } else {
            cx.theme().warning
        };
        column = column.child(
            card(cx)
                .debug_selector(move || format!("decision-finding-{i}"))
                .child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(Lucide::CircleAlert).size_3p5().text_color(tint))
                        .child(heading(finding.title.clone())),
                )
                .child(div().text_sm().child(SelectableText::new(
                    ("decision-finding", i),
                    finding.description.clone(),
                )))
                .child(controls(answers, i, w, cx)),
        );
    }
    for (i, check) in brief.failed.iter().enumerate() {
        let mut failed = card(cx)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(Lucide::CircleX)
                            .size_3p5()
                            .text_color(cx.theme().danger),
                    )
                    .child(heading(format!(
                        "Required check failed · {}",
                        check.command
                    ))),
            )
            .child(subtle(check.origin.clone(), cx));
        if check.clipped {
            failed = failed.child(subtle("Earlier output is on the Checks tab.", cx));
        }
        column = column.child(
            failed
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(SelectableText::new(
                            ("decision-check-log", i),
                            if check.output.is_empty() {
                                "No output".to_owned()
                            } else {
                                check.output.clone()
                            },
                        )),
                )
                .child(subtle("A failed check is always repaired.", cx))
                .child(controls(answers, brief.findings.len() + i, w, cx)),
        );
    }
    column
}

/// Lays the decision out on `alert`: the issues and the choice for each scroll in the
/// dialog's body, while what applying does and the buttons stay in view below it. `apply`
/// gets the resolution and says whether the dialog closes.
fn form(
    alert: AlertDialog,
    brief: &Brief,
    answers: &Entity<Answers>,
    apply: Apply,
    w: &mut Window,
    cx: &mut App,
) -> AlertDialog {
    let resolution = answers.read(cx).resolution(cx);
    let (label, outcome) = (apply_label(&resolution), consequence(&resolution));
    let submit = Rc::new({
        let answers = answers.clone();
        move |cx: &mut App| {
            let resolution = answers.read(cx).resolution(cx);
            apply(resolution, cx)
        }
    });
    let by_button = submit.clone();
    let fields = v_flex()
        .gap_3()
        .pt_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(subtle(outcome, cx))
        .child(
            DialogFooter::new()
                .child(
                    Button::new("decision-cancel")
                        .cursor_pointer()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("decision-apply")
                        .debug_selector(|| "decision-apply".into())
                        .cursor_pointer()
                        .primary()
                        .label(label)
                        .on_click(move |_, window, cx| {
                            if by_button(cx) {
                                window.close_dialog(cx);
                            }
                        }),
                ),
        );
    alert
        .width(DIALOG_WIDTH)
        .title("Review needs a decision")
        .description(brief.summary.clone())
        .child(evidence(brief, answers, w, cx))
        // What Enter triggers, wherever the focus is.
        .on_ok(move |_, _, cx| submit(cx))
        .footer(fields)
}

impl RunView {
    pub(super) fn stop(&self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let view = cx.weak_entity();
        w.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Stop this pipeline?")
                .child("Running work will stop. The worktrees and changes will remain available.")
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Stop run")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let result = AppState::get(cx)
                                .pipelines
                                .clone()
                                .update(cx, |p, cx| p.cancel(id, cx));
                            let _ = view.update(cx, |this, cx| {
                                this.error = result.err();
                                cx.notify();
                            });
                            true
                        }),
                )
        });
    }
    pub(super) fn review_findings(&self, r: &Run, w: &mut Window, cx: &mut Context<Self>) {
        let gate = r.phase();
        let Phase::Decision(review) = gate else {
            return;
        };
        let id = self.id;
        let findings = r.findings().to_vec();
        let brief = Brief::read(r, review);
        let answers = cx.new(|cx| Answers::new(brief.findings.len(), brief.failed.len(), w, cx));
        let view = cx.weak_entity();
        let apply: Apply = Rc::new(move |resolution, cx| {
            let result = AppState::get(cx).pipelines.clone().update(cx, |p, cx| {
                let run = p.run(id, cx)?;
                if run.phase() != gate || run.findings() != findings {
                    return Err("Findings changed. Reopen the decision.".into());
                }
                p.decide(id, Decision::Resolve(resolution), cx)
            });
            let _ = view.update(cx, |this, cx| {
                this.error = result.err();
                cx.notify();
            });
            true
        });
        w.open_alert_dialog(cx, move |alert, w, cx| {
            form(alert, &brief, &answers, apply.clone(), w, cx)
        });
    }
}

#[cfg(test)]
mod tests;

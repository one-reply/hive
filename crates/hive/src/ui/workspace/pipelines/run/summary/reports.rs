//! Structured stage reports, acceptance proof, and Markdown clipboard export for completed runs.
use super::super::acceptance::{Criterion, Proof, names_lanes, open_first, section_title};
use super::*;
use gpui_kit::component::text::TextView;
use hive_core::pipeline::{Finding, Report, Severity};

/// The stages whose latest report the digest lists, in order: every lane that was given work,
/// then every review stage.
pub(super) fn listed_reports(
    run: &Run,
) -> impl Iterator<Item = (Stage, Option<(Ticket, &Report)>)> {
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

/// The listed reports as Markdown, one section per stage, for clipboard export.
pub(super) fn reports_text(run: &Run) -> String {
    let mut sections = Vec::new();
    for (stage, report) in listed_reports(run) {
        let mut section = format!("## {}", report_title(run, stage, report));
        if let Stage::Develop(i) = stage
            && !run.lanes()[i].worktree.as_os_str().is_empty()
        {
            section += &format!("\n\n{}", run.lanes()[i].worktree.display());
        }
        let body = match (stage, report) {
            (_, Some((_, report))) => report_text(report, run),
            (Stage::Review(i), None) if run.skipped_reviews().contains(&i) => {
                let paths = run
                    .template()
                    .reviews
                    .get(i)
                    .map(|r| r.only_paths.join(", "))
                    .unwrap_or_default();
                format!("Skipped: no changed file matches {paths}.")
            }
            (_, None) => "No report saved for this stage.".to_owned(),
        };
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerdictTone {
    Success,
    Warning,
    Muted,
}

impl VerdictTone {
    fn color(self, cx: &App) -> Hsla {
        match self {
            Self::Success => cx.theme().success,
            Self::Warning => cx.theme().warning,
            Self::Muted => cx.theme().muted_foreground,
        }
    }
}

fn stage_verdict(
    run: &Run,
    stage: Stage,
    report: Option<(Ticket, &Report)>,
) -> (String, VerdictTone) {
    match stage {
        Stage::Develop(_) => {
            let passes = run.stage_reports(stage).count();
            match passes {
                0 => ("No report".into(), VerdictTone::Muted),
                1 => ("Implemented".into(), VerdictTone::Success),
                n => (format!("Implemented · {n} passes"), VerdictTone::Success),
            }
        }
        Stage::Review(i) => {
            if run.skipped_reviews().contains(&i) && report.is_none() {
                return ("Skipped".into(), VerdictTone::Muted);
            }
            match report {
                Some((ticket, Report::Review { findings, .. })) => {
                    if run.is_earlier_review(ticket) {
                        return ("Before later fixes".into(), VerdictTone::Muted);
                    }
                    let blocking = findings.iter().filter(|f| f.severity.blocks()).count();
                    let notes = findings.len() - blocking;
                    match (blocking, notes) {
                        (0, 0) => ("Passed".into(), VerdictTone::Success),
                        (0, _) => (
                            format!("Passed · {}", count(notes, "note", "notes")),
                            VerdictTone::Success,
                        ),
                        _ => (count(blocking, "finding", "findings"), VerdictTone::Warning),
                    }
                }
                Some(_) => ("Completed".into(), VerdictTone::Success),
                None => ("No report".into(), VerdictTone::Muted),
            }
        }
        _ => ("Completed".into(), VerdictTone::Success),
    }
}

fn stage_card_title(run: &Run, stage: Stage) -> String {
    match stage {
        Stage::Develop(i) => {
            let lane = &run.lanes()[i];
            let repo = path_name(&lane.project);
            let role = lane.name.trim();
            if role.is_empty()
                || role.eq_ignore_ascii_case("development")
                || role.eq_ignore_ascii_case(&repo)
            {
                repo
            } else {
                format!("{repo} · {role}")
            }
        }
        _ => stage.title(run),
    }
}

fn stage_meta(run: &Run, stage: Stage) -> String {
    let mut parts = Vec::new();
    let profile = match stage {
        Stage::Develop(i) => run.lanes().get(i).map(|l| &l.profile),
        Stage::Review(i) => run.template().reviews.get(i).map(|r| &r.profile),
        _ => None,
    };
    if let Some(profile) = profile {
        parts.push(profile.agent.name().to_owned());
        if !profile.model.is_empty() {
            parts.push(profile.model.clone());
        }
    }
    let now = elapsed::now_ms();
    let total_ms: u64 = stage
        .observations(run)
        .into_iter()
        .map(|row| elapsed::observed_end(row, now).saturating_sub(row.start_ms))
        .sum();
    if total_ms > 0 {
        parts.push(elapsed::duration(total_ms));
    }
    if let Stage::Develop(i) = stage
        && let Some(lane) = run.lanes().get(i)
        && !lane.branch.is_empty()
    {
        parts.push(lane.branch.clone());
    }
    parts.join(" · ")
}

/// Safe Markdown view for untrusted agent summaries: selectable, no nested scrollbars, and
/// links restricted strictly to `http://` and `https://`.
pub(super) fn report_markdown(
    id: impl Into<ElementId>,
    markdown: impl Into<SharedString>,
) -> AnyElement {
    let view = TextView::markdown(id, markdown)
        .selectable(true)
        .image_source(|uri| uri.clone().into())
        .on_link_click(|link, _, _, cx| {
            let url = link.trim();
            if url.starts_with("http://") || url.starts_with("https://") {
                cx.open_url(url);
            }
        });
    div()
        .w_full()
        .min_w_0()
        .debug_selector(|| "summary-markdown".into())
        .text_sm()
        .child(view)
        .into_any_element()
}

impl RunView {
    pub(super) fn reports_digest(&self, run: &Run, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut digest = v_flex()
            .gap_3()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border);

        let criteria = open_first(run);
        if !criteria.is_empty() {
            digest = digest.child(render_completed_criteria(run, &criteria, cx));
        }

        if let Some(notes) = self.review_notes(run, w, cx) {
            digest = digest.child(notes);
        }

        let mut stages = v_flex().gap_2();
        let mut any_stage = false;
        for (ix, (stage, report)) in listed_reports(run).enumerate() {
            any_stage = true;
            stages = stages.child(render_stage_card(ix, stage, report, run, cx));
        }
        if any_stage {
            digest = digest.child(
                v_flex()
                    .gap_1p5()
                    .child(section_title(Lucide::ScrollText, "Stage reports", cx))
                    .child(stages),
            );
        }
        digest
    }
}

fn render_completed_criteria(run: &Run, criteria: &[Criterion<'_>], cx: &App) -> Div {
    let total = criteria.len();
    let resolved = criteria.iter().filter(|c| c.resolved).count();
    let named = names_lanes(run);
    let label = if run.is_test() {
        "Scenarios"
    } else {
        "Acceptance criteria"
    };
    let ink = if resolved == total {
        cx.theme().success
    } else {
        cx.theme().warning
    };
    let header = section_title(Lucide::ListChecks, label, cx).child(status_pill(
        format!("{resolved} of {total} resolved"),
        theme::readable(ink, cx.theme().secondary),
    ));
    let mut cards = v_flex().gap_1p5();
    for criterion in criteria {
        let proof = Proof::of(&criterion.source, criterion.resolved);
        cards = cards.child(
            super::acceptance::criterion_card(
                criterion.line,
                named.then(|| run.lanes()[criterion.lane].name.as_str()),
                &proof,
                None,
                cx,
            )
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border),
        );
    }
    v_flex().gap_1p5().child(header).child(cards)
}

fn render_stage_card(
    ix: usize,
    stage: Stage,
    report: Option<(Ticket, &Report)>,
    run: &Run,
    cx: &App,
) -> Div {
    let surface = cx.theme().background;
    let (verdict, tone) = stage_verdict(run, stage, report);
    let verdict_color = theme::readable(tone.color(cx), surface);
    let icon_color = match tone {
        VerdictTone::Success => verdict_color,
        _ => theme::readable(stage.color(run, cx), surface),
    };
    let meta = stage_meta(run, stage);
    let header = h_flex()
        .gap_2p5()
        .flex_wrap()
        .items_center()
        .child(crate::ui::stage_role::tile(stage.icon(run), icon_color))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(heading(stage_card_title(run, stage)))
                .when(!meta.is_empty(), |col| col.child(subtle(meta, cx))),
        )
        .child(
            div()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(tone.color(cx).opacity(STATUS_TINT_OPACITY))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(verdict_color)
                .child(verdict),
        );

    let mut card = v_flex()
        .p_3()
        .gap_2()
        .rounded_md()
        .bg(surface)
        .border_1()
        .border_color(cx.theme().border)
        .child(header);

    match (stage, report) {
        (Stage::Review(r), None) if run.skipped_reviews().contains(&r) => {
            let paths = run
                .template()
                .reviews
                .get(r)
                .map(|step| step.only_paths.join(", "))
                .unwrap_or_default();
            card = card.child(subtle(
                format!("Skipped — no changed file matched {paths}."),
                cx,
            ));
        }
        (_, None) => {
            card = card.child(subtle(
                "No report saved for this stage. See Activity for recorded handoffs.",
                cx,
            ));
        }
        (_, Some((ticket, report))) => {
            card = card.child(render_report_content(ix, ticket, report, run, cx));
        }
    }
    card
}

fn render_report_content(ix: usize, ticket: Ticket, report: &Report, run: &Run, cx: &App) -> Div {
    let key = (ix * 10_000) + (ticket.attempt as usize);
    let mut body = v_flex().gap_2().min_w_0();
    match report {
        Report::Regression { test } => {
            body = body.child(subtle(format!("{} · {}", test.path, test.name), cx));
        }
        Report::Plan {
            assignments,
            contract,
        } => {
            if !contract.is_empty() {
                body = body
                    .child(heading("Shared contract"))
                    .child(report_markdown(
                        ("summary-plan-contract", key),
                        contract.clone(),
                    ));
            }
            for (a_ix, assignment) in assignments.iter().enumerate() {
                if let Some(lane) = run.lanes().get(assignment.lane) {
                    body = body
                        .child(heading(lane.name.clone()))
                        .child(report_markdown(
                            ("summary-plan-task", key + a_ix + 1),
                            assignment.task.clone(),
                        ));
                }
            }
        }
        Report::Developed { summary } => {
            body = body.child(report_markdown(("summary-dev-md", key), summary.clone()));
        }
        Report::Review {
            summary, findings, ..
        } => {
            if !summary.trim().is_empty() {
                body = body.child(report_markdown(("summary-rev-md", key), summary.clone()));
            }
            for (f_ix, finding) in findings.iter().enumerate() {
                body = body.child(render_finding(key + f_ix + 1, finding, run, cx));
            }
        }
    }
    body
}

fn render_finding(id: usize, finding: &Finding, run: &Run, cx: &App) -> Div {
    let raw_accent = match finding.severity {
        Severity::Blocker => cx.theme().danger,
        Severity::Major => cx.theme().warning,
        Severity::Minor => cx.theme().info,
    };
    let surface = cx.theme().secondary;
    let accent = theme::readable(raw_accent, surface);
    let lane_label = run
        .lanes()
        .get(finding.lane)
        .map(|l| path_name(&l.project))
        .unwrap_or_default();
    v_flex()
        .min_w_0()
        .gap_1()
        .px_2p5()
        .py_2()
        .rounded_sm()
        .bg(surface)
        .border_l_2()
        .border_color(accent)
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .child(Icon::new(Lucide::CircleAlert).size_3p5().text_color(accent))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent)
                        .child(finding.severity.label().to_uppercase()),
                )
                .when(!lane_label.is_empty(), |row| {
                    row.child(subtle(format!("· {lane_label}"), cx))
                }),
        )
        .child(report_markdown(
            ("summary-finding-md", id),
            finding.description.clone(),
        ))
}

#[cfg(test)]
mod tests;

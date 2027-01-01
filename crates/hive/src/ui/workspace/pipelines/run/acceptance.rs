//! What the user weighs at acceptance: every criterion with its proof and the ways to close
//! it, then the reviewer notes that did not block. Criterion actions are bound to the review
//! the user was looking at when opening the dialog.
use super::*;
use crate::ui::disclosure::{openness, reveal_after_gap};
use hive_core::pipeline::{CriterionDecision, EvidenceSource};

mod notes;
mod proof;
pub(in crate::ui::workspace::pipelines::run) use proof::{Proof, criterion_card};

/// Leave room for the reviewer notes, the diff and navigation when a plan has many criteria.
const CRITERIA_PREVIEW: usize = 2;
const CRITERIA_GAP: Rems = rems(0.375);

/// Whether rows say which lane they belong to. With one assigned lane its name would only
/// repeat on every row.
pub(in crate::ui::workspace::pipelines::run) fn names_lanes(run: &Run) -> bool {
    run.lanes().iter().filter(|lane| lane.is_assigned()).count() > 1
}

/// A criterion of the plan with the evidence it has now.
pub(in crate::ui::workspace::pipelines::run) struct Criterion<'a> {
    /// Place in the plan, which names the criterion's controls wherever it is listed.
    pub(super) index: usize,
    pub(super) lane: usize,
    pub(super) line: &'a str,
    pub(super) source: EvidenceSource<'a>,
    /// Whether the criterion no longer waits for the user.
    pub(super) resolved: bool,
}

/// The run's criteria, those waiting for the user first and each group in the plan's order,
/// so a preview never hides what holds acceptance back.
pub(in crate::ui::workspace::pipelines::run) fn open_first(run: &Run) -> Vec<Criterion<'_>> {
    let mut criteria: Vec<_> = run
        .criteria()
        .enumerate()
        .map(|(index, (lane, line))| {
            let source = run.criterion_source(lane, line);
            Criterion {
                index,
                lane,
                line,
                resolved: source.closes(),
                source,
            }
        })
        .collect();
    // Stable, so equal keys keep the order they came in.
    criteria.sort_by_key(|criterion| criterion.resolved);
    criteria
}

/// What a test run's report stage wrote and where: the files and any sheet or tracker link,
/// as its summary says. Selectable, so the link can be copied.
pub(in crate::ui::workspace::pipelines::run) fn bug_report(run: &Run, cx: &App) -> Option<Div> {
    let summary = run.bug_report()?.to_owned();
    Some(
        v_flex()
            .gap_1p5()
            .child(section_title(Lucide::FileSpreadsheet, "Bug report", cx))
            .child(
                div()
                    .text_sm()
                    .child(SelectableText::new("bug-report-summary", summary)),
            ),
    )
}

pub(in crate::ui::workspace::pipelines::run) fn section_title(
    icon: Lucide,
    title: &'static str,
    cx: &App,
) -> Div {
    h_flex()
        .flex_wrap()
        .gap_2()
        .child(
            Icon::new(icon)
                .size_4()
                .text_color(cx.theme().muted_foreground),
        )
        .child(heading(title))
}

impl RunView {
    /// Criteria and reviewer notes, at their full height: the run page scrolls around them.
    pub(super) fn acceptance_review(
        &self,
        run: &Run,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        v_flex()
            .gap_3()
            .child(self.criteria(run, w, cx))
            .children(self.review_notes(run, w, cx))
            .children(bug_report(run, cx))
    }

    fn criteria(&self, run: &Run, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let criteria = open_first(run);
        let total = criteria.len();
        let resolved = criteria.iter().filter(|c| c.resolved).count();
        // The rows past the preview fold as one block, kept drawn until it has folded away.
        let unfolded = openness("criteria-unfold", self.criteria_expanded, w, cx);
        let named = names_lanes(run);
        let heading = if run.is_test() {
            "Scenarios"
        } else {
            "Acceptance criteria"
        };
        let mut title = section_title(Lucide::ListChecks, heading, cx);
        if total > 0 {
            let ink = if resolved == total {
                cx.theme().success
            } else {
                cx.theme().warning
            };
            title = title.child(status_pill(
                format!("{resolved} of {total} resolved"),
                theme::readable(ink, cx.theme().background),
            ));
        }
        if total > CRITERIA_PREVIEW {
            title = title.child(div().flex_1()).child(button_with_icon(
                "expand-criteria",
                if self.criteria_expanded {
                    "Show fewer".into()
                } else {
                    format!("Show all {total}")
                },
                if self.criteria_expanded {
                    Lucide::ChevronUp
                } else {
                    Lucide::ChevronDown
                },
                ButtonLook::Outline,
                w,
                cx,
                |v, _, cx| {
                    v.criteria_expanded = !v.criteria_expanded;
                    cx.notify();
                },
            ));
        }
        let mut list = v_flex().gap(CRITERIA_GAP).child(title);
        if total == 0 {
            list = list.child(subtle("The plan has no acceptance criteria.", cx));
        }
        let card = |criterion: &Criterion, w: &mut Window, cx: &mut Context<Self>| {
            let actions = run
                .review_revision()
                .map(|revision| Self::criterion_actions(criterion, revision, run.is_test(), w, cx));
            criterion_card(
                criterion.line,
                named.then(|| run.lanes()[criterion.lane].name.as_str()),
                &Proof::of(&criterion.source, run.is_test()),
                actions,
                cx,
            )
        };
        for criterion in criteria.iter().take(CRITERIA_PREVIEW) {
            list = list.child(card(criterion, w, cx));
        }
        if unfolded > 0. && total > CRITERIA_PREVIEW {
            let rest = criteria
                .iter()
                .skip(CRITERIA_PREVIEW)
                .fold(v_flex().gap(CRITERIA_GAP), |rest, criterion| {
                    rest.child(card(criterion, w, cx))
                });
            list = list.child(reveal_after_gap(
                "criteria-fold",
                unfolded,
                CRITERIA_GAP,
                rest,
            ));
        }
        list
    }

    fn criterion_actions(
        criterion: &Criterion,
        revision: &str,
        test: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Criterion {
            index,
            lane,
            line,
            ref source,
            resolved,
        } = *criterion;
        let mut actions = h_flex().gap_1p5().flex_wrap().pt_0p5();
        if let EvidenceSource::Test(name) = source {
            let name = name.to_string();
            actions = actions.child(button_with_icon(
                ("see-test", index),
                "View test",
                Lucide::FlaskConical,
                ButtonLook::Outline,
                w,
                cx,
                move |v, _, cx| {
                    v.tab = RunTab::Checks;
                    v.expanded_checks.insert(lane);
                    v.selected_test = Some((lane, name.clone()));
                    cx.notify();
                },
            ));
        }
        let observe = (true, "Record observation", Lucide::Eye, "manual-proof");
        let waive = (
            false,
            "Accept exception",
            Lucide::ShieldAlert,
            "waive-proof",
        );
        // A risk is accepted only where nothing vouches for the criterion.
        for (manual, label, icon, id) in
            std::iter::once(observe).chain((!resolved).then_some(waive))
        {
            let (line, revision) = (line.to_owned(), revision.to_owned());
            actions = actions.child(button_with_icon(
                (id, index),
                label,
                icon,
                ButtonLook::Outline,
                w,
                cx,
                move |_, w, cx| {
                    let (criterion, revision) = (line.clone(), revision.clone());
                    Self::ask_reason(
                        label,
                        line.clone(),
                        if manual {
                            reason::Details::Required("What did you observe?")
                        } else {
                            reason::Details::Optional("Why accept this risk?")
                        },
                        w,
                        cx,
                        move |note| {
                            let decision = if manual {
                                CriterionDecision::Manual(note)
                            } else {
                                CriterionDecision::Exception(note)
                            };
                            Decision::Criterion(lane, criterion.clone(), revision.clone(), decision)
                        },
                    );
                },
            ));
        }
        let (line, revision) = (line.to_owned(), revision.to_owned());
        actions.child(button_with_icon(
            ("verify-criterion", index),
            if test { "Retest" } else { "Return to QA" },
            Lucide::RotateCcw,
            ButtonLook::Outline,
            w,
            cx,
            move |v, _, cx| {
                v.decide(
                    Decision::VerifyCriterion(lane, line.clone(), revision.clone()),
                    cx,
                );
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    // Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
    use super::{names_lanes, open_first};
    use hive_core::pipeline::{Lane, Phase, Run, Template};

    fn lane(name: &str, criteria: &str) -> Lane {
        Lane {
            name: name.into(),
            project: "/unused-acceptance-test-project".into(),
            base: "HEAD".into(),
            assignment: "Do the work".into(),
            criteria: criteria.into(),
            ..Lane::default()
        }
    }

    /// A saved run at the acceptance gate, as the state file would hold it; the transitions
    /// to get there need real worktrees.
    fn at_acceptance(lanes: Vec<Lane>, decided: &[&str]) -> Run {
        let owner = lanes[0].project.clone();
        let run = Run::new(7, owner, "Task".into(), Template::default(), lanes).expect("a run");
        let mut saved = serde_json::to_value(&run).expect("a run serializes");
        saved["phase"] = serde_json::to_value(Phase::Acceptance).expect("a phase serializes");
        saved["review_revision"] = "reviewed".into();
        saved["decisions"] = decided
            .iter()
            .map(|criterion| {
                serde_json::json!({
                    "lane": 0,
                    "criterion": criterion,
                    "revision": "reviewed",
                    "decision": { "Manual": "Checked by hand" },
                })
            })
            .collect();
        serde_json::from_value(saved).expect("the patched run loads")
    }

    #[test]
    fn criteria_waiting_for_the_user_come_first_and_each_group_keeps_the_plan_order() {
        let run = at_acceptance(
            vec![lane("Web", "First\nSecond\nThird\nFourth")],
            &["First", "Third"],
        );
        let listed: Vec<_> = open_first(&run).iter().map(|c| (c.index, c.line)).collect();
        assert_eq!(
            listed,
            [(1, "Second"), (3, "Fourth"), (0, "First"), (2, "Third")]
        );
    }

    #[test]
    fn a_run_without_criteria_lists_nothing() {
        assert!(open_first(&at_acceptance(vec![lane("Web", " \n")], &[])).is_empty());
    }

    #[test]
    fn rows_name_their_lane_only_when_more_than_one_lane_has_work() {
        assert!(!names_lanes(&at_acceptance(vec![lane("Web", "One")], &[])));
        let mut idle = lane("Api", "");
        idle.assignment.clear();
        let one_assigned = at_acceptance(vec![lane("Web", "One"), idle], &[]);
        assert!(!names_lanes(&one_assigned));
        let both = at_acceptance(vec![lane("Web", "One"), lane("Api", "Two")], &[]);
        assert!(names_lanes(&both));
    }
}

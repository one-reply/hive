// Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
use super::answers::{Answers, Choice, apply_label, consequence, resolve};
use super::{Apply, Brief, FailedCheck, FindingCard, form, summary, tail};
use crate::ui::destructive::testing::{is_open, settle, show, window};
use gpui_kit as gpui;
use gpui_kit::prelude::*;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use hive_core::pipeline::{Resolution, ReviewRole, Severity, Step, Verdict};
use std::cell::RefCell;
use std::rc::Rc;

fn brief(findings: usize, description: &str) -> Brief {
    Brief {
        summary: "QA still has open findings.".into(),
        findings: (0..findings)
            .map(|i| FindingCard {
                title: format!("{} · API · major", i + 1),
                severity: Severity::Major,
                description: description.into(),
            })
            .collect(),
        failed: vec![FailedCheck {
            command: "cargo test".into(),
            origin: "api · exit 101".into(),
            output: "test failed".into(),
            clipped: false,
        }],
    }
}

type Applied = Rc<RefCell<Vec<Resolution>>>;

/// The decision dialog over `brief` in a test window, with what it applied.
fn open(
    brief: Brief,
    cx: &mut TestAppContext,
) -> (&mut VisualTestContext, Entity<Answers>, Applied) {
    let cx = window(cx);
    let (findings, checks) = (brief.findings.len(), brief.failed.len());
    let answers = cx.update(|window, cx| cx.new(|cx| Answers::new(findings, checks, window, cx)));
    let applied = Applied::default();
    let sink = applied.clone();
    let apply: Apply = Rc::new(move |resolution, _| {
        sink.borrow_mut().push(resolution);
        true
    });
    let shown = answers.clone();
    show(cx, move |alert, window, cx| {
        form(alert, &brief, &shown, apply.clone(), window, cx)
    });
    (cx, answers, applied)
}

fn click_apply(cx: &mut VisualTestContext) {
    let apply = cx
        .debug_bounds("decision-apply")
        .expect("the Apply decision button");
    cx.simulate_click(apply.center(), Default::default());
    settle(cx);
}

#[test]
fn a_finding_names_its_review_only_when_the_gate_holds_findings_of_several() {
    assert_eq!(
        super::finding_title(2, None, "API", "major"),
        "2 · API · major"
    );
    assert_eq!(
        super::finding_title(1, Some("Security review"), "API", "blocker"),
        "1 · Security review · API · blocker"
    );
}

#[test]
fn the_summary_names_what_is_open_and_the_rounds_spent() {
    let mut qa = Step::new("QA", "");
    qa.limit = 3;
    assert_eq!(
        summary(Some(&qa), 2, 0, 3),
        "QA still has 2 open findings after 3 of 3 automatic repairs. Decide what happens next."
    );
    assert!(summary(Some(&qa), 1, 1, 3).contains("1 open finding and 1 failed check after"));
    qa.limit = 1;
    // Checks fail before QA has looked, so the sentence is not about QA.
    assert_eq!(
        summary(Some(&qa), 0, 2, 1),
        "2 required checks still fail after 1 of 1 automatic repair. Decide what happens next."
    );
    assert!(summary(Some(&qa), 0, 1, 1).starts_with("A required check still fails after"));
    // A gate read from a damaged state file still makes a sentence.
    assert_eq!(
        summary(None, 0, 0, 0),
        "The review has open issues. Decide what happens next."
    );
}

#[test]
fn qa_checks_fixes_after_the_code_review_limit_even_if_the_stage_was_renamed() {
    let mut step = Step::new("Correctness", "");
    step.review_role = ReviewRole::Code;
    assert_eq!(
        summary(Some(&step), 1, 0, 1),
        "Correctness has 1 open finding after 1 round. QA will check any further fixes."
    );
}

#[test]
fn the_tail_keeps_the_last_lines_and_says_when_it_cut() {
    assert_eq!(tail("a\nb\nc\n", 2), ("b\nc", true));
    assert_eq!(tail("a\nb\nc", 3), ("a\nb\nc", false));
    assert_eq!(tail("one line", 12), ("one line", false));
    assert_eq!(tail("", 12), ("", false));
    assert_eq!(tail("я\nї\nє", 1), ("є", true));
}

fn notes(notes: &[&str]) -> Vec<String> {
    notes.iter().map(|note| (*note).to_owned()).collect()
}

#[test]
fn a_plain_fix_sends_no_note_even_if_one_was_typed_before() {
    let resolution = resolve(&[Choice::Fix, Choice::Fix], &notes(&["typed", ""]), 1);
    assert_eq!(
        resolution,
        Resolution {
            findings: vec![Verdict::Fix(String::new())],
            checks: vec![String::new()],
        }
    );
}

#[test]
fn notes_and_reasons_go_with_their_issue_trimmed() {
    let choices = [Choice::Note, Choice::Dismiss, Choice::Note];
    let resolution = resolve(
        &choices,
        &notes(&[" keep the id ", " out of scope\n", " c "]),
        2,
    );
    assert_eq!(
        resolution,
        Resolution {
            findings: vec![
                Verdict::Fix("keep the id".into()),
                Verdict::Dismiss("out of scope".into()),
            ],
            checks: vec!["c".into()],
        }
    );
}

#[test]
fn a_dismissal_without_a_reason_is_sent_as_is() {
    let choices = [Choice::Dismiss, Choice::Dismiss];
    assert_eq!(
        resolve(&choices, &notes(&["fine", "  "]), 2).findings,
        [
            Verdict::Dismiss("fine".into()),
            Verdict::Dismiss(String::new())
        ]
    );
}

#[test]
fn the_button_says_what_applying_sets_off() {
    let dismissed = Resolution {
        findings: vec![Verdict::Dismiss("ok".into()); 2],
        checks: vec![],
    };
    assert_eq!(apply_label(&dismissed), "Dismiss and continue");
    assert!(consequence(&dismissed).contains("moves past this review"));
    let one = Resolution {
        findings: vec![Verdict::Dismiss("ok".into()), Verdict::Fix(String::new())],
        checks: vec![],
    };
    assert_eq!(apply_label(&one), "Send 1 issue back for repair");
    assert!(consequence(&one).contains("required checks before QA"));
    let with_check = Resolution {
        findings: vec![Verdict::Fix(String::new())],
        checks: vec![String::new()],
    };
    assert_eq!(apply_label(&with_check), "Send 2 issues back for repair");
}

#[gpui::test]
fn long_evidence_scrolls_while_the_cards_keep_their_height_and_apply_stays_in_view(
    cx: &mut TestAppContext,
) {
    let (cx, ..) = open(
        brief(12, &"A finding that takes a few lines. ".repeat(20)),
        cx,
    );
    let viewport = cx.update(|window, _| window.viewport_size());
    let cards: Vec<_> = (0..12)
        .map(|i| {
            cx.debug_bounds(Box::leak(format!("decision-finding-{i}").into_boxed_str()))
                .expect("a card for every finding")
        })
        .collect();
    let apply = cx.debug_bounds("decision-apply").expect("the Apply button");

    // More evidence than fits: it runs past the window, where only a scroller reaches it.
    assert!(cards[11].bottom() > viewport.height);
    // No card is squeezed to make room: each is as tall as the first, and none overlaps
    // the one before it.
    for pair in cards.windows(2) {
        assert_eq!(pair[1].size.height, pair[0].size.height);
        assert!(pair[1].top() >= pair[0].bottom());
    }
    assert!(cards[0].size.height > gpui::px(60.));
    // The decision is not pushed out by the evidence.
    assert!(apply.bottom() <= viewport.height);
    assert!(cards[0].top() < apply.top());
}

#[gpui::test]
fn apply_passes_every_answer_with_its_reason(cx: &mut TestAppContext) {
    let (cx, answers, applied) = open(brief(2, "Something is off."), cx);
    cx.update(|_, cx| answers.update(cx, |answers, _| answers.choose(1, Choice::Dismiss)));
    cx.update(|window, cx| {
        let note = answers.read(cx).note(1).clone();
        note.update(cx, |note, cx| {
            note.set_value("  Out of scope  ", window, cx)
        });
    });
    settle(cx);
    click_apply(cx);

    assert_eq!(
        *applied.borrow(),
        [Resolution {
            findings: vec![
                Verdict::Fix(String::new()),
                Verdict::Dismiss("Out of scope".into()),
            ],
            checks: vec![String::new()],
        }]
    );
    assert!(!is_open(cx));
}

#[gpui::test]
fn a_dismissal_applies_without_a_reason(cx: &mut TestAppContext) {
    let (cx, answers, applied) = open(brief(1, "Something is off."), cx);
    cx.update(|_, cx| answers.update(cx, |answers, _| answers.choose(0, Choice::Dismiss)));
    settle(cx);
    click_apply(cx);

    assert_eq!(
        *applied.borrow(),
        [Resolution {
            findings: vec![Verdict::Dismiss(String::new())],
            checks: vec![String::new()],
        }]
    );
    assert!(!is_open(cx));
}

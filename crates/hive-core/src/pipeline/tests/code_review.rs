use super::*;

fn before_code(limit: u8) -> Run {
    let mut run = run_with_recipe(&["/api"], limit, Template::in_turn());
    run.template.reviews[0].name = "Correctness".into();
    run.start_direct("Build and tests pass").unwrap();
    report(&mut run, developed());
    fingerprint(&mut run, None);
    run
}

#[test]
fn one_round_checks_only_the_requested_fix_and_qa_repairs_do_not_restart_code_review() {
    let mut run = before_code(1);
    let initial = run.prompt(&run.pending()[0]).unwrap();
    assert!(initial.contains("git diff <base commit>"));
    report(&mut run, review(vec![issue(0), note(0)]));
    report(&mut run, developed());
    run.record_review_trees("repair".into(), vec!["b".repeat(40)], None)
        .unwrap();

    let mut run: Run = serde_json::from_value(serde_json::to_value(run).unwrap()).unwrap();
    assert!(run.valid_snapshot());
    let retry = run.restart_attempt(&run.pending()[0]).unwrap();
    let prompt = run.prompt(&retry).unwrap();
    assert!(prompt.contains("Verify only"), "{prompt}");
    assert!(prompt.contains(&issue(0).description));
    assert!(!prompt.contains(&note(0).description));
    assert!(!prompt.contains("git diff <base commit>"));
    assert!(prompt.contains(&format!("git diff {} {}", "a".repeat(40), "b".repeat(40))));

    let unrelated = Finding {
        description: "An unrelated edge case".into(),
        ..issue(0)
    };
    let before = run.clone();
    assert!(run.report(&retry, review(vec![unrelated])).is_err());
    let downgraded = Finding {
        severity: Severity::Minor,
        ..issue(0)
    };
    assert!(run.report(&retry, review(vec![downgraded])).is_err());
    assert_eq!(run, before);
    report(&mut run, review(vec![]));
    assert_eq!(run.phase(), Phase::Review(1));
    assert!(
        run.prompt(&run.pending()[0])
            .unwrap()
            .contains("Code review observations for QA")
    );
    report(&mut run, review(vec![issue(0)]));
    report(&mut run, developed());
    assert_eq!(run.phase(), Phase::Review(1));
    assert!(run.review_revision().is_none());
    fingerprint(&mut run, None);
    assert!(run.valid_snapshot());
    assert!(
        !run.prompt(&run.pending()[0])
            .unwrap()
            .contains("Code review observations for QA")
    );
    report(&mut run, review(vec![]));
    assert_eq!(run.phase(), Phase::Review(2));
    report(&mut run, review(vec![]));
    assert_eq!(run.phase(), Phase::Acceptance);
    assert_eq!(run.stage_reports(Stage::Review(0)).count(), 2);
    let (_, body) = run.pull_request_text(0).unwrap();
    assert!(body.contains("Correctness (before later fixes)"));
    assert!(!body.contains("QA (before later fixes)"));
}

#[test]
fn an_unresolved_fix_needs_a_decision_and_cannot_buy_another_code_review() {
    let mut run = before_code(1);
    report(&mut run, review(vec![issue(0)]));
    report(&mut run, developed());
    fingerprint(&mut run, None);
    report(&mut run, review(vec![issue(0)]));
    assert_eq!(run.phase(), Phase::Decision(0));
    repair_all(&mut run, "");
    report(&mut run, developed());
    assert_eq!(run.phase(), Phase::Review(1));
    fingerprint(&mut run, None);
    assert!(
        run.prompt(&run.pending()[0])
            .unwrap()
            .contains(&issue(0).description)
    );
}

#[test]
fn a_review_with_only_notes_stays_done_even_with_rounds_left() {
    let mut run = before_code(3);
    report(&mut run, review(vec![note(0)]));
    assert_eq!(run.notes(), [(0, note(0))]);
    assert_eq!(run.phase(), Phase::Review(1));
    report(&mut run, review(vec![issue(0)]));
    report(&mut run, developed());
    assert_eq!(run.phase(), Phase::Review(1));
}

#[test]
fn each_round_verifies_only_findings_still_open_in_the_previous_report() {
    let mut run = before_code(2);
    run.template.reviews[0].instruction = "Use the API fixtures.".into();
    let other = Finding {
        description: "An empty response crashes the client".into(),
        ..issue(0)
    };
    report(&mut run, review(vec![issue(0), other.clone()]));
    report(&mut run, developed());
    fingerprint(&mut run, None);
    let first = run.prompt(&run.pending()[0]).unwrap();
    assert!(first.contains(&issue(0).description) && first.contains(&other.description));
    assert!(first.contains("Use the API fixtures.") && first.contains("Build and tests pass"));
    report(&mut run, review(vec![other.clone()]));
    report(&mut run, developed());
    fingerprint(&mut run, None);
    let second = run.prompt(&run.pending()[0]).unwrap();
    assert!(!second.contains(&issue(0).description) && second.contains(&other.description));
    assert!(
        run.report(&run.pending()[0], review(vec![issue(0)]))
            .is_err()
    );
    report(&mut run, review(vec![]));
    assert_eq!(run.phase(), Phase::Review(1));
    assert_eq!(run.stage_reports(Stage::Review(0)).count(), 3);
}

#[test]
fn failed_checks_preserve_the_code_fix_for_qa_after_a_manual_repair() {
    let mut run = run_with_recipe(&["/api"], 1, Template::in_turn());
    run.template.reviews[0].limit = 0;
    run.lanes[0].command = "cargo test".into();
    run.start_direct("Tests pass").unwrap();
    report(&mut run, developed());
    run.command_results(vec![check(true)]).unwrap();
    fingerprint(&mut run, None);
    report(&mut run, review(vec![issue(0)]));
    assert_eq!(run.phase(), Phase::Decision(0));
    repair_all(&mut run, "");
    report(&mut run, developed());
    run.command_results(vec![check(false)]).unwrap();
    assert_eq!(run.phase(), Phase::Development);
    report(&mut run, developed());
    run.command_results(vec![check(true)]).unwrap();
    assert_eq!(run.phase(), Phase::Review(1));
    fingerprint(&mut run, None);
    let prompt = run.prompt(&run.pending()[0]).unwrap();
    assert!(prompt.contains(&issue(0).description));
    assert!(prompt.contains("cargo test"));
}

/// Only a first look is told to read everything since the base commit.
const FULL_RANGE: &str = "A lane's changes are everything after its base commit";

/// Trees of a later pass: one object name per call, as Git would give a changed checkout.
fn changed_to(run: &mut Run, tree: &str) {
    run.record_review_trees(tree.into(), vec![tree.repeat(40)], None)
        .unwrap();
}

fn diff(old: &str, new: &str) -> String {
    format!("git diff {} {}", old.repeat(40), new.repeat(40))
}

#[test]
fn changes_the_user_asks_for_are_code_reviewed_from_where_the_reviewer_stopped() {
    let mut run = before_code(1);
    report(&mut run, review(vec![]));
    report(&mut run, review(vec![issue(0)]));
    // A QA repair still does not restart code review.
    report(&mut run, developed());
    assert_eq!(run.phase(), Phase::Review(1));
    changed_to(&mut run, "b");
    report(&mut run, review(vec![]));
    report(&mut run, review(vec![]));
    run.request_changes("Also export the report").unwrap();
    report(&mut run, developed());
    assert_eq!(run.phase(), Phase::Review(0));
    changed_to(&mut run, "c");

    let run: Run = serde_json::from_value(serde_json::to_value(run).unwrap()).unwrap();
    assert!(run.valid_snapshot());
    let prompt = run.prompt(&run.pending()[0]).unwrap();
    assert!(prompt.contains("Also export the report"), "{prompt}");
    // It never saw the QA repair either, so its diff starts at its own last trees.
    assert!(prompt.contains(&diff("a", "c")), "{prompt}");
    assert!(!prompt.contains(FULL_RANGE), "{prompt}");

    // It may find new defects, and its next look is again only at their fixes.
    let mut found = run.clone();
    report(&mut found, review(vec![issue(0)]));
    assert_eq!(found.phase(), Phase::Development);
    report(&mut found, developed());
    assert_eq!(found.phase(), Phase::Review(0));
    changed_to(&mut found, "d");
    let verify = found.prompt(&found.pending()[0]).unwrap();
    assert!(verify.contains("Verify only") && verify.contains(&diff("c", "d")));

    let mut clean = run;
    report(&mut clean, review(vec![]));
    assert_eq!(clean.phase(), Phase::Review(1));
    let qa = clean.prompt(&clean.pending()[0]).unwrap();
    assert!(qa.contains(&diff("b", "c")), "{qa}");
}

#[test]
fn files_changed_outside_the_run_are_code_reviewed_too() {
    let mut run = before_code(1);
    for _ in 0..3 {
        report(&mut run, review(vec![]));
    }
    run.recheck().unwrap();
    assert_eq!(run.phase(), Phase::Review(0));
    changed_to(&mut run, "b");
    let prompt = run.prompt(&run.pending()[0]).unwrap();
    assert!(prompt.contains("changed outside this run") && prompt.contains(&diff("a", "b")));
}

fn confirmed(criteria: &[&str]) -> Vec<CriterionEvidence> {
    criteria
        .iter()
        .map(|criterion| CriterionEvidence {
            lane: 0,
            criterion: (*criterion).into(),
            evidence: format!("Saw {criterion}"),
            test: None,
        })
        .collect()
}

fn reviewed(criteria: &[&str], findings: Vec<Finding>) -> Report {
    Report::Review {
        summary: "Checked".into(),
        findings,
        evidence: confirmed(criteria),
    }
}

/// A run of two criteria whose first review is QA, with development finished.
fn before_qa() -> Run {
    let mut run = run_with(&["/api"], 2);
    run.start_direct("Login works\nLogout works").unwrap();
    report(&mut run, developed());
    fingerprint(&mut run, None);
    run
}

#[test]
fn a_repeated_qa_looks_at_the_repair_and_carries_its_other_evidence_over() {
    let mut run = before_qa();
    let first = run.prompt(&run.pending()[0]).unwrap();
    assert!(first.contains(FULL_RANGE));
    assert!(!first.contains("Changed since your last report"));
    report(
        &mut run,
        reviewed(&["Login works"], vec![issue(0), note(0)]),
    );
    report(&mut run, developed());
    changed_to(&mut run, "b");
    let prompt = run.prompt(&run.pending()[0]).unwrap();
    for expected in [
        review_scope::UPDATE_PREAMBLE,
        &diff("a", "b"),
        &issue(0).description,
        &note(0).description,
        "Saw Login works",
        r#"Report {"kind":"review""#,
    ] {
        assert!(prompt.contains(expected), "no {expected} in {prompt}");
    }
    assert!(!prompt.contains(FULL_RANGE), "{prompt}");
    report(&mut run, reviewed(&["Login works", "Logout works"], vec![]));
    report(&mut run, review(vec![]));
    assert!(run.can_accept().is_ok());
}

#[test]
fn a_review_that_missed_a_pass_sees_everything_since_its_own_report() {
    // QA is clean, Security sends work back, and QA's own finding then ends the second pass
    // before Security has looked at it.
    let mut run = before_qa();
    report(&mut run, review(vec![]));
    report(&mut run, review(vec![issue(0)]));
    report(&mut run, developed());
    changed_to(&mut run, "b");
    report(&mut run, review(vec![note(0), issue(0)]));
    report(&mut run, developed());
    changed_to(&mut run, "c");
    report(&mut run, review(vec![]));
    assert_eq!(run.phase(), Phase::Review(1));
    let security = run.prompt(&run.pending()[0]).unwrap();
    assert!(security.contains(&diff("a", "c")), "{security}");
}

#[test]
fn a_recheck_of_one_criterion_leaves_the_rest_of_the_report_standing_for_later_passes() {
    let mut run = before_qa();
    report(
        &mut run,
        reviewed(&["Login works", "Logout works"], vec![note(0)]),
    );
    report(&mut run, review(vec![]));
    run.verify_criterion(0, "Logout works", "pass").unwrap();
    let recheck = run.prompt(&run.pending()[0]).unwrap();
    assert!(recheck.contains("Recheck this acceptance criterion in lane 0: Logout works"));
    assert!(recheck.contains("No files.") && !recheck.contains("Saw Login works"));
    report(&mut run, review(vec![]));
    assert!(run.criterion_source(0, "Login works").closes());
    assert!(!run.criterion_source(0, "Logout works").closes());

    run.request_changes("Fix logout").unwrap();
    report(&mut run, developed());
    changed_to(&mut run, "b");
    let prompt = run.prompt(&run.pending()[0]).unwrap();
    assert!(prompt.contains("Saw Login works"), "{prompt}");
    assert!(prompt.contains(&note(0).description), "{prompt}");
    assert!(!prompt.contains("Saw Logout works"), "{prompt}");
}

#[test]
fn a_run_saved_without_the_trees_of_its_reviews_repeats_them_in_full() {
    let mut run = before_qa();
    report(&mut run, review(vec![issue(0)]));
    report(&mut run, developed());
    let mut saved = serde_json::to_value(run).unwrap();
    saved.as_object_mut().unwrap().remove("seen_trees").unwrap();
    let mut run: Run = serde_json::from_value(saved).unwrap();
    assert!(run.valid_snapshot());
    changed_to(&mut run, "b");
    let prompt = run.prompt(&run.pending()[0]).unwrap();
    assert!(prompt.contains(FULL_RANGE), "{prompt}");
    assert!(prompt.contains(&diff("a", "b")), "{prompt}");
}

#[test]
fn an_accepted_risk_never_hides_what_a_reviewer_confirmed() {
    let mut run = before_qa();
    report(&mut run, reviewed(&["Login works"], vec![]));
    report(&mut run, review(vec![]));
    for line in ["Login works", "Logout works"] {
        let waived = CriterionDecision::Exception("skip".into());
        run.decide_criterion(0, line, "pass", waived).unwrap();
    }
    let source = |line: &str| run.criterion_source(0, line).to_string();
    assert_eq!(
        source("Login works"),
        "Reviewer assessment · QA · Saw Login works"
    );
    assert_eq!(source("Logout works"), "Accepted exception · skip");
}

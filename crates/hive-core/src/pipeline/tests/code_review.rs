use super::*;

fn before_code(limit: u8) -> Run {
    let mut run = run_with_recipe(&["/api"], limit, Template::default());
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
    let mut run = run_with_recipe(&["/api"], 1, Template::default());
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

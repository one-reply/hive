//! The repair decision: one answer that fixes or dismisses each open issue.
use super::*;

fn crash(lane: usize) -> Finding {
    Finding {
        lane,
        severity: Severity::Blocker,
        description: "Saving an empty title crashes the editor".into(),
    }
}

/// A run whose code review, out of repair rounds, stopped on two findings.
fn at_decision() -> Run {
    let mut run = run_with(&["/api"], 0);
    plan(&mut run);
    report(&mut run, developed());
    report(&mut run, review(vec![issue(0), crash(0)]));
    assert_eq!(run.phase, Phase::Decision(0));
    run
}

fn resolution(findings: Vec<Verdict>) -> Resolution {
    Resolution {
        findings,
        checks: vec![],
    }
}

#[test]
fn a_note_on_a_finding_reaches_its_lane_right_under_that_finding() {
    let mut run = at_decision();
    run.resolve(resolution(vec![
        Verdict::Fix("Keep the field named id on the server".into()),
        Verdict::Fix("  ".into()),
    ]))
    .unwrap();
    assert_eq!(run.phase, Phase::Development);
    let brief = run.prompt(&run.pending()[0]).unwrap();
    assert!(
        brief.contains(
            "Role 0: Server returns id but client reads task_id\n\
             User's note: Keep the field named id on the server\n\
             Role 0: Saving an empty title crashes the editor\n"
        ),
        "{brief}"
    );
    assert_eq!(brief.matches("User's note").count(), 1, "{brief}");
}

#[test]
fn dismissing_some_findings_sends_only_the_rest_back_and_charges_no_round() {
    let mut run = at_decision();
    run.resolve(resolution(vec![
        Verdict::Dismiss(" Tracked in another issue ".into()),
        Verdict::Fix(String::new()),
    ]))
    .unwrap();
    assert_eq!(run.phase, Phase::Development);
    assert_eq!(run.rounds[0], 0);
    assert_eq!(run.dismissed, [(0, issue(0))]);
    assert_eq!(run.findings, [crash(0)]);
    let brief = run.prompt(&run.pending()[0]).unwrap();
    assert!(brief.contains(&crash(0).description), "{brief}");
    assert!(!brief.contains(&issue(0).description), "{brief}");
    assert!(
        run.history
            .iter()
            .any(|line| line.ends_with("task_id”: Tracked in another issue")),
        "{:?}",
        run.history
    );
}

#[test]
fn dismissing_every_finding_moves_past_the_review_without_a_repair() {
    let mut run = at_decision();
    let reason = || Verdict::Dismiss("Out of scope".into());
    run.resolve(resolution(vec![reason(), reason()])).unwrap();
    assert_eq!(run.phase, Phase::Review(1));
    assert_eq!(run.dismissed.len(), 2);
    let pending = run.pending();
    assert!(pending.iter().all(|t| t.review == Some(1)), "{pending:?}");
}

#[test]
fn a_dismissal_without_a_reason_changes_nothing() {
    let mut run = at_decision();
    let error = run
        .resolve(resolution(vec![
            Verdict::Dismiss(" \n".into()),
            Verdict::Fix(String::new()),
        ]))
        .unwrap_err();
    assert!(matches!(error, Error::InvalidInput(_)), "{error:?}");
    assert_eq!(run.phase, Phase::Decision(0));
    assert_eq!(run.findings, [issue(0), crash(0)]);
    assert!(run.dismissed.is_empty());
}

#[test]
fn an_answer_given_for_other_issues_is_refused() {
    let mut run = at_decision();
    let one = resolution(vec![Verdict::Fix(String::new())]);
    assert!(matches!(run.resolve(one), Err(Error::InvalidInput(_))));
    let with_check = Resolution {
        findings: vec![Verdict::Fix(String::new()); 2],
        checks: vec![String::new()],
    };
    assert!(matches!(
        run.resolve(with_check),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(run.findings, [issue(0), crash(0)]);
}

#[test]
fn there_is_nothing_to_resolve_outside_a_decision() {
    let mut run = run_with(&["/api"], 0);
    plan(&mut run);
    assert!(matches!(
        run.resolve(Resolution::default()),
        Err(Error::WrongStage(_))
    ));
}

use super::*;

#[test]
fn a_planner_can_resubmit_after_exceeding_seven_criteria_across_lanes() {
    for shared_contract in [false, true] {
        let mut run = run_with(&["/api", "/web"], 1);
        run.template.shared_contract = shared_contract;
        let ticket = run.pending()[0];
        let prompt = run.prompt(&ticket).unwrap();
        assert!(prompt.contains("5–7"));
        assert!(prompt.contains("across all lanes"));
        let plan = |web: &str| Report::Plan {
            contract: "Shared API".into(),
            assignments: vec![
                Assignment {
                    lane: 0,
                    task: "API".into(),
                    criteria: "A\nB\nC\nD".into(),
                },
                Assignment {
                    lane: 1,
                    task: "Web".into(),
                    criteria: web.into(),
                },
            ],
        };
        let before = run.clone();
        let error = run.report(&ticket, plan("E\nF\nG\nH")).unwrap_err();
        assert!(error.to_string().contains("7"));
        assert_eq!(run, before);
        run.report(&ticket, plan("E\n \nF\r\nG\n")).unwrap();
        assert_eq!(run.criteria().count(), 7);
        assert_eq!(run.phase(), Phase::ApprovePlan);
    }
}

#[test]
fn every_assigned_lane_can_have_one_criterion_even_in_a_large_plan() {
    let mut run = run_with(&["/repo"; 8], 1);
    report(&mut run, assigning(0..8));
    assert_eq!(run.criteria().count(), 8);
}

#[test]
fn the_planner_limit_does_not_trim_user_supplied_criteria() {
    let criteria = "A\nB\nC\nD\nE\nF\nG\nH";
    let mut direct = run_with(&["/repo"], 1);
    direct.start_direct(criteria).unwrap();
    assert_eq!(direct.criteria().count(), 8);
    let mut edited = run_with(&["/repo"], 1);
    report(&mut edited, assigning([0]));
    edited
        .approve_with(vec![("Task".into(), criteria.into())])
        .unwrap();
    assert_eq!(edited.criteria().count(), 8);
}

#[test]
fn accepting_an_exception_needs_no_note_but_an_observation_still_does() {
    let mut run = run_with(&["/api"], 1);
    run.start_direct("Restore draft").unwrap();
    report(&mut run, developed());
    run.record_review_revision("v1".into()).unwrap();
    report(&mut run, review(vec![]));
    report(&mut run, review(vec![]));

    let decide = |run: &mut Run, revision: &str, decision| {
        run.decide_criterion(0, "Restore draft", revision, decision)
    };
    assert!(decide(&mut run, "v1", CriterionDecision::Manual("  ".into())).is_err());
    assert!(decide(&mut run, "old", CriterionDecision::Exception(String::new())).is_err());
    assert!(run.can_accept().is_err());

    decide(&mut run, "v1", CriterionDecision::Exception(String::new())).unwrap();
    let saved = serde_json::to_string(&run).unwrap();
    let restored: Run = serde_json::from_str(&saved).unwrap();
    assert!(restored.can_accept().is_ok());
    assert_eq!(
        restored.history().last().unwrap(),
        "Restore draft — Accepted exception"
    );
    assert_eq!(
        restored.criterion_source(0, "Restore draft").to_string(),
        "Accepted exception"
    );
}

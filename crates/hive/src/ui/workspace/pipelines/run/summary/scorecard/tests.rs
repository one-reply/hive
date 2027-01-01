use super::{CheckTally, ChipTarget, ChipTone, DiffSummary, Scorecard, check_outcome};
use hive_core::{
    git::status::Change,
    pipeline::{
        Assignment, CommandResult, CriterionDecision, CriterionEvidence, Finding, Lane, Library,
        RecipeKind, Report, Run, Severity, Template,
        workspace::{ReviewFile, ReviewRepo},
    },
};

#[test]
fn check_summary_counts_passed_against_required() {
    let tally = |passed, required| check_outcome(CheckTally { required, passed });
    assert_eq!(tally(0, 0), "No required commands");
    assert_eq!(tally(1, 1), "1/1 required check passed");
    assert_eq!(tally(1, 3), "1/3 required checks passed");
}

#[test]
fn scorecard_summarizes_criteria_exceptions_checks_reviews_and_diff_totals() {
    let lane = Lane {
        name: "Web".into(),
        project: "/unused-scorecard-project".into(),
        base: "HEAD".into(),
        command: "cargo test".into(),
        ..Lane::default()
    };
    let mut run = Run::new(
        9,
        lane.project.clone(),
        "Task".into(),
        Template::default(),
        vec![lane],
    )
    .unwrap();
    let ticket = run.pending()[0];
    run.report(
        &ticket,
        Report::Plan {
            contract: String::new(),
            assignments: vec![Assignment {
                lane: 0,
                task: "Build".into(),
                criteria: "Login works\nAudit log written\nErrors are shown".into(),
            }],
        },
    )
    .unwrap();
    run.approve().unwrap();
    let ticket = run.pending()[0];
    run.report(
        &ticket,
        Report::Developed {
            summary: "Built login.".into(),
        },
    )
    .unwrap();
    run.command_results(vec![CommandResult {
        lane: 0,
        command: "cargo test".into(),
        success: true,
        skipped: false,
        exit_code: Some(0),
        output: String::new(),
        passed: vec![],
    }])
    .unwrap();
    run.record_review_revision("rev-1".into()).unwrap();
    for _ in 0..3 {
        let ticket = run.pending()[0];
        run.report(
            &ticket,
            Report::Review {
                summary: "Looks good".into(),
                evidence: vec![CriterionEvidence {
                    lane: 0,
                    criterion: "Errors are shown".into(),
                    evidence: "Read the handler".into(),
                    test: None,
                }],
                findings: vec![],
            },
        )
        .unwrap();
    }
    run.decide_criterion(
        0,
        "Login works",
        "rev-1",
        CriterionDecision::Manual("Checked UI".into()),
    )
    .unwrap();
    run.decide_criterion(
        0,
        "Audit log written",
        "rev-1",
        CriterionDecision::Exception(String::new()),
    )
    .unwrap();
    run.accept().unwrap();

    let file: ReviewFile = serde_json::from_value(serde_json::json!({
        "path": "src/auth.rs",
        "change": Change::Modified,
        "added": 42,
        "removed": 7,
        "old_path": null,
        "untracked": false,
    }))
    .unwrap();
    let binary: ReviewFile = serde_json::from_value(serde_json::json!({
        "path": "assets/logo.png",
        "change": Change::Added,
        "added": null,
        "removed": null,
        "old_path": null,
        "untracked": false,
    }))
    .unwrap();
    let repos = [ReviewRepo {
        name: "web".into(),
        lane: 0,
        files: vec![file, binary],
    }];

    let card = Scorecard::of(&run, Some(&repos), false);
    assert_eq!(card.title, "Run complete");
    assert_eq!(card.subtitle, "Accepted on the first pass");
    assert_eq!(
        card.diff,
        Some((
            DiffSummary {
                files: 2,
                lines: Some((42, 7))
            },
            false
        ))
    );
    let labels: Vec<_> = card
        .chips
        .iter()
        .map(|c| (c.label.as_str(), c.tone, c.target))
        .collect();
    assert_eq!(
        labels,
        [
            (
                "3/3 criteria · 1 on review · 1 exception",
                ChipTone::Info,
                Some(ChipTarget::Reports)
            ),
            (
                "1/1 required check passed",
                ChipTone::Success,
                Some(ChipTarget::Checks)
            ),
            (
                "3/3 reviews passed",
                ChipTone::Success,
                Some(ChipTarget::Reports)
            ),
            ("First-pass clean", ChipTone::Success, None),
        ]
    );
}

#[test]
fn scorecard_handles_skipped_reviews_repairs_notes_binary_diffs_and_test_runs() {
    let lane = Lane {
        name: "Development".into(),
        project: "/unused-scorecard-project".into(),
        base: "HEAD".into(),
        assignment: "Fix auth".into(),
        criteria: "Token refreshes".into(),
        ..Lane::default()
    };
    let mut template = Template::default();
    template.reviews[2].only_paths = vec!["crates/auth/**".into()];
    let run = Run::new(
        11,
        lane.project.clone(),
        "Task".into(),
        template,
        vec![lane],
    )
    .unwrap();
    let mut saved = serde_json::to_value(&run).unwrap();
    saved["phase"] = "accepted".into();
    saved["rounds"] = serde_json::json!([0, 2, 0]);
    saved["skipped"] = serde_json::json!([2]);
    saved["notes"] = serde_json::json!([[
        0,
        Finding {
            lane: 0,
            severity: Severity::Minor,
            description: "Consider renaming helper".into(),
        }
    ]]);
    let patched: Run = serde_json::from_value(saved).unwrap();

    let binary: ReviewFile = serde_json::from_value(serde_json::json!({
        "path": "icon.png",
        "change": Change::Modified,
        "added": null,
        "removed": null,
        "old_path": null,
        "untracked": false,
    }))
    .unwrap();
    let repos = [ReviewRepo {
        name: "app".into(),
        lane: 0,
        files: vec![binary],
    }];
    let card = Scorecard::of(&patched, Some(&repos), true);
    assert_eq!(card.subtitle, "Accepted after 2 automatic repair rounds");
    assert_eq!(
        card.diff,
        Some((
            DiffSummary {
                files: 1,
                lines: None
            },
            true
        ))
    );
    let labels: Vec<_> = card.chips.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "0/1 criteria resolved",
            "2 reviews passed · 1 skipped",
            "2 repair rounds",
            "1 reviewer note",
        ]
    );

    let test_recipe = Library::default()
        .templates
        .into_iter()
        .find(|t| t.kind == RecipeKind::Test)
        .expect("stock test recipe");
    let mut test_run = Run::new_test(
        12,
        "/unused-test-owner".into(),
        "Verify checkout".into(),
        test_recipe,
        vec![],
    )
    .unwrap();
    test_run
        .start_direct("Cart opens\nReceipt renders")
        .unwrap();
    let test_card = Scorecard::of(&test_run, None, false);
    assert_eq!(test_card.title, "Testing complete");
    let test_labels: Vec<_> = test_card.chips.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(test_labels, ["0/2 scenarios confirmed", "No defects found"]);
}

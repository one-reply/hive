//! Test runs: one target lane, no development, findings as the result.
use super::*;
use std::path::Path;

fn test_run() -> Run {
    Run::new_test(
        23,
        "/owner".into(),
        "Check the checkout flow on https://staging.example.com".into(),
        Template::exploratory_test(),
        vec!["/api".into()],
    )
    .unwrap()
}

/// The planner's scenarios for the target.
fn scenarios(lines: &str) -> Report {
    Report::Plan {
        assignments: vec![Assignment {
            lane: 0,
            task: "Use the seeded account".into(),
            criteria: lines.into(),
        }],
        contract: String::new(),
    }
}

fn tested(evidence: &[&str], findings: Vec<Finding>) -> Report {
    Report::Review {
        summary: "Chrome 140 on staging".into(),
        evidence: evidence
            .iter()
            .map(|line| CriterionEvidence {
                lane: 0,
                criterion: (*line).into(),
                test: None,
                evidence: "Clicked Pay and saw the receipt".into(),
            })
            .collect(),
        findings,
    }
}

fn blocker(text: &str) -> Finding {
    Finding {
        lane: 0,
        severity: Severity::Blocker,
        description: text.into(),
    }
}

/// The bug reporter's report: what it wrote, with no findings of its own.
fn bug_list() -> Report {
    Report::Review {
        summary: "1 major defect. bug-report.csv and bug-report.md in the run folder.".into(),
        evidence: vec![],
        findings: vec![],
    }
}

/// A test run at its results: two scenarios, one passed and one failed, and the bug list.
fn at_results() -> Run {
    let mut run = test_run();
    report(&mut run, scenarios("Pay succeeds\nEmpty cart is refused"));
    run.approve().unwrap();
    report(
        &mut run,
        tested(&["Pay succeeds"], vec![blocker("Empty cart pays 0")]),
    );
    assert_eq!(run.phase, Phase::Review(1));
    report(&mut run, bug_list());
    run
}

#[test]
fn a_test_plan_can_cover_more_than_seven_scenarios() {
    let mut run = test_run();
    report(&mut run, scenarios("A\nB\nC\nD\nE\nF\nG\nH"));
    assert_eq!(run.criteria().count(), 8);
}

#[test]
fn an_approved_test_plan_goes_straight_to_testing() {
    let mut run = test_run();
    assert_eq!(run.lanes().len(), 1);
    assert_eq!(run.lanes()[0].name, "Target");
    report(&mut run, scenarios("Pay succeeds"));
    run.approve().unwrap();
    assert_eq!(run.phase, Phase::Review(0));
    assert!(run.review_revision().is_some());
    assert!(!run.timings.iter().any(|t| t.phase == Phase::Development));
}

#[test]
fn a_testers_findings_are_the_result_not_a_repair() {
    let run = at_results();
    assert_eq!(run.phase, Phase::Acceptance);
    assert!(run.findings().is_empty());
    assert_eq!(run.notes().len(), 1);
    assert_eq!(run.notes()[0].1.description, "Empty cart pays 0");
    assert!(matches!(
        run.criterion_source(0, "Pay succeeds"),
        EvidenceSource::Reviewer(..)
    ));
    assert!(matches!(
        run.criterion_source(0, "Empty cart is refused"),
        EvidenceSource::Missing
    ));
    // What the tester saw settles a scenario; a code reviewer's word alone does not.
    assert!(run.criterion_resolved(0, "Pay succeeds"));
    assert!(!run.criterion_resolved(0, "Empty cart is refused"));
}

#[test]
fn test_results_close_whatever_the_scenarios_came_to() {
    let mut run = at_results();
    run.can_accept().unwrap();
    run.accept().unwrap();
    assert_eq!(run.phase, Phase::Accepted);
    assert!(run.review_decisions().is_empty());
    assert_eq!(
        run.history().last().unwrap(),
        "User closed the test results"
    );
}

#[test]
fn testing_again_starts_a_new_round_that_asks_for_decisions_again() {
    let mut run = at_results();
    let first = run.review_revision().unwrap().to_owned();
    run.decide_criterion(
        0,
        "Empty cart is refused",
        &first,
        CriterionDecision::Manual("Checked by hand".into()),
    )
    .unwrap();
    assert!(run.criterion_source(0, "Empty cart is refused").closes());
    run.test_again().unwrap();
    assert_eq!(run.phase, Phase::Review(0));
    assert_ne!(run.review_revision(), Some(first.as_str()));
    assert!(run.notes().is_empty());
    assert!(!run.criterion_source(0, "Empty cart is refused").closes());
    report(
        &mut run,
        tested(&["Pay succeeds", "Empty cart is refused"], vec![]),
    );
    report(&mut run, bug_list());
    assert_eq!(run.phase, Phase::Acceptance);
}

#[test]
fn testing_again_is_only_for_a_test_runs_results() {
    let mut run = test_run();
    assert!(matches!(run.test_again(), Err(Error::WrongStage(_))));
    let mut change = run_with(&["/api"], 1);
    plan(&mut change);
    assert!(change.test_again().is_err());
    let mut results = at_results();
    assert!(results.recheck().is_err());
    assert!(results.test_again().is_ok());
    run.cancel().unwrap();
}

#[test]
fn quick_start_tests_the_users_scenarios_without_a_planner() {
    let mut run = test_run();
    run.start_direct("Pay succeeds").unwrap();
    assert_eq!(run.phase, Phase::Review(0));
    assert_eq!(run.lanes()[0].criteria, "Pay succeeds");
    assert_eq!(
        run.history().last().unwrap(),
        "User started testing with explicit scenarios"
    );
}

#[test]
fn a_test_run_has_no_regression_test() {
    let mut run = test_run();
    assert!(run.enable_regression().is_err());
}

#[test]
fn each_kind_of_run_needs_its_own_kind_of_recipe() {
    let change = Run::new(
        1,
        "/owner".into(),
        "Task".into(),
        Template::exploratory_test(),
        vec![Lane {
            name: "Development".into(),
            project: "/api".into(),
            ..Default::default()
        }],
    );
    assert!(change.is_err());
    let test = Run::new_test(
        1,
        "/owner".into(),
        "Task".into(),
        Template::default(),
        vec![],
    );
    assert!(test.is_err());
    let relative = Run::new_test(
        1,
        "/owner".into(),
        "Task".into(),
        Template::exploratory_test(),
        vec!["api".into()],
    );
    assert!(relative.is_err());
}

#[test]
fn a_test_run_is_saved_and_read_back_and_damage_is_caught() {
    let mut run = at_results();
    let saved = serde_json::to_value(&run).unwrap();
    assert_eq!(saved["kind"]["kind"], "test");
    let loaded: Run = serde_json::from_value(saved).unwrap();
    assert!(loaded.valid_snapshot());
    assert_eq!(loaded, run);
    // A second lane, or a code recipe, is not a test run any build wrote.
    let mut two_lanes = run.clone();
    two_lanes.lanes.push(two_lanes.lanes[0].clone());
    assert!(!two_lanes.valid_snapshot());
    run.template = Template::default();
    assert!(!run.valid_snapshot());
}

#[test]
fn a_code_change_run_is_saved_without_a_kind() {
    let run = run_with(&["/api"], 1);
    let saved = serde_json::to_value(&run).unwrap();
    assert!(saved.get("kind").is_none());
    assert!(!run.is_test());
}

#[test]
fn testers_read_the_target_from_the_task_and_scenarios_instead_of_a_diff() {
    let mut run = test_run();
    let planning = run.prompt(&run.pending()[0]).unwrap();
    assert!(planning.contains("on https://staging.example.com"));
    assert!(planning.contains("Target: the URL or app the task names."));
    assert!(planning.contains("If the task does not say what to open"));
    assert!(planning.contains("- /api"));
    assert!(planning.contains("Plan the testing only"));
    report(&mut run, scenarios("Pay succeeds"));
    run.approve().unwrap();
    let testing = run.prompt(&run.pending()[0]).unwrap();
    assert!(testing.contains("Scenarios:\nPay succeeds"));
    assert!(testing.contains("Target: the URL or app the task names."));
    assert!(testing.contains("Working folder for screenshots"));
    assert!(testing.contains("Exercise the scenarios against the target"));
    assert!(!testing.contains("git diff"));
}

#[test]
fn a_test_recipe_needs_a_tester_and_nothing_that_never_applies() {
    let mut recipe = Template::exploratory_test();
    recipe.lanes.clear();
    recipe.validate_structure().unwrap();
    let mut returning = recipe.clone();
    returning.reviews[0].return_lane = Some("Development".into());
    assert!(returning.validate_structure().is_err());
    let mut conditional = recipe.clone();
    conditional.reviews[0].only_paths = vec!["src/".into()];
    assert!(conditional.validate_structure().is_err());
    let mut contract = recipe.clone();
    contract.shared_contract = true;
    assert!(contract.validate_structure().is_err());
    let mut empty = recipe;
    empty.reviews.clear();
    assert!(empty.validate_structure().is_err());
}

#[test]
fn a_recipe_kind_from_a_newer_hive_reads_as_a_code_recipe() {
    let kind: RecipeKind = serde_json::from_str(r#""audit""#).unwrap();
    assert_eq!(kind, RecipeKind::Change);
    let saved = serde_json::to_value(Template::default()).unwrap();
    assert!(saved.get("kind").is_none());
    let test = serde_json::to_value(Template::exploratory_test()).unwrap();
    assert_eq!(test["kind"], "test");
}

#[test]
fn the_test_catalog_is_added_once_and_respects_an_emptied_prompt_list() {
    let test_recipes = |library: &Library| -> Vec<String> {
        let tests = library
            .templates
            .iter()
            .filter(|t| t.kind == RecipeKind::Test);
        tests.map(|t| t.name.clone()).collect()
    };
    // A library of catalog version 5 gets every test prompt and both starter recipes, once.
    let mut library = Library {
        templates: Template::presets()[..3].to_vec(),
        prompts: stock_prompts()[..5].to_vec(),
        ..Library::default()
    };
    library.add_test_catalog(5);
    library.add_test_catalog(5);
    assert_eq!(library.prompts().len(), 12);
    assert_eq!(test_recipes(&library), ["Exploratory test", "Release QA"]);
    assert_eq!(library.templates[3].reviews[0].prompt, Some(17));
    assert_eq!(library.templates[4].reviews[3].prompt, Some(20));
    // Version 6 already had Exploratory test: one the user deleted stays deleted.
    let mut six = Library {
        templates: Template::presets()[..3].to_vec(),
        prompts: stock_prompts()[..7].to_vec(),
        ..Library::default()
    };
    six.add_test_catalog(6);
    assert_eq!(test_recipes(&six), ["Release QA"]);
    assert_eq!(six.prompts().len(), 12);
    // Version 7 had both recipes: only the bug reporter's prompt is new.
    let mut seven = Library {
        templates: vec![],
        prompts: stock_prompts()[..11].to_vec(),
        ..Library::default()
    };
    seven.add_test_catalog(7);
    assert!(seven.templates.is_empty());
    assert_eq!(
        seven.prompt(22).map(|p| p.name.as_str()),
        Some("Bug reporter")
    );
    let mut emptied = Library {
        templates: vec![],
        prompts: vec![],
        ..Library::default()
    };
    emptied.add_test_catalog(5);
    assert!(emptied.prompts().is_empty());
    assert_eq!(emptied.templates[0].reviews[0].prompt, None);
}

#[test]
fn version_six_test_prompts_get_the_current_text_unless_the_user_edited_them() {
    let previous = include_str!("../prompts/previous/tester-v6.md").trim_ascii_end();
    let mut library = Library::default();
    library.save_prompt(Some(17), "Tester", previous).unwrap();
    library
        .save_prompt(Some(16), "Test planner", "House plan")
        .unwrap();
    library.add_test_catalog(6);
    let current = Library::default();
    assert_eq!(library.prompt(17), current.prompt(17));
    assert_eq!(library.prompt(16).unwrap().text, "House plan");
}

#[test]
fn a_fix_task_carries_the_findings_and_open_scenarios_but_no_run_folder() {
    let run = at_results();
    let task = run.fix_task().unwrap();
    assert!(task.contains("Tested task: Check the checkout flow on https://staging.example.com"));
    assert!(task.contains("- (blocker) Empty cart pays 0"));
    assert!(task.contains("Scenarios not confirmed:\n- Empty cart is refused"));
    assert!(!task.contains("- Pay succeeds"));
    assert!(!task.contains(&run.lanes()[0].worktree.display().to_string()));
    assert!(run_with(&["/api"], 1).fix_task().is_none());
}

#[test]
fn a_test_runs_timeline_has_no_development_and_counts_its_progress() {
    let run = at_results();
    let stages = Stage::recipe(&run);
    assert_eq!(
        stages,
        [
            Stage::Planner,
            Stage::Approval,
            Stage::Review(0),
            Stage::Review(1),
            Stage::Accept
        ]
    );
    assert_eq!(run.progress().total, 5);
    assert_eq!(Stage::Accept.title(&run), "Results");
}

#[test]
fn a_test_run_delivers_nothing_and_counts_what_was_confirmed() {
    let mut run = at_results();
    assert!(run.delivery_lanes().is_empty());
    assert_eq!(run.confirmed_scenarios(), (1, 2));
    let round = run.review_revision().unwrap().to_owned();
    run.decide_criterion(
        0,
        "Empty cart is refused",
        &round,
        CriterionDecision::Exception("Known issue".into()),
    )
    .unwrap();
    assert_eq!(run.confirmed_scenarios(), (1, 2));
    run.accept().unwrap();
    assert!(run.delivery_lanes().is_empty());
}

#[test]
fn switching_a_recipe_to_test_drops_what_testers_cannot_use_and_keeps_development() {
    let mut recipe = Template::presets().swap_remove(2);
    recipe.reviews[0].only_paths = vec!["src/".into()];
    recipe.reviews[1].return_lane = Some("API".into());
    let lanes = recipe.lanes.clone();
    recipe.set_kind(RecipeKind::Test);
    assert!(!recipe.shared_contract);
    assert!(
        recipe
            .reviews
            .iter()
            .all(|r| r.return_lane.is_none() && r.only_paths.is_empty())
    );
    assert_eq!(recipe.lanes, lanes);
    recipe.validate_structure().unwrap();
    recipe.set_kind(RecipeKind::Change);
    recipe.validate_structure().unwrap();
}

#[test]
fn a_test_recipe_offers_testers_and_a_tester_follows_the_tester_prompt() {
    assert_eq!(
        ReviewKind::offered(RecipeKind::Test),
        [
            ReviewKind::Testing,
            ReviewKind::EdgeCases,
            ReviewKind::Accessibility,
            ReviewKind::Layout,
            ReviewKind::MobileApp,
            ReviewKind::BugReport
        ]
    );
    let library = Library::default();
    for (kind, id) in ReviewKind::offered(RecipeKind::Test).iter().zip(17..) {
        assert_eq!(library.review_step(*kind).prompt, Some(id), "{kind:?}");
    }
    assert_eq!(ReviewKind::offered(RecipeKind::Change), ReviewKind::ALL);
    let step = Library::default().review_step(ReviewKind::Testing);
    assert_eq!(step.name, "Testing");
    assert_eq!(step.prompt, Some(17));
}

#[test]
fn a_test_runs_projects_are_its_owner_and_context_never_its_folder() {
    let run = test_run();
    let projects: Vec<_> = run.projects().collect();
    assert_eq!(projects, [Path::new("/owner"), Path::new("/api")]);
    let change = run_with(&["/api", "/web"], 1);
    let projects: Vec<_> = change.projects().collect();
    assert_eq!(
        projects,
        [Path::new("/owner"), Path::new("/api"), Path::new("/web")]
    );
}

#[test]
fn release_qa_runs_scenarios_and_edge_cases_then_accessibility_and_layout() {
    let recipe = Template::release_qa();
    recipe.validate_structure().unwrap();
    assert_eq!(recipe.kind, RecipeKind::Test);
    assert_eq!(recipe.review_groups(), [0..2, 2..4, 4..5]);
    let names: Vec<_> = recipe.reviews.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Functional",
            "Edge cases",
            "Accessibility",
            "Layout & visual",
            "Bug report"
        ]
    );
    let prompts: Vec<_> = recipe.reviews.iter().map(|r| r.prompt).collect();
    assert_eq!(prompts, [Some(17), Some(18), Some(19), Some(20), Some(22)]);
    let reporter = &recipe.reviews[4];
    assert_eq!(reporter.review_role, ReviewRole::Report);
    assert_eq!(reporter.profile.mode, Some(PermissionMode::AcceptEdits));
}

#[test]
fn a_testers_findings_never_mark_the_attempt_failed_but_a_reviewers_do() {
    let findings = tested(&[], vec![blocker("Empty cart pays 0")]);
    assert!(!test_run().report_fails(&findings));
    assert!(run_with(&["/api"], 1).report_fails(&findings));
    assert!(!run_with(&["/api"], 1).report_fails(&tested(&[], vec![])));
}

#[test]
fn a_bug_report_stage_comes_last_and_alone_in_a_test_recipe_only() {
    let library = Library::default();
    let reporter = library.review_step(ReviewKind::BugReport);
    assert_eq!(reporter.review_role, ReviewRole::Report);
    assert_eq!(reporter.profile.mode, Some(PermissionMode::AcceptEdits));
    let mut recipe = Template::exploratory_test();
    recipe.validate_structure().unwrap();
    let mut first = recipe.clone();
    first.reviews.reverse();
    assert!(first.validate_structure().is_err());
    let mut together = recipe.clone();
    together.reviews[1].with_previous = true;
    assert!(together.validate_structure().is_err());
    let mut twice = recipe.clone();
    twice.reviews.push(reporter.clone());
    assert!(twice.validate_structure().is_err());
    let mut alone = recipe.clone();
    alone.reviews.remove(0);
    assert!(alone.validate_structure().is_err());
    // A code recipe has no test findings to report: switching drops the stage.
    recipe.set_kind(RecipeKind::Change);
    assert!(
        recipe
            .reviews
            .iter()
            .all(|r| r.review_role != ReviewRole::Report)
    );
    recipe.validate_structure().unwrap();
    let mut change = Template::default();
    change.reviews.push(reporter);
    assert!(change.validate_structure().is_err());
}

#[test]
fn a_switch_to_code_that_leaves_no_review_brings_back_qa() {
    let mut recipe = Template::exploratory_test();
    recipe.reviews.remove(0);
    recipe.set_kind(RecipeKind::Change);
    assert_eq!(recipe.reviews.len(), 1);
    assert_eq!(recipe.reviews[0].review_role, ReviewRole::Qa);
    recipe.validate_structure().unwrap();
}

#[test]
fn the_reporter_reads_the_round_so_far_and_reports_only_where_it_wrote_the_list() {
    let mut run = test_run();
    report(&mut run, scenarios("Pay succeeds\nEmpty cart is refused"));
    run.approve().unwrap();
    let testing = run.prompt(&run.pending()[0]).unwrap();
    assert!(!testing.contains("Reports of this round so far"));
    report(
        &mut run,
        tested(&["Pay succeeds"], vec![blocker("Empty cart pays 0")]),
    );
    assert!(run.bug_report().is_none());
    let reporting = run.prompt(&run.pending()[0]).unwrap();
    assert!(reporting.contains("Reports of this round so far"));
    assert!(reporting.contains("Testing: Chrome 140 on staging"));
    assert!(reporting.contains("- Passed · Pay succeeds"));
    assert!(reporting.contains("- Finding (blocker): Empty cart pays 0"));
    assert!(reporting.contains("bug-report.csv"));
    assert!(!reporting.contains("Exercise the scenarios"));
    report(&mut run, bug_list());
    assert_eq!(run.phase, Phase::Acceptance);
    assert!(run.bug_report().unwrap().contains("bug-report.csv"));
    assert_eq!(run.notes().len(), 1);
    // A new round has no bug list until its reporter writes one.
    run.test_again().unwrap();
    assert!(run.bug_report().is_none());
}

#[test]
fn a_relocated_profile_rejects_another_profiles_test_folder() {
    let mut run = test_run();
    run.cancel().unwrap();
    assert!(run.valid_snapshot());
    let canonical = run.test_folder().unwrap().to_path_buf();
    let other_profile = std::env::temp_dir().join("previous-profile");
    let previous = other_profile
        .join("pipeline-runs")
        .join(run.id().to_string());
    assert_ne!(canonical, previous);
    run.lanes[0].project = previous.clone();
    run.lanes[0].worktree = previous;
    let loaded: Run = serde_json::from_slice(&serde_json::to_vec(&run).unwrap()).unwrap();
    assert!(!loaded.valid_snapshot());
}

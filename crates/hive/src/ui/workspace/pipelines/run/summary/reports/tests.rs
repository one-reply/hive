use super::{VerdictTone, report_markdown, reports_text, stage_card_title, stage_verdict};
use gpui_kit as gpui;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Pixels, TestAppContext, Window, div, px};
use hive_core::pipeline::{Assignment, Finding, Lane, Report, Run, Severity, Stage, Template};

fn run_with_default_reviews() -> Run {
    let lane = Lane {
        name: "Web".into(),
        project: "/unused-pipeline-test-project".into(),
        base: "HEAD".into(),
        ..Lane::default()
    };
    let owner = lane.project.clone();
    Run::new(7, owner, "Task".into(), Template::default(), vec![lane]).unwrap()
}

fn report(run: &mut Run, report: Report) {
    let ticket = run.pending()[0];
    run.report(&ticket, report).unwrap();
}

#[test]
fn copied_reports_list_each_stage_with_its_findings() {
    let mut run = run_with_default_reviews();
    let assignments = vec![Assignment {
        lane: 0,
        task: "Implement".into(),
        criteria: "Tests pass".into(),
    }];
    let plan = Report::Plan {
        assignments,
        contract: String::new(),
    };
    report(&mut run, plan);
    run.approve().unwrap();
    let developed = Report::Developed {
        summary: "Added the cart.".into(),
    };
    report(&mut run, developed);
    let finding = Finding {
        lane: 0,
        severity: Severity::Minor,
        description: "Rename `total`.".into(),
    };
    let review = Report::Review {
        summary: "Checked the diff.".into(),
        evidence: vec![],
        findings: vec![finding],
    };
    report(&mut run, review);
    assert_eq!(
        reports_text(&run),
        "## Web\n\nAdded the cart.\n\n\
         ## Code review\n\nChecked the diff.\n\n### Web · minor\n\nRename `total`.\n\n\
         ## QA\n\nNo report saved for this stage.\n\n\
         ## Security & performance\n\nNo report saved for this stage."
    );
}

#[test]
fn after_a_qa_repair_only_the_code_review_is_marked_as_earlier() {
    let recipe = crate::ui::workspace::pipelines::tests::reviews_in_turn();
    let mut run = run_with_default_reviews();
    run = Run::new(
        7,
        run.owner().into(),
        "Task".into(),
        recipe,
        run.lanes().to_vec(),
    )
    .unwrap();
    run.start_direct("Tests pass").unwrap();
    let developed = Report::Developed {
        summary: "Done".into(),
    };
    let reviewed = |findings| Report::Review {
        summary: "Checked".into(),
        evidence: vec![],
        findings,
    };
    report(&mut run, developed.clone());
    report(&mut run, reviewed(vec![]));
    report(
        &mut run,
        reviewed(vec![Finding {
            lane: 0,
            severity: Severity::Major,
            description: "Cart total is wrong.".into(),
        }]),
    );
    report(&mut run, developed);
    report(&mut run, reviewed(vec![]));
    let text = reports_text(&run);
    assert!(text.contains("## Code review (before later fixes)\n\nChecked"));
    assert!(text.contains("## QA\n\nChecked"));
    assert_eq!(text.matches("before later fixes").count(), 1);

    let earlier = run.stage_reports(Stage::Review(0)).next_back();
    assert_eq!(
        stage_verdict(&run, Stage::Review(0), earlier),
        ("Before later fixes".into(), VerdictTone::Muted)
    );
    let dev_latest = run.stage_reports(Stage::Develop(0)).next_back();
    assert_eq!(
        stage_verdict(&run, Stage::Develop(0), dev_latest),
        ("Implemented · 2 passes".into(), VerdictTone::Success)
    );
}

#[test]
fn copied_reports_skip_idle_lanes_and_name_missing_reports() {
    let run = run_with_default_reviews();
    assert_eq!(
        reports_text(&run),
        "## Code review\n\nNo report saved for this stage.\n\n\
         ## QA\n\nNo report saved for this stage.\n\n\
         ## Security & performance\n\nNo report saved for this stage."
    );
}

#[test]
fn stage_card_title_prefers_repository_over_generic_development_label() {
    let lanes = vec![
        Lane {
            name: "Development".into(),
            project: "/work/omna-back".into(),
            ..Lane::default()
        },
        Lane {
            name: "API".into(),
            project: "/work/omna-api".into(),
            ..Lane::default()
        },
    ];
    let run = Run::new(
        1,
        "/work/omna-back".into(),
        "Task".into(),
        Template::default(),
        lanes,
    )
    .unwrap();
    assert_eq!(stage_card_title(&run, Stage::Develop(0)), "omna-back");
    assert_eq!(stage_card_title(&run, Stage::Develop(1)), "omna-api · API");
}

#[test]
fn skipped_conditional_review_names_its_path_filter_in_copied_reports_and_verdict() {
    let lane = Lane {
        name: "Web".into(),
        project: "/unused-pipeline-test-project".into(),
        base: "HEAD".into(),
        ..Lane::default()
    };
    let mut template = Template::default();
    template.reviews[2].only_paths = vec!["crates/security/**".into()];
    let run = Run::new(8, lane.project.clone(), "Task".into(), template, vec![lane]).unwrap();
    let mut saved = serde_json::to_value(&run).unwrap();
    saved["skipped"] = serde_json::json!([2]);
    let skipped: Run = serde_json::from_value(saved).unwrap();

    assert_eq!(
        stage_verdict(&skipped, Stage::Review(2), None),
        ("Skipped".into(), VerdictTone::Muted)
    );
    assert!(reports_text(&skipped).contains(
        "## Security & performance\n\nSkipped: no changed file matches crates/security/**."
    ));
}

const WIDTH: Pixels = px(320.);

struct NarrowReport;
impl Render for NarrowReport {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let body = "- Added **`Exception`** optional details in `acceptance.rs` and verified wrapping across narrow viewports. ".repeat(4);
        div().w(WIDTH).child(report_markdown("narrow-md", body))
    }
}

#[gpui::test]
fn markdown_report_wraps_within_narrow_column_without_overflow(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| NarrowReport);
    cx.run_until_parked();

    let bounds = cx.debug_bounds("summary-markdown").expect("markdown drawn");
    assert!(bounds.right() <= WIDTH, "{bounds:?}");
    let one_line = cx.update(|window, _| window.line_height());
    assert!(bounds.size.height > one_line * 2., "{bounds:?}");
}

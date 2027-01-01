use super::{
    Delivery, DeliveryTrack, StepState, branch_route, checkout_preview, checkout_title,
    clean_preview, display_worktree_path, pull_request_hint,
};
use hive_core::{
    host::Host,
    identity::ProjectIdentity,
    pipeline::{Assignment, Lane, Report, Run, Template},
    projects::Project,
};
use std::path::Path;

#[test]
fn branch_route_falls_back_to_default_branch_and_hint_names_the_branch() {
    let mut lane = Lane {
        name: "API".into(),
        ..Default::default()
    };
    assert_eq!(branch_route(&lane), None);
    lane.branch = "feature/login".into();
    assert_eq!(
        branch_route(&lane),
        Some(("feature/login".into(), "default branch".into()))
    );
    lane.base_branch = "develop".into();
    assert_eq!(
        branch_route(&lane),
        Some(("feature/login".into(), "develop".into()))
    );
    assert!(pull_request_hint("feature/login").starts_with("Branch feature/login must"));
    assert!(pull_request_hint("").starts_with("The branch must"));
}

#[test]
fn checkout_title_shows_project_name_and_hides_redundant_role_names() {
    let lanes = vec![
        Lane {
            name: "Development".into(),
            project: "/work/omna-back".into(),
            worktree: "/work/omna-back-wt".into(),
            assignment: "Backend".into(),
            ..Default::default()
        },
        Lane {
            name: "omna-chat".into(),
            project: "/work/omna-chat".into(),
            worktree: "/work/omna-chat-wt".into(),
            assignment: "Chat".into(),
            ..Default::default()
        },
        Lane {
            name: "API".into(),
            project: "/work/omna-api".into(),
            worktree: "/work/omna-api-wt".into(),
            assignment: "Endpoints".into(),
            ..Default::default()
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
    let projects = [Project {
        name: "Omna Backend".into(),
        path: "/work/omna-back".into(),
        host: Host::Local,
        filter: Default::default(),
        identity: ProjectIdentity::default(),
        worktrees: vec![],
    }];
    let first = checkout_title(&run, 0, &projects);
    assert_eq!(first.project, "Omna Backend");
    assert_eq!(first.roles, None);
    assert!(first.badge.is_some());

    let second = checkout_title(&run, 1, &projects);
    assert_eq!(second.project, "omna-chat");
    assert_eq!(second.roles, None);

    let third = checkout_title(&run, 2, &projects);
    assert_eq!(third.project, "omna-api");
    assert_eq!(third.roles.as_deref(), Some("API"));
}

#[test]
fn delivery_track_maps_commit_push_pr_and_warnings() {
    assert_eq!(DeliveryTrack::of(None, None), DeliveryTrack::Checking);
    assert_eq!(
        DeliveryTrack::of(
            Some(&Delivery::Unpublished(
                "Commit the accepted changes in the worktree first.".into()
            )),
            None
        ),
        DeliveryTrack::Steps {
            commit: (StepState::Active, "Ready to commit"),
            push: (StepState::Pending, "Push branch"),
            request: (StepState::Pending, "Open PR"),
        }
    );
    assert_eq!(
        DeliveryTrack::of(
            Some(&Delivery::Unpublished(
                "Push the accepted commit to this branch before opening its request.".into()
            )),
            None
        ),
        DeliveryTrack::Steps {
            commit: (StepState::Done, "Committed"),
            push: (StepState::Active, "Ready to push"),
            request: (StepState::Pending, "Open PR"),
        }
    );
    assert_eq!(
        DeliveryTrack::of(Some(&Delivery::Publishing), None),
        DeliveryTrack::Steps {
            commit: (StepState::Active, "Committing and pushing…"),
            push: (StepState::Pending, "Push branch"),
            request: (StepState::Pending, "Open PR"),
        }
    );
    assert_eq!(
        DeliveryTrack::of(Some(&Delivery::Ready), None),
        DeliveryTrack::Steps {
            commit: (StepState::Done, "Committed"),
            push: (StepState::Done, "Pushed"),
            request: (StepState::Active, "Ready for PR"),
        }
    );
    assert_eq!(
        DeliveryTrack::of(Some(&Delivery::Ready), Some("MERGED")),
        DeliveryTrack::Steps {
            commit: (StepState::Done, "Committed"),
            push: (StepState::Done, "Pushed"),
            request: (StepState::Done, "PR merged"),
        }
    );
    assert_eq!(
        DeliveryTrack::of(
            Some(&Delivery::Unpublished(
                "The committed files differ from the accepted review.".into()
            )),
            None
        ),
        DeliveryTrack::Blocked("The committed files differ from the accepted review.".into())
    );
    assert_eq!(
        DeliveryTrack::of(Some(&Delivery::Failed("gh: auth error".into())), None),
        DeliveryTrack::Failed("gh: auth error".into())
    );
}

#[test]
fn worktree_path_shortens_only_against_local_home() {
    let path = Path::new("/Users/vitalii/projects/omna-back-worktrees/MHP-1424");
    assert_eq!(
        display_worktree_path(path, Some(Path::new("/Users/vitalii"))),
        "~/projects/omna-back-worktrees/MHP-1424"
    );
    assert_eq!(
        display_worktree_path(path, None),
        "/Users/vitalii/projects/omna-back-worktrees/MHP-1424"
    );
}

#[test]
fn clean_preview_strips_markdown_headings_and_bullets_and_degrades_gracefully() {
    let md = "## Changes\n\n- Added **`Exception`** optional details.\n- Limited planner to `7` criteria.\n- Updated tests.";
    assert_eq!(
        clean_preview(md, 180).as_deref(),
        Some("Added Exception optional details. · Limited planner to 7 criteria.")
    );
    assert_eq!(clean_preview("", 80), None);
    assert_eq!(clean_preview("   \n---\n```\nlet x = 1;\n```", 80), None);
    assert_eq!(
        clean_preview("### Heading only", 80).as_deref(),
        Some("Heading only")
    );
    let unicode = "Оновлено звіт пайплайну для кількох репозиторіїв";
    let clipped = clean_preview(unicode, 12).expect("truncated unicode");
    assert_eq!(clipped.chars().count(), 12);
    assert!(clipped.ends_with('…'));
}

#[test]
fn shared_worktree_combines_distinct_lane_roles_and_previews() {
    let lanes = vec![
        Lane {
            name: "API".into(),
            project: "/work/mono".into(),
            worktree: "/work/mono-wt".into(),
            ..Default::default()
        },
        Lane {
            name: "Worker".into(),
            project: "/work/mono".into(),
            worktree: "/work/mono-wt".into(),
            ..Default::default()
        },
    ];
    let mut run = Run::new(
        2,
        "/work/mono".into(),
        "Task".into(),
        Template::default(),
        lanes,
    )
    .unwrap();
    let plan_ticket = run.pending()[0];
    run.report(
        &plan_ticket,
        Report::Plan {
            contract: String::new(),
            assignments: vec![
                Assignment {
                    lane: 0,
                    task: "Add route".into(),
                    criteria: "200 OK".into(),
                },
                Assignment {
                    lane: 1,
                    task: "Add job".into(),
                    criteria: "Job runs".into(),
                },
            ],
        },
    )
    .unwrap();
    run.approve().unwrap();
    let t0 = run.pending()[0];
    run.report(
        &t0,
        Report::Developed {
            summary: "- Added `/health` endpoint.".into(),
        },
    )
    .unwrap();
    let t1 = run.pending()[0];
    run.report(
        &t1,
        Report::Developed {
            summary: "- Added queue consumer.".into(),
        },
    )
    .unwrap();

    let title = checkout_title(&run, 0, &[]);
    assert_eq!(title.project, "mono");
    assert_eq!(title.roles.as_deref(), Some("API + Worker"));
    assert_eq!(
        checkout_preview(&run, 0).as_deref(),
        Some("API: Added /health endpoint.  ·  Worker: Added queue consumer.")
    );
}

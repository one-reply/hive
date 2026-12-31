use super::{Pipelines, Preview, PreviewKey, Store, check_branches};
use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use hive_core::state::ProjectRef;
use hive_core::{
    host::Host,
    pipeline::{Lane, Phase, Report, Resolution, Run, Template, Verdict},
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) fn recovering(cx: &mut TestAppContext) -> Entity<Pipelines> {
    let store = cx.new(Store::with_held_recovery);
    store.update(cx, |s, _| {
        let path = PathBuf::from("/unused-pipeline-test-project");
        s.state
            .projects
            .push(ProjectRef::new(path.clone(), Host::Local));
        let lane = Lane {
            name: "Web".into(),
            project: path.clone(),
            base: "HEAD".into(),
            ..Lane::default()
        };
        let run = Run::new(42, path, "Task".into(), Template::default(), vec![lane]).unwrap();
        s.state.pipelines.runs.push(run.into());
    });
    let agents = cx.new(|cx| crate::state::agents::Agents::new(None, cx));
    cx.new(|cx| Pipelines::new(store, &agents, cx))
}

/// A saved run at the acceptance gate, as the state file would hold it; the transitions to
/// get there need real worktrees.
fn awaiting_acceptance(run: &Run, revision: &str) -> Run {
    let mut saved = serde_json::to_value(run).unwrap();
    saved["phase"] = serde_json::to_value(Phase::Acceptance).unwrap();
    saved["review_revision"] = revision.into();
    serde_json::from_value(saved).unwrap()
}

#[gpui::test]
fn a_saved_run_waits_only_while_its_owner_is_listed_on_the_same_host(cx: &mut TestAppContext) {
    use crate::state::{
        attention_queue::{AttentionQueue, Waiter},
        projects::Projects,
    };
    use hive_core::projects::Project;

    let pipelines = recovering(cx);
    let (agents, owner) = pipelines.read_with(cx, |p, cx| {
        (p.agents.clone(), p.store.read(cx).state.projects[0].clone())
    });
    // Supply scan results directly, including a same-path SSH project, without contacting a host.
    let store = cx.new(Store::with_held_recovery);
    let projects = cx.new(|cx| Projects::new(&store, cx));
    cx.run_until_parked();
    let queue = cx.new(|cx| AttentionQueue::new(&agents, &pipelines, &projects, cx));
    let mut remote = owner.clone();
    remote.host = Host::Ssh {
        target: "build".into(),
    };
    for (project, expected) in [
        (Some(&owner), true),
        (None, false),
        (Some(&remote), false),
        (Some(&owner), true),
    ] {
        projects.update(cx, |projects, cx| {
            projects.items = project.into_iter().map(Project::from).collect();
            cx.notify();
        });
        cx.run_until_parked();
        queue.update(cx, |queue, _| {
            assert_eq!(queue.count(), usize::from(expected));
            assert_eq!(queue.advance(), expected.then_some(Waiter::Run(42)));
        });
    }
}

#[gpui::test]
fn a_live_step_loses_its_destination_until_the_owning_project_returns(cx: &mut TestAppContext) {
    use crate::state::projects::Projects;
    use hive_core::projects::Project;

    let pipelines = recovering(cx);
    let (owner, session) = pipelines.update(cx, |pipelines, cx| {
        let owner = pipelines.store.read(cx).state.projects[0].clone();
        let ticket = pipelines.run(42, cx).unwrap().pending()[0];
        attach_session(pipelines, ticket, cx);
        (owner, pipelines.session(&ticket).unwrap().entity_id())
    });
    let store = cx.new(Store::with_held_recovery);
    let projects = cx.new(|cx| Projects::new(&store, cx));
    cx.run_until_parked();

    let mut remote = owner.clone();
    remote.host = Host::Ssh {
        target: "build".into(),
    };
    for (project, expected) in [
        (Some(&owner), true),
        (None, false),
        (Some(&remote), false),
        (Some(&owner), true),
    ] {
        projects.update(cx, |projects, _| {
            projects.items = project.into_iter().map(Project::from).collect();
        });
        pipelines.read_with(cx, |pipelines, cx| {
            let ticket = pipelines.ticket_for_session(session).unwrap();
            let destination = pipelines.listed_run(ticket.run, projects.read(cx), cx);
            assert_eq!(destination.is_some(), expected);
        });
    }
}

#[gpui::test]
fn duplicates_the_entire_recipe_and_edits_only_the_chosen_copy(cx: &mut TestAppContext) {
    recovering(cx).update(cx, |p, cx| {
        let source = p
            .store
            .read(cx)
            .state
            .pipelines
            .templates
            .last()
            .unwrap()
            .clone();
        let first = p.duplicate_template(&source, cx).unwrap();
        let mut expected = source.clone();
        expected.name = format!("{} copy", source.name);
        assert_eq!(first, expected);
        let second = p.duplicate_template(&source, cx).unwrap();
        assert_eq!(second.name, format!("{} 2", first.name));
        let mut edited = first.clone();
        edited.planner.prompt = None;
        edited.planner.instruction.push_str(" Check both lanes.");
        p.save_template(Some(&first), edited.clone(), cx).unwrap();
        let saved = &p.store.read(cx).state.pipelines.templates;
        assert!(saved.contains(&source) && saved.contains(&second) && saved.contains(&edited));
        assert!(p.duplicate_template(&first, cx).is_err());
    });
}

#[gpui::test]
fn saving_a_template_refreshes_a_stage_whose_prompt_changed_while_it_was_open(
    cx: &mut TestAppContext,
) {
    recovering(cx).update(cx, |p, cx| {
        let loaded = p.store.read(cx).state.pipelines.templates[0].clone();
        let id = loaded.planner.prompt.unwrap();
        let run = p.run(42, cx).unwrap().clone();
        p.save_prompt(Some(id), "House planner", "Plan the house way.", cx)
            .unwrap();
        assert_eq!(p.run(42, cx).unwrap(), &run);

        // The editor still holds the recipe as it was before the prompt changed.
        let mut draft = loaded.clone();
        draft.reviews[0].limit = 1;
        p.save_template(Some(&loaded), draft, cx).unwrap();
        let saved = &p.store.read(cx).state.pipelines.templates[0];
        assert_eq!(saved.planner.instruction, "Plan the house way.");
        assert_eq!(saved.planner.prompt, Some(id));
        assert_eq!(saved.reviews[0].limit, 1);

        let copy = p.duplicate_prompt(id, cx).unwrap();
        p.delete_prompt(id, cx).unwrap();
        let library = &p.store.read(cx).state.pipelines;
        assert_eq!(library.prompt(copy).unwrap().name, "House planner copy");
        assert_eq!(library.templates[0].planner.prompt, None);
        assert_eq!(
            library.templates[0].planner.instruction,
            "Plan the house way."
        );
    });
}

#[gpui::test]
fn rejected_prompt_edit_changes_nothing_and_is_not_announced(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let store = pipelines.read_with(cx, |p, _| p.store.clone());
    let announced = std::rc::Rc::new(std::cell::Cell::new(0));
    let counter = announced.clone();
    let _observer = cx.update(|cx| cx.observe(&store, move |_, _| counter.set(counter.get() + 1)));
    pipelines.update(cx, |p, cx| {
        let before = p.store.read(cx).state.pipelines.clone();
        let taken = before.prompts()[1].name.clone();
        assert!(
            p.save_prompt(Some(before.prompts()[0].id), &taken, "Text", cx)
                .is_err()
        );
        assert!(p.save_prompt(None, " ", "Text", cx).is_err());
        assert!(p.duplicate_prompt(u64::MAX, cx).is_err());
        assert!(p.delete_prompt(u64::MAX, cx).is_err());
        assert_eq!(p.store.read(cx).state.pipelines, before);
    });
    cx.run_until_parked();
    assert_eq!(announced.get(), 0);
    pipelines.update(cx, |p, cx| p.save_prompt(None, "Mine", "Text", cx).unwrap());
    cx.run_until_parked();
    assert_eq!(announced.get(), 1);
}

#[gpui::test]
fn moving_a_template_reorders_the_library_and_a_move_that_changes_nothing_is_not_announced(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    let store = pipelines.read_with(cx, |p, _| p.store.clone());
    let announced = std::rc::Rc::new(std::cell::Cell::new(0));
    let counter = announced.clone();
    let _observer = cx.update(|cx| cx.observe(&store, move |_, _| counter.set(counter.get() + 1)));
    let names = |p: &Pipelines, cx: &gpui::App| -> Vec<String> {
        let templates = &p.store.read(cx).state.pipelines.templates;
        templates.iter().map(|t| t.name.clone()).collect()
    };
    let before = pipelines.read_with(cx, |p, cx| names(p, cx));
    let (first, last) = (before[0].clone(), before[before.len() - 1].clone());
    assert_ne!(first, last, "the presets hold more than one template");

    pipelines.update(cx, |p, cx| {
        p.move_template(&first, &first, cx);
        p.move_template(&first, "No such template", cx);
        assert_eq!(names(p, cx), before);
    });
    cx.run_until_parked();
    assert_eq!(announced.get(), 0);

    pipelines.update(cx, |p, cx| {
        p.move_template(&first, &last, cx);
        let moved = names(p, cx);
        assert_eq!(moved.last(), Some(&first));
        assert_eq!(moved[..moved.len() - 1], before[1..]);
    });
    cx.run_until_parked();
    assert_eq!(announced.get(), 1);
}

#[gpui::test]
fn deleting_a_template_preserves_runs_and_rejects_stale_confirmations(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        let run = p.run(42, cx).unwrap().clone();
        let original = run.template().clone();
        let mut edited = original.clone();
        edited.planner.prompt = None;
        edited.planner.instruction.push_str(" Review the plan.");
        p.save_template(Some(&original), edited.clone(), cx)
            .unwrap();
        let before = p.store.read(cx).state.pipelines.templates.clone();
        assert!(p.delete_template(&original, cx).is_err());
        assert_eq!(p.store.read(cx).state.pipelines.templates, before);

        p.delete_template(&edited, cx).unwrap();
        assert!(p.delete_template(&edited, cx).is_err());
        let remaining: Vec<_> = before.into_iter().filter(|t| t != &edited).collect();
        assert_eq!(p.store.read(cx).state.pipelines.templates, remaining);
        assert_eq!(p.run(42, cx).unwrap(), &run);
    });
}

#[gpui::test]
fn restarted_attempt_requires_explicit_retry_and_failed_checkpoint_prevents_processes(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        let ticket = p.run(42, cx).unwrap().pending()[0];
        assert!(p.error(42).is_some());
        assert!(p.session(&ticket).is_none());
        assert_eq!(p.attention(cx).len(), 1);
        p.report(
            7,
            ticket,
            Report::Developed {
                summary: "unauthorized".into(),
            },
            |answer| assert!(answer.is_err()),
            cx,
        );
        assert!(p.resume(&ticket, cx).is_err());
        p.retry(42, cx).unwrap();
        assert_ne!(ticket, p.run(42, cx).unwrap().pending()[0]);
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, cx| {
        assert!(p.error(42).unwrap().contains("checkpoint"));
        assert!(
            p.run(42, cx).unwrap().lanes()[0]
                .worktree
                .as_os_str()
                .is_empty()
        );
        assert!(p.live.is_empty());
    });
}

#[gpui::test]
fn refuses_to_start_a_run_that_cannot_be_saved(cx: &mut TestAppContext) {
    recovering(cx).update(cx, |p, cx| {
        let before = p.store.read(cx).state.pipelines.runs.clone();
        let owner = before[0].owner().to_path_buf();
        let lanes = before[0].lanes().to_vec();
        let error = p
            .start(
                owner,
                "Another".into(),
                Template::default(),
                lanes,
                Default::default(),
                cx,
            )
            .unwrap_err();
        assert!(error.contains("cannot be saved"));
        assert_eq!(p.store.read(cx).state.pipelines.runs, before);
    });
}

#[gpui::test]
fn retrying_a_failed_checkpoint_keeps_the_number_of_a_ticket_that_never_launched(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| p.retry(42, cx).unwrap());
    cx.run_until_parked();
    let ticket = pipelines.update(cx, |p, cx| {
        assert!(p.error(42).unwrap().contains("checkpoint"));
        let ticket = p.run(42, cx).unwrap().pending()[0];
        p.retry(42, cx).unwrap();
        ticket
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, cx| {
        let run = p.run(42, cx).unwrap();
        assert_eq!(run.pending()[0], ticket);
        let retries = run.history().iter().filter(|h| h.starts_with("Retried"));
        assert_eq!(retries.count(), 1);
    });
}

#[gpui::test]
fn cancelling_while_checkpoint_is_pending_ignores_late_dispatch_and_clears_attention(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.retry(42, cx).unwrap();
        p.cancel(42, cx).unwrap();
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, cx| {
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Cancelled);
        assert!(p.error(42).is_none());
        assert!(p.attention(cx).is_empty());
        assert!(p.live.is_empty());
    });
}

#[gpui::test]
fn invalid_decision_does_not_partially_edit_the_run(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        assert!(
            p.edit(42, cx, |run| {
                run.record_worktree(0, "/partial-edit".into());
                Ok(run.approve()?)
            })
            .is_err()
        );
        let run = p.run(42, cx).unwrap();
        assert!(run.lanes()[0].worktree.as_os_str().is_empty());
    });
}

#[gpui::test]
fn a_decision_that_moves_the_run_replaces_the_failed_step_it_leaves(cx: &mut TestAppContext) {
    use hive_core::pipeline::CriterionDecision;
    const STALE: &str = "The acceptance check could not read the worktree.";
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, cx| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let reviewed = reviewed(run, Phase::Acceptance, &"a".repeat(40));
            let mut saved = serde_json::to_value(reviewed).unwrap();
            saved["lanes"][0]["criteria"] = "Sign-in works".into();
            *run = serde_json::from_value(saved).unwrap();
            s.set_test_writer(cx, |_| Ok(()));
        });
        p.fail(42, STALE.into(), cx);

        // A note on a criterion leaves the run at the gate whose check failed.
        let observed = CriterionDecision::Manual("Signed in by hand".into());
        p.edit(42, cx, |run| {
            Ok(run.decide_criterion(0, "Sign-in works", "reviewed", observed)?)
        })
        .unwrap();
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);
        assert_eq!(p.error(42), Some(STALE));

        p.edit(42, cx, |run| {
            Ok(run.request_changes("Handle the expired session")?)
        })
        .unwrap();
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Development);
        assert_eq!(p.error(42), None);
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, _| {
        // The development step ran instead of waiting for a retry: it got as far as the
        // fixture's checkout, which Git never made.
        let failure = p
            .error(42)
            .expect("the fixture has no checkout to develop in");
        assert_ne!(failure, STALE);
    });
}

#[gpui::test]
fn an_edit_that_leaves_work_in_the_same_phase_replaces_the_failed_step_too(
    cx: &mut TestAppContext,
) {
    const STALE: &str = "Preparing Web: the checkout is busy.";
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, cx| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let mut developing = reviewed(run, Phase::Acceptance, &"a".repeat(40));
            developing
                .request_changes("Handle the expired session")
                .unwrap();
            *run = developing;
            s.set_test_writer(cx, |_| Ok(()));
        });
        p.fail(42, STALE.into(), cx);
        let ticket = p.run(42, cx).unwrap().pending()[0];
        // No decision does this today; the rule must not depend on that.
        p.edit(42, cx, |run| Ok(run.restart_attempt(&ticket).map(drop)?))
            .unwrap();
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Development);
        assert_eq!(p.error(42), None);
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, _| {
        let failure = p
            .error(42)
            .expect("the fixture has no checkout to develop in");
        assert_ne!(failure, STALE);
    });
}

#[gpui::test]
fn only_the_reviewed_revision_can_be_accepted(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        let store = p.store.clone();
        let ready = |s: &mut Store| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            *run = awaiting_acceptance(run, "reviewed");
        };
        store.update(cx, |s, _| ready(s));
        let runtime = p.runtime_mut(42);
        runtime.accept_job = Some(1);
        runtime.generation = 1;
        p.finish_acceptance(42, 0, Ok("stale callback".into()), cx);
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);
        assert!(p.accepting(42));
        p.finish_acceptance(42, 1, Ok("manual edit".into()), cx);
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Review(0));
        assert!(p.run(42, cx).unwrap().review_revision().is_none());
        store.update(cx, |s, _| ready(s));
        let runtime = p.runtime_mut(42);
        runtime.generation = 3;
        runtime.accept_job = Some(3);
        p.finish_acceptance(42, 3, Ok("reviewed".into()), cx);
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Accepted);
    });
}

#[gpui::test]
fn a_checkpoint_that_could_not_be_saved_is_forgotten_once_a_later_one_is(cx: &mut TestAppContext) {
    use hive_core::pipeline::CriterionDecision;
    fn note(p: &mut Pipelines, criterion: &str, cx: &mut gpui::Context<Pipelines>) {
        let observed = CriterionDecision::Manual("Checked by hand".into());
        p.edit(42, cx, |run| {
            Ok(run.decide_criterion(0, criterion, "reviewed", observed)?)
        })
        .unwrap();
    }
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let reviewed = reviewed(run, Phase::Acceptance, &"a".repeat(40));
            let mut saved = serde_json::to_value(reviewed).unwrap();
            saved["lanes"][0]["criteria"] = "Sign-in works\nSign-out works".into();
            *run = serde_json::from_value(saved).unwrap();
        });
        // The fixture cannot save yet.
        note(p, "Sign-in works", cx);
    });
    cx.run_until_parked();
    pipelines.update(cx, |p, cx| {
        assert!(p.error(42).unwrap().contains("checkpoint"));
        p.store
            .update(cx, |s, cx| s.set_test_writer(cx, |_| Ok(())));
        // The next edit stays at the gate and schedules nothing, but its save holds both.
        note(p, "Sign-out works", cx);
    });
    cx.run_until_parked();
    pipelines.update(cx, |p, cx| {
        assert_eq!(p.error(42), None);

        // Any other failure is not about saving and outlives a save.
        p.fail(42, "The checkout is busy.".into(), cx);
        note(p, "Sign-in works", cx);
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, _| {
        assert_eq!(p.error(42), Some("The checkout is busy."))
    });
}

#[gpui::test]
fn retry_repeats_the_acceptance_check_only_when_that_check_is_what_failed(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let tree = "a".repeat(40);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let decision = reviewed(
                run,
                Phase::Decision(run.template().reviews.len() - 1),
                &tree,
            );
            let mut saved = serde_json::to_value(decision).unwrap();
            saved["findings"] = serde_json::json!([{"lane": 0, "description": "Left open"}]);
            *run = serde_json::from_value(saved).unwrap();
        });
        // The user's own decision reaches the gate; the fixture cannot save it.
        p.edit(42, cx, |run| {
            let resolution = Resolution {
                findings: vec![Verdict::Dismiss("Tracked separately".into())],
                checks: vec![],
            };
            Ok(run.resolve(resolution)?)
        })
        .unwrap();
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);
    });
    cx.run_until_parked();
    pipelines.update(cx, |p, cx| {
        assert!(p.error(42).unwrap().contains("checkpoint"));
        p.retry(42, cx).unwrap();
        assert!(!p.accepting(42), "saving again is not accepting");
    });
    cx.run_until_parked();
    pipelines.update(cx, |p, cx| {
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);
        assert!(p.error(42).unwrap().contains("checkpoint"));

        // The check Accept started could not read the worktree: Retry asks it again.
        let runtime = p.runtime_mut(42);
        runtime.generation = 7;
        runtime.accept_job = Some(7);
        p.finish_acceptance(42, 7, Err("fatal: not a git repository".into()), cx);
        assert_eq!(p.error(42), Some("fatal: not a git repository"));
        p.retry(42, cx).unwrap();
        assert!(p.accepting(42));
        assert_eq!(p.error(42), None);
    });
}

#[gpui::test]
fn cancelling_drops_everything_held_for_the_run(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let review = pipelines.update(cx, |p, cx| p.open_review(42, cx));
    pipelines.update(cx, |p, cx| {
        let worker = std::sync::Arc::new(hive_core::command::Cancellation::default());
        let runtime = p.runtime_mut(42);
        runtime.error = Some(super::runtime::Failure::Step("Checkout failed".into()));
        runtime.worker = Some(worker.clone());
        runtime.accept_job = Some(1);
        p.load_review(42, false, cx);
        p.cancel(42, cx).unwrap();
        assert!(p.runtime(42).is_none());
        assert!(worker.is_cancelled());
        assert!(p.error(42).is_none());
        assert!(!p.accepting(42));
        assert!(review.read(cx).repos().is_none());
    });
    cx.run_until_parked();
    review.read_with(cx, |review, _| assert!(review.repos().is_none()));
}

fn attach_session(
    pipelines: &mut Pipelines,
    ticket: super::Ticket,
    cx: &mut gpui::Context<Pipelines>,
) -> u64 {
    use hive_core::terminal::{Terminal, TerminalSize};
    let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
    let session = cx.new(|_| super::TerminalSession::for_test(terminal));
    let id = session.entity_id().as_u64();
    pipelines.suspended.remove(&ticket);
    pipelines.live.insert(
        ticket,
        super::Live {
            session,
            phase: pipelines.run(ticket.run, cx).unwrap().phase(),
            _subscriptions: vec![],
        },
    );
    id
}

fn submit(
    p: &mut Pipelines,
    from: u64,
    ticket: super::Ticket,
    report: Report,
    cx: &mut gpui::Context<Pipelines>,
) -> std::sync::mpsc::Receiver<Result<(), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    p.report(
        from,
        ticket,
        report,
        move |answer| tx.send(answer).unwrap(),
        cx,
    );
    rx
}

fn plan(lanes: usize) -> Report {
    Report::Plan {
        contract: String::new(),
        assignments: (0..lanes)
            .map(|lane| hive_core::pipeline::Assignment {
                lane,
                task: "Implement".into(),
                criteria: "Tests pass".into(),
            })
            .collect(),
    }
}

#[gpui::test]
fn report_retries_after_write_failure_without_closing_the_session_or_reapplying_the_transition(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    let (ticket, from, first) = pipelines.update(cx, |p, cx| {
        let ticket = p.run(42, cx).unwrap().pending()[0];
        let from = attach_session(p, ticket, cx);
        let first = submit(p, from, ticket, plan(1), cx);
        assert!(matches!(
            first.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        assert!(p.edit(42, cx, |run| Ok(run.approve()?)).is_err());
        assert_eq!(p.live_attempts(42), [(ticket, Phase::Planning)]);
        (ticket, from, first)
    });
    cx.run_until_parked();
    assert!(first.try_recv().unwrap().is_err());
    let (retry, duplicate) = pipelines.update(cx, |p, cx| {
        assert!(p.session(&ticket).is_some());
        p.store.update(cx, |s, cx| {
            s.set_test_writer(cx, |state| {
                assert_eq!(state.pipelines.runs[0].phase(), Phase::ApprovePlan);
                assert_eq!(state.pipelines.runs[0].reports().len(), 1);
                Ok(())
            })
        });
        let bad = Report::Developed {
            summary: "replacement".into(),
        };
        assert!(
            submit(p, from, ticket, bad, cx)
                .try_recv()
                .unwrap()
                .is_err()
        );
        let retry = submit(p, from, ticket, plan(1), cx);
        let duplicate = submit(p, from, ticket, plan(1), cx);
        assert!(retry.try_recv().is_err() && duplicate.try_recv().is_err());
        (retry, duplicate)
    });
    cx.run_until_parked();
    assert_eq!(retry.try_recv().unwrap(), Ok(()));
    assert_eq!(duplicate.try_recv().unwrap(), Ok(()));
    pipelines.read_with(cx, |p, cx| {
        assert!(p.session(&ticket).is_none());
        assert!(p.error(42).is_none());
        assert_eq!(p.run(42, cx).unwrap().reports().len(), 1);
    });
}

#[gpui::test]
fn parallel_reports_share_the_latest_durable_checkpoint_before_dispatch(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let replies = pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, cx| {
            let lanes = ["web", "api"].map(|name| Lane {
                name: name.into(),
                project: PathBuf::from("/fixture").join(name),
                base: "HEAD".into(),
                ..Default::default()
            });
            let mut run = Run::new(
                42,
                "/fixture".into(),
                "Task".into(),
                Template::default(),
                lanes.to_vec(),
            )
            .unwrap();
            let planner = run.pending()[0];
            run.report(&planner, plan(2)).unwrap();
            run.approve().unwrap();
            s.state.pipelines.runs[0] = run.into();
            s.set_test_writer(cx, |_| Ok(()));
        });
        let tickets = p.run(42, cx).unwrap().pending();
        assert_eq!(tickets.len(), 2);
        let mut replies = vec![];
        for ticket in tickets {
            let from = attach_session(p, ticket, cx);
            replies.push(submit(
                p,
                from,
                ticket,
                Report::Developed {
                    summary: "done".into(),
                },
                cx,
            ));
        }
        assert_eq!(p.live_attempts(42).len(), 2);
        assert!(replies.iter().all(|reply| reply.try_recv().is_err()));
        replies
    });
    cx.run_until_parked();
    assert!(
        replies
            .iter()
            .all(|reply| reply.try_recv().unwrap().is_ok())
    );
    pipelines.read_with(cx, |p, cx| {
        assert!(p.live.is_empty());
        assert_eq!(p.run(42, cx).unwrap().reports().len(), 3);
        assert!(p.error(42).unwrap().contains("registered"));
    });
}

/// Every `RunWaits` the entity emits from now on, in order.
fn announcements(
    pipelines: &Entity<Pipelines>,
    cx: &mut TestAppContext,
) -> (
    std::rc::Rc<std::cell::RefCell<Vec<super::RunWaits>>>,
    gpui::Subscription,
) {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    let subscription = cx.update(|cx| {
        cx.subscribe(pipelines, move |_, event: &super::RunWaits, _| {
            sink.borrow_mut().push(event.clone())
        })
    });
    (seen, subscription)
}

#[gpui::test]
fn a_gate_reached_by_an_agents_report_is_announced_once(cx: &mut TestAppContext) {
    use super::status::{Gate, Waiting};
    let pipelines = recovering(cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    let replies = pipelines.update(cx, |p, cx| {
        p.store
            .update(cx, |s, cx| s.set_test_writer(cx, |_| Ok(())));
        let ticket = p.run(42, cx).unwrap().pending()[0];
        let from = attach_session(p, ticket, cx);
        // A repeated report of the same ticket is the same gate, not a second one.
        [(); 2].map(|()| submit(p, from, ticket, plan(1), cx))
    });
    cx.run_until_parked();
    for reply in replies {
        assert_eq!(reply.try_recv().unwrap(), Ok(()));
    }
    let plan_ready = super::RunWaits {
        run: 42,
        reason: Waiting::Gate(Gate::Plan),
    };
    assert_eq!(*seen.borrow(), std::slice::from_ref(&plan_ready));
    pipelines.read_with(cx, |p, cx| {
        assert_eq!(
            p.notice(&plan_ready, cx),
            Some(("Plan ready for approval".into(), "Task".into()))
        );
    });
}

/// Puts the fixture's run into the state its planner's report leaves it in under `recipe`,
/// which `change` adjusts first, and announces the transition as a report would. The report
/// itself is not sent: an approved plan would start preparing worktrees.
fn planner_reported(
    pipelines: &Entity<Pipelines>,
    change: impl FnOnce(&mut Template, &mut Vec<Lane>),
    cx: &mut TestAppContext,
) {
    pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, _| {
            let saved = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let (mut recipe, mut lanes) = (saved.template().clone(), saved.lanes().to_vec());
            change(&mut recipe, &mut lanes);
            let mut run = Run::new(42, saved.owner().into(), "Task".into(), recipe, lanes).unwrap();
            let ticket = run.pending()[0];
            run.report(&ticket, plan(1)).unwrap();
            run.record_stage(Some(Phase::Planning), 1);
            *saved = run;
        });
        p.announce_gate(42, Phase::Planning, cx);
    });
}

#[gpui::test]
fn a_plan_approved_by_its_recipe_is_announced_without_a_gate(cx: &mut TestAppContext) {
    use super::status::Waiting;
    let pipelines = recovering(cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    planner_reported(&pipelines, |recipe, _| recipe.toggle_plan_approval(), cx);
    let approved = super::RunWaits {
        run: 42,
        reason: Waiting::PlanAutoApproved,
    };
    assert_eq!(*seen.borrow(), std::slice::from_ref(&approved));
    pipelines.read_with(cx, |p, cx| {
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Development);
        assert_eq!(
            p.notice(&approved, cx),
            Some(("Plan approved automatically".into(), "Task".into()))
        );
    });
}

#[gpui::test]
fn a_plan_its_recipe_could_not_approve_is_announced_at_the_gate(cx: &mut TestAppContext) {
    use super::status::{Gate, Waiting};
    let pipelines = recovering(cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    planner_reported(
        &pipelines,
        |recipe, lanes| {
            recipe.toggle_plan_approval();
            // The plan covers one lane, and this review returns its findings to the other.
            lanes.push(Lane {
                name: "API".into(),
                ..lanes[0].clone()
            });
            recipe.insert_lane(1, "API");
            recipe.reviews[0].return_lane = Some("API".into());
        },
        cx,
    );
    assert_eq!(
        *seen.borrow(),
        [super::RunWaits {
            run: 42,
            reason: Waiting::Gate(Gate::Plan),
        }]
    );
}

#[gpui::test]
fn a_gate_the_user_reaches_by_their_own_decision_is_not_announced(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let mut saved = serde_json::to_value(&*run).unwrap();
            saved["phase"] =
                serde_json::to_value(Phase::Decision(run.template().reviews.len() - 1)).unwrap();
            saved["outstanding"] = serde_json::json!([]);
            saved["findings"] = serde_json::json!([{"lane": 0, "description": "Left open"}]);
            *run = serde_json::from_value(saved).unwrap();
        });
        p.edit(42, cx, |run| {
            let resolution = Resolution {
                findings: vec![Verdict::Dismiss("Tracked separately".into())],
                checks: vec![],
            };
            Ok(run.resolve(resolution)?)
        })
        .unwrap();
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);
    });
    assert!(seen.borrow().is_empty());
}

#[gpui::test]
fn a_step_failure_is_announced_once_until_it_changes(cx: &mut TestAppContext) {
    use super::status::Waiting;
    let pipelines = recovering(cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    pipelines.update(cx, |p, cx| {
        p.fail(42, "Checkout failed".into(), cx);
        p.fail(42, "Checkout failed".into(), cx);
    });
    assert_eq!(
        *seen.borrow(),
        [super::RunWaits {
            run: 42,
            reason: Waiting::Failed("Checkout failed".into()),
        }]
    );
    pipelines.update(cx, |p, cx| p.fail(42, "Disk full".into(), cx));
    assert_eq!(seen.borrow().len(), 2);
}

/// The agent of the fixture's planning attempt, as the agents entity sees it.
struct StepAgent {
    agents: Entity<crate::state::agents::Agents>,
    pane: gpui::EntityId,
}

impl StepAgent {
    /// Makes the attempt live in a pipeline pane watched as one `kind` was launched in.
    fn attach(
        pipelines: &Entity<Pipelines>,
        kind: hive_core::agent::AgentKind,
        cx: &mut TestAppContext,
    ) -> Self {
        pipelines.update(cx, |p, cx| {
            let ticket = p.run(42, cx).unwrap().pending()[0];
            attach_session(p, ticket, cx);
            let session = p.session(&ticket).unwrap();
            session.update(cx, |session, _| {
                let grant = hive_core::agent::api::ReportGrant::generate().unwrap();
                session.report_grant = Some(grant);
            });
            p.agents.update(cx, |agents, cx| {
                let terminal = session.read(cx).terminal().unwrap();
                agents.watch(&session, &Host::Local, Some(kind), Path::new("/"), terminal);
            });
            Self {
                agents: p.agents.clone(),
                pane: session.entity_id(),
            }
        })
    }

    /// The agent reports `status`, as its hooks or OSC 7501 would.
    fn report(&self, status: hive_core::agent::AgentStatus, cx: &mut TestAppContext) {
        self.agents.update(cx, |agents, cx| {
            agents.report_for_test(self.pane, status, cx)
        });
    }

    /// Time passes with the agent silent, and the poll looks again.
    fn stay_quiet(&self, cx: &mut TestAppContext) {
        self.agents
            .update(cx, |agents, cx| agents.settle_quiet_turns_for_test(cx));
    }
}

fn run_status(pipelines: &Entity<Pipelines>, cx: &mut TestAppContext) -> super::RunStatus {
    pipelines.read_with(cx, |p, cx| p.status(p.run(42, cx).unwrap(), cx))
}

#[gpui::test]
fn a_step_whose_agent_went_idle_after_working_without_a_report_waits_for_the_user(
    cx: &mut TestAppContext,
) {
    use super::RunStatus;
    use hive_core::agent::{AgentKind, AgentStatus};
    let pipelines = recovering(cx);
    let agent = StepAgent::attach(&pipelines, AgentKind::Codex, cx);
    let redraws = std::rc::Rc::new(std::cell::Cell::new(0));
    let counter = redraws.clone();
    let _observer =
        cx.update(|cx| cx.observe(&pipelines, move |_, _| counter.set(counter.get() + 1)));

    // Codex is idle until it takes its prompt: the step has only started, however long.
    agent.report(AgentStatus::Idle, cx);
    agent.stay_quiet(cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::Running);
    agent.report(AgentStatus::Working, cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::Running);

    // Idle in the middle of a turn: it works again before anyone is asked anything.
    agent.report(AgentStatus::Idle, cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::Running);
    agent.report(AgentStatus::Working, cx);
    agent.stay_quiet(cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::Running);
    pipelines.read_with(cx, |p, cx| assert!(p.attention(cx).is_empty()));
    let before = redraws.get();

    // It ended the turn with a question in plain text instead of a report.
    agent.report(AgentStatus::Idle, cx);
    agent.stay_quiet(cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::NeedsYou);
    pipelines.read_with(cx, |p, cx| {
        let attention = p.attention(cx);
        assert_eq!(attention.len(), 1);
        assert!(attention[0].2.ends_with("Agent waits for a reply"));
        // The request is announced by the agents; the slow-attempt notice stays out of it.
        let ticket = p.run(42, cx).unwrap().pending()[0];
        assert!(p.agent_waits(&ticket, cx));
    });
    assert!(redraws.get() > before, "views of the run are told");

    // The user answered in the session; the next unreported turn asks again.
    agent.report(AgentStatus::Working, cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::Running);
    agent.report(AgentStatus::Idle, cx);
    agent.stay_quiet(cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::NeedsYou);
}

#[gpui::test]
fn claude_code_going_idle_in_the_middle_of_a_turn_keeps_its_step_running(cx: &mut TestAppContext) {
    use super::RunStatus;
    use hive_core::agent::{AgentKind, AgentStatus};
    let pipelines = recovering(cx);
    let agent = StepAgent::attach(&pipelines, AgentKind::ClaudeCode, cx);
    // `UserPromptSubmit`, then the `SessionStart` of a compaction.
    agent.report(AgentStatus::Working, cx);
    agent.report(AgentStatus::Idle, cx);
    agent.stay_quiet(cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::Running);
    pipelines.read_with(cx, |p, cx| assert!(p.attention(cx).is_empty()));
    // Its own `done` is what ends a turn without a report.
    agent.report(AgentStatus::Done, cx);
    assert_eq!(run_status(&pipelines, cx), RunStatus::NeedsYou);
}

#[gpui::test]
fn an_attempt_past_its_time_budget_is_announced_once(cx: &mut TestAppContext) {
    use super::status::Waiting;
    const STARTED: u64 = 1_000;
    const BUDGET: u64 = 30 * 60 * 1000;
    let pipelines = recovering(cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    pipelines.update(cx, |p, cx| {
        let ticket = p.run(42, cx).unwrap().pending()[0];
        attach_session(p, ticket, cx);
        p.store.update(cx, |s, _| {
            Arc::make_mut(&mut s.state.pipelines.runs[0]).start_attempt_at(ticket, STARTED)
        });
        p.announce_slow_attempts(STARTED + BUDGET - 1, cx);
    });
    assert!(seen.borrow().is_empty());
    pipelines.update(cx, |p, cx| {
        p.announce_slow_attempts(STARTED + BUDGET, cx);
        p.announce_slow_attempts(STARTED + 2 * BUDGET, cx);
    });
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    assert!(matches!(seen[0].reason, Waiting::Slow { minutes: 30, .. }));
    let (title, body) = seen[0].reason.notice("Task");
    assert!(title.ends_with("is still running after 30 min"), "{title}");
    assert_eq!(body, "Task");
}

/// Puts the fixture's run where all three of its reviews run together: development is
/// reported and the pass is fingerprinted, so nothing is left to read from a worktree.
fn reviewing_together(
    pipelines: &Entity<Pipelines>,
    cx: &mut TestAppContext,
) -> Vec<super::Ticket> {
    pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, cx| {
            let saved = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let mut recipe = saved.template().clone();
            recipe.join_review(1, 0, true).unwrap();
            recipe.join_review(2, 1, true).unwrap();
            let lanes = saved.lanes().to_vec();
            let mut run = Run::new(42, saved.owner().into(), "Task".into(), recipe, lanes).unwrap();
            let planner = run.pending()[0];
            run.report(&planner, plan(1)).unwrap();
            run.approve().unwrap();
            let developer = run.pending()[0];
            let done = Report::Developed {
                summary: "done".into(),
            };
            run.report(&developer, done).unwrap();
            run.record_review_trees("pass".into(), vec!["a".repeat(40)], None)
                .unwrap();
            *saved = run;
            s.set_test_writer(cx, |_| Ok(()));
        });
        let reviewers = p.run(42, cx).unwrap().pending();
        assert_eq!(reviewers.len(), 3);
        reviewers
    })
}

#[gpui::test]
fn one_reviewer_of_a_group_reports_and_the_others_keep_their_sessions(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let reviewers = reviewing_together(&pipelines, cx);
    let reply = pipelines.update(cx, |p, cx| {
        let mut sessions = Vec::new();
        for ticket in &reviewers {
            sessions.push(attach_session(p, *ticket, cx));
        }
        let clean = Report::Review {
            summary: "Checked the change".into(),
            findings: vec![],
            evidence: vec![],
        };
        submit(p, sessions[1], reviewers[1], clean, cx)
    });
    cx.run_until_parked();
    assert_eq!(reply.try_recv().unwrap(), Ok(()));
    pipelines.read_with(cx, |p, cx| {
        let run = p.run(42, cx).unwrap();
        assert_eq!(
            run.phase(),
            Phase::Review(0),
            "two reviewers are still at work"
        );
        assert_eq!(run.pending(), [reviewers[0], reviewers[2]]);
        let live: Vec<_> = p.live_attempts(42).into_iter().map(|(t, _)| t).collect();
        assert_eq!(live, [reviewers[0], reviewers[2]]);
        // The report stands under the review that made it, not under the group's first.
        let (_, phase, _) = run.reports().last().unwrap();
        assert_eq!(*phase, Phase::Review(1));
    });
}

#[gpui::test]
fn a_slow_reviewer_of_a_group_is_named_by_its_own_review(cx: &mut TestAppContext) {
    use super::status::Waiting;
    const STARTED: u64 = 1_000;
    const BUDGET: u64 = 30 * 60 * 1000;
    let pipelines = recovering(cx);
    let reviewers = reviewing_together(&pipelines, cx);
    let (seen, _subscription) = announcements(&pipelines, cx);
    pipelines.update(cx, |p, cx| {
        let security = reviewers[2];
        attach_session(p, security, cx);
        p.store.update(cx, |s, _| {
            Arc::make_mut(&mut s.state.pipelines.runs[0]).start_attempt_at(security, STARTED)
        });
        p.announce_slow_attempts(STARTED + BUDGET, cx);
    });
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    let Waiting::Slow { stage, .. } = &seen[0].reason else {
        panic!("{:?}", seen[0].reason);
    };
    assert_eq!(stage, "Security & performance");
}

#[gpui::test]
fn failed_removal_checkpoint_restores_the_finished_run_and_keeps_its_evidence(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.cancel(42, cx).unwrap();
        assert!(
            p.delete_on_host(42, cx)
                .unwrap_err()
                .contains("cannot save")
        );
        p.delete_run(42, cx).unwrap();
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, cx| {
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Cancelled);
    });
}

#[gpui::test]
fn only_a_finished_run_can_be_deleted_and_nothing_is_kept_for_it(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        let error = p.delete_run(42, cx).unwrap_err();
        assert!(error.contains("Stop the run"), "{error}");
        assert!(p.run(42, cx).is_ok());
        p.cancel(42, cx).unwrap();
        p.runtime_mut(42).error = Some(super::runtime::Failure::Step("A stale error".into()));
        p.delete_run(42, cx).unwrap();
        assert!(p.run(42, cx).is_err());
        assert!(p.runtime(42).is_none());
        assert!(p.attention(cx).is_empty());
        assert!(p.delete_run(42, cx).is_err());
    });
}

#[gpui::test]
fn a_pull_request_needs_accepted_work_and_its_outcome_is_kept_for_the_lane(
    cx: &mut TestAppContext,
) {
    use super::Delivery;
    use hive_core::git::pull_request::Draft;
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        let draft = || Draft {
            title: "Add login".into(),
            ..Draft::default()
        };
        let early = p.open_pull_request(42, 0, draft(), cx).unwrap_err();
        assert!(early.contains("Accept the changes"), "{early}");
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            let mut saved = serde_json::to_value(&*run).unwrap();
            saved["phase"] = serde_json::to_value(Phase::Accepted).unwrap();
            saved["outstanding"] = serde_json::json!([]);
            *run = serde_json::from_value(saved).unwrap();
        });
        // The fixture's lane never got a checkout, so nothing is asked of the hosting CLI.
        let nowhere = p.open_pull_request(42, 0, draft(), cx).unwrap_err();
        assert!(nowhere.contains("no worktree"), "{nowhere}");
        assert_eq!(p.delivery(42, 0), None);

        p.runtime_mut(42);
        p.finish_pull_request(42, 0, Err("gh: push the branch first".into()), cx);
        assert_eq!(
            p.delivery(42, 0),
            Some(&Delivery::Failed("gh: push the branch first".into()))
        );
        let url = "https://github.com/acme/app/pull/3";
        p.finish_pull_request(42, 0, Ok(url.into()), cx);
        assert_eq!(p.delivery(42, 0), Some(&Delivery::Opened(url.into())));
        assert_eq!(p.delivery(42, 1), None);

        p.delete_run(42, cx).unwrap();
        p.finish_pull_request(42, 0, Ok(url.into()), cx);
        assert_eq!(p.delivery(42, 0), None);
    });
}

/// The fixture run at `phase` after a review of `tree`, its lane assigned and bound to a
/// checkout Git never made.
fn reviewed(run: &Run, phase: Phase, tree: &str) -> Run {
    let mut run = run.clone();
    run.record_worktree(0, "/unused-pipeline-test-project-worktrees/missing".into());
    let mut saved = serde_json::to_value(&run).unwrap();
    saved["phase"] = serde_json::to_value(phase).unwrap();
    saved["outstanding"] = serde_json::json!([]);
    saved["review_revision"] = "reviewed".into();
    saved["review_trees"] = serde_json::json!([tree]);
    saved["lanes"][0]["assignment"] = "Add login".into();
    serde_json::from_value(saved).unwrap()
}

fn line_comment(tree: &str) -> hive_core::git::review_notes::Note {
    use hive_core::git::{diff::DiffSource, review_notes::Line};
    hive_core::git::review_notes::Note {
        path: "login.rs".into(),
        source: DiffSource::Compare(tree.into()),
        start: Line::Modified(3),
        end: Line::Modified(4),
        text: "Handle the expired session".into(),
    }
}

#[gpui::test]
fn logging_review_minutes_during_rework_preserves_the_pending_repair(cx: &mut TestAppContext) {
    use hive_core::remote::pipelines::Decision;

    recovering(cx).update(cx, |p, cx| {
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            *run = reviewed(run, Phase::Acceptance, &"a".repeat(40));
            run.record_stage(None, 1);
            run.request_changes("Restore the draft").unwrap();
            run.record_stage(Some(Phase::Acceptance), 2);
        });
        let run = p.run(42, cx).unwrap();
        let decision = run.review_decisions()[0].id;
        let repair = run.pending();
        p.stop_for(
            42,
            super::runtime::Failure::Step("Repair interrupted".into()),
            cx,
        );
        let generation = p.runtime(42).unwrap().generation;

        p.decide(42, Decision::SetReviewMinutes(decision, Some(3)), cx)
            .unwrap();
        let run = p.run(42, cx).unwrap();
        assert_eq!(run.review_decisions()[0].attention_minutes, Some(3));
        assert_eq!(run.pending(), repair);
        assert_eq!(p.runtime(42).unwrap().generation, generation);
        assert_eq!(p.error(42), Some("Repair interrupted"));
    });
}

#[gpui::test]
fn acceptance_waits_until_queued_line_comments_are_sent_or_removed(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        let tree = "a".repeat(40);
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            *run = reviewed(run, Phase::Acceptance, &tree);
        });
        let note = line_comment(&tree);
        p.decide(
            42,
            hive_core::remote::pipelines::Decision::AddComment(0, tree.clone(), note.clone()),
            cx,
        )
        .unwrap();
        // A comment on a tree the review no longer shows is refused and nothing is saved.
        let stale = p.decide(
            42,
            hive_core::remote::pipelines::Decision::AddComment(0, "b".repeat(40), note.clone()),
            cx,
        );
        assert!(stale.unwrap_err().contains("no longer matches"));
        assert_eq!(p.run(42, cx).unwrap().comments().len(), 1);

        let unsent = p.accept(42, cx).unwrap_err();
        assert!(unsent.contains("line comments"), "{unsent}");
        assert!(!p.accepting(42));
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Acceptance);

        p.decide(
            42,
            hive_core::remote::pipelines::Decision::RemoveComment(0, tree.clone(), note.clone()),
            cx,
        )
        .unwrap();
        p.accept(42, cx).unwrap();
        assert!(p.accepting(42));
    });
}

#[gpui::test]
async fn comments_for_an_unreadable_checkout_stay_queued_and_the_run_stays_at_acceptance(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    let tree = "a".repeat(40);
    let note = line_comment(&tree);
    let sending = pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            *run = reviewed(run, Phase::Acceptance, &tree);
        });
        p.decide(
            42,
            hive_core::remote::pipelines::Decision::AddComment(0, tree.clone(), note.clone()),
            cx,
        )
        .unwrap();
        p.send_comments(42, 0, tree.clone(), vec![note.clone()], cx)
    });
    assert!(sending.await.is_err());
    pipelines.read_with(cx, |p, cx| {
        let run = p.run(42, cx).unwrap();
        assert_eq!(run.phase(), Phase::Acceptance);
        assert_eq!(run.comments(), [(0, tree.clone(), note.clone())]);
        assert!(run.pending().is_empty());
    });
    let missing = pipelines.update(cx, |p, cx| p.send_comments(7, 0, tree, vec![note], cx));
    assert!(missing.await.unwrap_err().contains("unavailable"));
}

#[gpui::test]
fn delivery_is_checked_only_after_acceptance_and_a_missing_checkout_is_not_an_error(
    cx: &mut TestAppContext,
) {
    use super::Delivery;
    let pipelines = recovering(cx);
    let tree = "a".repeat(40);
    pipelines.update(cx, |p, cx| {
        p.suspended.clear();
        let store = p.store.clone();
        let at = |phase, s: &mut Store| {
            let run = Arc::make_mut(&mut s.state.pipelines.runs[0]);
            *run = reviewed(run, phase, &tree);
        };
        store.update(cx, |s, _| at(Phase::Acceptance, s));
        p.refresh_delivery(42, cx);
        assert_eq!(p.delivery(42, 0), None);
        store.update(cx, |s, _| at(Phase::Accepted, s));
        p.refresh_delivery(42, cx);
        assert_eq!(p.delivery(42, 0), Some(&Delivery::Checking));
    });
    cx.run_until_parked();
    pipelines.update(cx, |p, cx| {
        // Git has no such checkout, so the hosting CLI was never asked and nothing is recorded.
        assert!(
            matches!(p.delivery(42, 0), Some(Delivery::Unpublished(_))),
            "{:?}",
            p.delivery(42, 0)
        );
        assert_eq!(p.run(42, cx).unwrap().request_url(0), None);
        // A request the user starts while a check is running is not overwritten by its answer.
        p.refresh_delivery(42, cx);
        assert_eq!(p.delivery(42, 0), Some(&Delivery::Checking));
        p.runtime_mut(42).deliveries.insert(0, Delivery::Opening);
        p.refresh_delivery(42, cx);
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, _| {
        assert_eq!(p.delivery(42, 0), Some(&Delivery::Opening));
    });
}

fn lane_on(name: &str, branch: &str) -> Lane {
    Lane {
        name: name.into(),
        project: PathBuf::from("/repo"),
        branch: branch.into(),
        ..Lane::default()
    }
}

#[test]
fn a_new_run_needs_a_valid_branch_for_every_lane() {
    let repo = Path::new("/repo-worktrees");
    let missing = [lane_on("api", "")];
    assert!(
        check_branches(missing.iter().map(|lane| (repo, lane)))
            .unwrap_err()
            .contains("api")
    );
    let invalid = [lane_on("api", "bad name")];
    assert!(check_branches(invalid.iter().map(|lane| (repo, lane))).is_err());
    let valid = [lane_on("api", "feature/login")];
    assert!(check_branches(valid.iter().map(|lane| (repo, lane))).is_ok());
}

#[test]
fn lanes_in_one_repository_share_its_branch_and_other_repositories_may_differ() {
    let (web, api) = (Path::new("/web-worktrees"), Path::new("/api-worktrees"));
    let lanes = [lane_on("ui", "feature"), lane_on("docs", "other")];
    assert!(
        check_branches([(web, &lanes[0]), (web, &lanes[1])])
            .unwrap_err()
            .contains("same branch")
    );
    assert!(check_branches([(web, &lanes[0]), (api, &lanes[1])]).is_ok());
}

/// A Git repository in its own temporary directory, removed with the test.
struct TempRepository(PathBuf);

impl TempRepository {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let repository = Self(path.canonicalize().unwrap());
        hive_core::git::testing::init(&repository.0);
        repository
    }

    fn git(&self, args: &[&str]) {
        hive_core::git::testing::run(&self.0, args);
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.0.join(file), file).unwrap();
        self.git(&["add", "--", file]);
        self.git(&["commit", "-m", file]);
    }

    fn key(&self, reference: &str) -> PreviewKey {
        PreviewKey {
            host: Host::Local,
            project: self.0.clone(),
            checkout: self.0.clone(),
            reference: reference.into(),
        }
    }
}

impl Drop for TempRepository {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The commit and the local-changes flag of a base that has been read.
fn read_base(preview: &super::RepositoryPreview) -> (String, bool) {
    match preview.status() {
        Preview::Ready(preview) => (preview.commit.clone(), preview.dirty),
        other => panic!("the base is not read: {other:?}"),
    }
}

#[gpui::test]
fn closing_the_last_lane_releases_its_base_and_revokes_its_launch_proof(cx: &mut TestAppContext) {
    let repository = TempRepository::new("pipeline-preview-owners");
    repository.commit("first.txt");
    let key = repository.key("refs/heads/main");
    let pipelines = recovering(cx);
    let commit = {
        let first_lane = pipelines.update(cx, |p, cx| {
            p.store.update(cx, |s, _| {
                s.state
                    .projects
                    .push(ProjectRef::new(repository.0.clone(), Host::Local));
            });
            p.refresh_preview(key.clone(), cx)
        });
        {
            let second_lane = pipelines.update(cx, |p, cx| p.refresh_preview(key.clone(), cx));
            assert_eq!(first_lane, second_lane);
            cx.run_until_parked();
        }
        pipelines.read_with(cx, |p, cx| {
            let (commit, _) = read_base(first_lane.read(cx));
            assert!(
                p.previews
                    .resolved(&Host::Local, &repository.0, &commit, cx)
                    .is_some()
            );
            commit
        })
    };
    cx.run_until_parked();
    pipelines.read_with(cx, |p, cx| {
        assert!(
            p.previews
                .resolved(&Host::Local, &repository.0, &commit, cx)
                .is_none()
        );
    });
}

#[gpui::test]
fn reading_a_base_again_sees_where_its_branch_moved_and_what_changed_locally(
    cx: &mut TestAppContext,
) {
    let repository = TempRepository::new("pipeline-base-moved");
    repository.commit("first.txt");
    let key = repository.key("refs/heads/main");
    let pipelines = recovering(cx);
    let preview = pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, _| {
            let project = ProjectRef::new(repository.0.clone(), Host::Local);
            s.state.projects.push(project);
        });
        let preview = p.refresh_preview(key.clone(), cx);
        assert!(matches!(preview.read(cx).status(), Preview::Reading));
        preview
    });
    cx.run_until_parked();
    let (first, dirty) = preview.read_with(cx, |preview, _| read_base(preview));
    assert!(!dirty);

    // What a terminal does while the form stays open.
    repository.commit("second.txt");
    std::fs::write(repository.0.join("untracked.txt"), "local").unwrap();
    pipelines.update(cx, |p, cx| {
        p.refresh_preview(key.clone(), cx);
        // The earlier answer stays on screen until the new one arrives.
        assert!(preview.read(cx).is_reading());
        assert_eq!(read_base(preview.read(cx)), (first.clone(), false));
    });
    cx.run_until_parked();
    pipelines.read_with(cx, |p, cx| {
        let (second, dirty) = read_base(preview.read(cx));
        assert_ne!(second, first);
        assert!(dirty);
        assert!(!preview.read(cx).is_reading());
        // A run starts only from the commit read last.
        assert!(
            p.previews
                .resolved(&Host::Local, &repository.0, &second, cx)
                .is_some()
        );
        assert!(
            p.previews
                .resolved(&Host::Local, &repository.0, &first, cx)
                .is_none()
        );
    });
}

#[gpui::test]
fn a_base_that_cannot_be_read_fails_with_gits_answer_and_can_be_read_again(
    cx: &mut TestAppContext,
) {
    let repository = TempRepository::new("pipeline-base-unreadable");
    // No commit yet, so `main` resolves to nothing.
    let key = repository.key("refs/heads/main");
    let pipelines = recovering(cx);
    let preview = pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, _| {
            let project = ProjectRef::new(repository.0.clone(), Host::Local);
            s.state.projects.push(project);
        });
        p.refresh_preview(key.clone(), cx)
    });
    cx.run_until_parked();
    pipelines.update(cx, |p, cx| {
        let Preview::Failed(failure) = preview.read(cx).status() else {
            panic!("an unborn branch was read: {:?}", preview.read(cx).status());
        };
        // Git's own line, without the command and the folder that the detail adds.
        assert!(failure.summary.starts_with("fatal:"), "{failure:?}");
        assert!(failure.detail.contains("rev-parse"), "{failure:?}");
        assert!(!preview.read(cx).is_reading());
        // The retry shows as a read in progress, not as the old failure.
        p.refresh_preview(key.clone(), cx);
        assert!(matches!(preview.read(cx).status(), Preview::Reading));
    });
    repository.commit("first.txt");
    cx.run_until_parked();
    // The retry was started before the commit existed; whichever it saw, one more read is
    // conclusive.
    pipelines.update(cx, |p, cx| p.refresh_preview(key.clone(), cx));
    cx.run_until_parked();
    preview.read_with(cx, |preview, _| {
        assert!(matches!(preview.status(), Preview::Ready(_)))
    });
}

#[gpui::test]
fn a_repository_removed_from_hive_fails_its_read_instead_of_staying_unread(
    cx: &mut TestAppContext,
) {
    let pipelines = recovering(cx);
    let key = PreviewKey {
        host: Host::Local,
        project: "/removed-from-hive".into(),
        checkout: "/removed-from-hive".into(),
        reference: "HEAD".into(),
    };
    pipelines.update(cx, |p, cx| {
        let preview = p.refresh_preview(key, cx);
        let Preview::Failed(failure) = preview.read(cx).status() else {
            panic!("the removed project is still being read");
        };
        let said = &failure.summary;
        assert!(said.contains("no longer a project in Hive"), "{said}");
        assert!(!preview.read(cx).is_reading());
    });
}

fn launch_draft(owner: &str) -> hive_core::pipeline::draft::LaunchDraft {
    hive_core::pipeline::draft::LaunchDraft {
        host: Host::Local,
        owner: owner.into(),
        template: Template::default(),
        original: None,
        frozen: false,
        task: "Add login".into(),
        regression: false,
        direct: false,
        criteria: String::new(),
        lanes: Vec::new(),
        context: Vec::new(),
    }
}

#[gpui::test]
fn the_overview_covers_every_project_and_marks_what_a_removed_one_left_behind(
    cx: &mut TestAppContext,
) {
    use super::{Entry, Group, ListedRun, RunStatus};
    let pipelines = recovering(cx);
    pipelines.update(cx, |p, cx| {
        p.store.update(cx, |s, _| {
            let lane = Lane {
                name: "Web".into(),
                project: "/removed-project".into(),
                base: "HEAD".into(),
                ..Lane::default()
            };
            let orphan = Run::new(
                7,
                "/removed-project".into(),
                "Task".into(),
                Template::default(),
                vec![lane],
            )
            .unwrap();
            let library = &mut s.state.pipelines;
            library.runs.push(orphan.into());
            library.drafts = vec![
                launch_draft("/removed-project"),
                launch_draft("/unused-pipeline-test-project"),
            ];
        });
    });
    pipelines.read_with(cx, |p, cx| {
        let overview = p.overview(cx);
        assert_eq!(
            overview.groups,
            [
                // Run 42 was interrupted by the restart, so it waits for a retry.
                (
                    Group::NeedsYou,
                    vec![Entry::Run(ListedRun {
                        id: 42,
                        status: RunStatus::Failed,
                        reachable: true,
                    })]
                ),
                (
                    Group::Running,
                    vec![Entry::Run(ListedRun {
                        id: 7,
                        status: RunStatus::Running,
                        reachable: false,
                    })]
                ),
                // Nothing could open the draft of the removed project.
                (
                    Group::Drafts,
                    vec![Entry::Draft(
                        Host::Local,
                        "/unused-pipeline-test-project".into()
                    )]
                ),
            ]
        );
        assert_eq!(p.active_counts(cx), (1, 0));
    });
}

#[gpui::test]
fn the_status_bar_counts_live_reachable_runs_when_projects_or_phases_change(
    cx: &mut TestAppContext,
) {
    recovering(cx).update(cx, |p, cx| {
        let project = PathBuf::from("/another-project");
        p.store.update(cx, |store, _| {
            let seed = serde_json::to_value(&store.state.pipelines.runs[0]).unwrap();
            for (id, phase) in [
                (1, Phase::Review(0)),
                (2, Phase::Acceptance),
                (3, Phase::Accepted),
                (4, Phase::Cancelled),
            ] {
                let mut record = seed.clone();
                record["id"] = id.into();
                record["owner"] = serde_json::to_value(&project).unwrap();
                record["phase"] = serde_json::to_value(phase).unwrap();
                record["outstanding"] = serde_json::json!([]);
                store
                    .state
                    .pipelines
                    .runs
                    .push(serde_json::from_value(record).unwrap());
            }
        });
        assert_eq!(p.active_counts(cx), (1, 0));
        p.store.update(cx, |store, _| {
            store
                .state
                .projects
                .push(ProjectRef::new(project.clone(), Host::Local));
        });
        assert_eq!(p.active_counts(cx), (2, 1));
        p.store.update(cx, |store, _| {
            Arc::make_mut(&mut store.state.pipelines.runs[1])
                .cancel()
                .unwrap();
        });
        assert_eq!(p.active_counts(cx), (2, 0));
    });
}

#[gpui::test]
fn revealing_a_draft_names_its_project_to_the_windows(cx: &mut TestAppContext) {
    let pipelines = recovering(cx);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&pipelines, move |_, event: &super::RevealDraft, _| {
            sink.borrow_mut().push(event.1.clone())
        })
    });
    pipelines.update(cx, |p, cx| p.reveal_draft(Host::Local, "/api".into(), cx));
    cx.run_until_parked();
    assert_eq!(*seen.borrow(), [PathBuf::from("/api")]);
}

/// A test run with the id of the `recovering` fixture's run, at its results: one scenario
/// confirmed, one finding.
fn test_run_at_results() -> Run {
    use hive_core::pipeline::{Assignment, CriterionEvidence, Finding, Severity};
    let mut run = Run::new_test(
        42,
        "/unused-pipeline-test-project".into(),
        "Check checkout on https://staging.example.com".into(),
        Template::exploratory_test(),
        vec![],
    )
    .unwrap();
    let plan = Report::Plan {
        assignments: vec![Assignment {
            lane: 0,
            task: "Seeded account".into(),
            criteria: "Pay succeeds".into(),
        }],
        contract: String::new(),
    };
    run.report(&run.pending()[0], plan).unwrap();
    run.approve().unwrap();
    let tested = Report::Review {
        summary: "Chrome on staging".into(),
        evidence: vec![CriterionEvidence {
            lane: 0,
            criterion: "Pay succeeds".into(),
            test: None,
            evidence: "Saw the receipt".into(),
        }],
        findings: vec![Finding {
            lane: 0,
            severity: Severity::Minor,
            description: "Receipt font is tiny".into(),
        }],
    };
    run.report(&run.pending()[0], tested).unwrap();
    let listed = Report::Review {
        summary: "1 minor defect in bug-report.csv".into(),
        evidence: vec![],
        findings: vec![],
    };
    run.report(&run.pending()[0], listed).unwrap();
    assert_eq!(run.phase(), Phase::Acceptance);
    run
}

#[gpui::test]
fn test_results_read_no_worktree_and_close_or_test_again_at_once(cx: &mut TestAppContext) {
    recovering(cx).update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            s.state.pipelines.runs[0] = test_run_at_results().into()
        });
        let review = p.open_review(42, cx);
        p.load_review(42, false, cx);
        assert!(review.read(cx).repos().is_none());
        assert!(p.attention(cx)[0].2.ends_with("Read test results"));
        p.test_again(42, cx).unwrap();
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Review(0));
    });
    recovering(cx).update(cx, |p, cx| {
        p.suspended.clear();
        p.store.update(cx, |s, _| {
            s.state.pipelines.runs[0] = test_run_at_results().into()
        });
        p.accept(42, cx).unwrap();
        assert!(!p.accepting(42));
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Accepted);
    });
}

#[gpui::test]
fn refuses_a_test_run_on_an_ssh_host_or_one_that_cannot_be_saved(cx: &mut TestAppContext) {
    use super::TestLaunch;
    recovering(cx).update(cx, |p, cx| {
        let before = p.store.read(cx).state.pipelines.runs.clone();
        let launch = |host| TestLaunch {
            host,
            context: vec![],
            frozen: false,
            direct_criteria: None,
        };
        let owner = PathBuf::from("/unused-pipeline-test-project");
        let remote = Host::Ssh {
            target: "dev".into(),
        };
        let start = |p: &mut Pipelines, host, cx: &mut gpui::Context<Pipelines>| {
            p.start_test(
                owner.clone(),
                "Check".into(),
                Template::exploratory_test(),
                launch(host),
                cx,
            )
            .unwrap_err()
        };
        assert!(start(p, remote, cx).contains("on this Mac only"));
        assert!(start(p, Host::Local, cx).contains("cannot be saved"));
        assert_eq!(p.store.read(cx).state.pipelines.runs, before);
    });
}

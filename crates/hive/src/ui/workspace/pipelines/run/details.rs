//! The evidence and attempt controls revealed by selecting a stage.
use super::*;
use hive_core::agent::launch::PipelineRole;
use hive_core::pipeline::ReviewRole;

fn code_review_progress(reports: usize, limit: u8) -> String {
    let reports = match reports {
        0 => "No reports yet".into(),
        1 => "1 initial report".into(),
        n => format!(
            "1 initial report · {}",
            count(n - 1, "follow-up", "follow-ups")
        ),
    };
    format!("{reports} · Fix round limit · {limit}")
}

impl RunView {
    pub(super) fn stage_detail(
        &mut self,
        stage: Stage,
        r: &Run,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut detail = v_flex()
            .mx_2()
            .mb_2()
            .px_3()
            .py_2()
            .gap_2()
            .border_l_2()
            .border_color(cx.theme().border);
        let step = match stage {
            Stage::Planner => Some(&r.template().planner),
            Stage::Develop(_) => Some(&r.template().development),
            Stage::Review(i) => r.template().reviews.get(i),
            _ => None,
        };
        if let Some(step) = step {
            let profile = match stage {
                Stage::Develop(i) => &r.lanes()[i].profile,
                _ => &step.profile,
            };
            let mut meta = vec![profile.agent.name()];
            if !profile.model.is_empty() {
                meta.push(&profile.model);
            }
            if !profile.effort.is_empty() {
                meta.push(&profile.effort);
            }
            let role = match stage {
                Stage::Develop(_) => PipelineRole::Develop,
                Stage::Review(_) => PipelineRole::Review,
                _ => PipelineRole::Plan,
            };
            meta.push(profile.mode.unwrap_or(role.default_mode()).label());
            detail = detail.child(subtle(meta.join(" · "), cx));
            if !step.instruction.trim().is_empty() {
                detail = detail.child(div().text_sm().child(step.instruction.clone()));
            }
        }
        let now = elapsed::now_ms();
        if let Some((start, _)) = elapsed::range(r.timings(), now) {
            for timing in stage.observations(r) {
                let action = timing
                    .attempt
                    .map_or_else(|| "Checkpoint".to_string(), |n| format!("Attempt {n}"));
                let length = if timing.failed && timing.end_ms.is_none() {
                    "end unknown".to_owned()
                } else {
                    elapsed::duration(
                        elapsed::observed_end(timing, now).saturating_sub(timing.start_ms),
                    )
                };
                let when = elapsed::duration(timing.start_ms.saturating_sub(start));
                detail = detail.child(subtle(
                    format!("{action} · started at +{when} · {length}"),
                    cx,
                ));
            }
        }
        match stage {
            Stage::Approval => {
                if r.template().shared_contract {
                    detail = if self.editing_plan {
                        detail.child(paragraph("Shared contract", &self.contract, cx))
                    } else {
                        detail
                            .child(heading("Shared contract"))
                            .child(div().text_sm().child(r.shared_contract().to_owned()))
                    };
                }
                let mut assigned = 0;
                for (i, lane) in r.lanes().iter().enumerate() {
                    let fields = self.editing_plan.then(|| self.plan.get(i)).flatten();
                    if fields.is_none() && !lane.is_assigned() {
                        continue;
                    }
                    assigned += 1;
                    detail = detail.child(heading(format!(
                        "{} · {}",
                        lane.name,
                        path_name(&lane.project)
                    )));
                    if let Some((task, criteria)) = fields {
                        detail = detail
                            .child(paragraph("Assignment", task, cx))
                            .child(paragraph("Acceptance criteria", criteria, cx));
                    } else {
                        detail = detail
                            .child(div().text_sm().child(lane.assignment.clone()))
                            .child(subtle("Acceptance criteria", cx))
                            .child(div().text_sm().child(lane.criteria.clone()));
                    }
                }
                if assigned == 0 {
                    detail =
                        detail.child(subtle("The planner has not submitted assignments yet.", cx));
                }
                if r.phase() == Phase::ApprovePlan {
                    detail = detail.child(h_flex().pt_1().child(button(
                        "approve-plan-inline",
                        "Approve plan and start development",
                        ButtonLook::Primary,
                        w,
                        cx,
                        |view, _, cx| view.approve(cx),
                    )));
                }
            }
            Stage::Develop(i) => {
                let lane = &r.lanes()[i];
                detail = detail.child(heading(path_name(&lane.project)));
                if lane.is_assigned() {
                    detail = detail
                        .child(div().text_sm().child(lane.assignment.clone()))
                        .child(subtle(lane.criteria.clone(), cx));
                }
            }
            Stage::Review(i) | Stage::Decision(i) => {
                if !r.is_test()
                    && let Some(step) = r.template().reviews.get(i)
                {
                    let progress = if step.review_role == ReviewRole::Code {
                        code_review_progress(r.stage_reports(Stage::Review(i)).count(), step.limit)
                    } else {
                        format!(
                            "Automatic repairs · {} of {}",
                            match stage {
                                Stage::Decision(_) => r.spent_repairs(i),
                                _ => r.cycles(i),
                            },
                            step.limit
                        )
                    };
                    detail = detail.child(subtle(progress, cx));
                }
                if r.phase() == Phase::Decision(i) || r.phase() == Phase::Commands(i) {
                    for f in r.findings() {
                        if let Some(lane) = r.lanes().get(f.lane) {
                            detail = detail.child(
                                div()
                                    .text_sm()
                                    .child(format!("{} · {}", lane.name, f.description)),
                            );
                        }
                    }
                }
            }
            Stage::Commands(_) => {
                detail = detail.child(h_flex().child(button(
                    "inspect-stage-checks",
                    "View checks",
                    ButtonLook::Outline,
                    w,
                    cx,
                    |v, _, cx| {
                        v.tab = RunTab::Checks;
                        cx.notify();
                    },
                )))
            }
            // A test run's results are its criteria and findings, shown at the gate.
            Stage::Accept if r.is_test() => {}
            Stage::Accept => {
                detail = detail.child(h_flex().child(button(
                    "inspect-stage-changes",
                    "View changes",
                    ButtonLook::Outline,
                    w,
                    cx,
                    |v, _, cx| {
                        v.tab = RunTab::Changes;
                        v.refresh_changes(cx);
                        cx.notify();
                    },
                )))
            }
            Stage::Regression => {
                if let Some(test) = r.regression() {
                    detail = detail.child(subtle(test.description(), cx));
                }
            }
            Stage::Planner => {}
        }
        if r.stage_reports(stage).next().is_some() {
            detail = detail.child(self.handoffs(stage, r, w, cx));
        }
        let resumable: Vec<_> = {
            let p = AppState::get(cx).pipelines.read(cx);
            if p.error(r.id()).is_some() {
                r.pending()
                    .into_iter()
                    .filter(|t| Stage::from_phase(r.ticket_phase(t), t.lane) == Some(stage))
                    .filter(|t| {
                        p.session(t).is_none()
                            && !p.remote_attempts(r.id()).any(|remote| remote == *t)
                            && r.sessions().iter().any(|(saved, _)| saved == t)
                    })
                    .collect()
            } else {
                Vec::new()
            }
        };
        for ticket in resumable {
            detail = detail.child(h_flex().child(button(
                ("resume-pipeline-attempt", ticket.attempt as usize),
                "Resume conversation",
                ButtonLook::Outline,
                w,
                cx,
                move |v, _, cx| {
                    v.error = AppState::get(cx)
                        .pipelines
                        .clone()
                        .update(cx, |p, cx| p.resume(&ticket, cx))
                        .err();
                    cx.notify();
                },
            )));
        }
        detail
    }
}

#[cfg(test)]
mod tests {
    use super::code_review_progress;

    #[test]
    fn the_initial_report_is_separate_from_follow_ups_and_the_limit() {
        assert_eq!(
            code_review_progress(0, 1),
            "No reports yet · Fix round limit · 1"
        );
        assert_eq!(
            code_review_progress(1, 1),
            "1 initial report · Fix round limit · 1"
        );
        assert_eq!(
            code_review_progress(2, 1),
            "1 initial report · 1 follow-up · Fix round limit · 1"
        );
        assert_eq!(
            code_review_progress(6, 1),
            "1 initial report · 5 follow-ups · Fix round limit · 1"
        );
    }
}

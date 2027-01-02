//! After acceptance: per-repository cards showing what changed, branch targets, and the
//! 3-step delivery track (Commit -> Push -> Pull request).
use super::summary::DiffSummary;
use super::*;
use crate::state::pipelines::{Delivery, PublishStep};
use crate::ui::hover::SmoothHoverBg as _;
use crate::ui::project_badge;
use hive_core::git::pull_request::Draft;

mod track;
use track::{
    DeliveryTrack, StepState, branch_route, checkout_preview, checkout_title,
    display_worktree_path, pull_request_hint,
};

const PROJECT_BADGE_SIZE: Pixels = px(15.);

impl RunView {
    /// One card per checkout with accepted work: what changed there and how to deliver it.
    pub(super) fn delivery(
        &self,
        run: &Run,
        repo_diffs: &[(usize, DiffSummary)],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if run.phase() != Phase::Accepted {
            return None;
        }
        let local_home = run
            .host()
            .is_local()
            .then(|| std::env::var_os("HOME").map(PathBuf::from))
            .flatten();
        let mut rows = v_flex().gap_2();
        let mut any = false;
        for ix in run.delivery_lanes() {
            any = true;
            rows =
                rows.child(self.delivery_card(run, ix, repo_diffs, local_home.as_deref(), w, cx));
        }
        any.then_some(rows)
    }

    fn delivery_card(
        &self,
        run: &Run,
        ix: usize,
        repo_diffs: &[(usize, DiffSummary)],
        local_home: Option<&Path>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let app = AppState::get(cx);
        let lane = &run.lanes()[ix];
        let title = checkout_title(run, ix, &app.projects.read(cx).items);
        let state = app.pipelines.read(cx).delivery(run.id(), ix).cloned();
        let branch = hive_core::pipeline::workspace::branch(run.id(), lane);
        let head = hive_core::projects::Head::Branch(branch);
        let cached = match app
            .pull_requests
            .read(cx)
            .status(run.host(), &lane.worktree, &head)
        {
            Some(crate::state::pull_requests::Status::Ready(snapshot)) => {
                snapshot.request().cloned()
            }
            _ => None,
        };
        let pr = match &state {
            Some(Delivery::Existing(pr)) => Some(
                cached
                    .filter(|p| p.web_url() == pr.web_url())
                    .unwrap_or_else(|| pr.clone()),
            ),
            Some(Delivery::Opened(url)) => cached.filter(|p| p.web_url() == Some(url)),
            _ => None,
        };
        let pr_link = pr
            .as_ref()
            .and_then(|request| request.web_url().map(|u| (request, u.to_owned())));
        let track = DeliveryTrack::of(
            state.as_ref(),
            pr_link.as_ref().map(|(req, _)| req.state.as_str()),
        );

        let mut identity = h_flex().gap_1p5().min_w_0().flex_wrap();
        if let Some((project_id, color)) = title.badge {
            identity = identity.child(project_badge::render(
                &project_id,
                &title.project,
                color,
                PROJECT_BADGE_SIZE,
            ));
        }
        identity = identity.child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(title.project),
        );
        if let Some(roles) = title.roles {
            identity = identity.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(roles),
            );
        }
        if let Some((source, target)) = branch_route(lane) {
            identity = identity.child(branch_pill(&source, &target, cx));
        }
        if let Some(stats) = checkout_diff(run, ix, repo_diffs) {
            identity = identity.child(Self::checkout_diff_chip(ix, stats, w, cx));
        }

        let actions = self.delivery_actions(run, ix, state.as_ref(), pr_link, w, cx);
        let top = h_flex()
            .gap_2()
            .justify_between()
            .flex_wrap()
            .child(identity)
            .child(actions);

        let mut card = v_flex()
            .p_3()
            .gap_2()
            .rounded_md()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .child(top);

        if !self.summary_expanded
            && let Some(preview) = checkout_preview(run, ix)
        {
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().secondary_foreground)
                    .child(preview),
            );
        }

        let path = display_worktree_path(&lane.worktree, local_home);
        let footer = h_flex()
            .gap_x_3()
            .gap_y_1()
            .flex_wrap()
            .items_center()
            .child(render_track(ix, &track, cx))
            .when(!path.is_empty(), |row| {
                row.child(
                    h_flex()
                        .ml_auto()
                        .gap_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            Icon::new(Lucide::Folder)
                                .flex_none()
                                .size_3()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(SelectableText::new(("delivery-worktree", ix), path)),
                )
            });
        card.child(footer)
    }

    fn delivery_actions(
        &self,
        run: &Run,
        ix: usize,
        state: Option<&Delivery>,
        pr_link: Option<(&hive_core::git::pull_request::PullRequest, String)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let lane = &run.lanes()[ix];
        let (project, worktree) = (lane.project.clone(), lane.worktree.clone());
        let host = run.host().clone();
        let select_worktree = move |w: &mut Window, cx: &mut App| {
            AppState::get(cx)
                .projects
                .clone()
                .update(cx, |projects, cx| {
                    projects.select(&host, &project, Some(&worktree), cx)
                });
            w.dispatch_action(Box::new(TogglePipelines), cx);
        };
        if let Some((pr, url)) = pr_link {
            let mut row = h_flex()
                .gap_1p5()
                .flex_wrap()
                .child(subtle(format!("{} · {}", pr.state, pr.checks()), cx))
                .child(icon_action(
                    ("open-pr-worktree", ix),
                    "Open worktree",
                    Lucide::FolderGit2,
                    w,
                    cx,
                    move |_, w, cx| select_worktree(w, cx),
                ));
            if let Some(failed_url) = pr.failed_check_url().map(str::to_owned) {
                row = row.child(button_with_icon(
                    ("failed-ci", ix),
                    "Failing check",
                    Lucide::CircleAlert,
                    ButtonLook::Outline,
                    w,
                    cx,
                    move |_, _, cx| cx.open_url(&failed_url),
                ));
            }
            return row.child(button_with_icon(
                ("view-existing-request", ix),
                "View PR",
                Lucide::ExternalLink,
                ButtonLook::Primary,
                w,
                cx,
                move |_, _, cx| cx.open_url(&url),
            ));
        }
        if let Some(Delivery::Opened(url)) = state {
            let url = url.clone();
            return h_flex()
                .gap_1p5()
                .flex_wrap()
                .child(subtle("Check status unavailable", cx))
                .child(icon_action(
                    ("open-pr-worktree", ix),
                    "Open worktree",
                    Lucide::FolderGit2,
                    w,
                    cx,
                    move |_, w, cx| select_worktree(w, cx),
                ))
                .child(button_with_icon(
                    ("view-run-pull-request", ix),
                    "View pull request",
                    Lucide::ExternalLink,
                    ButtonLook::Primary,
                    w,
                    cx,
                    move |_, _, cx| cx.open_url(&url),
                ));
        }
        let refresh = icon_action(
            ("refresh-delivery", ix),
            "Refresh delivery status",
            Lucide::RefreshCw,
            w,
            cx,
            |v, _, cx| {
                AppState::get(cx)
                    .pipelines
                    .clone()
                    .update(cx, |p, cx| p.refresh_delivery(v.id, cx))
            },
        );
        let open_worktree = button_with_icon(
            ("open-run-worktree", ix),
            "Open worktree",
            Lucide::FolderGit2,
            ButtonLook::Outline,
            w,
            cx,
            move |_, w, cx| select_worktree(w, cx),
        );
        let mut actions = h_flex().gap_1().child(refresh).child(open_worktree);
        match state.and_then(Delivery::next_step) {
            Some(PublishStep::Commit) => {
                actions = actions.child(button_with_icon(
                    ("commit-and-push-run", ix),
                    "Commit and push…",
                    Lucide::GitCommitHorizontal,
                    ButtonLook::Primary,
                    w,
                    cx,
                    move |v, w, cx| v.ask_commit_message(ix, w, cx),
                ));
            }
            Some(PublishStep::Push) => {
                actions = actions.child(button_with_icon(
                    ("push-run", ix),
                    "Push branch",
                    Lucide::ArrowUp,
                    ButtonLook::Primary,
                    w,
                    cx,
                    move |v, _, cx| Self::publish(v.id, ix, String::new(), cx),
                ));
            }
            None => {}
        }
        if matches!(state, Some(Delivery::Ready)) {
            actions = actions.child(button_with_icon(
                ("create-run-pull-request", ix),
                "Create pull request…",
                Lucide::GitPullRequest,
                ButtonLook::Primary,
                w,
                cx,
                move |v, w, cx| v.draft_pull_request(ix, w, cx),
            ));
        }
        actions
    }

    fn checkout_diff_chip(
        ix: usize,
        stats: DiffSummary,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ElementId::from(("checkout-diff", ix));
        let hover = Hover::new(id.clone(), w, cx);
        let muted = cx.theme().muted_foreground;
        let bg = cx.theme().secondary;
        let mut pill = h_flex()
            .id(id)
            .cursor_pointer()
            .gap_1p5()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .text_xs()
            .hover_bg(&hover, bg, cx.theme().button_hover)
            .child(Icon::new(Lucide::FileDiff).size_3().text_color(muted))
            .child(
                div()
                    .text_color(muted)
                    .child(count(stats.files, "file", "files")),
            );
        if let Some((added, removed)) = stats.lines {
            pill = pill
                .child(
                    div()
                        .text_color(theme::readable(cx.theme().success, bg))
                        .child(format!("+{added}")),
                )
                .child(
                    div()
                        .text_color(theme::readable(cx.theme().danger, bg))
                        .child(format!("−{removed}")),
                );
        }
        on_activate(pill, cx, |view, _, cx| view.open_changes(cx))
    }

    fn publish(id: u64, ix: usize, message: String, cx: &mut App) {
        let app = AppState::get(cx);
        let git = app.git.clone();
        app.pipelines
            .clone()
            .update(cx, |p, cx| p.publish_changes(id, ix, message, git, cx));
    }

    /// Asks for the commit message, starting from the task's title: a task is rarely worded as
    /// a commit, and this one leaves the machine.
    fn ask_commit_message(&self, ix: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.run.as_ref() else { return };
        let Some((title, _)) = run.pull_request_text(ix) else {
            return;
        };
        let id = self.id;
        let branch = hive_core::pipeline::workspace::branch(run.id(), &run.lanes()[ix]);
        let hint = format!(
            "Commits every accepted change in the worktree and pushes {branch}. If a commit hook changes the files, nothing is pushed."
        );
        let input = area(&title, "What does this change?", w, cx);
        w.open_alert_dialog(cx, move |dialog, _, cx| {
            let message = input.clone();
            dialog
                .title("Commit and push")
                .child(
                    v_flex()
                        .gap_3()
                        .child(subtle(hint.clone(), cx))
                        .child(paragraph("Commit message", &input, cx)),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Commit and push")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let message = message.read(cx).value().trim().to_owned();
                            if message.is_empty() {
                                return false;
                            }
                            Self::publish(id, ix, message, cx);
                            true
                        }),
                )
        });
    }

    fn draft_pull_request(&self, ix: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.run.as_ref() else { return };
        let Some((title, body)) = run.pull_request_text(ix) else {
            return;
        };
        let id = self.id;
        let lane = &run.lanes()[ix];
        let draft = Draft {
            title,
            body,
            base: lane.base_branch.clone(),
        };
        let view = cx.weak_entity();
        crate::ui::pull_request_dialog::open(
            pull_request_hint(&lane.branch),
            &draft,
            // The run has written it already.
            None,
            w,
            cx,
            move |draft, _, cx| {
                let result = AppState::get(cx)
                    .pipelines
                    .clone()
                    .update(cx, |p, cx| p.open_pull_request(id, ix, draft, cx));
                let _ = view.update(cx, |this, cx| {
                    this.error = result.err();
                    cx.notify();
                });
            },
        );
    }
}

fn branch_pill(source: &str, target: &str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded_sm()
        .bg(cx.theme().secondary)
        .text_xs()
        .child(Icon::new(Lucide::GitBranch).size_3().text_color(muted))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(source.to_owned()),
        )
        .child(div().text_color(muted).child("→"))
        .child(div().text_color(muted).child(target.to_owned()))
}

fn render_track(ix: usize, track: &DeliveryTrack, cx: &App) -> Div {
    let surface = cx.theme().background;
    match track {
        DeliveryTrack::Checking => subtle("Checking branch status…", cx),
        DeliveryTrack::Steps {
            commit,
            push,
            request,
        } => {
            let arrow = || {
                Icon::new(Lucide::ChevronRight)
                    .size_3()
                    .text_color(cx.theme().muted_foreground.opacity(0.6))
            };
            h_flex()
                .gap_1()
                .flex_wrap()
                .items_center()
                .child(step_badge(*commit, false, surface, cx))
                .child(arrow())
                .child(step_badge(*push, false, surface, cx))
                .child(arrow())
                .child(step_badge(*request, true, surface, cx))
        }
        DeliveryTrack::Blocked(reason) => delivery_notice(
            ix,
            Lucide::TriangleAlert,
            theme::readable(cx.theme().warning, surface),
            reason.clone(),
        ),
        DeliveryTrack::Failed(error) => delivery_notice(
            ix,
            Lucide::CircleX,
            theme::readable(cx.theme().danger, surface),
            error.clone(),
        ),
    }
}

fn step_badge(
    (state, label): (StepState, &'static str),
    final_step: bool,
    surface: Hsla,
    cx: &App,
) -> Div {
    let (icon, raw_ink, pill_bg, weight) = match state {
        StepState::Done => (
            Lucide::CircleCheck,
            cx.theme().success,
            None,
            FontWeight::NORMAL,
        ),
        StepState::Active => {
            let accent = if final_step {
                cx.theme().success
            } else {
                cx.theme().warning
            };
            (
                Lucide::CircleDot,
                accent,
                Some(accent.opacity(STATUS_TINT_OPACITY)),
                FontWeight::MEDIUM,
            )
        }
        StepState::Pending => (
            Lucide::Circle,
            cx.theme().muted_foreground,
            None,
            FontWeight::NORMAL,
        ),
    };
    let ink = theme::readable(raw_ink, surface);
    h_flex()
        .gap_1()
        .text_xs()
        .when_some(pill_bg, |el, bg| el.px_1p5().py_0p5().rounded_sm().bg(bg))
        .child(Icon::new(icon).size_3().text_color(ink))
        .child(div().text_color(ink).font_weight(weight).child(label))
}

fn delivery_notice(ix: usize, icon: Lucide, color: Hsla, text: String) -> Div {
    h_flex()
        .min_w_0()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded_sm()
        .bg(color.opacity(STATUS_TINT_OPACITY))
        .text_xs()
        .text_color(color)
        .child(Icon::new(icon).flex_none().size_3().text_color(color))
        .child(SelectableText::new(("delivery-message", ix), text))
}

fn checkout_diff(
    run: &Run,
    representative: usize,
    repo_diffs: &[(usize, DiffSummary)],
) -> Option<DiffSummary> {
    let worktree = &run.lanes()[representative].worktree;
    repo_diffs
        .iter()
        .find(|(repo_lane, _)| {
            *repo_lane == representative
                || (!worktree.as_os_str().is_empty()
                    && run
                        .lanes()
                        .get(*repo_lane)
                        .is_some_and(|l| &l.worktree == worktree))
        })
        .map(|(_, stats)| *stats)
}

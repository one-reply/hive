use super::*;
use crate::terminal::view::TerminalView;
use gpui_kit::base::SelectableText;
use gpui_kit::component::{
    IndexPath,
    dialog::DialogButtonProps,
    searchable_list::SearchableVec,
    select::{Select, SelectState},
};
use hive_core::agent::AgentStatus;
use hive_core::pipeline::{Phase, Ticket};
use hive_core::remote::pipelines::Decision;

mod acceptance;
mod changes;
mod checkpoint;
mod comments;
mod decision;
mod delivery;
mod details;
mod elapsed;
mod evidence;
mod handoff;
mod header;
pub(super) use header::task_title;
mod interaction;
use interaction::{actionable, toggle};
mod reason;
mod results;
mod review_time;
mod sessions;
use sessions::LiveSession;
mod stage;
mod summary;
mod timeline;
pub(super) use timeline::working_icon;
mod unsaved;
use stage::{Stage, StageIcon as _, StageStatus};

use gpui_kit::component::{
    diff::DiffState,
    tab::{Tab, TabBar},
};

/// How long the run took from its first recorded stage to its last, for lists of runs.
pub(super) fn length(run: &Run, now: u64) -> Option<String> {
    let (start, end) = elapsed::range(run.timings(), now)?;
    Some(elapsed::duration(end.saturating_sub(start)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunTab {
    Timeline,
    Changes,
    Checks,
    Activity,
}
impl RunTab {
    const ALL: [Self; 4] = [Self::Timeline, Self::Changes, Self::Checks, Self::Activity];
    /// A test run changes no file and runs no check, so it has neither tab.
    const TEST: [Self; 2] = [Self::Timeline, Self::Activity];

    /// The tabs `run` shows, in order.
    fn shown(run: Option<&Run>) -> &'static [Self] {
        if run.is_some_and(Run::is_test) {
            &Self::TEST
        } else {
            &Self::ALL
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Timeline => "Timeline",
            Self::Changes => "Changes",
            Self::Checks => "Checks",
            Self::Activity => "Activity",
        }
    }
    fn icon(self) -> Lucide {
        match self {
            Self::Timeline => Lucide::ChartGantt,
            Self::Changes => Lucide::FileDiff,
            Self::Checks => Lucide::ListChecks,
            Self::Activity => Lucide::ScrollText,
        }
    }
}

pub(super) struct RunView {
    id: u64,
    /// The panel, which opens the launch form a test run's results lead to.
    parent: WeakEntity<PipelinePanel>,
    run: Option<std::sync::Arc<Run>>,
    review: Entity<crate::state::pipelines::Review>,
    note: Entity<TextareaState>,
    contract: Entity<TextareaState>,
    plan: Vec<(Entity<TextareaState>, Entity<TextareaState>)>,
    session: Option<(Ticket, Entity<TerminalView>)>,
    /// Keeps keyboard focus inside the run when its live session closes.
    focus: FocusHandle,
    error: Option<String>,
    tab: RunTab,
    editing_plan: bool,
    giving_feedback: bool,
    since_feedback: bool,
    phase: Option<Phase>,
    selected_stage: Option<Stage>,
    expanded_checks: HashSet<usize>,
    selected_test: Option<(usize, String)>,
    expanded_reviews: HashSet<usize>,
    expanded_reports: HashSet<u64>,
    expanded_events: HashSet<usize>,
    expanded_notes: HashSet<usize>,
    selected_file: Option<(usize, String)>,
    display: Option<Entity<DiffState>>,
    timer: Option<Task<()>>,
    description_open: bool,
    criteria_expanded: bool,
    summary_expanded: bool,
    _subscriptions: Vec<Subscription>,
}
impl RunView {
    pub(super) fn new(
        id: u64,
        parent: WeakEntity<PipelinePanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppState::get(cx);
        let store = app.store.clone();
        let pipelines = app.pipelines.clone();
        let agents = app.agents.clone();
        let pull_requests = app.pull_requests.clone();
        let projects = app.projects.clone();
        let run = saved_run(store.read(cx), id).cloned();
        let review = pipelines.update(cx, |p, cx| {
            p.refresh_remote(id, cx);
            p.open_review(id, cx)
        });
        let subscriptions = vec![
            cx.observe(&store, move |this, store, cx| {
                let state = store.read(cx);
                let saved = saved_run(state, id);
                if this.run.as_ref() != saved {
                    this.run = saved.cloned();
                    cx.notify();
                }
            }),
            cx.observe(&pull_requests, |view, _, cx| {
                if view.phase == Some(Phase::Accepted) {
                    cx.notify();
                }
            }),
            cx.observe(&projects, |view, _, cx| {
                if view.phase == Some(Phase::Accepted) {
                    cx.notify();
                }
            }),
            cx.observe(&agents, |view, _, cx| {
                if view.session.is_none()
                    && view.run.as_ref().is_some_and(|r| !r.pending().is_empty())
                {
                    cx.notify();
                }
            }),
            cx.observe_in(&pipelines, window, |view, pipelines, window, cx| {
                if let Some((ticket, _)) = &view.session
                    && pipelines.read(cx).session(ticket).is_none()
                {
                    view.close_session(window, cx);
                }
                if view.tab == RunTab::Changes && view.review.read(cx).repos().is_none() {
                    view.selected_file = None;
                    view.display = None;
                    let owner = cx.weak_entity();
                    cx.defer(move |cx| {
                        if let Some(owner) = owner.upgrade() {
                            let view = owner.read(cx);
                            let (id, since) = (view.id, view.since_feedback);
                            if view.tab == RunTab::Changes && view.review.read(cx).repos().is_none()
                            {
                                pipelines.update(cx, |p, cx| p.load_review(id, since, cx));
                            }
                        }
                    });
                }
                cx.notify();
            }),
        ];
        Self {
            id,
            parent,
            run,
            review,
            note: area("", "Feedback or decision rationale", window, cx),
            contract: area("", "Shared contract", window, cx),
            plan: vec![],
            session: None,
            focus: cx.focus_handle(),
            error: None,
            tab: RunTab::Timeline,
            editing_plan: false,
            giving_feedback: false,
            since_feedback: false,
            phase: None,
            selected_stage: None,
            expanded_checks: HashSet::new(),
            selected_test: None,
            expanded_reviews: HashSet::new(),
            expanded_reports: HashSet::new(),
            expanded_events: HashSet::new(),
            expanded_notes: HashSet::new(),
            selected_file: None,
            display: None,
            timer: None,
            description_open: false,
            criteria_expanded: false,
            summary_expanded: false,
            _subscriptions: subscriptions,
        }
    }
    fn decide(&mut self, decision: hive_core::remote::pipelines::Decision, cx: &mut Context<Self>) {
        self.error = AppState::get(cx)
            .pipelines
            .clone()
            .update(cx, |p, cx| p.decide(self.id, decision, cx))
            .err();
        cx.notify();
    }
    fn approve(&mut self, cx: &mut Context<Self>) {
        if !self.editing_plan {
            self.decide(Decision::ApproveCurrent, cx);
            return;
        }
        let assignments = self
            .plan
            .iter()
            .map(|(task, criteria)| {
                (
                    task.read(cx).value().to_string(),
                    criteria.read(cx).value().to_string(),
                )
            })
            .collect::<Vec<_>>();
        let contract = self.contract.read(cx).value().to_string();
        self.decide(Decision::Approve(assignments, contract), cx);
    }
    pub(super) fn terminal(&mut self, ticket: Ticket, w: &mut Window, cx: &mut Context<Self>) {
        if ticket.run != self.id {
            return;
        }
        let session = AppState::get(cx).pipelines.clone().update(cx, |p, cx| {
            if p.remote_attempts(ticket.run).any(|t| t == ticket) {
                p.attach_attempt(ticket, cx)
            } else {
                p.session(&ticket)
            }
        });
        if let Some(session) = session {
            let view = cx.new(|cx| TerminalView::with_session(session, None, w, cx));
            view.focus_handle(cx).focus(w, cx);
            self.session = Some((ticket, view));
            self.error = None;
        } else {
            self.error = Some(
                "The live session is unavailable. Retry or resume the interrupted attempt.".into(),
            );
        }
        cx.notify();
    }
    fn close_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session = None;
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = AppState::get(cx)
            .pipelines
            .clone()
            .update(cx, |p, cx| p.retry(self.id, cx))
            .err();
        cx.notify();
    }
    fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        self.selected_file = None;
        self.display = None;
        AppState::get(cx)
            .pipelines
            .clone()
            .update(cx, |p, cx| p.load_review(self.id, self.since_feedback, cx));
    }
    pub(super) fn open_changes(&mut self, cx: &mut Context<Self>) {
        self.tab = RunTab::Changes;
        if self.review.read(cx).repos().is_none() {
            self.refresh_changes(cx);
        }
        cx.notify();
    }
    pub(super) fn open_checks(&mut self, cx: &mut Context<Self>) {
        self.tab = RunTab::Checks;
        cx.notify();
    }
}
impl Render for RunView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session_entered = entering(
            ("pipeline-run-session", self.id),
            self.session.as_ref().map(|(ticket, _)| *ticket),
            w,
            cx,
        );
        if let Some((ticket, session)) = &self.session {
            let back_hover = Hover::new("session-back", w, cx);
            return v_flex()
                .size_full()
                .when(session_entered < 1., |el| el.opacity(session_entered))
                .child(
                    h_flex()
                        .p_2()
                        .gap_2()
                        .child(
                            Button::new("session-back")
                                .cursor_pointer()
                                .small()
                                .icon(Lucide::ArrowLeft)
                                .label("Back to run")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_session(window, cx);
                                }))
                                .smooth_hover(ButtonLook::Outline, &back_hover, cx),
                        )
                        .child(subtle(
                            format!("Live session · Attempt {}", ticket.attempt),
                            cx,
                        )),
                )
                .child(div().flex_1().min_h_0().child(session.clone()))
                .into_any_element();
        }
        let Some(run) = self.run.clone() else {
            return div()
                .p_4()
                .track_focus(&self.focus)
                .child("This run is unavailable.")
                .into_any_element();
        };
        if self.phase != Some(run.phase()) {
            self.phase = Some(run.phase());
            self.selected_test = None;
            self.since_feedback =
                !run.feedback_trees().is_empty() && run.phase() == Phase::Acceptance;
            self.editing_plan = false;
            self.giving_feedback = false;
            // A new review pass numbers its notes anew.
            self.expanded_notes.clear();
            self.plan.clear();
            self.note = area("", "Add feedback for the agent", w, cx);
            self.selected_stage = match run.phase() {
                Phase::ApprovePlan => Some(Stage::Approval),
                Phase::Decision(ix) => Some(Stage::Decision(ix)),
                _ => None,
            };
            if run.phase() == Phase::Accepted {
                let id = self.id;
                cx.defer(move |cx| {
                    AppState::get(cx)
                        .pipelines
                        .clone()
                        .update(cx, |p, cx| p.refresh_delivery(id, cx))
                });
            }
            if matches!(run.phase(), Phase::Acceptance | Phase::Accepted) {
                let view = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |v, cx| v.refresh_changes(cx));
                });
            }
        }
        let stopped = matches!(run.phase(), Phase::Accepted | Phase::Cancelled);
        let sessions = LiveSession::for_run(&run, cx);
        let now = elapsed::now_ms();
        let range = elapsed::range(run.timings(), now);
        let recording = !stopped
            && run
                .timings()
                .iter()
                .any(|r| r.end_ms.is_none() && !r.failed);
        self.tick_while(recording, cx);
        let top = self.header(&run, &sessions, range, stopped, w, cx);
        let navigation = self.navigation(&sessions, stopped, w, cx);
        if !RunTab::shown(Some(&run)).contains(&self.tab) {
            self.tab = RunTab::Timeline;
        }
        let tab_entered = entering(("pipeline-run-tab", self.id), self.tab, w, cx);
        let content = match self.tab {
            RunTab::Timeline => {
                let scale = range.map(|range| elapsed::chart_range(range, recording));
                self.timeline(&run, &sessions, now, scale, w, cx)
            }
            RunTab::Changes => self.changes(&run, w, cx),
            RunTab::Checks => self.checks(&run, w, cx),
            RunTab::Activity => self.activity(&run, w, cx),
        };
        let content = if tab_entered < 1. {
            div()
                .flex_none()
                .min_w_0()
                .opacity(tab_entered)
                .child(content)
                .into_any_element()
        } else {
            content
        };
        // The page scrolls as one: a header taller than the window would otherwise crush the
        // tab below it to nothing. The page is at least the window's height so a diff can fill
        // what the header leaves, and never shrinks below its content (see
        // wiki/gotchas/gpui-scroll-content-shrink.md).
        let page = v_flex()
            .flex_shrink_0()
            .min_h_full()
            .when(session_entered < 1., |page| page.opacity(session_entered))
            .child(top)
            .child(navigation)
            .children(self.completion_summary(&run, w, cx))
            .child(content);
        v_flex()
            .id("run-page")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_focus(&self.focus)
            .child(page)
            .into_any_element()
    }
}

/// A tab's body at its full height. It does not scroll on its own inside the scrolling page:
/// GPUI scrolls every container under the pointer at once.
fn tab_body(body: impl IntoElement) -> AnyElement {
    v_flex()
        .flex_none()
        .min_w_0()
        .p_4()
        .gap_3()
        .child(body)
        .into_any_element()
}

fn saved_run(store: &crate::state::store::Store, id: u64) -> Option<&std::sync::Arc<Run>> {
    store.state.pipelines.runs.iter().find(|r| r.id() == id)
}

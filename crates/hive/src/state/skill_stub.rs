//! The skill stub for agents the user starts in a pane, behind the Settings button: its state
//! in every skills folder, read and changed off the main thread.

use gpui_kit::*;
use hive_core::agent::api::stub::{self, StubAction, StubState};

/// What the button can do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Reading,
    Ready(StubAction),
    Changing(StubAction),
}

pub(crate) struct SkillStub {
    phase: Phase,
    /// Skills folders with someone else's `hive-agents`, kept as they are.
    foreign: usize,
    /// The last action's failures, shown until the next one.
    error: Option<SharedString>,
    _task: Task<()>,
}

impl SkillStub {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            phase: Phase::Reading,
            foreign: 0,
            error: None,
            _task: Task::ready(()),
        };
        this.refresh(cx);
        this
    }

    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    pub(crate) fn foreign(&self) -> usize {
        self.foreign
    }

    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Rereads the folders: the user may have changed them in another app meanwhile.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Changing(_)) {
            return;
        }
        self.run(None, cx);
    }

    /// Does what the button offers in every folder.
    pub(crate) fn apply(&mut self, cx: &mut Context<Self>) {
        let Phase::Ready(action) = self.phase else {
            return;
        };
        self.phase = Phase::Changing(action);
        self.error = None;
        cx.notify();
        self.run(Some(action), cx);
    }

    fn run(&mut self, action: Option<StubAction>, cx: &mut Context<Self>) {
        self._task = cx.spawn(async move |this, cx| {
            let (errors, states) = cx
                .background_executor()
                .spawn(async move {
                    let roots = stub::roots();
                    let errors = action.map_or_else(Vec::new, |action| stub::apply(action, &roots));
                    let states: Vec<StubState> =
                        roots.iter().map(|root| stub::status(root)).collect();
                    (errors, states)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                for error in &errors {
                    tracing::warn!(%error, "skill stub");
                }
                this.error = (!errors.is_empty()).then(|| {
                    let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
                    lines.join("\n").into()
                });
                this.foreign = states
                    .iter()
                    .filter(|state| **state == StubState::Foreign)
                    .count();
                this.phase = Phase::Ready(stub::next_action(&states));
                cx.notify();
            });
        });
    }
}

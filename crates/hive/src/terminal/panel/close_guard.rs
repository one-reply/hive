//! Ending a terminal in which a CLI agent runs asks first, unless the user turned that off in
//! Settings → Agents: closing its pane or tab, closing the window, quitting Hive. A shell
//! that exits on its own closes without asking.
//!
//! "An agent runs" has one meaning for all of them: the last poll of `Agents` saw one in the
//! terminal. What differs is which terminals an action ends.
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt as _, v_flex};

use super::*;
use crate::state::agents::AgentSession;

/// What the user asked to close.
#[derive(Clone)]
enum Closing {
    Pane(Entity<TerminalView>),
    Tab,
    /// The tab as the closing window drops it: its jobs under owners run on.
    Window,
}

/// What is about to end the agents' terminals; it words the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Pane,
    Tab,
    /// The main window: every terminal in it.
    Window,
    /// Hive itself: every terminal it runs, also for an update that restarts it.
    App,
}

impl TerminalPanel {
    pub(super) fn request_close_pane(
        &mut self,
        view: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_close(Closing::Pane(view), window, cx);
    }

    pub(crate) fn request_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(Closing::Tab, window, cx);
    }

    fn request_close(&mut self, closing: Closing, window: &mut Window, cx: &mut Context<Self>) {
        let ending = match closing {
            Closing::Pane(_) => Ending::Pane,
            Closing::Tab => Ending::Tab,
            Closing::Window => Ending::Window,
        };
        let agents = self.agent_lines(&closing, cx);
        let panel = cx.entity().downgrade();
        confirm_stopping(ending, agents, window, cx, move |window, cx| {
            if let Some(panel) = panel.upgrade() {
                panel.update(cx, |panel, cx| panel.finish_close(&closing, window, cx));
            }
        });
    }

    fn finish_close(&mut self, closing: &Closing, window: &mut Window, cx: &mut Context<Self>) {
        if !self.host.is_local() {
            let mut views = Vec::new();
            match closing {
                Closing::Pane(view) => views.push(view.clone()),
                Closing::Tab | Closing::Window => {
                    self.panes.for_each(&mut |view| views.push(view.clone()))
                }
            }
            let mut stops = Vec::new();
            for view in &views {
                if let Some(task) = view.read(cx).session().read(cx).stop_remote(cx) {
                    stops.push(task);
                }
            }
            if !stops.is_empty() {
                cx.spawn_in(window, async move |panel, cx| {
                    for stop in stops {
                        if let Err(error) = stop.await {
                            tracing::warn!(%error, "could not confirm remote terminal stop");
                            let _ = cx.update(|window, cx| {
                                window.push_notification(
                                    Notification::error(error)
                                        .title("Could not stop remote terminal"),
                                    cx,
                                );
                            });
                            return;
                        }
                    }
                    let _ = panel.update_in(cx, |panel, window, cx| {
                        for view in &views {
                            panel.close_pane(view, Reveal::Requested, window, cx);
                        }
                    });
                })
                .detach();
                return;
            }
        }
        match closing {
            Closing::Pane(view) => self.close_pane(view, Reveal::Requested, window, cx),
            Closing::Tab | Closing::Window => self.close(Reveal::Requested, window, cx),
        }
    }

    /// The agents running in this tab, one line each, as the question about stopping them
    /// lists them. The window asks every tab before it closes.
    pub(crate) fn running_agents(&self, cx: &App) -> Vec<SharedString> {
        if self.host.is_local() {
            self.agent_lines(&Closing::Window, cx)
        } else {
            Vec::new()
        }
    }

    /// Agents the last poll saw in the terminals this close would end, in pane order.
    fn agent_lines(&self, closing: &Closing, cx: &App) -> Vec<SharedString> {
        let mut views = Vec::new();
        match closing {
            Closing::Pane(view) => views.push(view.clone()),
            Closing::Tab => self.panes.for_each(&mut |view| views.push(view.clone())),
            Closing::Window => self.panes.for_each(&mut |view| {
                if view.read(cx).session().read(cx).local_pty.is_none() {
                    views.push(view.clone());
                }
            }),
        }
        let sessions: Vec<_> = views
            .iter()
            .map(|view| view.read(cx).session().entity_id())
            .collect();
        let agents = AppState::get(cx).agents.read(cx);
        let all: Vec<_> = agents.all().map(|(_, agent)| agent).collect();
        let seen = agents_in(&sessions, &all);
        let mut lines: Vec<_> = seen
            .iter()
            .map(|agent| agent_line(agent, self.host.is_local()))
            .collect();
        // A dropped SSH connection removes the job from local observations while it runs on.
        for view in views {
            let entity = view.read(cx).session();
            let session = entity.read(cx);
            if session.remote_pty.is_some()
                && !seen.iter().any(|agent| agent.session == entity.entity_id())
            {
                if let Some(agent) = session.launched_agent {
                    lines.push(agent.name().into());
                } else if session.exited {
                    lines.push("Disconnected remote terminal".into());
                }
            }
        }
        lines
    }
}

/// Every agent the last poll saw, in any terminal Hive runs: what quitting stops. Unlike a
/// closing window, that includes the terminals of pipeline steps, which no tab holds. Jobs
/// under owners of their own run on.
pub(crate) fn all_running_agents(cx: &App) -> Vec<SharedString> {
    let agents = AppState::get(cx).agents.read(cx);
    agents
        .all()
        .filter(|((host, _), agent)| host.is_local() && !agents.is_hosted(agent.session))
        .map(|(_, agent)| agent_line(agent, true))
        .collect()
}

/// Whether ending `agents` is asked about at all: there is one, and the user has not turned
/// the question off.
pub(crate) fn asks_before_stopping(agents: &[SharedString], cx: &App) -> bool {
    !agents.is_empty()
        && AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .confirm_close_running_agent
}

/// Runs `proceed` once the user agrees to stop `agents`, or once the caller's update is over
/// when there is nothing to ask. A dismissed question drops `proceed` uncalled, which is how a
/// quit learns "no".
///
/// Never on the caller's stack: a tab's close button asks from inside the panel's update, and
/// `proceed` closes the panel, which would update it a second time.
pub(crate) fn confirm_stopping(
    ending: Ending,
    agents: Vec<SharedString>,
    window: &mut Window,
    cx: &mut App,
    proceed: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    if !asks_before_stopping(&agents, cx) {
        window.defer(cx, proceed);
        return;
    }
    let store = AppState::get(cx).store.clone();
    ask(
        ending,
        agents,
        window,
        cx,
        move |dont_ask_again, window, cx| {
            if dont_ask_again {
                store.update(cx, |store, cx| {
                    store.set_confirm_close_running_agent(false, cx)
                });
            }
            proceed(window, cx);
        },
    );
}

/// What runs on the answer "yes", told whether "Don't ask again" was ticked.
type Answer = Box<dyn FnOnce(bool, &mut Window, &mut App)>;

/// The question itself. `answer` is given whether "Don't ask again" was ticked, and only
/// when the red button is pressed, once the question has closed; Cancel and Escape drop it.
fn ask(
    ending: Ending,
    agents: Vec<SharedString>,
    window: &mut Window,
    cx: &mut App,
    answer: impl FnOnce(bool, &mut Window, &mut App) + 'static,
) {
    let (title, body) = prompt_text(agents.len(), ending);
    let dont_ask = Rc::new(Cell::new(false));
    let answer: Rc<Cell<Option<Answer>>> = Rc::new(Cell::new(Some(Box::new(answer))));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let checkbox_state = dont_ask.clone();
        let (ok_state, answer) = (dont_ask.clone(), answer.clone());
        crate::ui::destructive::confirmation_without_enter(
            alert.confirm().title(title.clone()).description(
                v_flex()
                    .gap_3()
                    .child(body.clone())
                    .children(agents.iter().cloned())
                    .child(
                        Checkbox::new("dont-ask-close-running-agent")
                            .label("Don't ask again for running agents")
                            .checked(dont_ask.get())
                            .on_click(move |checked, window, _| {
                                checkbox_state.set(*checked);
                                window.refresh();
                            }),
                    ),
            ),
            if agents.len() == 1 {
                "Stop Agent"
            } else {
                "Stop Agents"
            },
            move |window, cx| {
                if let Some(answer) = answer.take() {
                    let dont_ask_again = ok_state.get();
                    // After the question has closed: it then gives the keyboard back to the
                    // terminal it was asked from, and a question that follows opens over
                    // nothing. A window closed meanwhile drops the answer.
                    window.defer(cx, move |window, cx| answer(dont_ask_again, window, cx));
                }
                true
            },
        )
    });
}

/// The agents running in `sessions`, ordered like `sessions`.
fn agents_in(sessions: &[EntityId], agents: &[&AgentSession]) -> Vec<AgentSession> {
    sessions
        .iter()
        .filter_map(|session| agents.iter().find(|agent| agent.session == *session))
        .map(|agent| (*agent).clone())
        .collect()
}

/// The agent and its last known status shown in the close confirmation.
fn agent_line(agent: &AgentSession, local: bool) -> SharedString {
    let host = if local { "" } else { " · SSH" };
    format!("{} · {}{host}", agent.kind.name(), agent.status.label()).into()
}

/// Title and explanation of the confirmation for `count` agents that `ending` would stop.
fn prompt_text(count: usize, ending: Ending) -> (SharedString, SharedString) {
    let action = match ending {
        Ending::Pane => "Closing this terminal pane",
        Ending::Tab => "Closing this terminal tab",
        Ending::Window => "Closing this window",
        Ending::App => "Quitting Hive",
    };
    if count == 1 {
        return (
            "Stop this agent?".into(),
            format!("{action} stops the agent's current work.").into(),
        );
    }
    let scope = match ending {
        Ending::Pane | Ending::Tab | Ending::Window => "every agent in it",
        Ending::App => "every agent",
    };
    (
        format!("Stop {count} agents?").into(),
        format!("{action} stops the current work of {scope}.").into(),
    )
}

#[cfg(test)]
mod tests;

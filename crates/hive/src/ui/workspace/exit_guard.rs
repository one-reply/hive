//! Quitting Hive ends every terminal it runs, and closing the main window ends the ones in
//! it. Both ask first about the agents still working there, then about unsaved documents; a
//! "no" to either question leaves everything as it was.
//!
//! The agents come first: asking about them changes nothing, while the documents' question
//! saves or discards on its way, which a quit cancelled afterwards could not take back.
//!
//! A quit that installs an update has a third answer: wait until the agents are free, then
//! quit without asking about them again.
//!
//! Terminals under PTY owners of their own run on through a quit; the question then offers to
//! stop them too.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::{WindowExt as _, v_flex};

use super::*;
use crate::state::local_hosts::LocalHosts;
use crate::terminal::panel::{Ending, all_running_agents, asks_before_stopping, confirm_stopping};
use crate::ui::destructive;
use crate::ui::editor_panel::close;

impl Workspace {
    /// The agents running in this window's terminals, one line each.
    fn running_agents(&self, cx: &App) -> Vec<SharedString> {
        self.centers
            .values()
            .flat_map(|center| center.running_agents(cx))
            .collect()
    }
}

/// The agents running in the terminals `window` holds: none for a window other than the main
/// one, such as Settings, whose closing ends no terminal.
fn agents_in(window: &Window, cx: &App) -> Vec<SharedString> {
    workspace_in(window, cx)
        .map(|workspace| workspace.read(cx).running_agents(cx))
        .unwrap_or_default()
}

/// Whether `window` may close without a question.
pub(crate) fn closes_at_once(window: &Window, cx: &App) -> bool {
    let unsaved = !AppState::get(cx).documents.read(cx).dirty(cx).is_empty();
    nothing_to_ask(unsaved, asks_before_stopping(&agents_in(window, cx), cx))
}

/// A window with unsaved documents or with agents to ask about stays until it is answered.
fn nothing_to_ask(unsaved_documents: bool, asks_about_agents: bool) -> bool {
    !unsaved_documents && !asks_about_agents
}

/// Closes `window` once the questions it owes are answered "yes".
pub(crate) fn close_window(window: &mut Window, cx: &mut App) {
    let agents = agents_in(window, cx);
    confirm_stopping(Ending::Window, agents, window, cx, |window, cx| {
        close::all(window, cx, |window, _| window.remove_window())
    });
}

/// A window for the quit's questions when every window is closed. The terminals of pipeline
/// steps outlive the main window, and their agents are still working; with nowhere to ask
/// about them, the main window comes back. `None` when there is nothing to ask.
pub(crate) fn window_to_ask_in(cx: &mut App) -> Option<AnyWindowHandle> {
    if !asks_before_stopping(&all_running_agents(cx), cx) {
        return None;
    }
    crate::open_main_window(cx);
    crate::dialog_window(cx)
}

/// Answers a request to quit, asked in `window`. A dismissed question drops `request`, which
/// cancels the quit.
///
/// Sparkle's request for an update is refused at once and asked as [`install_update`]
/// instead, whose answer may be "later": Sparkle's installer waits for Hive to quit however
/// long that takes, then installs and relaunches it.
pub(crate) fn quit(request: crate::quit::Request, window: &mut Window, cx: &mut App) {
    // A "Stop All and Quit" that was cancelled must not reach this quit.
    if let Some(hosts) = AppState::get(cx).local_hosts.clone() {
        hosts.update(cx, |hosts, _| hosts.set_stop_on_quit(false));
    }
    if request.is_for_update() {
        drop(request);
        let updates = AppState::get(cx).updates.clone();
        updates.update(cx, |updates, cx| updates.install_on_quit(cx));
        return install_update(window, cx);
    }
    match AppState::get(cx).local_hosts.clone() {
        Some(hosts) => quit_leaving_jobs(hosts, request, window, cx),
        None => quit_stopping_agents(request, window, cx),
    }
}

fn quit_stopping_agents(request: crate::quit::Request, window: &mut Window, cx: &mut App) {
    let agents = all_running_agents(cx);
    confirm_stopping(Ending::App, agents, window, cx, move |window, cx| {
        close::quit(request, window, cx)
    });
}

/// Asks before a quit that leaves terminals running, unless the user turned the questions of
/// closing off.
fn quit_leaving_jobs(
    hosts: Entity<LocalHosts>,
    request: crate::quit::Request,
    window: &mut Window,
    cx: &mut App,
) {
    let running = hosts.read(cx).running(cx);
    window
        .spawn(cx, async move |cx| {
            let running = running.await;
            // A window closed meanwhile drops the request, which cancels this quit.
            let _ = cx.update(|window, cx| {
                let store = AppState::get(cx).store.read(cx);
                if running == 0 || !store.state.settings.confirm_close_running_agent {
                    quit_stopping_agents(request, window, cx)
                } else {
                    ask_about_jobs(hosts, running, request, window, cx)
                }
            });
        })
        .detach();
}

fn ask_about_jobs(
    hosts: Entity<LocalHosts>,
    running: usize,
    request: crate::quit::Request,
    window: &mut Window,
    cx: &mut App,
) {
    // Agents outside owners, such as pipeline steps, stop either way.
    let agents = all_running_agents(cx);
    let body = jobs_prompt(running, !agents.is_empty());
    let request = Rc::new(Cell::new(Some(request)));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (quit, stop, cancel) = (request.clone(), request.clone(), request.clone());
        let hosts = hosts.clone();
        destructive::choice(
            alert.confirm().title("Quit Hive?").description(
                v_flex()
                    .gap_3()
                    .child(body.clone())
                    .children(agents.iter().cloned()),
            ),
            // Each answer acts once the question has closed.
            ("Quit", move |window: &mut Window, cx: &mut App| {
                if let Some(request) = quit.take() {
                    window.defer(cx, move |window, cx| close::quit(request, window, cx));
                }
                true
            }),
            (
                "Stop All and Quit",
                move |window: &mut Window, cx: &mut App| {
                    let hosts = hosts.clone();
                    if let Some(request) = stop.take() {
                        window.defer(cx, move |window, cx| {
                            // Documents first: a quit cancelled there must stop nothing.
                            close::all(window, cx, move |window, cx| {
                                hosts.update(cx, |hosts, _| hosts.set_stop_on_quit(true));
                                close::quit(request, window, cx)
                            })
                        });
                    }
                    true
                },
            ),
            move |_, _| drop(cancel.take()),
        )
    });
}

fn jobs_prompt(running: usize, also_stops: bool) -> SharedString {
    let kept = if running == 1 {
        "1 terminal keeps running and is back when Hive opens again.".to_owned()
    } else {
        format!("{running} terminals keep running and are back when Hive opens again.")
    };
    if also_stops {
        format!("{kept} Quitting still stops these agents:").into()
    } else {
        kept.into()
    }
}

/// Whether a downloaded update waits for a quit that would stop agents Hive asks about.
pub(crate) fn asks_about_update(cx: &App) -> bool {
    AppState::get(cx).updates.read(cx).install_pending()
        && asks_before_stopping(&all_running_agents(cx), cx)
}

/// Restarts Hive into the update Sparkle holds ready, asking first about running agents
/// unless the user turned that question off.
pub(crate) fn install_update(window: &mut Window, cx: &mut App) {
    let agents = all_running_agents(cx);
    if !asks_before_stopping(&agents, cx) {
        window.defer(cx, restart);
        return;
    }
    let (title, body) = update_prompt(agents.len());
    window.open_alert_dialog(cx, move |alert, _, _| {
        destructive::choice(
            alert.confirm().title(title).description(
                v_flex()
                    .gap_3()
                    .child(body.clone())
                    .children(agents.iter().cloned()),
            ),
            // Each answer acts once the question has closed.
            (
                "Install When Agents Finish",
                |window: &mut Window, cx: &mut App| {
                    window.defer(cx, |_, cx| wait_for_agents(cx));
                    true
                },
            ),
            ("Restart Now", |window: &mut Window, cx: &mut App| {
                window.defer(cx, restart);
                true
            }),
            |_, _| {},
        )
    });
}

fn update_prompt(count: usize) -> (&'static str, SharedString) {
    let work = if count == 1 {
        "the agent's current work".to_string()
    } else {
        format!("the current work of all {count} agents")
    };
    (
        "Install the update now?",
        format!(
            "Restarting stops {work}. At the latest, the update installs the next time you quit."
        )
        .into(),
    )
}

fn wait_for_agents(cx: &mut App) {
    let updates = AppState::get(cx).updates.clone();
    updates.update(cx, |updates, cx| {
        updates.install_when_idle(
            |cx| AppState::get(cx).agents.read(cx).busy(Instant::now()),
            restart_when_free,
            cx,
        );
    });
}

/// Quits for the update; unsaved documents are still asked about.
fn restart(window: &mut Window, cx: &mut App) {
    let updates = AppState::get(cx).updates.clone();
    updates.update(cx, |updates, cx| updates.stop_waiting(cx));
    close::all(window, cx, |_, cx| crate::quit::approve(cx));
}

/// [`restart`] for the end of a wait, from whatever window there is. `false` while the user is
/// answering something: a quit, whose "yes" installs the update anyway, or a dialog, whose
/// input a restart would drop.
fn restart_when_free(cx: &mut App) -> bool {
    if crate::quit::pending() || dialog_open(cx) {
        return false;
    }
    match crate::dialog_window(cx) {
        Some(window) => window
            .update(cx, |_, window, cx| restart(window, cx))
            .is_ok(),
        // No window, so no unsaved document either: closing one asks about them.
        None => {
            crate::quit::approve(cx);
            true
        }
    }
}

fn dialog_open(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        // The dictation bar has no dialog layer to ask.
        .filter(|window| window.downcast::<gpui_kit::base::Root>().is_some())
        .any(|window| {
            window
                .update(cx, |_, window, cx| window.has_active_dialog(cx))
                .unwrap_or(false)
        })
}

#[cfg(test)]
mod tests {
    use gpui_kit as gpui;

    use super::{dialog_open, jobs_prompt, nothing_to_ask, update_prompt};

    #[test]
    fn the_quit_question_says_what_runs_on_and_what_stops() {
        assert_eq!(
            jobs_prompt(1, false),
            "1 terminal keeps running and is back when Hive opens again."
        );
        let both = jobs_prompt(3, true);
        assert!(both.starts_with("3 terminals keep running"), "{both}");
        assert!(both.ends_with("still stops these agents:"), "{both}");
    }

    #[gpui::test]
    fn an_open_dialog_is_seen_so_the_restart_can_wait_for_it(cx: &mut gpui::TestAppContext) {
        use crate::ui::destructive::testing;
        let cx = testing::window(cx);
        // Asked from outside any window, as the wait does.
        assert!(!gpui::TestAppContext::update(cx, dialog_open));
        testing::show(cx, |alert, _, _| alert.title("New worktree"));
        assert!(gpui::TestAppContext::update(cx, dialog_open));
    }

    #[test]
    fn the_update_question_counts_the_agents_it_would_stop() {
        let (_, one) = update_prompt(1);
        assert!(
            one.starts_with("Restarting stops the agent's current work."),
            "{one}"
        );
        let (_, three) = update_prompt(3);
        assert!(three.contains("all 3 agents"), "{three}");
    }

    #[test]
    fn a_window_closes_at_once_only_with_nothing_unsaved_and_no_agent_to_ask_about() {
        assert!(nothing_to_ask(false, false));
        assert!(!nothing_to_ask(true, false));
        assert!(
            !nothing_to_ask(false, true),
            "a running agent holds the window as an unsaved document does"
        );
        assert!(!nothing_to_ask(true, true));
    }
}

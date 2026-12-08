//! `hive agent start` and `run`: a named agent or command opens beside the pane that asked for
//! it, without taking the user's keyboard focus or switching what the user is looking at.
use super::*;
use crate::state::agents::{Program, SpawnRequest};
use crate::state::terminal_session::TerminalSession;
use crate::terminal::view::TerminalView;
use hive_core::agent::launch::Launch;

impl ProjectCenter {
    pub(in crate::ui::workspace) fn spawn_agent(
        &mut self,
        request: &SpawnRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TerminalSession> {
        self.prune(cx);
        let view = pane_view(&self.host, request, window, cx);
        let session = view.read(cx).session().clone();
        let focused = window.focused(cx);
        let caller = (!request.tab)
            .then(|| {
                self.terminals.iter().find_map(|panel| {
                    let pane = panel.read(cx).pane_of(request.caller, cx)?;
                    Some((panel.clone(), pane))
                })
            })
            .flatten();
        match caller {
            Some((panel, pane)) => {
                panel.update(cx, |panel, cx| {
                    panel.split_with(pane.clone(), view, Axis::Horizontal, window, cx);
                    // The caller stays the tab's active pane, as if nothing moved under it.
                    panel.focus_pane(pane, window, cx);
                });
                restore_focus(focused, window, cx);
            }
            None => {
                let panel = TerminalPanel::open_with_view(
                    &self.host,
                    view,
                    // Nobody at the keyboard asked for this tab. It takes the keyboard only
                    // from the tab it covers, and never from a hidden project or from a field
                    // the user is typing in elsewhere.
                    Reveal::Unprompted,
                    self.dock.downgrade(),
                    window,
                    cx,
                );
                self.add(panel_handle(panel.clone()), window, cx);
                self.terminals.push(panel);
                self.sync_alone(cx);
            }
        }
        session.update(cx, |session, cx| {
            session.set_name(Some(request.name.clone()), cx)
        });
        session
    }
}

fn pane_view(
    host: &Host,
    request: &SpawnRequest,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TerminalView> {
    let worktree = request.worktree.as_path();
    match &request.program {
        Program::Agent(kind) => cx.new(|cx| {
            let paths = (Some(worktree), Some(worktree));
            TerminalView::on_host(host, paths, Some(Launch::New(*kind)), true, window, cx)
        }),
        Program::Command(line) => {
            let session = cx.new(|cx| {
                TerminalSession::run(
                    worktree.to_owned(),
                    Some(worktree.to_owned()),
                    line.clone(),
                    cx,
                )
            });
            cx.new(|cx| TerminalView::with_session(session, Some(worktree), window, cx))
        }
    }
}

fn restore_focus(focused: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
    match focused {
        Some(handle) => handle.focus(window, cx),
        None => window.blur(cx),
    }
}

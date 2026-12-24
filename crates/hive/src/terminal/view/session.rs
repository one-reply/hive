//! Session subscriptions and in-place agent/shell handoff.
use super::*;

impl TerminalView {
    pub(super) fn subscribe_session(
        session: &Entity<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        vec![
            cx.observe(session, |_, _, cx| cx.notify()),
            cx.subscribe_in(session, window, |this, _, event, window, cx| match event {
                SessionEvent::TitleChanged => cx.emit(TerminalViewEvent::TitleChanged),
                SessionEvent::DirectoryChanged => cx.emit(TerminalViewEvent::DirectoryChanged),
                SessionEvent::Exited => {
                    let session = this.session.read(cx);
                    if this.shell_after_exit
                        && session.host.is_local()
                        && !session.opened_for_agents()
                    {
                        this.continue_in_shell(window, cx);
                    } else {
                        cx.emit(TerminalViewEvent::Exited);
                    }
                }
                SessionEvent::PasteFailed(error) => window.push_notification(
                    Notification::error(error.clone()).title("Could not paste"),
                    cx,
                ),
                SessionEvent::StartAgent(agent, placement) => {
                    cx.emit(TerminalViewEvent::StartAgent(*agent, *placement));
                }
                SessionEvent::LaunchFailed(error) => window.push_notification(
                    Notification::error(error.clone()).title("Could not start agent"),
                    cx,
                ),
                // As a pane restored without an owner does.
                SessionEvent::ResumedAnew => this.shell_after_exit = true,
                SessionEvent::NotHosted(error) => window.push_notification(
                    Notification::warning(error.clone())
                        .title("This terminal will close with Hive"),
                    cx,
                ),
            }),
        ]
    }

    pub(super) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.session.read(cx);
        let (remote, local) = (old.remote_pty.clone(), old.local_pty.clone());
        let host = old.host.clone();
        let directory = self.restore_directory(cx);
        let worktree = self.cwd.clone();
        let launched = old.launched_agent;
        let resume = old.resume.clone();
        let name = old.name.clone();
        let session = match (remote, local) {
            (Some(id), _) => {
                cx.new(|cx| TerminalSession::attach_remote(host, Some(directory), worktree, id, cx))
            }
            (None, Some(id)) => {
                let resume = resume.clone();
                cx.new(|cx| TerminalSession::attach_local(directory, worktree, id, resume, cx))
            }
            (None, None) => return,
        };
        session.update(cx, |session, _| {
            session.launched_agent = launched;
            session.resume = resume;
            session.name = name;
        });
        self.replace_session(session, window, cx);
    }

    /// Ends the jobs of this pane that run under owners, the hidden shell's included: the pane
    /// is being closed.
    pub(crate) fn stop_hosted(&self, cx: &App) {
        self.session.read(cx).stop_hosted(cx);
        if let Some(shell) = &self.shell {
            shell.read(cx).stop_hosted(cx);
        }
    }

    /// The shell an agent was launched over, while it is hidden.
    pub(crate) fn hidden_shell(&self) -> Option<&Entity<TerminalSession>> {
        self.shell.as_ref()
    }

    /// What a restored pane does when its program ends, and the shell it had hidden.
    pub(crate) fn restore_shell(
        &mut self,
        after_exit: bool,
        shell: Option<Entity<TerminalSession>>,
    ) {
        self.shell_after_exit = after_exit;
        self.shell = shell;
    }

    /// Replaces the ended agent with a shell in its last directory, keeping the tile in place.
    pub(super) fn continue_in_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shell_after_exit = false;
        let directory = self.restore_directory(cx);
        let worktree = self.cwd.clone();
        let focused = self.has_keyboard(window);
        let host = self.session.read(cx).host.clone();
        let alive = |shell: &Entity<TerminalSession>| {
            let session = shell.read(cx);
            !session.exited && !matches!(session.status, SessionStatus::Failed(_))
        };
        let session = match self.shell.take() {
            Some(shell) if alive(&shell) => shell,
            gone => {
                if let Some(shell) = gone {
                    shell.read(cx).stop_hosted(cx);
                }
                cx.new(|cx| {
                    let mut session =
                        TerminalSession::new(host, Some(directory), worktree, None, true, cx);
                    session.set_focused(focused);
                    session
                })
            }
        };
        self.session.read(cx).stop_hosted(cx);
        self.replace_session(session, window, cx);
    }

    pub(crate) fn start_agent(
        &mut self,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.restore_directory(cx);
        let worktree = self.cwd.clone();
        let host = self.session.read(cx).host.clone();
        let session = cx.new(|cx| {
            TerminalSession::new(host, Some(directory), worktree, Some(launch), true, cx)
        });
        if self.shell.is_none() {
            self.shell = Some(self.session.clone());
        } else {
            self.session.read(cx).stop_hosted(cx);
        }
        self.shell_after_exit = true;
        self.replace_session(session, window, cx);
    }

    fn replace_session(
        &mut self,
        session: Entity<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session
            .update(cx, |session, _| session.set_focused(false));
        session.update(cx, |session, _| {
            session.set_focused(self.has_keyboard(window));
            if let Some(grid) = self.grid {
                session.resize(grid.cols, grid.rows);
            }
        });
        self._session_subscriptions = Self::subscribe_session(&session, window, cx);
        self.session = session;
        // A composition begun for the program that left is not text for the one replacing it,
        // and the keys still down did not go down for it.
        self.marked_text = None;
        self.held_keys.clear();
        self.restart_cursor_blink(cx);
        self.stop_selection();
        self.scroll_remainder = 0.;
        cx.emit(TerminalViewEvent::TitleChanged);
        cx.emit(TerminalViewEvent::DirectoryChanged);
        cx.notify();
    }
}

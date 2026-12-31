//! A terminal's asynchronous startup, input and retained event subscription.
use gpui_kit::*;
use hive_core::host::Host;
use hive_core::terminal::{
    Point, ScrollModifiers, SearchQuery, SearchStep, SelectionType, Side, Terminal, TerminalSize,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use crate::app::AppState;
use hive_core::agent::{
    api, hooks,
    launch::{Launch, ResumeSession},
};

mod draft;
mod hosted;
mod inbox;
mod input;
mod launch;
mod source_link;
pub(crate) use draft::{AgentDraft, DraftStatus};
pub(crate) use inbox::{Message, Recipient};
use input::Input;
pub(crate) use launch::AgentPlacement;

pub(crate) enum SessionStatus {
    Starting,
    Ready(Terminal),
    Failed(String),
}

pub(crate) enum SessionEvent {
    TitleChanged,
    DirectoryChanged,
    Exited,
    PasteFailed(String),
    StartAgent(hive_core::agent::AgentKind, AgentPlacement),
    LaunchFailed(String),
    /// The job runs in the pane itself, so it ends with Hive; why no owner took it.
    NotHosted(String),
    /// A restored pane found its job gone and resumed the conversation in a new one.
    ResumedAnew,
}

pub(crate) struct TerminalSession {
    pub(crate) remote_pty: Option<hive_core::remote::pty::Id>,
    /// The job on this Mac that runs under its own PTY owner and outlives Hive.
    pub(crate) local_pty: Option<hive_core::local_pty::Id>,
    /// That job's process; the terminal runs the bridge to it.
    job: Option<u32>,
    pty_launch: std::sync::Arc<std::sync::Mutex<PtyLaunch>>,
    pub(crate) host: Host,
    pub(crate) status: SessionStatus,
    pub(crate) title: Option<String>,
    pub(crate) exited: bool,
    pub(crate) directory: Option<PathBuf>,
    worktree: Option<PathBuf>,
    /// Present only in pipeline PTYs and rotated on every launch, including resume.
    pub(super) report_grant: Option<api::ReportGrant>,
    /// The conversation this terminal's agent is running, kept so a restart can resume it.
    pub(crate) resume: Option<ResumeSession>,
    focused: bool,
    pub(crate) last_focused: Option<std::time::Instant>,
    /// When input was last sent into this terminal: keys, pastes, another agent's message.
    /// Unlike its [`Activity`](hive_core::terminal::Activity), a resize or a focus report is
    /// not input here.
    pub(crate) typed_at: Option<std::time::Instant>,
    pub(crate) launched_agent: Option<hive_core::agent::AgentKind>,
    pub(crate) agent_draft: Option<AgentDraft>,
    draft_task: Option<Task<()>>,
    /// The name `hive agent start` gave this pane; persisted with it.
    pub(crate) name: Option<String>,
    /// The terminal whose agent opened this pane with `hive agent start`; only it may close the
    /// pane. Kept for this run only: a saved layout is no proof of who opened a pane.
    pub(crate) opener: Option<EntityId>,
    /// Panes whose agents sent this pane a message in this run: an agent on an SSH host may
    /// answer them although they are not on its host.
    pub(crate) heard_from: Vec<EntityId>,
    /// The line `hive agent run` started this pane with; kept for this run only, so a restored
    /// layout reopens the pane as a plain shell and never reruns the command.
    pub(crate) command: Option<String>,
    /// Messages from other agents, delivered one at a time.
    inbox: VecDeque<inbox::Queued>,
    inbox_task: Option<Task<()>>,
    _start: Task<()>,
    _events: Option<Task<()>>,
    _directory: Option<Task<()>>,
    pending_input: VecDeque<Input>,
    paste_task: Option<Task<()>>,
    launch_task: Option<Task<()>>,
    /// Every byte written to the terminal, for tests of what a key or the input method sent.
    #[cfg(test)]
    pub(crate) written: Vec<u8>,
}

/// What a new terminal runs.
enum Start {
    /// The user's login shell.
    Shell,
    Agent(Launch),
    /// A `hive agent run` line for `/bin/sh -c`.
    Command(String),
}

/// A saved pane's PTY, to attach to instead of starting one.
enum Existing {
    Remote(hive_core::remote::pty::Id),
    /// A job under an owner on this Mac; when it is gone, the pane starts anew under its id.
    Local(hive_core::local_pty::Id),
}

/// What a pane sent to the owner of its PTY, on this Mac or over SSH.
#[derive(Default)]
enum PtyLaunch {
    #[default]
    Preparing,
    MayBeRunning,
    Stopped,
}

impl PtyLaunch {
    fn stop(&mut self, stop_remote: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if matches!(self, Self::MayBeRunning) {
            stop_remote()?;
        }
        *self = Self::Stopped;
        Ok(())
    }
}

impl EventEmitter<SessionEvent> for TerminalSession {}

impl TerminalSession {
    #[cfg(test)]
    pub(crate) fn for_test(terminal: Terminal) -> Self {
        Self::with_status_for_test(SessionStatus::Ready(terminal))
    }

    /// A session whose shell has not started: for tests of what surrounds a terminal, which
    /// then need no process.
    #[cfg(test)]
    pub(crate) fn starting_for_test() -> Self {
        Self::with_status_for_test(SessionStatus::Starting)
    }

    #[cfg(test)]
    fn with_status_for_test(status: SessionStatus) -> Self {
        Self {
            local_pty: None,
            job: None,
            pty_launch: Default::default(),
            remote_pty: None,
            host: Host::Local,
            status,
            title: None,
            exited: false,
            directory: None,
            worktree: None,
            resume: None,
            report_grant: None,
            focused: false,
            last_focused: None,
            typed_at: None,
            launched_agent: None,
            agent_draft: None,
            draft_task: None,
            name: None,
            opener: None,
            heard_from: Vec::new(),
            command: None,
            inbox: VecDeque::new(),
            inbox_task: None,
            _start: Task::ready(()),
            _events: None,
            _directory: None,
            pending_input: VecDeque::new(),
            paste_task: None,
            launch_task: None,
            #[cfg(test)]
            written: Vec::new(),
        }
    }

    pub(crate) fn new(
        host: Host,
        cwd: Option<PathBuf>,
        worktree: Option<PathBuf>,
        launch: Option<Launch>,
        connect: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = launch.map_or(Start::Shell, Start::Agent);
        Self::open(host, cwd, worktree, start, connect, None, cx)
    }

    /// A local pane that runs `line` with `/bin/sh -c` in the user's login environment.
    pub(crate) fn run(
        cwd: PathBuf,
        worktree: Option<PathBuf>,
        line: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = Start::Command(line.clone());
        let mut session = Self::open(Host::Local, Some(cwd), worktree, start, true, None, cx);
        session.command = Some(line);
        session
    }

    /// Restore a known PTY by identity. A failed attach must never replay a command.
    pub(crate) fn attach_remote(
        host: Host,
        cwd: Option<PathBuf>,
        worktree: Option<PathBuf>,
        id: hive_core::remote::pty::Id,
        cx: &mut Context<Self>,
    ) -> Self {
        let existing = Some(Existing::Remote(id));
        Self::open(host, cwd, worktree, Start::Shell, true, existing, cx)
    }

    fn open(
        host: Host,
        cwd: Option<PathBuf>,
        worktree: Option<PathBuf>,
        start: Start,
        connect: bool,
        existing: Option<Existing>,
        cx: &mut Context<Self>,
    ) -> Self {
        let restoring = existing.is_some();
        let (existing_remote, existing_local) = match existing {
            Some(Existing::Remote(id)) => (Some(id), None),
            Some(Existing::Local(id)) => (None, Some(id)),
            None => (None, None),
        };
        let remote_pty = if host.is_local() {
            None
        } else {
            existing_remote.or_else(|| Some(hive_core::remote::pty::Id::fresh()))
        };
        let remote_identity = remote_pty.clone();
        let pty_launch = std::sync::Arc::new(std::sync::Mutex::new(if restoring {
            PtyLaunch::MayBeRunning
        } else {
            PtyLaunch::Preparing
        }));
        let launch_gate = pty_launch.clone();
        let checkpoint = remote_identity
            .as_ref()
            .filter(|_| connect && !restoring)
            .map(|id| {
                AppState::get(cx)
                    .store
                    .read(cx)
                    .remote_pty_checkpoint(&host, id)
            });
        let terminals = AppState::get(cx).terminals.clone();
        let directory = cwd.clone();
        let endpoint = AppState::get(cx).agents.read(cx).endpoint();
        let (launch, command_line) = match start {
            Start::Shell => (None, None),
            Start::Agent(launch) => (Some(launch.with_known_session()), None),
            Start::Command(line) => (None, Some(line)),
        };
        let pipeline = matches!(launch, Some(Launch::Pipeline(_)));
        // Pipeline steps and `hive agent run` lines end with Hive: it schedules the former and
        // reads the latter's exit code.
        let local = AppState::get(cx)
            .local_hosts
            .as_ref()
            .filter(|_| host.is_local())
            .map(|hosts| hosts.read(cx))
            .and_then(|hosts| {
                let keeps = hosts.keeps_new() && !pipeline && command_line.is_none();
                let id = existing_local.or_else(|| keeps.then(hive_core::local_pty::Id::fresh))?;
                Some((hosts.hosts().clone(), id))
            });
        let local_pty = local.as_ref().map(|(_, id)| id.clone());
        // Hooks and `hive agent` name the pane by it; a hosted one keeps it across runs.
        let address = local_pty
            .as_ref()
            .map_or_else(|| cx.entity_id().as_u64(), hive_core::local_pty::address);
        let launched_agent = launch.as_ref().map(Launch::agent);
        let unsent = launch.as_ref().and_then(Launch::task).map(str::to_owned);
        let resume = launch.as_ref().and_then(Launch::session).cloned();
        let remote_host = host.clone();
        let owning_worktree = worktree.clone();
        let open = async move {
            if !connect {
                return Err(
                    "SSH session is disconnected. Open a new SSH session to continue.".to_owned(),
                );
            }
            let Some(starting) = terminals.begin() else {
                return Err("Hive is shutting down".to_owned());
            };
            let report_grant = if pipeline {
                if endpoint
                    .as_ref()
                    .and_then(|endpoint| endpoint.api.as_ref())
                    .is_none()
                {
                    return Err(
                        "Pipeline reporting is unavailable. Reopen Hive before retrying this step."
                            .to_owned(),
                    );
                }
                Some(
                    api::ReportGrant::generate()
                        .map_err(|e| format!("Could not prepare pipeline reporting: {e}"))?,
                )
            } else {
                None
            };
            if command_line.is_some() && remote_identity.is_some() {
                return Err("Command panes run on this Mac only".to_owned());
            }
            let mut attached = false;
            let result = if let Some(id) = remote_identity {
                use hive_core::remote::pty;
                let cancel = hive_core::command::Cancellation::default();
                let mut launch_state = launch_gate.lock().unwrap_or_else(|e| e.into_inner());
                if matches!(*launch_state, PtyLaunch::Stopped) {
                    return Err("Remote terminal was stopped before launch.".into());
                }
                if restoring {
                    if !pty::running(&remote_host, &id, &cancel)? {
                        return Ok(None);
                    }
                } else {
                    let directory = cwd.as_deref().ok_or("Choose a remote directory")?;
                    let program = launch
                        .as_ref()
                        .map(|launch| launch.remote_arguments(&remote_host))
                        .transpose()
                        .map_err(|e| e.to_string())?;
                    let args: Vec<_> = program
                        .as_ref()
                        .into_iter()
                        .flat_map(|(_, args)| args.iter().map(String::as_str))
                        .collect();
                    *launch_state = PtyLaunch::MayBeRunning;
                    pty::start(
                        &remote_host,
                        &id,
                        directory,
                        owning_worktree.as_deref().unwrap_or(directory),
                        program.as_ref().map(|(name, _)| (*name, args.as_slice())),
                        &cancel,
                    )
                    .map_err(|error| {
                        format!("{error}. Reconnect to check whether the remote terminal started.")
                    })?;
                }
                attached = restoring;
                let command = pty::attach(&remote_host, &id).map_err(|e| e.to_string())?;
                hosted::Started::direct(command, cwd.as_deref(), TerminalSize::new(80, 24))
            } else {
                let mut launch_state = launch_gate.lock().unwrap_or_else(|e| e.into_inner());
                if matches!(*launch_state, PtyLaunch::Stopped) {
                    return Err("Terminal was closed before launch.".into());
                }
                // A job that outlived the last Hive is shown as it is, whatever the pane
                // launches otherwise.
                let running = match &local {
                    Some((hosts, id)) if restoring => hosted::attach(hosts, id, cwd.as_deref())?,
                    _ => None,
                };
                if let Some(started) = running {
                    attached = true;
                    Ok(started)
                } else {
                    let executable = std::env::current_exe()
                        .inspect_err(
                            |error| tracing::warn!(%error, "hooks and hive agent need the app path"),
                        )
                        .ok();
                    let mut command = match (launch, &command_line) {
                        (None, Some(line)) => {
                            Host::Local.command("/bin/sh", &["-c", line], cwd.as_deref())
                        }
                        (Some(launch), _) => {
                            let settings = endpoint.as_ref().zip(executable.as_ref()).map(
                                |(endpoint, executable)| {
                                    hooks::settings(executable, &endpoint.hooks, address)
                                },
                            );
                            launch
                                .command(
                                    cwd.as_deref()
                                        .ok_or("Choose a worktree before starting an agent")?,
                                    settings.as_deref(),
                                )
                                .map_err(|error| error.to_string())?
                        }
                        (None, None) => Terminal::shell_command(cwd.as_deref())
                            .map_err(|error| error.to_string())?,
                    };
                    api::clear_environment(&mut command);
                    if let Some(grant) = &report_grant {
                        grant.attach(&mut command);
                    }
                    if let (Some(endpoint), Some(executable)) = (&endpoint, &executable)
                        && let Some(socket) = &endpoint.api
                    {
                        api::environment(
                            &mut command,
                            socket,
                            address,
                            endpoint.launcher.as_deref(),
                            executable,
                        );
                        if let Some(agent) = launched_agent {
                            api::mcp_config::attach(
                                &mut command,
                                agent,
                                socket,
                                address,
                                executable,
                            )
                            .map_err(|error| format!("Could not configure Hive tools: {error}"))?;
                        }
                    }
                    match &local {
                        Some((hosts, id)) => {
                            *launch_state = PtyLaunch::MayBeRunning;
                            hosted::start(hosts, id, command, cwd.as_deref())
                        }
                        None => hosted::Started::direct(
                            command,
                            cwd.as_deref(),
                            TerminalSize::new(80, 24),
                        ),
                    }
                }
            };
            if let Ok(started) = &result {
                starting.register(&started.terminal);
            }
            result.map(|started| Some((started, attached, report_grant)))
        };
        let registered_worktree = worktree.clone();
        let start = cx.spawn(async move |this, cx| {
            if let Some(checkpoint) = checkpoint
                && let Err(error) = checkpoint.recv().await
                    .unwrap_or_else(|_| Err("Workspace writer stopped".into()))
            {
                let _ = this.update(cx, |this, cx| {
                    tracing::warn!(%error, "could not save remote terminal before start");
                    this.remote_pty = None;
                    this.exited = true;
                    this.status = SessionStatus::Failed(format!(
                        "Could not save this terminal for reconnect. {error}"
                    ));
                    cx.emit(SessionEvent::DirectoryChanged);
                    cx.notify();
                });
                return;
            }
            let result = cx.background_executor().spawn(open).await;
            // If the view closed while spawning, dropping the result closes the late PTY.
            let _ = this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(None) => {
                        this.remote_pty = None;
                        this.exited = true;
                        SessionStatus::Failed("The remote terminal has ended. Open a new SSH session to continue.".into())
                    }
                    Ok(Some((started, attached, grant))) => {
                        let hosted::Started { mut terminal, job, unhosted } = started;
                        this.report_grant = grant;
                        this.job = job;
                        // What a saved pane says of its agent holds for the job found running.
                        if restoring && !attached {
                            this.launched_agent = launched_agent;
                            if launched_agent.is_some() {
                                cx.emit(SessionEvent::ResumedAnew);
                            }
                        }
                        if let Some(reason) = unhosted {
                            this.local_pty = None;
                            cx.emit(SessionEvent::DirectoryChanged);
                            cx.emit(SessionEvent::NotHosted(reason));
                        }
                        if this.host.is_local() {
                            this.watch_directory(job.unwrap_or_else(|| terminal.shell_pid()), cx);
                        }
                        terminal.set_focused(this.focused);
                        if let Some(worktree) = &registered_worktree {
                            let session = cx.entity();
                            AppState::get(cx).agents.clone().update(cx, |agents, _| {
                                agents.watch(&session, &this.host, this.launched_agent, worktree, &terminal);
                                agents.identify(session.entity_id(), address, job);
                            });
                        }
                        if let Some(events) = terminal.events() {
                            this._events = Some(cx.spawn(async move |this, cx| {
                                // No throttle: `notify` only marks the window dirty and GPUI
                                // draws once per display refresh, so a burst still costs one
                                // frame per refresh, and the bounded(1) channel hands each
                                // `recv` the latest state.
                                while let Ok(update) = events.recv().await {
                                    if update.exited() && Self::lost_bridge(&this, cx).await {
                                        break;
                                    }
                                    let alive = this.update(cx, |this, cx| {
                                        this.copy_from_program(cx);
                                        if this.title.as_deref() != update.title() {
                                            this.title = update.title().map(str::to_owned);
                                            cx.emit(SessionEvent::TitleChanged);
                                        }
                                        if update.exited() && !this.exited {
                                            this.exited = true;
                                            this.pending_input.clear();
                                            this.paste_task = None;
                                            this.draft_task = None;
                                            this.fail_inbox(cx);
                                            cx.emit(SessionEvent::Exited);
                                        }
                                        cx.notify();
                                        !this.exited
                                    });
                                    if !matches!(alive, Ok(true)) {
                                        break;
                                    }
                                }
                            }));
                        }
                        SessionStatus::Ready(terminal)
                    }
                    Err(mut error) => {
                        // Nothing was sent to an owner: there is no job to reconnect or stop.
                        // A held gate is a stop under way, which only a sent job has.
                        let unsent_to_owner = this
                            .pty_launch
                            .try_lock()
                            .is_ok_and(|gate| matches!(*gate, PtyLaunch::Preparing));
                        if unsent_to_owner && this.local_pty.take().is_some() {
                            cx.emit(SessionEvent::DirectoryChanged);
                        }
                        tracing::error!(directory = ?this.directory, %error, "failed to start terminal");
                        // A start that fails must not lose what the user typed for the agent.
                        if let Some(task) = unsent {
                            cx.write_to_clipboard(ClipboardItem::new_string(task));
                            error = format!(
                                "{}. The task is on the clipboard.",
                                error.trim_end_matches('.')
                            );
                        }
                        SessionStatus::Failed(error)
                    },
                };
                cx.notify();
            });
        });
        Self {
            remote_pty,
            local_pty,
            job: None,
            pty_launch,
            host,
            status: SessionStatus::Starting,
            title: None,
            exited: !connect,
            directory,
            worktree,
            resume,
            report_grant: None,
            focused: false,
            last_focused: None,
            typed_at: None,
            launched_agent,
            agent_draft: None,
            draft_task: None,
            name: None,
            opener: None,
            heard_from: Vec::new(),
            command: None,
            inbox: VecDeque::new(),
            inbox_task: None,
            _start: start,
            _events: None,
            _directory: None,
            pending_input: VecDeque::new(),
            paste_task: None,
            launch_task: None,
            #[cfg(test)]
            written: Vec::new(),
        }
    }

    /// Records the conversation the agent runs now, or that none runs; persisted with the tile.
    pub(crate) fn set_resume(&mut self, resume: Option<ResumeSession>, cx: &mut Context<Self>) {
        if self.resume != resume {
            self.resume = resume;
            cx.emit(SessionEvent::DirectoryChanged);
        }
    }

    /// A named pane opened for an agent or a `hive agent run` command has only that program's
    /// scrollback. A restored named shell may contain the user's own output.
    pub(crate) fn opened_for_agents(&self) -> bool {
        self.name.is_some() && (self.launched_agent.is_some() || self.command.is_some())
    }

    /// The exit code of a finished `hive agent run` command: `Some(None)` when a signal ended
    /// it, `None` while it runs or until its process is reaped.
    pub(crate) fn command_exit(&self) -> Option<Option<i32>> {
        let SessionStatus::Ready(terminal) = &self.status else {
            return None;
        };
        let control = terminal.control();
        (self.exited && control.is_closed()).then(|| control.exit_code())
    }

    /// Names the pane for `hive agent`; persisted with the tile like its conversation.
    pub(crate) fn set_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.name != name {
            self.name = name;
            cx.emit(SessionEvent::DirectoryChanged);
            cx.notify();
        }
    }

    fn watch_directory(&mut self, pid: u32, cx: &mut Context<Self>) {
        // shortcut: sampled each second; use shell directory events if immediate cd-and-quit must be exact.
        self._directory = Some(cx.spawn(async move |this, cx| {
            let mut reported = false;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if !matches!(this.update(cx, |this, _| !this.exited), Ok(true)) {
                    break;
                }
                let directory = cx
                    .background_executor()
                    .spawn(async move { hive_core::terminal::working_directory(pid) })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if this.exited {
                            return;
                        }
                        match directory {
                            Ok(directory) => {
                                reported = false;
                                if this.directory.as_ref() != Some(&directory) {
                                    this.directory = Some(directory);
                                    cx.emit(SessionEvent::DirectoryChanged);
                                }
                            }
                            Err(error) if !reported => {
                                tracing::warn!(%error, "keeping last known terminal directory");
                                reported = true;
                            }
                            Err(_) => {}
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn detach_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_pty.is_some()
            && let Some(terminal) = self.terminal()
        {
            terminal.control().shutdown();
            self.pending_input.clear();
            self.paste_task = None;
            self.fail_inbox(cx);
            self.exited = true;
            cx.emit(SessionEvent::Exited);
            cx.notify();
        }
    }

    pub(crate) fn stop_remote(&self, cx: &App) -> Option<Task<Result<(), String>>> {
        let id = self.remote_pty.clone()?;
        let host = self.host.clone();
        let gate = self.pty_launch.clone();
        Some(cx.background_executor().spawn(async move {
            let mut launch = gate.lock().unwrap_or_else(|e| e.into_inner());
            launch.stop(|| hive_core::remote::pty::stop(&host, &id, &Default::default()))
        }))
    }

    /// Release a pipeline's process even if an open card still displays its scrollback.
    pub(crate) fn stop_pipeline(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, SessionStatus::Starting) {
            self._start = Task::ready(());
            self.status = SessionStatus::Failed("Pipeline stopped before launch completed.".into());
        }
        if let Some(terminal) = self.terminal() {
            terminal.control().shutdown();
        }
        self.exited = true;
        self.fail_inbox(cx);
        cx.notify();
    }

    pub(crate) fn terminal(&self) -> Option<&Terminal> {
        match &self.status {
            SessionStatus::Ready(terminal) => Some(terminal),
            _ => None,
        }
    }

    pub(crate) fn set_focused(&mut self, focused: bool) {
        if focused && !self.focused {
            self.last_focused = Some(std::time::Instant::now());
        }
        self.focused = focused;
        if let Some(terminal) = self.terminal() {
            terminal.set_focused(focused);
        }
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) {
        if let SessionStatus::Ready(terminal) = &mut self.status {
            terminal.resize(TerminalSize::new(cols, rows));
        }
    }

    pub(crate) fn scroll_wheel(
        &mut self,
        lines: i32,
        point: Point<usize>,
        modifiers: ScrollModifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(terminal) = self.terminal() else {
            return;
        };
        match terminal.scroll_wheel(lines, point, modifiers) {
            Some(bytes) => self.write_input(bytes, cx),
            // History moved locally: draw on the next frame instead of waiting for the
            // throttled terminal event, so the wheel tracks the display's refresh rate.
            None => cx.notify(),
        }
    }

    /// Selects and scrolls to the match `step` leads to, keeping it out of the `covered` rows
    /// at the top; `false` when there is none.
    pub(crate) fn search(
        &mut self,
        query: &SearchQuery,
        step: SearchStep,
        covered: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(terminal) = self.terminal() else {
            return false;
        };
        let found = terminal.search(query, step, covered);
        cx.notify();
        found
    }

    pub(crate) fn start_selection(
        &mut self,
        point: Point<usize>,
        side: Side,
        kind: SelectionType,
        cx: &mut Context<Self>,
    ) {
        if let Some(terminal) = self.terminal() {
            terminal.start_selection(point, side, kind);
            cx.notify();
        }
    }

    pub(crate) fn update_selection(
        &mut self,
        point: Point<usize>,
        side: Side,
        cx: &mut Context<Self>,
    ) {
        if let Some(terminal) = self.terminal() {
            terminal.update_selection(point, side);
            cx.notify();
        }
    }

    pub(crate) fn scroll_selection(
        &mut self,
        lines: i32,
        point: Point<usize>,
        side: Side,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.exited {
            return false;
        }
        if let Some(terminal) = self.terminal()
            && let Some(bytes) = terminal.selection_scroll_input(lines, point)
        {
            // Wheel reports must not clear the drag selection or jump to the bottom.
            terminal.write(bytes);
            return true;
        }
        let changed = self
            .terminal()
            .is_some_and(|terminal| terminal.scroll_selection(lines, point, side));
        if changed {
            cx.notify();
        }
        changed
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.terminal().and_then(Terminal::selected_text).is_some()
    }

    pub(crate) fn copy(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.terminal().and_then(Terminal::selected_text) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Puts on the system clipboard what the program asked to copy (OSC 52): how Claude Code
    /// and tmux copy on the far side of an SSH connection.
    fn copy_from_program(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.terminal().and_then(Terminal::take_clipboard) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Host, Input, PtyLaunch, Terminal, TerminalSession, TerminalSize};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext};

    #[test]
    fn closing_a_pending_pane_needs_no_ssh_but_an_unconfirmed_stop_is_retried() {
        let mut pending = PtyLaunch::Preparing;
        pending
            .stop(|| panic!("unsent launch cannot be running"))
            .unwrap();
        assert!(matches!(pending, PtyLaunch::Stopped));

        let mut started = PtyLaunch::MayBeRunning;
        assert!(started.stop(|| Err("offline".into())).is_err());
        assert!(matches!(started, PtyLaunch::MayBeRunning));
        started.stop(|| Ok(())).unwrap();
        started
            .stop(|| panic!("stop was already confirmed"))
            .unwrap();
    }

    #[gpui::test]
    fn text_a_program_copies_reaches_the_system_clipboard(cx: &mut TestAppContext) {
        use alacritty_terminal::vte::ansi::Processor;
        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let mut parser: Processor = Processor::new();
        // "привіт" for the clipboard, then a request to read it back.
        parser.advance(
            &mut *terminal.term().lock(),
            b"\x1b]52;c;0L/RgNC40LLRltGC\x07\x1b]52;c;?\x07",
        );
        let session = cx.new(|_| TerminalSession::for_test(terminal));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
        session.update(cx, |session, cx| session.copy_from_program(cx));
        let copied =
            |cx: &mut TestAppContext| cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied(cx).as_deref(), Some("привіт"));

        // Nothing new from the program leaves the clipboard alone.
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
        session.update(cx, |session, cx| session.copy_from_program(cx));
        assert_eq!(copied(cx).as_deref(), Some("kept"));
    }

    #[gpui::test]
    fn disconnect_discards_pending_input_and_preserves_remote_identity(cx: &mut TestAppContext) {
        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let session = cx.new(|_| TerminalSession::for_test(terminal));
        session.update(cx, |session, cx| {
            session
                .pending_input
                .push_back(Input::Bytes(b"run\n".to_vec()));
            session.detach_remote(cx);
            assert!(!session.exited);
            assert_eq!(session.pending_input.len(), 1);

            let id = hive_core::remote::pty::Id::fresh();
            session.host = Host::Ssh {
                target: "fixture".into(),
            };
            session.remote_pty = Some(id.clone());
            session.detach_remote(cx);
            assert!(session.exited);
            assert!(session.pending_input.is_empty());
            assert_eq!(session.remote_pty, Some(id));
        });
    }
}

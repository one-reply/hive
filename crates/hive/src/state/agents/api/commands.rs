//! `hive agent run`: an agent starts a command (a dev server, a test watcher) in a named pane
//! beside it, reads its output, waits for a line or its exit, and closes it. The pane is never
//! an agent's: `send` and `interrupt` answer `no_agent`, and it never becomes a shell.
use super::*;
use hive_core::agent::api::{CommandInfo, CommandState};

/// Terminal lines `wait --for` searches each tick: output printed before the call counts.
const WATCH_LINES: usize = 1_000;
/// Longest text `wait --for` looks for.
const WATCH_TEXT_LIMIT: usize = 1_024;

/// A `run` whose pane the workspace is opening.
pub(in crate::state::agents) struct Running {
    name: String,
    parent: EntityId,
    session: Option<WeakEntity<TerminalSession>>,
    deadline: Instant,
    reply: Incoming,
}

/// A `wait` on a command pane: until its output shows `text`, or its command exits.
pub(in crate::state::agents) struct Watching {
    session: EntityId,
    text: Option<String>,
    deadline: Instant,
    reply: Incoming,
}

/// What a kept `wait` on a command pane needs next.
#[derive(Debug, PartialEq)]
enum Watch {
    Keep,
    Matched,
    Exited,
    ExitedWithout,
    Closed,
    Expired,
}

impl Running {
    pub(super) fn is_named(&self, name: &str) -> bool {
        self.name == name
    }
}

impl Agents {
    pub(super) fn run(
        &mut self,
        from: Option<u64>,
        name: String,
        line: String,
        tab: bool,
        incoming: Incoming,
        cx: &mut Context<Self>,
    ) {
        match self.open_command(from, &name, &line, tab, cx) {
            Ok(parent) => self.runs.push(Running {
                name,
                parent,
                session: None,
                deadline: deadline(None, protocol::START_TIMEOUT),
                reply: incoming,
            }),
            Err(error) => incoming.reply(Outcome::Error(error)),
        }
    }

    fn open_command(
        &mut self,
        from: Option<u64>,
        name: &str,
        line: &str,
        tab: bool,
        cx: &mut Context<Self>,
    ) -> Result<EntityId, ApiError> {
        self.sender(from, cx)?;
        check_run(name, line, self.name_taken(name, cx))?;
        let caller = self
            .watched
            .iter()
            .find(|watched| Some(watched.address) == from)
            .ok_or_else(caller_unknown)?;
        if !caller.probe.host.is_local() {
            return Err(ApiError::new(
                ErrorCode::Unsupported,
                "Command panes run on this Mac only",
            ));
        }
        cx.emit(AgentsEvent::Spawn(SpawnRequest {
            caller: caller.id,
            host: Host::Local,
            worktree: caller.probe.worktree.clone(),
            program: Program::Command(line.to_owned()),
            name: name.to_owned(),
            tab,
        }));
        Ok(caller.id)
    }

    /// The workspace opened the pane of a `run`; `false` when no `run` waits for `name`.
    pub(super) fn command_started(
        &mut self,
        name: &str,
        session: &Result<Entity<TerminalSession>, String>,
        cx: &mut App,
    ) -> bool {
        let Some(index) = self.runs.iter().position(|run| run.name == name) else {
            return false;
        };
        match session {
            Ok(session) => {
                let run = &mut self.runs[index];
                session.update(cx, |session, _| session.opener = Some(run.parent));
                // Keep the name reserved until the PTY starts and watch registers it.
                run.session = Some(session.downgrade());
            }
            Err(error) => self
                .runs
                .remove(index)
                .reply
                .reply(Outcome::Error(ApiError::new(
                    ErrorCode::Unavailable,
                    error.clone(),
                ))),
        }
        true
    }

    fn run_result(&self, run: &Running, cx: &App) -> Option<Result<Response, ApiError>> {
        let Some(session) = run.session.as_ref()?.upgrade() else {
            return Some(Err(ApiError::new(
                ErrorCode::AgentGone,
                "The command's pane was closed",
            )));
        };
        match &session.read(cx).status {
            SessionStatus::Starting => None,
            SessionStatus::Failed(error) => {
                Some(Err(ApiError::new(ErrorCode::Unavailable, error.clone())))
            }
            SessionStatus::Ready(_) => self
                .command_info(session.entity_id(), cx)
                .map(|command| Ok(Response::Command { command })),
        }
    }

    /// Every open command pane, in terminal order.
    pub(super) fn commands(&self, cx: &App) -> Vec<CommandInfo> {
        self.watched
            .iter()
            .filter_map(|watched| self.command_info(watched.id, cx))
            .collect()
    }

    fn command_info(&self, id: EntityId, cx: &App) -> Option<CommandInfo> {
        let watched = self.watched.iter().find(|watched| watched.id == id)?;
        let session = watched.session.upgrade()?;
        let session = session.read(cx);
        Some(CommandInfo {
            id: id.as_u64(),
            name: session.name.clone()?,
            command: session.command.clone()?,
            worktree: watched.probe.worktree.clone(),
            state: match session.command_exit() {
                None => CommandState::Running,
                Some(code) => CommandState::Exited { code },
            },
        })
    }

    /// The command pane `target` names, if it is one.
    pub(super) fn command_pane(&self, target: &Address, cx: &App) -> Option<EntityId> {
        let found = self.find_pane(target, cx).ok()?;
        found.session.read(cx).command.is_some().then_some(found.id)
    }

    /// `wait` on a command pane, or `wait --for`: kept until the tick settles it.
    pub(super) fn watch_command(
        &mut self,
        target: &Address,
        text: Option<String>,
        timeout_ms: Option<u64>,
        incoming: Incoming,
        cx: &App,
    ) {
        let checked = check_watch(text.as_deref()).and_then(|()| {
            self.command_pane(target, cx).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    format!(
                        "{target} is not a pane opened with hive agent run; \
                         wait without --for waits for an agent's turn"
                    ),
                )
            })
        });
        match checked {
            Ok(session) => self.watches.push(Watching {
                session,
                text,
                deadline: deadline(timeout_ms, protocol::WAIT_TIMEOUT),
                reply: incoming,
            }),
            Err(error) => incoming.reply(Outcome::Error(error)),
        }
    }

    pub(super) fn settle_commands(&mut self, now: Instant, cx: &App) {
        for run in std::mem::take(&mut self.runs) {
            if let Some(answer) = self.run_result(&run, cx) {
                run.reply.reply(outcome(answer));
            } else if now < run.deadline {
                self.runs.push(run);
            } else {
                run.reply.reply(Outcome::Error(ApiError::new(
                    ErrorCode::Timeout,
                    format!("The pane of {} did not open in time", run.name),
                )));
            }
        }
        let mut snapshots = HashMap::new();
        for watch in std::mem::take(&mut self.watches) {
            if watch.reply.is_abandoned() {
                continue;
            }
            let info = self.command_info(watch.session, cx);
            let shown = |text: &str| {
                snapshots
                    .entry(watch.session)
                    .or_insert_with(|| {
                        self.live_terminal(watch.session, cx)
                            .map(|terminal| terminal.last_lines(WATCH_LINES))
                    })
                    .as_ref()
                    .is_some_and(|lines| lines.contains(text))
            };
            let verdict = settle_watch(
                info.as_ref().map(|info| info.state),
                watch.text.as_deref().is_some_and(shown),
                watch.text.is_some(),
                now >= watch.deadline,
            );
            let name = info
                .as_ref()
                .map_or_else(String::new, |info| info.name.clone());
            let answer = match verdict {
                Watch::Keep => {
                    self.watches.push(watch);
                    continue;
                }
                Watch::Matched | Watch::Exited => info
                    .map(|command| Response::Command { command })
                    .ok_or_else(|| ApiError::new(ErrorCode::AgentGone, "The pane was closed")),
                Watch::ExitedWithout => Err(ApiError::new(
                    ErrorCode::AgentGone,
                    format!(
                        "{name} exited before printing the text; read it with hive agent read {name}"
                    ),
                )),
                Watch::Closed => Err(ApiError::new(
                    ErrorCode::AgentGone,
                    "The command's pane was closed",
                )),
                Watch::Expired => Err(ApiError::new(
                    ErrorCode::Timeout,
                    format!("{name} is still running"),
                )),
            };
            watch.reply.reply(outcome(answer));
        }
    }

    fn live_terminal<'a>(&self, id: EntityId, cx: &'a App) -> Option<&'a Terminal> {
        let watched = self.watched.iter().find(|watched| watched.id == id)?;
        let session = watched.session.upgrade()?;
        let SessionStatus::Ready(terminal) = &session.read(cx).status else {
            return None;
        };
        Some(terminal)
    }
}

fn check_run(name: &str, line: &str, taken: bool) -> Result<(), ApiError> {
    if !protocol::valid_name(name) {
        return Err(ApiError::new(
            ErrorCode::InvalidName,
            format!("{name:?} is not a valid pane name"),
        ));
    }
    if line.trim().is_empty() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "Give the command to run",
        ));
    }
    if taken {
        return Err(ApiError::new(
            ErrorCode::NameTaken,
            format!("A pane is already named {name}; choose another name"),
        ));
    }
    Ok(())
}

fn check_watch(text: Option<&str>) -> Result<(), ApiError> {
    match text {
        Some(text) if text.is_empty() || text.contains('\n') || text.len() > WATCH_TEXT_LIMIT => {
            Err(ApiError::new(
                ErrorCode::InvalidRequest,
                format!("--for takes one line of text, at most {WATCH_TEXT_LIMIT} bytes"),
            ))
        }
        _ => Ok(()),
    }
}

/// `state` is `None` once the pane is gone. A match wins over an exit seen in the same tick.
fn settle_watch(state: Option<CommandState>, matched: bool, looking: bool, expired: bool) -> Watch {
    match state {
        None => Watch::Closed,
        Some(_) if matched => Watch::Matched,
        Some(CommandState::Exited { .. }) if looking => Watch::ExitedWithout,
        Some(CommandState::Exited { .. }) => Watch::Exited,
        Some(CommandState::Running) if expired => Watch::Expired,
        Some(CommandState::Running) => Watch::Keep,
    }
}

#[cfg(test)]
mod tests;

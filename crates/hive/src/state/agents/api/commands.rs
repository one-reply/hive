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
    command: String,
    worktree: PathBuf,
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
            Ok((parent, worktree)) => self.runs.push(Running {
                name,
                parent,
                command: line,
                worktree,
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
    ) -> Result<(EntityId, PathBuf), ApiError> {
        self.sender(from, cx)?;
        check_run(name, line, self.name_taken(name, cx))?;
        let caller = self
            .watched
            .iter()
            .find(|watched| Some(watched.id.as_u64()) == from)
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
        Ok((caller.id, caller.probe.worktree.clone()))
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
        let run = self.runs.remove(index);
        let answer = match session {
            Ok(session) => {
                session.update(cx, |session, _| session.opener = Some(run.parent));
                Ok(Response::Command {
                    command: CommandInfo {
                        id: session.entity_id().as_u64(),
                        name: run.name,
                        command: run.command,
                        worktree: run.worktree,
                        state: CommandState::Running,
                    },
                })
            }
            Err(error) => Err(ApiError::new(ErrorCode::Unavailable, error.clone())),
        };
        run.reply.reply(outcome(answer));
        true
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
            if now < run.deadline {
                self.runs.push(run);
                continue;
            }
            run.reply.reply(Outcome::Error(ApiError::new(
                ErrorCode::Timeout,
                format!("The pane of {} did not open in time", run.name),
            )));
        }
        for watch in std::mem::take(&mut self.watches) {
            let info = self.command_info(watch.session, cx);
            let shown = |text: &str| {
                self.live_terminal(watch.session, cx)
                    .is_some_and(|terminal| terminal.last_lines(WATCH_LINES).contains(text))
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
mod tests {
    use super::{
        CommandState, ErrorCode, WATCH_TEXT_LIMIT, Watch, check_run, check_watch, settle_watch,
    };
    use gpui_kit as gpui;

    #[gpui::test]
    fn a_command_pane_is_readable_but_never_an_agent_and_list_reports_its_exit(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::super::Agents;
        use super::super::{Address, Host, Path, Response, TerminalSession};
        use gpui_kit::AppContext as _;
        use hive_core::terminal::{Terminal, TerminalSize};
        use std::time::{Duration, Instant};

        let agents = cx.new(|cx| Agents::new(None, cx));
        let mut pane = |command: Option<&str>| {
            let script = command.unwrap_or("sleep 30");
            let process = Host::Local.command("/bin/sh", &["-c", script], None);
            let terminal =
                Terminal::spawn_command(process, None, TerminalSize::new(80, 24)).unwrap();
            let session = cx.new(|_| {
                let mut session = TerminalSession::for_test(terminal);
                session.name = command.map(|_| "dev".into());
                session.command = command.map(str::to_owned);
                session
            });
            agents.update(cx, |agents, cx| {
                let terminal = session.read(cx).terminal().unwrap();
                agents.watch(&session, &Host::Local, None, Path::new("/repo"), terminal);
            });
            session
        };
        let caller = pane(None);
        let dev = pane(Some("printf 'ready on 3000'; exit 3"));
        let control = dev.read_with(cx, |session, _| session.terminal().unwrap().control());
        assert!(control.wait_until(Instant::now() + Duration::from_secs(5)));
        dev.update(cx, |session, _| session.exited = true);

        agents.update(cx, |agents, cx| {
            // The poll never looks for an agent in it, so nothing can type into it.
            assert!(
                agents
                    .probes(cx)
                    .iter()
                    .all(|(id, _)| *id != dev.entity_id())
            );
            let target = Address::Name("dev".into());
            assert!(matches!(
                agents.read_terminal(&target, None, cx),
                Ok(Response::Text { text }) if text.contains("ready on 3000")
            ));
            let from = Some(caller.entity_id().as_u64());
            let sent = agents.send(from, &target, "hi", cx).err().unwrap().code;
            assert_eq!(sent, ErrorCode::AgentGone);
            assert!(agents.interrupt_now(&target, None, cx).is_err());
            assert_eq!(agents.command_pane(&target, cx), Some(dev.entity_id()));
            let listed = agents.commands(cx);
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].command, "printf 'ready on 3000'; exit 3");
            assert_eq!(listed[0].state, CommandState::Exited { code: Some(3) });
            assert_eq!(
                agents.command_pane(&Address::Terminal(caller.entity_id().as_u64()), cx),
                None
            );
        });
    }

    #[test]
    fn waiting_on_a_command_ends_with_its_exit_a_match_or_the_deadline() {
        let running = Some(CommandState::Running);
        let exited = Some(CommandState::Exited { code: Some(1) });
        assert_eq!(settle_watch(running, false, false, false), Watch::Keep);
        assert_eq!(settle_watch(running, false, true, false), Watch::Keep);
        assert_eq!(settle_watch(running, true, true, false), Watch::Matched);
        assert_eq!(settle_watch(running, false, true, true), Watch::Expired);
        assert_eq!(settle_watch(exited, false, false, false), Watch::Exited);
        assert_eq!(
            settle_watch(exited, false, true, false),
            Watch::ExitedWithout
        );
        assert_eq!(settle_watch(exited, true, true, true), Watch::Matched);
        assert_eq!(settle_watch(None, true, true, false), Watch::Closed);
    }

    #[test]
    fn a_run_needs_a_valid_free_name_and_a_command() {
        assert!(check_run("dev", "npm run dev", false).is_ok());
        let code = |name, line, taken| check_run(name, line, taken).unwrap_err().code;
        assert_eq!(code("Dev", "npm run dev", false), ErrorCode::InvalidName);
        assert_eq!(code("dev", "  ", false), ErrorCode::InvalidRequest);
        assert_eq!(code("dev", "npm run dev", true), ErrorCode::NameTaken);
        assert!(check_watch(None).is_ok() && check_watch(Some("ready")).is_ok());
        for text in ["", "a\nb", &"x".repeat(WATCH_TEXT_LIMIT + 1)] {
            assert!(check_watch(Some(text)).is_err(), "{text:?}");
        }
    }
}

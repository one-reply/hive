//! Answers `hive agent …` calls from the terminals: list, start, close, send, read, wait and
//! interrupt.
//!
//! Quick calls are answered at once. `wait` and `start` are kept until the poll sees the
//! agent settle or appear; `send` is answered by the recipient's terminal once the message
//! is submitted. A pipeline report waits for its durable checkpoint.
use super::*;
use crate::state::terminal_session::{Message, Recipient, SessionStatus};
use hive_core::agent::api::Checkout;
use hive_core::agent::api::{
    self as protocol, Address, AgentInfo, ApiError, ErrorCode, Incoming, Outcome, Request, Response,
};
use hive_core::agent::launch::AGENTS;
use placement::{Placement, Stage, placement};

mod close;
mod commands;
mod placement;
mod remote_calls;
mod transcript;

pub(super) use commands::{Running, Watching};
pub(super) use remote_calls::Relays;

/// What a pane opened for `hive agent` runs.
pub(crate) enum Program {
    Agent(AgentKind),
    /// A `hive agent run` command line.
    Command(String),
}

/// What the workspace needs to open a named agent beside its caller.
pub(crate) struct SpawnRequest {
    /// The caller's terminal; the new pane opens beside it.
    pub(crate) caller: EntityId,
    pub(crate) host: Host,
    pub(crate) worktree: PathBuf,
    pub(crate) program: Program,
    pub(crate) name: String,
    /// Open a new tab instead of splitting the caller's pane.
    pub(crate) tab: bool,
}

/// A `wait` or `send --wait` call kept until its agent settles.
pub(super) struct Waiting {
    session: EntityId,
    /// After `send --wait` the turn counts only once the agent was seen working.
    after_submit: bool,
    seen_working: bool,
    deadline: Instant,
    reply: Incoming,
}

/// A `start` call kept until its agent runs (and took its first task).
pub(super) struct Starting {
    name: String,
    kind: AgentKind,
    /// The caller, told later when its helper is blocked, fails or exits.
    parent: EntityId,
    stage: Stage,
    /// The first task, already wrapped for the recipient.
    prompt: Option<String>,
    deadline: Instant,
    reply: Incoming,
}

/// A terminal a call names.
struct Found {
    session: Entity<TerminalSession>,
    id: EntityId,
}

/// What a kept call needs next.
#[derive(Debug, PartialEq)]
enum Verdict {
    Keep,
    Settled,
    NoAgent,
    Expired,
}

impl Agents {
    pub(super) fn handle(&mut self, incoming: Incoming, cx: &mut Context<Self>) {
        let from = incoming.call().from;
        let caller = from
            .and_then(|id| self.watched.iter().find(|w| w.address == id))
            .and_then(|w| self.live_session(w.id, cx));
        // Advisory, not isolation: `from` is the caller's own HIVE_TERMINAL, which a pipeline
        // agent can unset (`env -u HIVE_TERMINAL hive agent start ..`), and its shell can start
        // a CLI directly anyway. This keeps a well-behaved step from scheduling work; only
        // `report` is enforced, by the grant.
        if !matches!(incoming.call().request, Request::Report { .. })
            && caller
                .as_ref()
                .is_some_and(|s| s.read(cx).report_grant.is_some())
        {
            incoming.reply(Outcome::Error(ApiError::new(
                ErrorCode::Unsupported,
                "Hive schedules pipeline steps. Use report for the assigned handoff.",
            )));
            return;
        }
        let answer = match incoming.call().request.clone() {
            Request::List => Ok(Response::Agents {
                agents: self.infos(from, cx),
                commands: self.commands(cx),
            }),
            Request::Run { name, command, tab } => {
                self.run(from, name, command, tab, incoming, cx);
                return;
            }
            Request::WaitFor {
                target,
                text,
                timeout_ms,
            } => {
                self.watch_command(&target, Some(text), timeout_ms, incoming, cx);
                return;
            }
            Request::Wait { target, timeout_ms } if self.command_pane(&target, cx).is_some() => {
                self.watch_command(&target, None, timeout_ms, incoming, cx);
                return;
            }
            Request::Close { target } => self.close(from, &target, cx),
            Request::Report {
                ticket,
                result,
                grant,
            } => {
                let bound = caller.filter(|s| grant.is_some() && s.read(cx).report_grant == grant);
                match bound {
                    Some(session) => {
                        crate::app::AppState::get(cx).pipelines.clone().update(
                            cx,
                            |pipelines, cx| {
                                pipelines.report(
                                    session.entity_id().as_u64(),
                                    ticket,
                                    result,
                                    move |saved| {
                                        incoming.reply(outcome(
                                            saved.map(|()| Response::Reported).map_err(|e| {
                                                ApiError::new(ErrorCode::InvalidRequest, e)
                                            }),
                                        ));
                                    },
                                    cx,
                                );
                            },
                        );
                        return;
                    }
                    None => Err(ApiError::new(
                        ErrorCode::InvalidRequest,
                        "Report requires the active pipeline pane's grant",
                    )),
                }
            }
            Request::Read { target, lines } => self.read_terminal(&target, lines, cx),
            Request::Transcript { target, last } => {
                self.transcript(&target, last, incoming, cx);
                return;
            }
            Request::Interrupt { target } => {
                self.interrupt(target, incoming, cx);
                return;
            }
            Request::Wait { target, timeout_ms } => match self.working_agent(&target, cx) {
                Ok(Some(session)) => {
                    self.waits.push(Waiting {
                        session,
                        after_submit: false,
                        seen_working: true,
                        deadline: deadline(timeout_ms, protocol::WAIT_TIMEOUT),
                        reply: incoming,
                    });
                    return;
                }
                Ok(None) => self.agent_response(&target, cx),
                Err(error) => Err(error),
            },
            Request::Send {
                to,
                text,
                wait,
                timeout_ms,
            } => {
                let deadline = deadline(
                    timeout_ms,
                    if wait {
                        protocol::WAIT_TIMEOUT
                    } else {
                        protocol::SEND_TIMEOUT
                    },
                );
                match self.send(from, &to, &text, cx) {
                    Ok((found, info, envelope)) => {
                        let message =
                            self.message(found.id, info, envelope, wait, deadline, incoming, cx);
                        let sender = caller.as_ref().map(|caller| caller.entity_id());
                        found.session.update(cx, |session, cx| {
                            if let Some(sender) = sender
                                && !session.heard_from.contains(&sender)
                            {
                                session.heard_from.push(sender);
                            }
                            session.queue_message(message, cx);
                        });
                        return;
                    }
                    Err(error) => Err(error),
                }
            }
            Request::Start {
                name,
                kind,
                tab,
                prompt,
                timeout_ms,
                checkout,
            } => match self.start_named(from, &name, kind, tab, &checkout, cx) {
                Ok((parent, sender, stage)) => {
                    self.starts.push(Starting {
                        name,
                        kind,
                        parent,
                        stage,
                        prompt: prompt.map(|prompt| protocol::envelope(&sender, &prompt)),
                        deadline: deadline(timeout_ms, protocol::START_TIMEOUT),
                        reply: incoming,
                    });
                    return;
                }
                Err(error) => Err(error),
            },
        };
        incoming.reply(outcome(answer));
    }

    /// The workspace opened (or could not open) the pane of `hive agent start <name>`.
    pub(crate) fn started(
        &mut self,
        name: &str,
        session: Result<Entity<TerminalSession>, String>,
        cx: &mut App,
    ) {
        if self.command_started(name, &session, cx) {
            return;
        }
        let Some(index) = self
            .starts
            .iter()
            .position(|start| start.name == name && matches!(start.stage, Stage::Opening))
        else {
            return;
        };
        match session {
            Ok(session) => {
                let opener = self.starts[index].parent;
                session.update(cx, |session, _| session.opener = Some(opener));
                self.starts[index].stage = Stage::Opened(session.downgrade());
            }
            Err(error) => self
                .starts
                .remove(index)
                .reply
                .reply(Outcome::Error(ApiError::new(ErrorCode::AgentGone, error))),
        }
    }

    /// What a message delivery needs to know about the agent in `session` right now.
    pub(crate) fn recipient(&self, session: EntityId) -> Recipient {
        let watched = self.watched.iter().find(|watched| watched.id == session);
        let sighted = self.agent(session);
        let claude = sighted.is_some_and(|agent| agent.kind == AgentKind::ClaudeCode);
        let reported = watched.and_then(|watched| watched.reported);
        Recipient {
            status: reported.or(sighted.map(|agent| agent.status)),
            exact: watched.is_some_and(Watched::has_report),
            queues_input: claude,
            idle_prompt: claude && watched.is_some_and(|w| w.idle_prompt && !w.turn_open),
            awaiting_report: claude
                && reported.is_none()
                && self.hooks.is_some()
                && watched.is_some_and(|watched| {
                    watched.probe.launched_agent == Some(AgentKind::ClaudeCode)
                }),
            idle_since: watched.and_then(|watched| watched.idle_since),
        }
    }

    /// Hook reports arrive between polls; a turn that starts and ends within one poll still
    /// counts as seen working.
    pub(super) fn note_status(&mut self, session: EntityId, status: AgentStatus) {
        if status != AgentStatus::Working {
            return;
        }
        for wait in &mut self.waits {
            if wait.session == session {
                wait.seen_working = true;
            }
        }
    }

    /// Answers kept calls whose agent settled, appeared, vanished or ran out of time.
    pub(super) fn settle_calls(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        for mut wait in std::mem::take(&mut self.waits) {
            if wait.reply.is_abandoned() {
                continue;
            }
            let alive = self.live_session(wait.session, cx).is_some();
            let status = self.agent(wait.session).map(|agent| agent.status);
            let verdict = settle(
                wait.after_submit,
                &mut wait.seen_working,
                status.filter(|_| alive),
                now >= wait.deadline,
            );
            match verdict {
                Verdict::Keep => self.waits.push(wait),
                Verdict::Settled => {
                    let info = self.info(wait.session);
                    wait.reply
                        .reply(outcome(info.map(|agent| Response::Agent { agent })));
                }
                Verdict::NoAgent => wait.reply.reply(Outcome::Error(ApiError::new(
                    ErrorCode::AgentGone,
                    "The agent exited or its pane closed",
                ))),
                Verdict::Expired => wait.reply.reply(Outcome::Error(ApiError::new(
                    ErrorCode::Timeout,
                    "The agent is still working",
                ))),
            }
        }
        for start in std::mem::take(&mut self.starts) {
            self.settle_start(start, now, cx);
        }
        self.settle_commands(now, cx);
    }

    fn settle_start(&mut self, start: Starting, now: Instant, cx: &mut Context<Self>) {
        let session = match &start.stage {
            Stage::Opened(session) => Some(session.upgrade()),
            Stage::Creating { .. } | Stage::Opening => None,
        };
        let info = session
            .clone()
            .flatten()
            .and_then(|session| self.info(session.entity_id()).ok())
            .filter(|info| info.kind == start.kind);
        let pane = match &session {
            None if matches!(start.stage, Stage::Creating { .. }) => Pane::Creating,
            None => Pane::Opening,
            Some(None) => Pane::Closed,
            Some(Some(session)) => match &session.read(cx).status {
                SessionStatus::Failed(error) => Pane::Failed(error.clone()),
                _ if session.read(cx).exited => Pane::Exited,
                _ => Pane::Open {
                    runs_agent: info.is_some(),
                },
            },
        };
        match start_verdict(&start.name, pane, now >= start.deadline) {
            StartVerdict::Ready => {}
            StartVerdict::Keep => {
                self.starts.push(start);
                return;
            }
            StartVerdict::TimedOut(message) => {
                start
                    .reply
                    .reply(Outcome::Error(ApiError::new(ErrorCode::Timeout, message)));
                return;
            }
            StartVerdict::Gone(message) => {
                start
                    .reply
                    .reply(Outcome::Error(ApiError::new(ErrorCode::AgentGone, message)));
                return;
            }
        }
        let (Some(Some(session)), Some(info)) = (session, info) else {
            return;
        };
        let id = session.entity_id();
        if let Some(watched) = self.watched.iter_mut().find(|watched| watched.id == id) {
            watched.helper = Some(Helper {
                parent: start.parent,
                name: start.name.clone(),
            });
        }
        let Some(prompt) = start.prompt else {
            start
                .reply
                .reply(Outcome::Result(Response::Agent { agent: info }));
            return;
        };
        let name = start.name;
        let Message {
            agent,
            text,
            deadline,
            done,
        } = self.message(id, info, prompt, false, start.deadline, start.reply, cx);
        let done = Box::new(move |result: Result<(), ApiError>, cx: &mut App| {
            let result = result.map_err(|error| {
                ApiError::new(
                    error.code,
                    format!(
                        "{name} started but Hive could not submit its first task. {}",
                        error.message
                    ),
                )
            });
            done(result, cx)
        });
        let message = Message {
            agent,
            text,
            deadline,
            done,
        };
        session.update(cx, |session, cx| session.queue_message(message, cx));
    }

    /// A message for the agent in `session` whose delivery answers `reply`. `info` is the
    /// agent as it was when the message was sent: a delivered message is always answered with
    /// success, also if the poll no longer sees the agent, so the sender never resends it.
    #[allow(clippy::too_many_arguments)]
    fn message(
        &self,
        session: EntityId,
        info: AgentInfo,
        text: String,
        wait: bool,
        deadline: Instant,
        reply: Incoming,
        cx: &mut Context<Self>,
    ) -> Message {
        let agents = cx.entity().downgrade();
        Message {
            agent: info.kind,
            text,
            deadline,
            done: Box::new(move |result, cx| {
                if let Err(error) = result {
                    reply.reply(Outcome::Error(error));
                    return;
                }
                let kept = agents.update(cx, |agents, _| {
                    if wait {
                        agents.waits.push(Waiting {
                            session,
                            after_submit: true,
                            seen_working: false,
                            deadline,
                            reply,
                        });
                        None
                    } else {
                        Some((agents.info(session).unwrap_or(info), reply))
                    }
                });
                if let Ok(Some((agent, reply))) = kept {
                    reply.reply(Outcome::Result(Response::Agent { agent }));
                }
            }),
        }
    }

    fn send(
        &self,
        from: Option<u64>,
        to: &Address,
        text: &str,
        cx: &App,
    ) -> Result<(Found, AgentInfo, String), ApiError> {
        let sender = self.sender(from, cx)?;
        let found = self.resolve(to, cx)?;
        if from == Some(self.address(found.id)) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "An agent cannot send a message to itself",
            ));
        }
        let info = self.info(found.id).map_err(|_| no_agent(to))?;
        if self.recipient(found.id).status == Some(AgentStatus::WaitingApproval) {
            return Err(blocked(to));
        }
        let envelope = protocol::envelope(&sender, text);
        Ok((found, info, envelope))
    }

    /// Checks a `start`, then asks the workspace to open the pane or creates its worktree
    /// first; returns the caller's terminal and label, and how far the start has come.
    fn start_named(
        &self,
        from: Option<u64>,
        name: &str,
        kind: AgentKind,
        tab: bool,
        checkout: &Checkout,
        cx: &mut Context<Self>,
    ) -> Result<(EntityId, Address, Stage), ApiError> {
        let sender = self.sender(from, cx)?;
        check_start(name, kind, self.name_taken(name, cx))?;
        let caller = self
            .watched
            .iter()
            .find(|watched| Some(watched.address) == from)
            .ok_or_else(caller_unknown)?;
        let (id, host) = (caller.id, caller.probe.host.clone());
        let project = self.caller_project(&host, &caller.probe.worktree, cx);
        match placement(project, &caller.probe.worktree, name, tab, checkout)? {
            Placement::Open { worktree, tab } => {
                cx.emit(AgentsEvent::Spawn(SpawnRequest {
                    caller: id,
                    host,
                    worktree,
                    program: Program::Agent(kind),
                    name: name.to_owned(),
                    tab,
                }));
                Ok((id, sender, Stage::Opening))
            }
            Placement::Create { project, base } => {
                self.create_worktree(host.clone(), &project, name, kind, base, cx)?;
                Ok((id, sender, Stage::Creating { host }))
            }
        }
    }

    /// `hive agent interrupt`. An SSH pane is looked at on its host first: the poll's status
    /// may be seconds old, and Esc in a dialog would answer it for the user.
    fn interrupt(&self, target: Address, incoming: Incoming, cx: &mut Context<Self>) {
        let remote = self.resolve(&target, cx).ok().and_then(|found| {
            let session = found.session.read(cx);
            let pty = session.remote_pty.clone()?;
            Some((found.id, session.host.clone(), pty))
        });
        let Some((session, host, pty)) = remote else {
            incoming.reply(outcome(self.interrupt_now(&target, None, cx)));
            return;
        };
        cx.spawn(async move |this, cx| {
            let looked = Self::look_now(&this, session, host, pty, cx).await;
            let answer = looked.and_then(|_| {
                this.update(cx, |this, cx| {
                    this.interrupt_now(&target, Some(session), cx)
                })
                .unwrap_or_else(|_| Err(ApiError::new(ErrorCode::Unavailable, "Hive is quitting")))
            });
            incoming.reply(outcome(answer));
        })
        .detach();
    }

    /// Esc, the key Claude Code and Codex stop a turn with.
    fn interrupt_now(
        &self,
        target: &Address,
        observed_session: Option<EntityId>,
        cx: &mut Context<Self>,
    ) -> Result<Response, ApiError> {
        let found = self.resolve(target, cx)?;
        if observed_session.is_some_and(|session| session != found.id) {
            return Err(ApiError::new(
                ErrorCode::AgentGone,
                format!("{target} changed while Hive checked its status"),
            ));
        }
        self.agent(found.id).ok_or_else(|| no_agent(target))?;
        check_interrupt(target, self.recipient(found.id).status)?;
        found
            .session
            .update(cx, |session, cx| session.interrupt(cx));
        self.agent_response(target, cx)
    }

    /// The session to wait for, or `None` when its agent is not working and `wait` is
    /// answered at once.
    fn working_agent(&self, target: &Address, cx: &App) -> Result<Option<EntityId>, ApiError> {
        let found = self.resolve(target, cx)?;
        let agent = self.agent(found.id).ok_or_else(|| no_agent(target))?;
        Ok((agent.status == AgentStatus::Working).then_some(found.id))
    }

    /// `hive agent read`: the screen of a pane that runs an agent, or that an agent left in a
    /// pane opened for it. Any other pane is the user's own shell, and its scrollback (a
    /// printed `.env`, a token) is not for an agent that was talked into asking for it.
    fn read_terminal(
        &self,
        target: &Address,
        lines: Option<usize>,
        cx: &App,
    ) -> Result<Response, ApiError> {
        let session = self.readable(target, cx)?;
        let session = session.read(cx);
        let lines = lines
            .unwrap_or(protocol::READ_LINES)
            .min(protocol::MAX_READ_LINES);
        let text = session
            .terminal()
            .map(|terminal| terminal.last_lines(lines))
            .ok_or_else(|| {
                ApiError::new(ErrorCode::NotReady, format!("{target} has not started yet"))
            })?;
        Ok(Response::Text { text })
    }

    /// A pane whose output belongs to an agent conversation: one that runs an agent now, or
    /// the pane of a helper after it exited. The user's own shell may show secrets.
    fn readable(&self, target: &Address, cx: &App) -> Result<Entity<TerminalSession>, ApiError> {
        let found = self.find_pane(target, cx)?;
        let session = found.session.read(cx);
        if !session.opened_for_agents() && (session.exited || self.agent(found.id).is_none()) {
            return Err(no_agent(target));
        }
        Ok(found.session)
    }

    fn agent_response(&self, target: &Address, cx: &App) -> Result<Response, ApiError> {
        let found = self.resolve(target, cx)?;
        self.info(found.id).map(|agent| Response::Agent { agent })
    }

    /// The live local terminal `address` names.
    fn resolve(&self, address: &Address, cx: &App) -> Result<Found, ApiError> {
        let found = self.find_pane(address, cx)?;
        if found.session.read(cx).exited {
            return Err(ApiError::new(
                ErrorCode::AgentGone,
                format!("{address} has exited"),
            ));
        }
        Ok(found)
    }

    fn find_pane(&self, address: &Address, cx: &App) -> Result<Found, ApiError> {
        let watched = self.watched.iter().find(|watched| match address {
            Address::Terminal(id) => watched.address == *id,
            Address::Name(name) => watched
                .session
                .upgrade()
                .is_some_and(|session| session.read(cx).name.as_deref() == Some(name.as_str())),
        });
        let watched = watched.ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnknownTarget,
                format!("No open Hive pane is called {address}; run hive agent list"),
            )
        })?;
        let session = watched
            .session
            .upgrade()
            .ok_or_else(|| ApiError::new(ErrorCode::AgentGone, format!("{address} has exited")))?;
        Ok(Found {
            session,
            id: watched.id,
        })
    }

    pub(super) fn live_session(&self, id: EntityId, cx: &App) -> Option<Entity<TerminalSession>> {
        self.watched
            .iter()
            .find(|watched| watched.id == id)
            .and_then(|watched| watched.session.upgrade())
            .filter(|session| !session.read(cx).exited)
    }

    /// How the caller signs its messages: its name, or its terminal id.
    fn sender(&self, from: Option<u64>, cx: &App) -> Result<Address, ApiError> {
        let id = from.ok_or_else(caller_unknown)?;
        let watched = self
            .watched
            .iter()
            .find(|watched| watched.address == id)
            .ok_or_else(caller_unknown)?;
        let session = watched.session.upgrade().ok_or_else(caller_unknown)?;
        let session = session.read(cx);
        if session.exited {
            return Err(caller_unknown());
        }
        Ok(session
            .name
            .clone()
            .map_or(Address::Terminal(id), Address::Name))
    }

    fn name_taken(&self, name: &str, cx: &App) -> bool {
        self.starts.iter().any(|start| start.name == name)
            || self.runs.iter().any(|run| run.is_named(name))
            || self.watched.iter().any(|watched| {
                watched
                    .session
                    .upgrade()
                    .is_some_and(|session| session.read(cx).name.as_deref() == Some(name))
            })
    }

    /// The agent the last poll saw in `session`.
    pub(crate) fn agent(&self, session: EntityId) -> Option<&AgentSession> {
        self.all()
            .map(|(_, agent)| agent)
            .find(|agent| agent.session == session)
    }

    fn info(&self, session: EntityId) -> Result<AgentInfo, ApiError> {
        self.all()
            .find(|(_, agent)| agent.session == session)
            .map(|((host, worktree), agent)| AgentInfo {
                id: self.address(session),
                ..agent_info(host, worktree, agent)
            })
            .ok_or_else(|| ApiError::new(ErrorCode::NoAgent, "The pane runs no agent now"))
    }

    /// `list`: every agent with its project, the pane that opened it and which is the caller.
    fn infos(&self, from: Option<u64>, cx: &App) -> Vec<AgentInfo> {
        // Terminal order, which is the order agents were opened in, stays stable across calls.
        self.watched
            .iter()
            .filter_map(|watched| {
                let session = self.live_session(watched.id, cx)?;
                let mut info = self.info(watched.id).ok()?;
                info.parent = session.read(cx).opener.map(|opener| self.address(opener));
                info.project = self
                    .caller_project(&watched.probe.host, &info.worktree, cx)
                    .map(|project| project.path.clone());
                info.me = from == Some(info.id);
                Some(info)
            })
            .collect()
    }
}

fn agent_info(host: &Host, worktree: &Path, agent: &AgentSession) -> AgentInfo {
    AgentInfo {
        id: agent.session.as_u64(),
        name: agent.name.as_ref().map(ToString::to_string),
        kind: agent.kind,
        state: agent.status,
        worktree: worktree.to_owned(),
        title: agent.title.as_ref().map(ToString::to_string),
        project: None,
        parent: None,
        me: false,
        host: match host {
            Host::Local => None,
            Host::Ssh { target } => Some(target.clone()),
        },
    }
}

/// Whether a kept `wait` is answered now.
fn settle(
    after_submit: bool,
    seen_working: &mut bool,
    status: Option<AgentStatus>,
    expired: bool,
) -> Verdict {
    match status {
        None => Verdict::NoAgent,
        Some(AgentStatus::Working) => {
            *seen_working = true;
            if expired {
                Verdict::Expired
            } else {
                Verdict::Keep
            }
        }
        Some(_) if !after_submit || *seen_working => Verdict::Settled,
        Some(_) if expired => Verdict::Expired,
        Some(_) => Verdict::Keep,
    }
}

/// The pane of a kept `start`, as this tick finds it.
#[derive(Debug, PartialEq)]
enum Pane {
    /// Its worktree is still being created.
    Creating,
    /// The workspace has not opened it yet.
    Opening,
    Closed,
    Failed(String),
    Exited,
    Open {
        /// The poll sees the requested agent in it.
        runs_agent: bool,
    },
}

/// What a kept `start` needs next.
#[derive(Debug, PartialEq)]
enum StartVerdict {
    Keep,
    Ready,
    TimedOut(String),
    Gone(String),
}

fn start_verdict(name: &str, pane: Pane, expired: bool) -> StartVerdict {
    match pane {
        Pane::Closed => StartVerdict::Gone(format!("The pane of {name} closed")),
        Pane::Failed(error) => StartVerdict::Gone(format!("{name} could not start: {error}")),
        Pane::Exited => StartVerdict::Gone(format!("{name} exited")),
        Pane::Open { runs_agent: true } => StartVerdict::Ready,
        // Git goes on; the caller can start the agent there once the worktree exists.
        Pane::Creating if expired => StartVerdict::TimedOut(format!(
            "The worktree of {name} is still being created; once hive agent list or the sidebar shows it, start the agent there with --worktree {name}"
        )),
        Pane::Opening | Pane::Open { runs_agent: false } if expired => {
            StartVerdict::TimedOut(format!("{name} has not started in time; check its pane"))
        }
        Pane::Creating | Pane::Opening | Pane::Open { runs_agent: false } => StartVerdict::Keep,
    }
}

/// The rules a `start` must pass before a pane opens.
fn check_start(name: &str, kind: AgentKind, taken: bool) -> Result<(), ApiError> {
    if !protocol::valid_name(name) {
        return Err(ApiError::new(
            ErrorCode::InvalidName,
            format!("{name:?} is not a valid agent name"),
        ));
    }
    if !AGENTS.contains(&kind) {
        return Err(ApiError::new(
            ErrorCode::Unsupported,
            format!("Hive cannot start {}", kind.name()),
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

/// Esc stops a running turn, but on a dialog it answers for the user, and an estimated idle
/// agent may be showing one; so only a working agent is interrupted.
fn check_interrupt(target: &Address, status: Option<AgentStatus>) -> Result<(), ApiError> {
    match status {
        Some(AgentStatus::Working) => Ok(()),
        Some(AgentStatus::WaitingApproval | AgentStatus::WaitingInput) => Err(ApiError::new(
            ErrorCode::AgentBlocked,
            format!("{target} waits for the user in a dialog; Esc would answer it"),
        )),
        _ => Err(ApiError::new(
            ErrorCode::NotReady,
            format!("{target} is not working; there is nothing to interrupt"),
        )),
    }
}

fn deadline(timeout_ms: Option<u64>, default: Duration) -> Instant {
    Instant::now() + wait_for(timeout_ms, default)
}

/// The caller's timeout within the protocol's ceiling: a call holds a thread until it ends,
/// and the socket takes any number from any local process.
fn wait_for(timeout_ms: Option<u64>, default: Duration) -> Duration {
    timeout_ms
        .map_or(default, Duration::from_millis)
        .min(protocol::MAX_TIMEOUT)
}

fn outcome(answer: Result<Response, ApiError>) -> Outcome {
    match answer {
        Ok(response) => Outcome::Result(response),
        Err(error) => Outcome::Error(error),
    }
}

fn caller_unknown() -> ApiError {
    ApiError::new(
        ErrorCode::InvalidRequest,
        "Run hive agent from a terminal of a Hive project",
    )
}

fn no_agent(target: &Address) -> ApiError {
    ApiError::new(ErrorCode::NoAgent, format!("{target} runs no agent now"))
}

fn blocked(target: &Address) -> ApiError {
    ApiError::new(
        ErrorCode::AgentBlocked,
        format!("{target} waits for a permission decision; ask the user to look at its pane"),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Address, AgentKind, AgentStatus, ErrorCode, Pane, StartVerdict, Verdict, check_interrupt,
        check_start, settle, start_verdict,
    };
    use gpui_kit as gpui;

    #[gpui::test]
    fn interrupt_refuses_a_name_that_now_points_to_a_different_pane(cx: &mut gpui::TestAppContext) {
        use super::{AgentSession, Agents, Host, Path, TerminalSession};
        use gpui_kit::AppContext as _;
        use hive_core::terminal::{Terminal, TerminalSize};

        let agents = cx.new(|cx| Agents::new(None, cx));
        let mut pane = || {
            let terminal =
                Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
            let session = cx.new(|_| TerminalSession::for_test(terminal));
            agents.update(cx, |agents, cx| {
                let terminal = session.read(cx).terminal().unwrap();
                agents.watch(&session, &Host::Local, None, Path::new("/repo"), terminal);
            });
            session
        };
        let observed = pane();
        let replacement = pane();
        observed.update(cx, |session, _| session.name = Some("worker".into()));
        let address = Address::Name("worker".into());
        let checked = agents.update(cx, |agents, cx| agents.resolve(&address, cx).unwrap().id);

        observed.update(cx, |session, _| session.name = None);
        replacement.update(cx, |session, _| session.name = Some("worker".into()));
        agents.update(cx, |agents, cx| {
            agents.by_worktree.insert(
                (Host::Local, "/repo".into()),
                vec![AgentSession {
                    session: replacement.entity_id(),
                    kind: AgentKind::Codex,
                    status: AgentStatus::Working,
                    reported: true,
                    unread: false,
                    title: None,
                    name: Some("worker".into()),
                }],
            );
            assert_eq!(
                agents.resolve(&address, cx).unwrap().id,
                replacement.entity_id()
            );
            let error = agents
                .interrupt_now(&address, Some(checked), cx)
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::AgentGone);
        });
    }

    #[gpui::test]
    fn only_a_pane_that_runs_an_agent_can_be_read(cx: &mut gpui::TestAppContext) {
        use super::{AgentSession, Agents, Host, Path, Response, TerminalSession};
        use gpui_kit::AppContext as _;
        use hive_core::terminal::{Terminal, TerminalSize};

        let agents = cx.new(|cx| Agents::new(None, cx));
        // A watched pane and the agent Hive launched in it, if any.
        let mut pane = |launched: Option<AgentKind>| {
            let terminal =
                Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
            let session = cx.new(|_| {
                let mut session = TerminalSession::for_test(terminal);
                session.launched_agent = launched;
                session
            });
            agents.update(cx, |agents, cx| {
                let terminal = session.read(cx).terminal().unwrap();
                agents.watch(
                    &session,
                    &Host::Local,
                    launched,
                    Path::new("/repo"),
                    terminal,
                );
            });
            session
        };
        // All are open local panes; the poll sees an agent only in `agent`.
        let (shell, agent) = (pane(None), pane(None));
        let (helper, restored) = (pane(Some(AgentKind::Codex)), pane(None));
        // The user's shell, where Hive launched an agent in place and the agent has exited.
        let reused = pane(Some(AgentKind::Codex));
        agents.update(cx, |agents, _| {
            agents.by_worktree.insert(
                (Host::Local, "/repo".into()),
                vec![AgentSession {
                    session: agent.entity_id(),
                    kind: AgentKind::Codex,
                    status: AgentStatus::Idle,
                    reported: false,
                    unread: false,
                    title: None,
                    name: None,
                }],
            );
        });
        agents.read_with(cx, |agents, cx| {
            let target = |session: &gpui::Entity<TerminalSession>| {
                Address::Terminal(session.entity_id().as_u64())
            };
            // The user's own shell may show secrets; it answers like `wait` and `interrupt`.
            let refused = agents.read_terminal(&target(&shell), None, cx).unwrap_err();
            assert_eq!(refused.code, ErrorCode::NoAgent);
            assert_eq!(
                refused.message,
                agents
                    .working_agent(&target(&shell), cx)
                    .unwrap_err()
                    .message
            );
            assert!(matches!(
                agents.read_terminal(&target(&agent), Some(5), cx),
                Ok(Response::Text { .. })
            ));
            // Its transcript follows the same rule, and needs the conversation Hive found.
            let shell = agents.conversation(&target(&shell), cx).unwrap_err();
            assert_eq!(shell.code, ErrorCode::NoAgent);
            let unknown = agents.conversation(&target(&agent), cx).unwrap_err();
            assert_eq!(unknown.code, ErrorCode::NotReady);
        });

        // A pane `hive agent start` opened keeps its name when its agent exits, and what the
        // agent left on screen is why its parent wants to read it.
        helper.update(cx, |session, cx| {
            session.set_name(Some("reviewer".into()), cx);
            let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
            parser.advance(
                &mut *session.terminal().unwrap().term().lock(),
                b"final answer",
            );
            session.exited = true;
        });
        // After a restart the same name is on a plain shell Hive launched no agent in.
        restored.update(cx, |session, cx| {
            session.set_name(Some("planner".into()), cx)
        });
        agents.update(cx, |agents, cx| {
            assert!(
                agents
                    .probes(cx)
                    .iter()
                    .all(|(id, _)| *id != helper.entity_id())
            );
        });
        agents.read_with(cx, |agents, cx| {
            let plain = agents.read_terminal(&Address::Name("planner".into()), None, cx);
            assert_eq!(plain.unwrap_err().code, ErrorCode::NoAgent);
            let own = Address::Terminal(reused.entity_id().as_u64());
            let own = agents.read_terminal(&own, None, cx);
            assert_eq!(own.unwrap_err().code, ErrorCode::NoAgent);
            assert!(agents.agent(helper.entity_id()).is_none());
            for address in [
                Address::Name("reviewer".into()),
                Address::Terminal(helper.entity_id().as_u64()),
            ] {
                assert!(matches!(
                    agents.read_terminal(&address, None, cx),
                    Ok(Response::Text { text }) if text.contains("final answer")
                ));
            }
            // Its other requests still need a running agent.
            let gone = agents.working_agent(&Address::Name("reviewer".into()), cx);
            assert_eq!(gone.unwrap_err().code, ErrorCode::AgentGone);
            assert!(agents.name_taken("reviewer", cx));
            let caller = Some(shell.entity_id().as_u64());
            let reviewer = Address::Name("reviewer".into());
            assert_eq!(
                agents
                    .send(caller, &reviewer, "task", cx)
                    .err()
                    .unwrap()
                    .code,
                ErrorCode::AgentGone
            );
            assert!(
                agents
                    .sender(Some(helper.entity_id().as_u64()), cx)
                    .is_err()
            );
        });
        drop(helper);
        cx.run_until_parked();
        agents.update(cx, |agents, cx| {
            agents.probes(cx);
            assert!(!agents.name_taken("reviewer", cx));
        });
    }

    #[gpui::test]
    fn an_ssh_pane_is_listed_reachable_and_takes_its_hosts_fresh_report(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{Agents, look};
        use super::{Host, Path, TerminalSession};
        use AgentStatus::{Idle, WaitingApproval};
        use gpui_kit::AppContext as _;
        use hive_core::remote::pty::{Foreground, Id, Signals};
        use hive_core::terminal::{Terminal, TerminalSize};
        use std::time::Instant;

        let host = Host::Ssh {
            target: "box".into(),
        };
        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let session = cx.new(|_| {
            let mut session = TerminalSession::for_test(terminal);
            session.remote_pty = Some(Id::fresh());
            session.host = host.clone();
            session
        });
        let id = session.entity_id();
        let agents = cx.new(|cx| Agents::new(None, cx));
        let observation = |reported| Foreground {
            agent: Some(AgentKind::Codex),
            agent_pid: None,
            conversation: None,
            signals: Some(Signals {
                reported: Some(reported),
                idle_prompt: false,
                streaming: false,
                turns: 1,
            }),
        };
        agents.update(cx, |agents, cx| {
            let terminal = session.read(cx).terminal().unwrap();
            agents.watch(
                &session,
                &host,
                Some(AgentKind::Codex),
                Path::new("/srv"),
                terminal,
            );
            agents.watched[0].probe.remote = Some(observation(Idle));
            let probes = agents.probes(cx);
            agents.apply(look(&probes), Instant::now(), cx);
            let listed = agents.infos(None, cx);
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].host.as_deref(), Some("box"));

            // Right before Enter, Hive looks again: a prompt shown since the poll counts.
            agents.observed(id, observation(WaitingApproval), cx);
            assert_eq!(agents.recipient(id).status, Some(WaitingApproval));

            let target = Address::Terminal(id.as_u64());
            assert!(agents.find_pane(&target, cx).is_ok());
            let refused = agents.conversation(&target, cx).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Unsupported);
        });
    }

    #[test]
    fn a_caller_cannot_ask_to_wait_past_the_protocol_ceiling() {
        use super::{protocol, wait_for};
        use std::time::Duration;
        let default = Duration::from_secs(60);
        assert_eq!(wait_for(None, default), default);
        assert_eq!(wait_for(Some(1_500), default), Duration::from_millis(1_500));
        assert_eq!(wait_for(Some(u64::MAX), default), protocol::MAX_TIMEOUT);
    }

    #[test]
    fn start_needs_a_valid_free_name_and_a_launchable_agent() {
        assert!(check_start("reviewer", AgentKind::Codex, false).is_ok());
        let code = |name, kind, taken| check_start(name, kind, taken).unwrap_err().code;
        assert_eq!(
            code("Reviewer", AgentKind::Codex, false),
            ErrorCode::InvalidName
        );
        assert_eq!(code("7", AgentKind::Codex, false), ErrorCode::InvalidName);
        assert_eq!(
            code("reviewer", AgentKind::Aider, false),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code("reviewer", AgentKind::Codex, true),
            ErrorCode::NameTaken
        );
    }

    #[test]
    fn a_kept_start_is_ready_once_its_agent_runs_and_fails_with_its_pane() {
        let verdict = |pane, expired| start_verdict("helper", pane, expired);
        assert_eq!(verdict(Pane::Opening, false), StartVerdict::Keep);
        assert_eq!(
            verdict(Pane::Open { runs_agent: false }, false),
            StartVerdict::Keep
        );
        assert_eq!(
            verdict(Pane::Open { runs_agent: true }, true),
            StartVerdict::Ready
        );
        assert_eq!(
            verdict(Pane::Opening, true),
            StartVerdict::TimedOut("helper has not started in time; check its pane".into())
        );
        assert_eq!(
            verdict(Pane::Open { runs_agent: false }, true),
            verdict(Pane::Opening, true)
        );
        assert_eq!(verdict(Pane::Creating, false), StartVerdict::Keep);
        let StartVerdict::TimedOut(creating) = verdict(Pane::Creating, true) else {
            panic!("a start still creating its worktree times out");
        };
        assert!(creating.contains("--worktree helper"), "{creating}");
        assert_eq!(
            verdict(Pane::Closed, false),
            StartVerdict::Gone("The pane of helper closed".into())
        );
        assert_eq!(
            verdict(Pane::Failed("codex: not found".into()), false),
            StartVerdict::Gone("helper could not start: codex: not found".into())
        );
        assert_eq!(
            verdict(Pane::Exited, false),
            StartVerdict::Gone("helper exited".into())
        );
    }

    #[test]
    fn only_a_working_agent_is_interrupted_and_never_through_a_dialog() {
        let target = Address::Name("helper".into());
        assert!(check_interrupt(&target, Some(AgentStatus::Working)).is_ok());
        for status in [AgentStatus::WaitingApproval, AgentStatus::WaitingInput] {
            assert_eq!(
                check_interrupt(&target, Some(status)).unwrap_err().code,
                ErrorCode::AgentBlocked
            );
        }
        for status in [Some(AgentStatus::Idle), Some(AgentStatus::Done), None] {
            assert_eq!(
                check_interrupt(&target, status).unwrap_err().code,
                ErrorCode::NotReady
            );
        }
    }

    #[test]
    fn plain_wait_answers_as_soon_as_the_agent_stops_working() {
        let mut seen = false;
        assert_eq!(
            settle(false, &mut seen, Some(AgentStatus::Idle), false),
            Verdict::Settled
        );
        assert_eq!(
            settle(false, &mut seen, Some(AgentStatus::Working), false),
            Verdict::Keep
        );
        assert_eq!(
            settle(false, &mut seen, Some(AgentStatus::WaitingApproval), false),
            Verdict::Settled
        );
    }

    #[test]
    fn wait_after_a_message_needs_the_turn_to_start_first() {
        let mut seen = false;
        assert_eq!(
            settle(true, &mut seen, Some(AgentStatus::Idle), false),
            Verdict::Keep
        );
        assert_eq!(
            settle(true, &mut seen, Some(AgentStatus::Working), false),
            Verdict::Keep
        );
        assert!(seen);
        assert_eq!(
            settle(true, &mut seen, Some(AgentStatus::Done), false),
            Verdict::Settled
        );
    }

    #[test]
    fn a_vanished_agent_or_a_passed_deadline_ends_the_wait() {
        let mut seen = false;
        assert_eq!(settle(false, &mut seen, None, false), Verdict::NoAgent);
        assert_eq!(
            settle(true, &mut seen, Some(AgentStatus::Idle), true),
            Verdict::Expired
        );
        assert_eq!(
            settle(false, &mut seen, Some(AgentStatus::Working), true),
            Verdict::Expired
        );
    }
}

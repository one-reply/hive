//! Calls from panes on SSH hosts: one relay per host with Hive panes
//! ([`hive_core::agent::api::relay`]) and the rule for what such a caller may reach.
//!
//! Any process of the SSH account can call, so a host must not become a way into the Mac: a
//! caller there reaches the panes of its own host, and beyond them only the pane that started
//! it and panes whose agents wrote to it, so it can answer them. It never runs commands or
//! reports pipeline steps on the Mac.
use super::{Agents, outcome};
use gpui_kit::*;
use hive_core::agent::api::relay::{self, Answer, Forwarded};
use hive_core::agent::api::{Address, ApiError, ErrorCode, Incoming, Outcome, Request, Response};
use hive_core::host::Host;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A relay that stayed up this long was working: the next failure retries quickly again.
const HEALTHY: Duration = Duration::from_secs(60);
const MAX_RETRY: Duration = Duration::from_secs(60);

/// The relay of one host; dropping it stops the relay's SSH command.
pub(in crate::state::agents) struct Relay {
    _task: Task<()>,
}

/// What a call from a host needs before or instead of the usual handling.
#[derive(Debug, PartialEq)]
enum Reach {
    /// Handled as a call from a pane on this Mac.
    Pass,
    Refuse(ApiError),
}

impl Agents {
    /// Starts a relay for each SSH host with Hive panes and stops those of hosts without.
    pub(in crate::state::agents) fn keep_relays<'a>(
        &mut self,
        hosts: impl IntoIterator<Item = &'a Host>,
        cx: &mut Context<Self>,
    ) {
        let hosts: Vec<&Host> = hosts.into_iter().collect();
        self.relays.retain(|host, _| hosts.contains(&host));
        for host in hosts {
            if !self.relays.contains_key(host) {
                let task = relay(host.clone(), cx);
                self.relays.insert(host.clone(), Relay { _task: task });
            }
        }
    }

    /// A call the relay of `host` forwarded; its answer goes back through `answers`, the
    /// connection it came on, so a reconnected relay never gets an answer meant for another.
    fn remote_call(
        &mut self,
        host: &Host,
        forwarded: Forwarded,
        answers: async_channel::Sender<Answer>,
        cx: &mut Context<Self>,
    ) {
        let Forwarded { id, mut call } = forwarded;
        let caller = call
            .pane
            .as_deref()
            .and_then(|pane| self.remote_pane(host, pane, cx));
        call.from = caller.map(EntityId::as_u64);
        let request = call.request.clone();
        let (incoming, answer) = Incoming::new(call);
        cx.background_executor()
            .spawn(async move {
                let outcome = answer.recv().await.unwrap_or_else(|_| {
                    Outcome::Error(ApiError::new(
                        ErrorCode::Unavailable,
                        "Hive dropped the call",
                    ))
                });
                let _ = answers.send(Answer { id, outcome }).await;
            })
            .detach();
        if let Request::List = request {
            let agents = self
                .infos(caller.map(EntityId::as_u64), cx)
                .into_iter()
                .filter(|info| self.reachable(host, caller, &Address::Terminal(info.id), cx))
                .collect();
            let commands = Vec::new();
            incoming.reply(Outcome::Result(Response::Agents { agents, commands }));
            return;
        }
        let target = target(&request).map(|target| self.reachable(host, caller, target, cx));
        match reach(&request, target) {
            Reach::Pass => self.handle(incoming, cx),
            Reach::Refuse(error) => incoming.reply(outcome(Err(error))),
        }
    }

    /// The live pane on `host` whose PTY id is `pane`.
    fn remote_pane(&self, host: &Host, pane: &str, cx: &App) -> Option<EntityId> {
        self.watched
            .iter()
            .filter(|watched| &watched.probe.host == host)
            .filter_map(|watched| self.live_session(watched.id, cx))
            .find(|session| {
                let session = session.read(cx);
                session
                    .remote_pty
                    .as_ref()
                    .is_some_and(|id| id.to_string() == pane)
            })
            .map(|session| session.entity_id())
    }

    /// Whether a caller on `host` may name `target`: a pane of its own host, the pane that
    /// started it, or one whose agent wrote to it.
    fn reachable(&self, host: &Host, caller: Option<EntityId>, target: &Address, cx: &App) -> bool {
        let Ok(found) = self.find_pane(target, cx) else {
            // Unknown either way; the usual handling says so.
            return true;
        };
        if &found.session.read(cx).host == host {
            return true;
        }
        caller
            .and_then(|caller| self.live_session(caller, cx))
            .is_some_and(|caller| {
                let caller = caller.read(cx);
                caller.opener == Some(found.id) || caller.heard_from.contains(&found.id)
            })
    }
}

/// The pane a call names, for the methods that name one.
fn target(request: &Request) -> Option<&Address> {
    match request {
        Request::Send { to, .. } => Some(to),
        Request::Wait { target, .. }
        | Request::WaitFor { target, .. }
        | Request::Read { target, .. }
        | Request::Transcript { target, .. }
        | Request::Interrupt { target }
        | Request::Close { target } => Some(target),
        Request::List | Request::Start { .. } | Request::Run { .. } | Request::Report { .. } => {
            None
        }
    }
}

/// The rule for a call from an SSH host, given whether the pane it names (if any) is
/// `reachable` by the caller. A pane it may not reach looks like no pane at all, so a host cannot probe
/// the names of the Mac's panes.
fn reach(request: &Request, reachable: Option<bool>) -> Reach {
    match request {
        Request::Run { .. } | Request::WaitFor { .. } | Request::Report { .. } => {
            Reach::Refuse(ApiError::new(
                ErrorCode::Unsupported,
                "A pane on an SSH host cannot run commands or report pipeline steps on the Mac",
            ))
        }
        _ => match (target(request), reachable) {
            (Some(address), Some(false)) => Reach::Refuse(ApiError::new(
                ErrorCode::UnknownTarget,
                format!("No open Hive pane is called {address}; run hive agent list"),
            )),
            _ => Reach::Pass,
        },
    }
}

/// Keeps the relay of `host` running, restarting it with a growing pause after failures.
fn relay(host: Host, cx: &mut Context<Agents>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut delay = Duration::from_secs(1);
        loop {
            let (answers, pending) = async_channel::unbounded();
            let (calls, forwarded) = async_channel::unbounded();
            let started = Instant::now();
            let relay_host = host.clone();
            let executor = cx.background_executor().clone();
            let connection = cx.background_executor().spawn(crate::state::file_io::run(
                executor,
                move |cancel| {
                    relay::connect(
                        &relay_host,
                        cancel,
                        |call| {
                            let _ = calls.send_blocking(call);
                        },
                        pending,
                    )
                },
            ));
            while let Ok(call) = forwarded.recv().await {
                let answers = answers.clone();
                if this
                    .update(cx, |this, cx| this.remote_call(&host, call, answers, cx))
                    .is_err()
                {
                    return;
                }
            }
            if let Err(error) = connection.await {
                tracing::warn!(%error, %host, "agent API relay stopped");
            }
            delay = if started.elapsed() >= HEALTHY {
                Duration::from_secs(1)
            } else {
                (delay * 2).min(MAX_RETRY)
            };
            cx.background_executor().timer(delay).await;
        }
    })
}

/// The relays by host, as [`Agents`] keeps them.
pub(in crate::state::agents) type Relays = HashMap<Host, Relay>;

#[cfg(test)]
mod tests {
    use super::{Reach, reach, target};
    use hive_core::agent::api::{Address, ErrorCode, Request};

    fn send(to: &str) -> Request {
        Request::Send {
            to: Address::Name(to.into()),
            text: "hi".into(),
            wait: false,
            timeout_ms: None,
        }
    }

    #[gpui::test]
    fn a_host_pane_is_known_by_its_pty_reaches_its_host_and_answers_who_wrote_to_it(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::super::{AgentSession, Agents};
        use super::super::{Host, Path, TerminalSession};
        use gpui_kit::AppContext as _;
        use hive_core::agent::api::relay::{Answer, Forwarded};
        use hive_core::agent::api::{Call, Outcome, Response};
        use hive_core::agent::{AgentKind, AgentStatus};
        use hive_core::remote::pty::Id;
        use hive_core::terminal::{Terminal, TerminalSize};

        let host = Host::Ssh {
            target: "box".into(),
        };
        let agents = cx.new(|cx| Agents::new(None, cx));
        let pty = Id::fresh();
        let mut pane = |on: &Host, remote: Option<Id>| {
            let terminal =
                Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
            let session = cx.new(|_| {
                let mut session = TerminalSession::for_test(terminal);
                session.host = on.clone();
                session.remote_pty = remote;
                session
            });
            agents.update(cx, |agents, cx| {
                let terminal = session.read(cx).terminal().unwrap();
                agents.watch(&session, on, None, Path::new("/repo"), terminal);
            });
            session
        };
        let (local, remote) = (pane(&Host::Local, None), pane(&host, Some(pty.clone())));
        agents.update(cx, |agents, _| {
            let agent = |session: &gpui::Entity<TerminalSession>| AgentSession {
                session: session.entity_id(),
                kind: AgentKind::Codex,
                status: AgentStatus::Idle,
                reported: false,
                unread: false,
                title: None,
                name: None,
            };
            agents
                .by_worktree
                .insert((Host::Local, "/repo".into()), vec![agent(&local)]);
            agents
                .by_worktree
                .insert((host.clone(), "/repo".into()), vec![agent(&remote)]);
        });
        let (answers, answered) = async_channel::unbounded();
        let ask = |request, cx: &mut gpui::TestAppContext| {
            let call = Call {
                from: Some(local.entity_id().as_u64()),
                pane: Some(pty.to_string()),
                request,
            };
            agents.update(cx, |agents, cx| {
                agents.remote_call(&host, Forwarded { id: 1, call }, answers.clone(), cx)
            });
            cx.run_until_parked();
            let Answer { id, outcome } = answered.try_recv().unwrap();
            assert_eq!(id, 1);
            outcome
        };
        let read_local = || Request::Read {
            target: Address::Terminal(local.entity_id().as_u64()),
            lines: None,
        };

        // The pane is the one its PTY names, whatever `from` the host claims.
        let Outcome::Result(Response::Agents { agents: listed, .. }) = ask(Request::List, cx)
        else {
            panic!("list failed");
        };
        assert_eq!(listed.len(), 1, "only its own host");
        assert!(listed[0].me && listed[0].id == remote.entity_id().as_u64());

        let Outcome::Error(refused) = ask(read_local(), cx) else {
            panic!("a pane on the Mac was read from the host");
        };
        assert_eq!(refused.code, ErrorCode::UnknownTarget);

        remote.update(cx, |session, _| session.heard_from.push(local.entity_id()));
        assert!(matches!(
            ask(read_local(), cx),
            Outcome::Result(Response::Text { .. })
        ));
    }

    #[test]
    fn a_host_never_runs_commands_or_reports_on_the_mac() {
        let run = Request::Run {
            name: "dev".into(),
            command: "make".into(),
            tab: false,
        };
        assert!(matches!(reach(&run, None), Reach::Refuse(e) if e.code == ErrorCode::Unsupported));
        let watch = Request::WaitFor {
            target: Address::Name("dev".into()),
            text: "ready".into(),
            timeout_ms: None,
        };
        assert!(matches!(reach(&watch, Some(true)), Reach::Refuse(_)));
    }

    #[test]
    fn a_pane_out_of_reach_looks_like_no_pane_and_the_rest_pass() {
        let refused = reach(&send("lead"), Some(false));
        assert!(
            matches!(refused, Reach::Refuse(e) if e.code == ErrorCode::UnknownTarget
                && e.message.contains("No open Hive pane is called lead"))
        );
        assert_eq!(reach(&send("lead"), Some(true)), Reach::Pass);
        assert_eq!(reach(&Request::List, None), Reach::Pass);
        let interrupt = Request::Interrupt {
            target: Address::Terminal(7),
        };
        assert_eq!(target(&interrupt), Some(&Address::Terminal(7)));
    }
}

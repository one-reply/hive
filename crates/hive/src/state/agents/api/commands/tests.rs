use super::{
    Address, Agents, CommandState, ErrorCode, Host, Incoming, Instant, Outcome, Path, Request,
    Response, SessionStatus, Terminal, TerminalSession, WATCH_TEXT_LIMIT, Watch, check_run,
    check_watch, settle_watch,
};
use gpui_kit::{self as gpui, AppContext as _};
use hive_core::agent::api::Call;
use hive_core::terminal::TerminalSize;

#[gpui::test]
fn a_command_pane_is_readable_but_never_an_agent_and_list_reports_its_exit(
    cx: &mut gpui::TestAppContext,
) {
    use std::time::Duration;

    let agents = cx.new(|cx| Agents::new(None, cx));
    let mut pane = |command: Option<&str>| {
        let script = command.unwrap_or("sleep 30");
        let process = Host::Local.command("/bin/sh", &["-c", script], None);
        let terminal = Terminal::spawn_command(process, None, TerminalSize::new(80, 24)).unwrap();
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

fn watched(
    agents: &gpui::Entity<Agents>,
    cx: &mut gpui::TestAppContext,
) -> gpui::Entity<TerminalSession> {
    let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
    let session = cx.new(|_| TerminalSession::for_test(terminal));
    agents.update(cx, |agents, cx| {
        let terminal = session.read(cx).terminal().unwrap();
        agents.watch(&session, &Host::Local, None, Path::new("/repo"), terminal);
    });
    session
}

fn command_pane(cx: &mut gpui::TestAppContext) -> gpui::Entity<TerminalSession> {
    cx.new(|_| {
        let mut session = TerminalSession::starting_for_test();
        session.name = Some("dev".into());
        session.command = Some("cat".into());
        session
    })
}

fn run(from: u64) -> (Incoming, async_channel::Receiver<Outcome>) {
    Incoming::new(Call {
        from: Some(from),
        pane: None,
        request: Request::Run {
            name: "dev".into(),
            command: "cat".into(),
            tab: false,
        },
    })
}

#[gpui::test]
fn run_cannot_return_running_until_the_pane_is_addressable(cx: &mut gpui::TestAppContext) {
    let agents = cx.new(|cx| Agents::new(None, cx));
    let caller = watched(&agents, cx);
    let id = caller.entity_id().as_u64();
    let dev = command_pane(cx);
    let (call, response) = run(id);
    let (duplicate, rejection) = run(id);
    agents.update(cx, |agents, cx| {
            agents.handle(call, cx);
            agents.started("dev", Ok(dev.clone()), cx);
            agents.settle_commands(Instant::now(), cx);
            assert!(response.is_empty() && !response.is_closed());
            assert!(agents.name_taken("dev", cx));
            agents.handle(duplicate, cx);
            assert!(matches!(rejection.try_recv(), Ok(Outcome::Error(error)) if error.code == ErrorCode::NameTaken));
            let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
            dev.update(cx, |session, _| session.status = SessionStatus::Ready(terminal));
            agents.settle_commands(Instant::now(), cx);
            assert!(response.is_empty());
            agents.watch(&dev, &Host::Local, None, Path::new("/repo"), dev.read(cx).terminal().unwrap());
            agents.settle_commands(Instant::now(), cx);
            assert!(matches!(response.try_recv(), Ok(Outcome::Result(Response::Command { command })) if command.id == dev.entity_id().as_u64()));
            let target = Address::Name("dev".into());
            let (wait, _reply) = Incoming::new(Call {
                from: Some(id),
                pane: None,
                request: Request::Wait { target, timeout_ms: None },
            });
            agents.handle(wait, cx);
            assert_eq!(agents.watches.len(), 1);
            assert_eq!(agents.watches[0].session, dev.entity_id());
        });
}

#[gpui::test]
fn failed_and_closed_command_panes_release_their_names(cx: &mut gpui::TestAppContext) {
    let agents = cx.new(|cx| Agents::new(None, cx));
    let caller = watched(&agents, cx);
    for code in [ErrorCode::Unavailable, ErrorCode::AgentGone] {
        let dev = command_pane(cx);
        let (call, response) = run(caller.entity_id().as_u64());
        agents.update(cx, |agents, cx| {
            agents.handle(call, cx);
            agents.started("dev", Ok(dev.clone()), cx);
        });
        if code == ErrorCode::Unavailable {
            dev.update(cx, |session, _| {
                session.status = SessionStatus::Failed("PTY launch failed".into())
            });
        } else {
            drop(dev);
        }
        agents.update(cx, |agents, cx| {
            agents.settle_commands(Instant::now(), cx);
            assert!(matches!(response.try_recv(), Ok(Outcome::Error(error)) if error.code == code));
            assert!(!agents.name_taken("dev", cx));
        });
    }
}

#[gpui::test]
fn abandoned_wait_for_is_forgotten_on_the_next_poll(cx: &mut gpui::TestAppContext) {
    let agents = cx.new(|cx| Agents::new(None, cx));
    let dev = watched(&agents, cx);
    dev.update(cx, |session, _| {
        session.name = Some("dev".into());
        session.command = Some("cat".into());
    });
    let target = Address::Name("dev".into());
    let wait = |text: &str| {
        Incoming::new(Call {
            from: None,
            pane: None,
            request: Request::WaitFor {
                target: target.clone(),
                text: text.into(),
                timeout_ms: None,
            },
        })
    };
    let (call, response) = wait("ready");
    let (other, active) = wait("started");
    agents.update(cx, |agents, cx| {
        agents.handle(call, cx);
        agents.handle(other, cx);
        agents.settle_commands(Instant::now(), cx);
        assert_eq!(agents.watches.len(), 2);
        drop(response);
        assert!(agents.watches[0].reply.is_abandoned());
        agents.settle_commands(Instant::now(), cx);
        assert_eq!(agents.watches.len(), 1);
        assert_eq!(agents.watches[0].text.as_deref(), Some("started"));
        assert!(!active.is_closed());
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        parser.advance(
            &mut *dev.read(cx).terminal().unwrap().term().lock(),
            b"started",
        );
        agents.settle_commands(Instant::now(), cx);
        assert!(agents.watches.is_empty());
        assert!(matches!(
            active.try_recv(),
            Ok(Outcome::Result(Response::Command { .. }))
        ));
    });
}

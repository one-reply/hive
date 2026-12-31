//! Whether Hive may restart itself for an update without cutting an agent off.
use super::*;

/// Keystrokes this recent mean the user is typing to the agent; a restart would drop the line.
const TYPING: Duration = Duration::from_secs(2);

/// Whether the agent's turn is open once it reports `status`. Work opens one; finishing,
/// failing or going idle closes it. A question or approval leaves it as it was: asked while
/// working it is the middle of a turn, while Claude Code's idle prompt after a finished
/// response and its trust prompt at start are not.
pub(super) fn turn_open(was_open: bool, status: AgentStatus) -> bool {
    match status {
        AgentStatus::Working => true,
        AgentStatus::WaitingInput | AgentStatus::WaitingApproval => was_open,
        AgentStatus::Idle | AgentStatus::Done | AgentStatus::Failed => false,
    }
}

impl Agents {
    /// How many agents a restart at `now` would cut off: those with a turn still open, or with
    /// output or typing in their terminal, which is all an agent without reports shows. They
    /// are taken from the agents a quit asks about, this Mac's: one on an SSH host runs on
    /// without it.
    pub(crate) fn busy(&self, now: Instant) -> usize {
        self.all()
            .filter(|((host, _), agent)| {
                host.is_local()
                    // A job under an owner runs on through the restart.
                    && !self.is_hosted(agent.session)
                    && self.watched.iter().any(|watched| {
                        watched.id == agent.session
                            && (watched.turn_open
                                || watched.probe.activity.is_streaming(now)
                                || watched.probe.activity.had_input_within(TYPING, now))
                    })
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AgentKind, AgentStatus, Agents, Duration, Host, Instant, Path, Sighting, Terminal,
        TerminalSession, turn_open,
    };
    use gpui_kit::{self as gpui, AppContext as _};
    use hive_core::agent::hooks;
    use hive_core::terminal::TerminalSize;

    #[test]
    fn only_work_opens_a_turn_and_a_question_keeps_it_as_it_was() {
        use AgentStatus::{Done, Failed, Idle, WaitingApproval, WaitingInput, Working};
        for was_open in [false, true] {
            assert!(turn_open(was_open, Working));
            for status in [WaitingInput, WaitingApproval] {
                assert_eq!(turn_open(was_open, status), was_open, "{status:?}");
            }
            for status in [Idle, Done, Failed] {
                assert!(!turn_open(was_open, status), "{status:?}");
            }
        }
    }

    #[gpui::test]
    fn a_restart_waits_for_open_turns_and_typing_but_not_for_an_idle_prompt(
        cx: &mut gpui::TestAppContext,
    ) {
        use AgentStatus::{Done, Idle, WaitingApproval, WaitingInput, Working};
        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let session = cx.new(|_| TerminalSession::for_test(terminal));
        let id = session.entity_id();
        let agents = cx.new(|cx| Agents::new(None, cx));
        agents.update(cx, |agents, cx| {
            let terminal = session.read(cx).terminal().unwrap();
            let kind = AgentKind::ClaudeCode;
            agents.watch(&session, &Host::Local, Some(kind), Path::new("/"), terminal);
            let sighting = Sighting {
                host: Host::Local,
                id,
                worktree: "/".into(),
                kind,
                status: Idle,
                conversation: None,
                discovery: None,
            };
            agents.apply(Ok(vec![sighting]), Instant::now(), cx);
        });
        // Long past anything the terminal printed or was sent.
        let quiet = || Instant::now() + Duration::from_secs(60);
        let after = |status, cx: &mut gpui::TestAppContext| {
            agents.update(cx, |agents, cx| {
                agents.report_status(id, status, cx);
                agents.busy(quiet())
            })
        };

        // The trust prompt before the first turn.
        assert_eq!(after(Some(WaitingApproval), cx), 0);
        assert_eq!(after(Some(Working), cx), 1);
        // A permission prompt or a question in the middle of the turn.
        assert_eq!(after(Some(WaitingApproval), cx), 1);
        assert_eq!(after(Some(WaitingInput), cx), 1);
        assert_eq!(after(Some(Done), cx), 0);
        // Claude Code asks for input once it has sat at its prompt.
        assert_eq!(after(Some(WaitingInput), cx), 0);
        assert_eq!(after(Some(Working), cx), 1);
        // A withdrawn report ends what it said.
        assert_eq!(after(None, cx), 0);

        // Taken before the keystrokes, so a slow test machine cannot age them out.
        let typed_at = Instant::now();
        agents.read_with(cx, |_, cx| {
            session.read(cx).terminal().unwrap().write("half a prompt");
        });
        agents.read_with(cx, |agents, _| {
            assert_eq!(agents.busy(typed_at), 1);
            assert_eq!(agents.busy(quiet()), 0);
        });
    }

    #[gpui::test]
    fn a_hosted_agent_answers_to_its_own_address_and_outlives_a_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
        let session = cx.new(|_| TerminalSession::for_test(terminal));
        let id = session.entity_id();
        let address = 1 << 52 | 7;
        let agents = cx.new(|cx| Agents::new(None, cx));
        agents.update(cx, |agents, cx| {
            let terminal = session.read(cx).terminal().unwrap();
            let kind = AgentKind::ClaudeCode;
            agents.watch(&session, &Host::Local, Some(kind), Path::new("/"), terminal);
            agents.identify(id, address, Some(1));
            let sighting = Sighting {
                host: Host::Local,
                id,
                worktree: "/".into(),
                kind,
                status: AgentStatus::Idle,
                conversation: None,
                discovery: None,
            };
            agents.apply(Ok(vec![sighting]), Instant::now(), cx);
            let report = |terminal| hooks::Report {
                terminal,
                session: None,
                status: Some(AgentStatus::Working),
                idle_prompt: false,
                path: None,
            };
            // Another run of Hive may have had a pane with this entity id.
            agents.apply_reports(vec![report(id.as_u64())], cx);
            assert_eq!(agents.watched[0].reported, None);
            agents.apply_reports(vec![report(address)], cx);
            assert_eq!(agents.watched[0].reported, Some(AgentStatus::Working));

            // Its turn is open, and a restart cuts nothing off.
            assert!(agents.is_hosted(id));
            assert_eq!(agents.busy(Instant::now()), 0);
        });
    }
}

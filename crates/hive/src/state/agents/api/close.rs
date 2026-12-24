//! `hive agent close`: an agent closes a pane it opened with `start`. Every other pane is the
//! user's, so it stays.
use super::*;

impl Agents {
    pub(super) fn close(
        &mut self,
        from: Option<u64>,
        target: &Address,
        cx: &mut Context<Self>,
    ) -> Result<Response, ApiError> {
        self.sender(from, cx)?;
        let found = self.find_pane(target, cx)?;
        let session = found.session.read(cx);
        let owned = session
            .opener
            .is_some_and(|opener| Some(self.address(opener)) == from);
        let status = if session.exited {
            None
        } else {
            self.recipient(found.id).status
        };
        check_close(target, owned, status)?;
        // The closer knows the helper is gone; an "exited" report would only be noise.
        if let Some(watched) = self.watched.iter_mut().find(|w| w.id == found.id) {
            watched.helper = None;
        }
        cx.emit(AgentsEvent::Close(found.id));
        Ok(Response::Closed)
    }
}

/// Closing ends the agent's process, so a turn in progress is lost and a dialog is the
/// user's to answer first.
fn check_close(target: &Address, owned: bool, status: Option<AgentStatus>) -> Result<(), ApiError> {
    if !owned {
        return Err(ApiError::new(
            ErrorCode::NotOwner,
            format!("You did not open {target} in this run of Hive; it is the user's to close"),
        ));
    }
    match status {
        Some(AgentStatus::Working) => Err(ApiError::new(
            ErrorCode::NotReady,
            format!("{target} is working; interrupt it or wait for it first"),
        )),
        Some(AgentStatus::WaitingApproval | AgentStatus::WaitingInput) => Err(ApiError::new(
            ErrorCode::AgentBlocked,
            format!("{target} waits for the user; ask the user to look at its pane"),
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Address, AgentStatus, ErrorCode, check_close};
    use gpui_kit as gpui;

    #[gpui::test]
    fn an_agent_closes_only_the_tile_it_opened_and_list_names_who_opened_whom(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::super::{AgentSession, Agents, AgentsEvent};
        use super::super::{Host, Path, Response, TerminalSession};
        use gpui_kit::AppContext as _;
        use hive_core::agent::AgentKind;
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
        let (parent, helper, stranger) = (pane(), pane(), pane());
        helper.update(cx, |session, _| session.opener = Some(parent.entity_id()));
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
            agents.by_worktree.insert(
                (Host::Local, "/repo".into()),
                vec![agent(&parent), agent(&helper), agent(&stranger)],
            );
        });
        let closed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = closed.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&agents, move |_, event: &AgentsEvent, _| {
                if let AgentsEvent::Close(session) = event {
                    sink.borrow_mut().push(*session);
                }
            })
        });
        let id = |session: &gpui::Entity<TerminalSession>| session.entity_id().as_u64();

        agents.read_with(cx, |agents, cx| {
            let listed = agents.infos(Some(id(&parent)), cx);
            let entry = |session| listed.iter().find(|info| info.id == id(session)).unwrap();
            assert!(entry(&parent).me && !entry(&helper).me);
            assert_eq!(entry(&helper).parent, Some(id(&parent)));
            assert_eq!(entry(&stranger).parent, None);
        });
        agents.update(cx, |agents, cx| {
            let target = Address::Terminal(id(&helper));
            let refused = agents.close(Some(id(&stranger)), &target, cx);
            assert_eq!(refused.unwrap_err().code, ErrorCode::NotOwner);
            let not_opened = Address::Terminal(id(&stranger));
            let refused = agents.close(Some(id(&parent)), &not_opened, cx);
            assert_eq!(refused.unwrap_err().code, ErrorCode::NotOwner);
            assert!(matches!(
                agents.close(Some(id(&parent)), &target, cx),
                Ok(Response::Closed)
            ));
        });
        cx.run_until_parked();
        assert_eq!(*closed.borrow(), [helper.entity_id()]);
    }

    #[test]
    fn only_the_pane_that_opened_a_tile_may_close_it_and_never_mid_turn() {
        let target = Address::Name("helper".into());
        let code = |owned, status| check_close(&target, owned, status).unwrap_err().code;
        assert_eq!(code(false, None), ErrorCode::NotOwner);
        assert_eq!(code(false, Some(AgentStatus::Idle)), ErrorCode::NotOwner);
        assert_eq!(code(true, Some(AgentStatus::Working)), ErrorCode::NotReady);
        for status in [AgentStatus::WaitingApproval, AgentStatus::WaitingInput] {
            assert_eq!(code(true, Some(status)), ErrorCode::AgentBlocked);
        }
        for status in [
            None,
            Some(AgentStatus::Idle),
            Some(AgentStatus::Done),
            Some(AgentStatus::Failed),
        ] {
            assert!(check_close(&target, true, status).is_ok(), "{status:?}");
        }
    }
}

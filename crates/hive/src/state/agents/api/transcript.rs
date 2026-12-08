//! `hive agent read --transcript`: an agent's last final answers, read from its CLI's
//! transcript instead of the screen, where a full-screen TUI shows only its last page.
use super::*;
use hive_core::agent::conversation::transcript::{self, TranscriptError};
use hive_core::agent::launch::ResumeSession;

impl Agents {
    /// Checks the pane on the UI thread, then reads the file in the background: a transcript
    /// tail can be megabytes.
    pub(super) fn transcript(
        &self,
        target: &Address,
        last: Option<usize>,
        incoming: Incoming,
        cx: &mut Context<Self>,
    ) {
        let session = match self.conversation(target, cx) {
            Ok(session) => session,
            Err(error) => return incoming.reply(Outcome::Error(error)),
        };
        let target = target.clone();
        cx.background_executor()
            .spawn(async move {
                let answers = transcript::last_answers(&session, last.unwrap_or(1));
                incoming.reply(outcome(messages(&target, answers)));
            })
            .detach();
    }

    pub(super) fn conversation(
        &self,
        target: &Address,
        cx: &App,
    ) -> Result<ResumeSession, ApiError> {
        let session = self.readable(target, cx)?;
        let session = session.read(cx);
        // The transcript is a file on the SSH host, which this reader cannot open.
        if session.remote_pty.is_some() {
            return Err(ApiError::new(
                ErrorCode::Unsupported,
                format!(
                    "{target} runs on {}; its transcript stays there. Use hive agent read {target} for its screen",
                    session.host
                ),
            ));
        }
        session.resume.clone().ok_or_else(|| {
            ApiError::new(
                ErrorCode::NotReady,
                format!(
                    "Hive does not know the conversation of {target} yet; \
                     use hive agent read {target} for its screen"
                ),
            )
        })
    }
}

fn messages(
    target: &Address,
    answers: Result<Vec<String>, TranscriptError>,
) -> Result<Response, ApiError> {
    let screen = format!("use hive agent read {target} for its screen");
    match answers {
        Ok(messages) if messages.is_empty() => Err(ApiError::new(
            ErrorCode::NotReady,
            format!("{target} has not finished a turn yet; wait for it first"),
        )),
        Ok(messages) => Ok(Response::Messages { messages }),
        Err(error @ TranscriptError::Unsupported(_)) => Err(ApiError::new(
            ErrorCode::Unsupported,
            format!("{error}; {screen}"),
        )),
        Err(error @ TranscriptError::Missing { .. }) => Err(ApiError::new(
            ErrorCode::NotReady,
            format!("{error}; {screen}"),
        )),
        Err(error @ TranscriptError::Unreadable { .. }) => {
            tracing::warn!(%error, "cannot read an agent transcript");
            Err(ApiError::new(
                ErrorCode::Unavailable,
                format!("{error}; {screen}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Address, ErrorCode, Response, TranscriptError, messages};
    use hive_core::agent::AgentKind;

    #[test]
    fn a_transcript_without_an_answer_is_never_answered_with_the_screen() {
        let target = Address::Name("helper".into());
        let code = |answers| messages(&target, answers).unwrap_err().code;
        assert_eq!(code(Ok(Vec::new())), ErrorCode::NotReady);
        let unsupported = Err(TranscriptError::Unsupported(AgentKind::OpenCode));
        assert_eq!(code(unsupported), ErrorCode::Unsupported);
        let missing = Err(TranscriptError::Missing { id: "x".into() });
        assert_eq!(code(missing), ErrorCode::NotReady);
        let unreadable = Err(TranscriptError::Unreadable { path: "/t".into() });
        assert_eq!(code(unreadable), ErrorCode::Unavailable);
        assert_eq!(
            messages(&target, Ok(vec!["done".into()])).unwrap(),
            Response::Messages {
                messages: vec!["done".into()]
            }
        );
    }
}

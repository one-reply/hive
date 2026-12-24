//! An agent with no status of its own calls for the user when its terminal rings: BEL,
//! `OSC 9` or `OSC 777;notify`. An agent that reports its status says so itself, so its rings
//! are not heard.
use super::*;

/// A ring this soon after input answers it, such as a completion with nothing to complete.
const ECHO: Duration = Duration::from_millis(400);
/// A program that rang within this long has not stopped ringing.
const QUIET: Duration = Duration::from_secs(10);

/// Whether a ring at `rang` says something new, given the one before it and when input last
/// went into the terminal. Without the `previous` rule a program that keeps ringing would
/// call again each time the user has looked at it.
fn is_new_call(previous: Option<Instant>, rang: Instant, typed: Option<Instant>) -> bool {
    let echo = typed.is_some_and(|typed| rang.saturating_duration_since(typed) < ECHO);
    let resting = previous.is_none_or(|previous| {
        rang.saturating_duration_since(previous) >= QUIET
            || typed.is_some_and(|typed| typed > previous)
    });
    !echo && resting
}

impl Agents {
    /// Takes the rings since the last poll: marks the agents that now call for the user and
    /// drops the mark of those the user has answered.
    pub(super) fn hear_calls(&mut self, cx: &mut Context<Self>) {
        for watched in &mut self.watched {
            let ring = watched.program.take_ring();
            let Some(session) = watched.session.upgrade() else {
                continue;
            };
            let typed = session.read(cx).typed_at;
            if typed
                .zip(watched.rang)
                .is_some_and(|(typed, rang)| typed > rang)
            {
                watched.called = false;
            }
            let Some(rang) = ring else {
                continue;
            };
            let new = is_new_call(watched.rang.replace(rang), rang, typed);
            // A shell without an agent calls nobody.
            if new && !watched.called && watched.sighted.is_some() && watched.reported.is_none() {
                watched.called = true;
                cx.emit(AgentsEvent::Attention(
                    watched.id,
                    AgentStatus::WaitingInput,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, ECHO, Instant, QUIET, is_new_call};

    #[test]
    fn a_ring_is_new_unless_it_echoes_input_or_the_program_never_stopped_ringing() {
        let start = Instant::now() + QUIET;
        let moment = Duration::from_millis(1);
        assert!(is_new_call(None, start, None));

        // The user's own key rang it; a ring long after their input is the program's own.
        assert!(!is_new_call(None, start, Some(start - moment)));
        assert!(is_new_call(None, start, Some(start - ECHO)));
        // Input after the ring already answered it.
        assert!(!is_new_call(None, start, Some(start + moment)));

        // Still ringing: nothing new until it has rested.
        let previous = Some(start - QUIET + moment);
        assert!(!is_new_call(previous, start, None));
        assert!(is_new_call(Some(start - QUIET), start, None));
        // The user answered the ring before this one, so this is another request.
        assert!(is_new_call(previous, start, Some(start - ECHO)));
    }
}

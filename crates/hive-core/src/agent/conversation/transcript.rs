//! The final answers of a conversation, read from the transcript its CLI writes.
//!
//! An answer is what the agent said when its turn ended, without the tool calls, thinking and
//! progress notes before it. Claude Code writes each content block as its own line and marks
//! the response that ended the turn with a `stop_reason` other than `tool_use`; Codex writes a
//! `task_complete` event with the turn's last agent message. Only a bounded tail of the file is
//! read, widened until it holds enough answers.
use super::{claude_config_directory, codex, read_tail};
use crate::agent::{AgentKind, launch::ResumeSession};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Most answers one call returns.
pub const MAX_ANSWERS: usize = 20;
/// Tail windows tried in turn; a long tool result between two answers needs a wider one.
const TAILS: [u64; 3] = [64 * 1024, 1024 * 1024, 16 * 1024 * 1024];
/// Text returned in all, well inside the socket's 4 MiB reply.
const TEXT_LIMIT: usize = 256 * 1024;
const CUT_NOTE: &str = "\n[… cut by Hive]";

/// Why the answers could not be read.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TranscriptError {
    /// The CLI keeps no transcript Hive can read.
    #[error("Hive cannot read the transcript of {0:?} conversations")]
    Unsupported(AgentKind),
    /// No transcript file names this conversation yet.
    #[error("no transcript of conversation {id} was found")]
    Missing {
        /// The conversation looked for.
        id: String,
    },
    /// The file exists but could not be read.
    #[error("cannot read transcript {path}")]
    Unreadable {
        /// The transcript file.
        path: PathBuf,
    },
}

/// Blocking: the last `count` (1..=[`MAX_ANSWERS`]) final answers of `session`, oldest first.
/// Fewer when the conversation has fewer; empty before its first turn ends.
pub fn last_answers(session: &ResumeSession, count: usize) -> Result<Vec<String>, TranscriptError> {
    let parse: fn(&[u8]) -> Vec<String> = match session.agent() {
        AgentKind::ClaudeCode => claude_answers,
        AgentKind::Codex => codex_answers,
        other => return Err(TranscriptError::Unsupported(other)),
    };
    let missing = || TranscriptError::Missing {
        id: session.id().to_owned(),
    };
    let path = match session.agent() {
        AgentKind::ClaudeCode => claude_transcript(
            &claude_config_directory().ok_or_else(missing)?,
            session.id(),
        ),
        _ => codex_rollout(&codex::home().ok_or_else(missing)?, session.id()),
    }
    .ok_or_else(missing)?;
    read_answers(&path, count.clamp(1, MAX_ANSWERS), parse)
}

fn read_answers(
    path: &Path,
    count: usize,
    parse: fn(&[u8]) -> Vec<String>,
) -> Result<Vec<String>, TranscriptError> {
    let unreadable = || TranscriptError::Unreadable {
        path: path.to_owned(),
    };
    let length = std::fs::metadata(path).map_err(|_| unreadable())?.len();
    let mut answers = Vec::new();
    for limit in TAILS {
        answers = parse(&read_tail(path, limit).ok_or_else(unreadable)?);
        if answers.len() >= count || length <= limit {
            break;
        }
    }
    let keep = answers.len().saturating_sub(count);
    answers.drain(..keep);
    Ok(bounded(answers))
}

/// Drops the oldest answers past [`TEXT_LIMIT`], and cuts the newest one if it alone is larger.
fn bounded(mut answers: Vec<String>) -> Vec<String> {
    let mut total = 0;
    let Some(over) = answers.iter().rposition(|answer| {
        total += answer.len();
        total > TEXT_LIMIT
    }) else {
        return answers;
    };
    if over + 1 == answers.len() {
        let mut newest = answers.pop().unwrap_or_default();
        let mut cut = TEXT_LIMIT - CUT_NOTE.len();
        while !newest.is_char_boundary(cut) {
            cut -= 1;
        }
        newest.truncate(cut);
        newest.push_str(CUT_NOTE);
        return vec![newest];
    }
    answers.drain(..=over);
    answers
}

/// `<config>/projects/<folder of the cwd>/<id>.jsonl`; the folder is searched, as the agent's
/// directory at launch may differ from the pane's worktree.
fn claude_transcript(config: &Path, id: &str) -> Option<PathBuf> {
    let file = format!("{id}.jsonl");
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .map(|folder| folder.path().join(&file))
        .find(|path| path.is_file())
}

/// `sessions/<year>/<month>/<day>/rollout-<time>-<id>.jsonl`.
fn codex_rollout(home: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    codex::rollout_files(&home.join("sessions"))
        .into_iter()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(&suffix))
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    is_sidechain: bool,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    stop_reason: Option<String>,
    #[serde(default)]
    content: Vec<serde_json::Value>,
}

/// Lines that do not parse, a cut first or last line included, are skipped.
fn claude_answers(tail: &[u8]) -> Vec<String> {
    tail.split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<ClaudeLine>(line).ok())
        .filter(|line| line.kind == "assistant" && !line.is_sidechain)
        .filter_map(|line| line.message)
        .filter(|message| {
            message
                .stop_reason
                .as_deref()
                .is_some_and(|reason| reason != "tool_use")
        })
        .filter_map(|message| {
            let text: Vec<&str> = message
                .content
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            let text = text.join("\n");
            (!text.trim().is_empty()).then_some(text)
        })
        .collect()
}

#[derive(Deserialize)]
struct CodexLine {
    #[serde(rename = "type")]
    kind: String,
    payload: CodexEvent,
}

#[derive(Deserialize)]
struct CodexEvent {
    #[serde(rename = "type")]
    kind: Option<String>,
    last_agent_message: Option<String>,
}

/// An interrupted turn completes without a message and is skipped.
fn codex_answers(tail: &[u8]) -> Vec<String> {
    tail.split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<CodexLine>(line).ok())
        .filter(|line| line.kind == "event_msg")
        .filter(|line| line.payload.kind.as_deref() == Some("task_complete"))
        .filter_map(|line| line.payload.last_agent_message)
        .filter(|text| !text.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::conversation::history::tests::scratch;

    /// Shapes captured from Claude Code 2.1.339 on macOS, values replaced and fields trimmed.
    const CLAUDE_THINKING: &str = r#"{"parentUuid":"866b","isSidechain":false,"type":"assistant","uuid":"d45d","timestamp":"2026-12-08T09:59:40.405Z","sessionId":"5ebe5ee3-3ce0-4fcc-bc17-d169f8d5cb9b","version":"2.1.339","message":{"id":"msg_01","type":"message","role":"assistant","model":"claude-opus-5-5","stop_reason":"tool_use","content":[{"type":"thinking","thinking":"plan","signature":"x"}]}}"#;
    const CLAUDE_PROGRESS: &str = r#"{"parentUuid":"d45d","isSidechain":false,"type":"assistant","uuid":"d45e","sessionId":"5ebe5ee3-3ce0-4fcc-bc17-d169f8d5cb9b","version":"2.1.339","message":{"id":"msg_01","type":"message","role":"assistant","stop_reason":"tool_use","content":[{"type":"text","text":"Let me look at the tests."}]}}"#;
    const CLAUDE_TOOL: &str = r#"{"parentUuid":"d45e","isSidechain":false,"type":"assistant","uuid":"d45f","sessionId":"5ebe5ee3-3ce0-4fcc-bc17-d169f8d5cb9b","version":"2.1.339","message":{"id":"msg_01","type":"message","role":"assistant","stop_reason":"tool_use","content":[{"type":"tool_use","id":"toolu_01","name":"Bash","input":{"command":"cargo test"}}]}}"#;
    const CLAUDE_RESULT: &str = r#"{"parentUuid":"d45f","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_01","type":"tool_result","content":"ok"}]},"uuid":"d460","sessionId":"5ebe5ee3-3ce0-4fcc-bc17-d169f8d5cb9b"}"#;
    const CLAUDE_ANSWER: &str = r#"{"parentUuid":"d460","isSidechain":false,"type":"assistant","uuid":"d461","timestamp":"2026-12-08T09:59:45.405Z","sessionId":"5ebe5ee3-3ce0-4fcc-bc17-d169f8d5cb9b","version":"2.1.339","message":{"id":"msg_02","type":"message","role":"assistant","model":"claude-opus-5-5","stop_reason":"end_turn","content":[{"type":"text","text":"All 12 tests pass."}]}}"#;
    const CLAUDE_FINAL_THINKING: &str = r#"{"isSidechain":false,"type":"assistant","uuid":"d462","message":{"id":"msg_02","stop_reason":"end_turn","content":[{"type":"thinking","thinking":"done","signature":"x"}]}}"#;
    const CLAUDE_SIDECHAIN: &str = r#"{"isSidechain":true,"type":"assistant","uuid":"d463","message":{"id":"msg_03","stop_reason":"end_turn","content":[{"type":"text","text":"subagent report"}]}}"#;

    /// Shapes captured from Codex 0.174.0 on macOS, values replaced.
    const CODEX_STARTED: &str = r#"{"timestamp":"2026-12-08T09:55:33.000Z","ordinal":1,"type":"event_msg","payload":{"type":"task_started","turn_id":"01a25514-73b5-7cc1-a348-ff02b93b22c4"}}"#;
    const CODEX_MESSAGE: &str = r#"{"timestamp":"2026-12-08T09:55:40.000Z","ordinal":20,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Checking the conflicts."}]}}"#;
    const CODEX_COMPLETE: &str = r#"{"timestamp":"2026-12-08T09:56:51.468Z","ordinal":113,"type":"event_msg","payload":{"type":"task_complete","root_turn_id":"01a25514-73b5-7cc1-a348-ff02b93b22c4","turn_id":"01a25514-73b5-7cc1-a348-ff02b93b22c4","last_agent_message":"Resolved both conflicts.","started_at":1796723733,"completed_at":1796723811,"duration_ms":78010,"time_to_first_token_ms":2819}}"#;
    const CODEX_INTERRUPTED: &str = r#"{"timestamp":"2026-12-08T09:57:00.000Z","ordinal":130,"type":"event_msg","payload":{"type":"task_complete","turn_id":"01a25515","last_agent_message":null}}"#;

    fn lines(lines: &[&str]) -> Vec<u8> {
        (lines.join("\n") + "\n").into_bytes()
    }

    #[test]
    fn a_claude_answer_is_the_text_that_ended_the_turn() {
        let tail = lines(&[
            CLAUDE_THINKING,
            CLAUDE_PROGRESS,
            CLAUDE_TOOL,
            CLAUDE_RESULT,
            CLAUDE_ANSWER,
            CLAUDE_FINAL_THINKING,
            CLAUDE_SIDECHAIN,
        ]);
        assert_eq!(claude_answers(&tail), ["All 12 tests pass."]);
    }

    #[test]
    fn cut_and_garbage_lines_are_skipped() {
        let cut = &CLAUDE_ANSWER[..CLAUDE_ANSWER.len() / 2];
        let mut tail = lines(&[CLAUDE_ANSWER, "\u{0}\u{1}not json", "{}", "[1]"]);
        tail.extend_from_slice(cut.as_bytes());
        assert_eq!(claude_answers(&tail), ["All 12 tests pass."]);
        assert!(claude_answers(b"").is_empty());
        assert!(claude_answers(&[0xff, 0xfe, b'\n']).is_empty());
        assert!(codex_answers(&tail).is_empty());
    }

    #[test]
    fn a_codex_answer_is_the_last_message_of_a_completed_task() {
        let tail = lines(&[
            CODEX_STARTED,
            CODEX_MESSAGE,
            CODEX_COMPLETE,
            CODEX_INTERRUPTED,
        ]);
        assert_eq!(codex_answers(&tail), ["Resolved both conflicts."]);
    }

    #[test]
    fn the_newest_answers_are_returned_oldest_first() {
        let directory = scratch("transcript-count");
        let path = directory.join("t.jsonl");
        let answer = |n: u32| CLAUDE_ANSWER.replace("All 12 tests pass.", &format!("answer {n}"));
        let all: Vec<String> = (1..=4).map(answer).collect();
        std::fs::write(
            &path,
            lines(&all.iter().map(String::as_str).collect::<Vec<_>>()),
        )
        .unwrap();
        assert_eq!(
            read_answers(&path, 2, claude_answers).unwrap(),
            ["answer 3", "answer 4"]
        );
        assert_eq!(read_answers(&path, 9, claude_answers).unwrap().len(), 4);
        let missing = read_answers(&directory.join("gone"), 1, claude_answers);
        assert!(matches!(missing, Err(TranscriptError::Unreadable { .. })));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_answer_behind_a_long_tool_result_is_found_in_a_wider_tail() {
        let directory = scratch("transcript-wide");
        let path = directory.join("t.jsonl");
        let huge = CLAUDE_RESULT.replace("\"ok\"", &format!("\"{}\"", "x".repeat(200 * 1024)));
        std::fs::write(&path, lines(&[CLAUDE_ANSWER, &huge])).unwrap();
        assert_eq!(
            read_answers(&path, 1, claude_answers).unwrap(),
            ["All 12 tests pass."]
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn answers_past_the_text_limit_are_dropped_or_cut() {
        let big = "a".repeat(TEXT_LIMIT / 2 + 1);
        let kept = bounded(vec!["old".into(), big.clone(), big.clone()]);
        assert_eq!(kept, [big]);
        let cut = bounded(vec!["é".repeat(TEXT_LIMIT)]);
        assert!(cut[0].len() <= TEXT_LIMIT && cut[0].ends_with(CUT_NOTE));
        assert_eq!(bounded(vec!["a".into(), "b".into()]), ["a", "b"]);
        assert!(bounded(Vec::new()).is_empty());
    }

    #[test]
    fn transcripts_are_found_by_conversation_id() {
        let config = scratch("transcript-claude");
        let id = "88ff5cc9-2be5-40e5-b624-2603e7746d4d";
        let folder = config.join("projects/-Users-me-project");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{id}.jsonl")), CLAUDE_ANSWER).unwrap();
        assert_eq!(
            claude_transcript(&config, id),
            Some(folder.join(format!("{id}.jsonl")))
        );
        assert!(claude_transcript(&config, "other").is_none());

        let home = scratch("transcript-codex");
        let day = home.join("sessions/2026/12/08");
        std::fs::create_dir_all(&day).unwrap();
        let id = "01a25514-5427-7693-95cb-339723f84358";
        let rollout = day.join(format!("rollout-2026-12-08T10-55-25-{id}.jsonl"));
        std::fs::write(&rollout, CODEX_COMPLETE).unwrap();
        assert_eq!(codex_rollout(&home, id), Some(rollout));
        assert!(codex_rollout(&home, "01a25514-0000").is_none());
        std::fs::remove_dir_all(config).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn opencode_and_antigravity_transcripts_are_unsupported() {
        for kind in [AgentKind::OpenCode, AgentKind::Antigravity] {
            let id = match kind {
                AgentKind::OpenCode => "ses_0123456789abcdef",
                _ => "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
            };
            let session = ResumeSession::new(kind, id).unwrap();
            assert_eq!(
                last_answers(&session, 1),
                Err(TranscriptError::Unsupported(kind))
            );
        }
    }
}

//! Claude's session-scoped hooks. Payloads never contain prompts or tool arguments after parsing,
//! except the path of a file a finished edit tool changed.
use super::AgentStatus;
use rustix::net::sockopt;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    os::unix::{fs::DirBuilderExt, net::UnixDatagram},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// A report Hive sends itself: a terminal id, a session id and a status.
const MAX_EVENT: usize = 64 * 1024;
/// Reports waiting for the next poll. macOS gives a local datagram socket 4 KiB, about 22
/// reports, which agents running quick tools filled between two polls: the rest were lost.
const RECEIVE_BUFFER: usize = 1024 * 1024;
/// What Claude writes to a hook. `PreToolUse` and `PermissionRequest` carry the tool's input
/// (a whole file for Write) and `PostToolUse` its output, so events run far past 64 KiB.
/// Parsing streams over it and keeps only four short fields, so memory stays flat.
const MAX_INPUT: u64 = 64 * 1024 * 1024;

/// A lifecycle report associated with the terminal that installed its hooks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    /// Application-owned terminal identity, never a PID.
    pub terminal: u64,
    /// Agent conversation id, when supplied by the CLI.
    pub session: Option<String>,
    /// Explicit lifecycle status; unknown hook events have no effect.
    pub status: Option<AgentStatus>,
    /// The absolute path a finished Edit, Write, MultiEdit or NotebookEdit changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Event {
    pub(crate) session: Option<String>,
    pub(crate) status: Option<AgentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<PathBuf>,
}

impl Event {
    fn for_terminal(self, terminal: u64) -> Report {
        Report {
            terminal,
            session: self.session,
            status: self.status,
            path: self.path,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    hook_event_name: String,
    session_id: String,
    notification_type: String,
    tool_name: String,
    tool_input: ToolInput,
}

/// The two tool arguments Hive keeps; serde skips the rest, a whole file's content included,
/// without holding it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolInput {
    file_path: Option<String>,
    notebook_path: Option<String>,
}

/// Longer paths are not real files; they would only bloat the datagram.
const MAX_PATH: usize = 4096;

/// The file a finished edit tool changed. Other tools' arguments, and paths of a tool that
/// is only about to run or failed, are dropped.
fn edited_path(event: &Input) -> Option<PathBuf> {
    if event.hook_event_name != "PostToolUse" {
        return None;
    }
    let input = &event.tool_input;
    let path = match event.tool_name.as_str() {
        "Edit" | "Write" | "MultiEdit" => input.file_path.as_deref(),
        "NotebookEdit" => input.notebook_path.as_deref(),
        _ => None,
    }?;
    let path = Path::new(path);
    (path.is_absolute() && path.as_os_str().len() <= MAX_PATH).then(|| path.to_owned())
}

/// Parse only the event fields Hive needs; ignore unknown future events and fields.
pub fn parse(terminal: u64, bytes: &[u8]) -> Result<Report, serde_json::Error> {
    Ok(event(serde_json::from_slice(bytes)?).for_terminal(terminal))
}

/// Read a hook's bounded input and keep only its sanitized lifecycle fields.
pub(crate) fn read_event(input: impl Read) -> io::Result<Event> {
    let input = io::BufReader::new(input.take(MAX_INPUT));
    Ok(event(
        serde_json::from_reader(input).map_err(io::Error::other)?,
    ))
}

fn event(event: Input) -> Event {
    let path = edited_path(&event);
    let status = match event.hook_event_name.as_str() {
        "SessionStart" => Some(AgentStatus::Idle),
        "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" => Some(AgentStatus::Working),
        "PreToolUse" if event.tool_name == "AskUserQuestion" => Some(AgentStatus::WaitingInput),
        "PreToolUse" => Some(AgentStatus::Working),
        "PermissionRequest" => Some(AgentStatus::WaitingApproval),
        "Notification" if event.notification_type == "permission_prompt" => {
            Some(AgentStatus::WaitingApproval)
        }
        "Notification" if event.notification_type == "idle_prompt" => {
            Some(AgentStatus::WaitingInput)
        }
        "Stop" => Some(AgentStatus::Done),
        "StopFailure" => Some(AgentStatus::Failed),
        "SessionEnd" => Some(AgentStatus::Idle),
        _ => None,
    };
    let session = super::launch::valid_session_id(&event.session_id).then_some(event.session_id);
    Event {
        session,
        status,
        path,
    }
}

/// Private per-process datagram endpoint, polled from the background executor.
pub struct Server {
    socket: UnixDatagram,
    path: PathBuf,
}
impl Server {
    /// Blocking: create an owner-only directory and nonblocking socket.
    pub fn bind() -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("hh-{}-{stamp:x}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path = directory.join("e");
        let result = (|| {
            let socket = UnixDatagram::bind(&path)?;
            if let Err(error) = sockopt::set_socket_recv_buffer_size(&socket, RECEIVE_BUFFER) {
                tracing::warn!(%error, "hook endpoint keeps the system's receive buffer");
            }
            socket.set_nonblocking(true)?;
            Ok(Self { socket, path })
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&directory);
        }
        result
    }

    /// Endpoint passed only to sessions started by this Hive instance.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The owner-only directory holding the endpoint; other per-instance sockets share it.
    pub fn directory(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// Blocking IO, but never waits for an event. Bounds work per polling pass.
    pub fn drain(&self) -> io::Result<Vec<Report>> {
        let mut reports = Vec::new();
        let mut buffer = vec![0; MAX_EVENT + 1];
        for _ in 0..256 {
            match self.socket.recv(&mut buffer) {
                Ok(count) if count <= MAX_EVENT => match serde_json::from_slice(&buffer[..count]) {
                    Ok(report) => reports.push(report),
                    Err(error) => tracing::warn!(%error, "invalid agent hook report"),
                },
                Ok(_) => tracing::warn!("agent hook report too large"),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(reports)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(directory) = self.path.parent()
            && let Err(error) = fs::remove_dir_all(directory)
        {
            tracing::warn!(%error, "could not remove hook endpoint");
        }
    }
}

/// Blocking hook entrypoint: stream bounded stdin, discard sensitive fields, then send one
/// report. Input past 64 MiB fails as truncated JSON.
pub fn forward(path: &Path, terminal: u64, input: impl Read) -> io::Result<()> {
    let report = read_event(input)?.for_terminal(terminal);
    let bytes = serde_json::to_vec(&report).map_err(io::Error::other)?;
    let socket = UnixDatagram::unbound()?;
    // The send buffer is also the largest datagram it sends: 2 KiB by default on macOS.
    sockopt::set_socket_send_buffer_size(&socket, MAX_EVENT)?;
    socket.set_write_timeout(Some(std::time::Duration::from_millis(200)))?;
    socket.send_to(&bytes, path)?;
    Ok(())
}

/// Additional Claude settings for this launch; never edits the user's global configuration.
pub fn settings(executable: &Path, endpoint: &Path, terminal: u64) -> String {
    let command = format!(
        "{} --agent-hook {} {terminal}",
        crate::host::quote(&executable.to_string_lossy()),
        crate::host::quote(&endpoint.to_string_lossy())
    );
    settings_for_command(&command)
}

pub(crate) fn settings_for_command(command: &str) -> String {
    let mut hooks = serde_json::Map::new();
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "PostToolUseFailure",
        "PermissionRequest",
        "Notification",
        "Stop",
        "StopFailure",
        "SessionEnd",
    ] {
        hooks.insert(event.into(), serde_json::json!([{ "hooks": [{ "type": "command", "command": command, "timeout": 2 }] }]));
    }
    serde_json::json!({"hooks": hooks}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_ignores_unknown_events_and_drops_sensitive_fields() {
        let report = parse(42, br#"{"session_id":"c90e-1234","hook_event_name":"PermissionRequest","tool_input":{"command":"secret"},"extra":true}"#).unwrap();
        assert_eq!(report.status, Some(AgentStatus::WaitingApproval));
        assert!(!serde_json::to_string(&report).unwrap().contains("secret"));
        assert_eq!(
            parse(42, br#"{"hook_event_name":"future"}"#)
                .unwrap()
                .status,
            None
        );
        assert_eq!(
            parse(42, br#"{"hook_event_name":"Stop"}"#).unwrap().status,
            Some(AgentStatus::Done)
        );
        assert!(parse(42, b"not json").is_err());
    }
    #[test]
    fn a_finished_edit_keeps_only_its_file_path() {
        let edit = br#"{"session_id":"c90e-1234","hook_event_name":"PostToolUse","tool_name":"Edit","tool_input":{"file_path":"/repo/src/a.rs","old_string":"secret old","new_string":"secret new"},"tool_response":{"filePath":"/repo/src/a.rs","structuredPatch":"secret"}}"#;
        let report = parse(7, edit).unwrap();
        assert_eq!(report.path.as_deref(), Some(Path::new("/repo/src/a.rs")));
        assert_eq!(report.status, Some(AgentStatus::Working));
        assert!(!serde_json::to_string(&report).unwrap().contains("secret"));
        let notebook = br#"{"hook_event_name":"PostToolUse","tool_name":"NotebookEdit","tool_input":{"notebook_path":"/repo/n.ipynb","new_source":"x"}}"#;
        assert_eq!(
            parse(7, notebook).unwrap().path.as_deref(),
            Some(Path::new("/repo/n.ipynb"))
        );
    }

    #[test]
    fn other_tools_pending_edits_and_relative_paths_report_no_path() {
        for event in [
            br#"{"hook_event_name":"PreToolUse","tool_name":"Write","tool_input":{"file_path":"/repo/a"}}"#.as_slice(),
            br#"{"hook_event_name":"PostToolUseFailure","tool_name":"Edit","tool_input":{"file_path":"/repo/a"}}"#,
            br#"{"hook_event_name":"PostToolUse","tool_name":"Read","tool_input":{"file_path":"/repo/a"}}"#,
            br#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_input":{"file_path":"src/a"}}"#,
            br#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_input":"not an object"}"#,
        ] {
            let report = parse(7, event);
            assert!(report.as_ref().map_or(true, |r| r.path.is_none()), "{report:?}");
        }
    }

    #[test]
    fn a_report_from_an_older_hive_without_a_path_still_parses() {
        let report: Report =
            serde_json::from_str(r#"{"terminal":7,"session":null,"status":"Done"}"#).unwrap();
        assert_eq!(report.path, None);
    }

    /// A `PermissionRequest` for a Write of a 300 KiB file, with the event name last.
    fn large_permission_request() -> Vec<u8> {
        let content = "x".repeat(300 * 1024);
        serde_json::to_vec(&serde_json::json!({
            "session_id": "c90e-1234",
            "tool_name": "Write",
            "tool_input": {"file_path": "/repo/big.txt", "content": content},
            "hook_event_name": "PermissionRequest",
        }))
        .unwrap()
    }

    #[test]
    fn an_event_far_past_64_kib_still_reports_its_status() {
        let server = Server::bind().unwrap();
        let event = large_permission_request();
        assert!(event.len() > 4 * MAX_EVENT);
        forward(server.path(), 42, &event[..]).unwrap();
        let reports = server.drain().unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].status, Some(AgentStatus::WaitingApproval));
        assert_eq!(reports[0].session.as_deref(), Some("c90e-1234"));
    }

    #[test]
    fn truncated_or_oversized_input_sends_nothing() {
        let server = Server::bind().unwrap();
        let event = large_permission_request();
        assert!(forward(server.path(), 42, &event[..event.len() - 10]).is_err());
        assert!(
            forward(
                server.path(),
                42,
                &b"{\"hook_event_name\":\"Stop\"} trailing"[..]
            )
            .is_err()
        );
        let endless = std::io::repeat(b' ').take(MAX_INPUT + 1);
        assert!(forward(server.path(), 42, endless).is_err());
        assert!(server.drain().unwrap().is_empty());
    }

    #[test]
    fn a_burst_of_reports_between_two_polls_all_arrive() {
        let server = Server::bind().unwrap();
        let read =
            br#"{"session_id":"c90e-1234","hook_event_name":"PostToolUse","tool_name":"Read"}"#;
        for _ in 0..200 {
            forward(server.path(), 42, &read[..]).unwrap();
        }
        assert_eq!(server.drain().unwrap().len(), 200);
    }

    #[test]
    fn a_report_with_a_long_path_arrives() {
        let server = Server::bind().unwrap();
        let path = format!("/repo/{}", "a".repeat(4000));
        let event = serde_json::to_vec(&serde_json::json!({
            "hook_event_name": "PostToolUse",
            "tool_name": "Edit",
            "tool_input": {"file_path": path},
        }))
        .unwrap();
        forward(server.path(), 42, &event[..]).unwrap();
        let reports = server.drain().unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].path.as_deref(), Some(Path::new(&path)));
    }

    #[test]
    fn reports_are_consumed_once() {
        let server = Server::bind().unwrap();
        forward(server.path(), 42, &br#"{"hook_event_name":"Stop"}"#[..]).unwrap();
        assert_eq!(server.drain().unwrap().len(), 1);
        assert!(server.drain().unwrap().is_empty());
    }
}

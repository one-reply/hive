//! Claude's session-scoped hooks. Payloads never contain prompts or tool arguments after parsing,
//! except the path of a file a finished edit tool changed.
use super::AgentStatus;
use rustix::net::sockopt;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        net::UnixDatagram,
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Prefix of per-instance temporary directories holding the hook and agent API sockets.
const ENDPOINT_PREFIX: &str = "hh-";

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
    /// Claude's idle reminder, distinct from a question with the same status.
    #[serde(default)]
    pub idle_prompt: bool,
    /// The absolute path a finished Edit, Write, MultiEdit or NotebookEdit changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Event {
    pub(crate) session: Option<String>,
    pub(crate) status: Option<AgentStatus>,
    #[serde(default)]
    pub(crate) idle_prompt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<PathBuf>,
}

impl Event {
    fn for_terminal(self, terminal: u64) -> Report {
        Report {
            terminal,
            session: self.session,
            status: self.status,
            idle_prompt: self.idle_prompt,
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
    let idle_prompt =
        event.hook_event_name == "Notification" && event.notification_type == "idle_prompt";
    let status = match event.hook_event_name.as_str() {
        "SessionStart" => Some(AgentStatus::Idle),
        "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" => Some(AgentStatus::Working),
        "PreToolUse" if event.tool_name == "AskUserQuestion" => Some(AgentStatus::WaitingInput),
        "PreToolUse" => Some(AgentStatus::Working),
        "PermissionRequest" => Some(AgentStatus::WaitingApproval),
        "Notification" if event.notification_type == "permission_prompt" => {
            Some(AgentStatus::WaitingApproval)
        }
        "Notification" if idle_prompt => Some(AgentStatus::WaitingInput),
        "Stop" => Some(AgentStatus::Done),
        "StopFailure" => Some(AgentStatus::Failed),
        "SessionEnd" => Some(AgentStatus::Idle),
        _ => None,
    };
    let session = super::launch::valid_session_id(&event.session_id).then_some(event.session_id);
    Event {
        session,
        status,
        idle_prompt,
        path,
    }
}

/// Private per-process datagram endpoint, polled from the background executor.
pub struct Server {
    socket: UnixDatagram,
    path: PathBuf,
    /// The directory is this run's alone and goes with the server.
    temporary: bool,
}
impl Server {
    /// Blocking: create an owner-only directory and nonblocking socket.
    pub fn bind() -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("{ENDPOINT_PREFIX}{}-{stamp:x}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let result = Self::bind_at(directory.join("e"), true);
        if result.is_err() {
            let _ = fs::remove_dir_all(&directory);
        }
        result
    }

    /// Blocking: the endpoint of a Hive whose terminals outlive it, at the same path in every
    /// run. Fails while another instance listens in `directory`; what an earlier run left
    /// there is replaced, the agent API's socket included.
    #[cfg(feature = "desktop")]
    pub fn bind_in(directory: &Path) -> io::Result<Self> {
        crate::pty_server::private_directory(directory)?;
        if std::os::unix::net::UnixStream::connect(directory.join("a")).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "another Hive listens here",
            ));
        }
        for socket in ["e", "a"] {
            match fs::remove_file(directory.join(socket)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Self::bind_at(directory.join("e"), false)
    }

    fn bind_at(path: PathBuf, temporary: bool) -> io::Result<Self> {
        let socket = UnixDatagram::bind(&path)?;
        if let Err(error) = sockopt::set_socket_recv_buffer_size(&socket, RECEIVE_BUFFER) {
            tracing::warn!(%error, "hook endpoint keeps the system's receive buffer");
        }
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            path,
            temporary,
        })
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
        let removed = match self.path.parent() {
            Some(directory) if self.temporary => fs::remove_dir_all(directory),
            _ => fs::remove_file(&self.path),
        };
        if let Err(error) = removed {
            tracing::warn!(%error, "could not remove hook endpoint");
        }
    }
}

/// Blocking: removes temporary endpoint directories left by earlier Hive processes that are no
/// longer running (after a crash or force quit). Only directories owned by this account,
/// matching Hive's `hh-<pid>-<hex>` name, and holding nothing beyond Hive's sockets and
/// launcher link are removed.
pub fn tidy() {
    tidy_in(
        &std::env::temp_dir(),
        rustix::process::geteuid().as_raw(),
        process_exists,
    );
}

fn tidy_in(dir: &Path, uid: u32, is_alive: impl Fn(u32) -> bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let Some(pid) = entry.file_name().to_str().and_then(endpoint_owner_pid) else {
            continue;
        };
        if is_alive(pid) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_dir() || metadata.uid() != uid {
            continue;
        }
        remove_stale_endpoint(&path);
    }
}

fn endpoint_owner_pid(name: &str) -> Option<u32> {
    let (pid, stamp) = name.strip_prefix(ENDPOINT_PREFIX)?.split_once('-')?;
    if pid.is_empty()
        || !pid.bytes().all(|b| b.is_ascii_digit())
        || stamp.is_empty()
        || !stamp.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    pid.parse::<u32>().ok().filter(|pid| *pid > 0)
}

fn process_exists(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    rustix::process::Pid::from_raw(raw)
        .is_some_and(|pid| rustix::process::test_kill_process(pid) != Err(rustix::io::Errno::SRCH))
}

fn remove_stale_endpoint(dir: &Path) {
    for socket in ["e", "a"] {
        let path = dir.join(socket);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            let _ = fs::remove_file(&path);
        }
    }
    let bin = dir.join("bin");
    let launcher = bin.join("hive");
    if fs::symlink_metadata(&launcher).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&launcher);
    }
    if fs::symlink_metadata(&bin).is_ok_and(|m| m.file_type().is_dir()) {
        let _ = fs::remove_dir(&bin);
    }
    if fs::remove_dir(dir).is_ok() {
        tracing::info!(?dir, "removed stale agent endpoint");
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

    #[cfg(feature = "desktop")]
    #[test]
    fn a_stable_endpoint_replaces_what_an_earlier_run_left_and_yields_to_a_live_one() {
        use std::os::unix::net::UnixListener;
        let directory = std::env::temp_dir().join(format!("hs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let first = Server::bind_in(&directory).unwrap();
        assert_eq!(first.path(), directory.join("e"));
        let api = UnixListener::bind(directory.join("a")).unwrap();
        let refused = Server::bind_in(&directory).err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::AddrInUse);
        assert!(
            directory.join("e").exists(),
            "the live one keeps its socket"
        );

        drop(api);
        // A process another test is forking may hold the listener until it execs.
        while std::os::unix::net::UnixStream::connect(directory.join("a")).is_ok() {
            std::thread::yield_now();
        }
        drop(first);
        assert!(directory.exists() && !directory.join("e").exists());
        fs::write(directory.join("e"), "left by a crash").unwrap();
        let next = Server::bind_in(&directory).unwrap();
        assert!(!directory.join("a").exists());
        drop(next);
        fs::remove_dir_all(&directory).unwrap();
    }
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

    #[test]
    fn tidy_removes_only_dead_owned_endpoints_without_unexpected_files() {
        let root = std::env::temp_dir().join(format!(
            "hive-hooks-tidy-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let uid = rustix::process::geteuid().as_raw();

        let make_endpoint = |name: &str| {
            let dir = root.join(name);
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let _e = UnixDatagram::bind(dir.join("e")).unwrap();
            let _a = std::os::unix::net::UnixListener::bind(dir.join("a")).unwrap();
            super::super::api::link_launcher(&dir.join("bin"), Path::new("/bin/sh")).unwrap();
            dir
        };

        let dead = make_endpoint("hh-4242-1a2b");
        let live = make_endpoint("hh-7777-1a2b");
        let with_user_file = make_endpoint("hh-4242-keep");
        fs::write(with_user_file.join("notes.txt"), "keep").unwrap();
        let unrelated = root.join("other-4242-1a2b");
        fs::create_dir(&unrelated).unwrap();
        let linked = root.join("hh-4242-cafe");
        std::os::unix::fs::symlink(&unrelated, &linked).unwrap();

        tidy_in(&root, uid, |pid| pid == 7777);
        assert!(!dead.exists(), "dead endpoint should be removed");
        assert!(live.exists(), "live endpoint must stay");
        assert!(
            with_user_file.join("notes.txt").exists(),
            "unexpected user file must prevent directory removal"
        );
        assert!(unrelated.exists());
        assert!(fs::symlink_metadata(&linked).is_ok(), "symlink must stay");

        // Another account's directory is never touched.
        let other_uid = make_endpoint("hh-4242-beef");
        tidy_in(&root, uid.wrapping_add(1), |_| false);
        assert!(other_uid.exists());

        assert_eq!(endpoint_owner_pid("hh-0-1a"), None);
        assert_eq!(endpoint_owner_pid("hh-12-zz"), None);
        assert_eq!(endpoint_owner_pid("hh-12-"), None);
        assert_eq!(endpoint_owner_pid("hh-12-deadBEEF"), Some(12));

        let _ = fs::remove_dir_all(&root);
    }
}

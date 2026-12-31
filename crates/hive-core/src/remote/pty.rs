//! An SSH attachment is disposable. The private socket and foreground job belong to the host.
use crate::{command, host::Host};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    hash::{BuildHasher, RandomState},
    io,
    path::Path,
    process::Command,
    str::FromStr,
    time::Duration,
};

#[cfg(feature = "remote-helper")]
mod service;
#[cfg(feature = "remote-helper")]
pub use service::{dispatch, relay_socket};

#[cfg(feature = "remote-helper")]
pub(crate) fn claude_settings(id: &Id) -> io::Result<String> {
    let executable = std::env::current_exe()?;
    let quoted = crate::host::quote(
        executable
            .to_str()
            .ok_or_else(|| io::Error::other("The remote helper path must be UTF-8"))?,
    );
    Ok(crate::agent::hooks::settings_for_command(&format!(
        "{quoted} pty hook {id}"
    )))
}

/// The persistent identity of one remote PTY, scoped by its SSH host.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Id(String);

impl Id {
    /// Allocate an identity before sending a launch, so an interrupted request can be reconciled.
    pub fn fresh() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let seed = RandomState::new();
        Self(format!(
            "{:016x}{:016x}",
            seed.hash_one((sequence, false)),
            seed.hash_one((sequence, true))
        ))
    }
}

impl TryFrom<String> for Id {
    type Error = io::Error;
    fn try_from(value: String) -> io::Result<Self> {
        if value.len() == 32
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            Ok(Self(value))
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid remote terminal identity",
            ))
        }
    }
}

impl From<Id> for String {
    fn from(value: Id) -> Self {
        value.0
    }
}
impl FromStr for Id {
    type Err = io::Error;
    fn from_str(s: &str) -> io::Result<Self> {
        s.to_owned().try_into()
    }
}
impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// `text` as one word of the script `sh` runs. An agent's task travels as base64: every SSH
/// layer quotes the line again, which multiplies quotes and newlines past what a server takes.
pub(crate) fn word(text: &str) -> String {
    use base64::Engine as _;
    // `$(..)` drops trailing newlines, so a text ending in one is quoted as it is.
    if text.ends_with('\n') || !text.contains(['\n', '\'', '\\', '!']) {
        return crate::host::quote(text);
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    format!(
        "\"$(printf %s {} | base64 -d)\"",
        crate::host::quote(&encoded)
    )
}

const HELPER: &str = concat!(
    "exec \"$HOME/.hive/bin/hive-remote-",
    env!("CARGO_PKG_VERSION"),
    "\" pty "
);

fn call(
    host: &Host,
    cwd: Option<&Path>,
    action: &str,
    id: &Id,
    args: &[&str],
    cancel: &command::Cancellation,
) -> Result<Option<i32>, String> {
    super::install::ensure(host, cancel).map_err(|e| e.to_string())?;
    let mut script = format!("{HELPER}{action} {id}");
    for arg in args {
        script.push(' ');
        script.push_str(&word(arg));
    }
    let output = command::run(
        host.login_command(&script, cwd),
        &[],
        cancel,
        Duration::from_secs(30),
        64 * 1024,
    )
    .map_err(|error| error.to_string())?;
    match output.code {
        Some(0 | 3) => {
            crate::host::preamble::strip(&output.stdout).map_err(|error| error.to_string())?;
            Ok(output.code)
        }
        _ => Err(format!(
            "{host:?}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}

#[cfg(feature = "desktop")]
fn read_json<T: serde::de::DeserializeOwned>(
    host: &Host,
    cwd: Option<&Path>,
    action: &str,
    cancel: &command::Cancellation,
) -> Result<T, String> {
    super::install::ensure(host, cancel).map_err(|error| error.to_string())?;
    let output = command::run(
        host.login_command(&format!("{HELPER}{action}"), cwd),
        &[],
        cancel,
        Duration::from_secs(30),
        512 * 1024,
    )
    .map_err(|e| e.to_string())?;
    if output.code != Some(0) {
        return Err(format!(
            "{host:?}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let bytes = crate::host::preamble::strip(&output.stdout).map_err(|e| e.to_string())?;
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

/// Read the CLI histories on their owning host, in the selected remote worktree.
#[cfg(feature = "desktop")]
pub fn history(
    host: &Host,
    cwd: &Path,
    cancel: &command::Cancellation,
) -> Result<Vec<crate::agent::conversation::history::Conversation>, String> {
    use crate::agent::{conversation::history::Conversation, launch::ResumeSession};
    let entries: Vec<Conversation> = read_json(host, Some(cwd), "history", cancel)?;
    if entries.len() > 200
        || entries.iter().any(|entry| {
            let session = entry.session();
            ResumeSession::new(session.agent(), session.id()).is_none()
                || entry.title().is_some_and(|s| s.chars().count() > 200)
                || entry
                    .updated()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(true, |t| t.as_secs() > 253402300799)
        })
    {
        return Err("Invalid conversation history from remote host".into());
    }
    Ok(entries)
}

/// Foreground command and conversation discovered in one durable terminal on the host.
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Foreground {
    /// Recognized agent in the PTY's foreground process group.
    pub agent: Option<crate::agent::AgentKind>,
    /// Process that matched the agent. Older helpers only identified its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid: Option<u32>,
    /// Conversation identified from the CLI's own records.
    pub conversation: Option<crate::agent::launch::ResumeSession>,
    /// Host activity and explicit lifecycle reports, when the PTY owner supports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signals: Option<Signals>,
}

/// The foreground job's last explicit status and its current output activity on the host.
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Signals {
    /// The agent's explicit hook or OSC 7501 status.
    pub reported: Option<crate::agent::AgentStatus>,
    /// Whether this report is Claude's reminder that a new prompt is welcome.
    pub idle_prompt: bool,
    /// Recent output independent of input, echo or resize.
    pub streaming: bool,
    /// Turns the agent reported starting since the PTY opened, so a turn shorter than the
    /// Mac's poll still counts; zero from an older helper.
    pub turns: u32,
}

/// Observe the requested terminals in one SSH call and one remote process-table pass.
#[cfg(feature = "desktop")]
pub fn observe(
    host: &Host,
    ids: &[Id],
    cancel: &command::Cancellation,
) -> Result<std::collections::HashMap<Id, Foreground>, String> {
    let mut observations = std::collections::HashMap::new();
    for batch in ids.chunks(256) {
        let mut action = String::from("observe");
        for id in batch {
            action.push(' ');
            action.push_str(&id.to_string());
        }
        let rows: Vec<(Id, Foreground)> = read_json(host, None, &action, cancel)?;
        if rows.len() > batch.len() {
            return Err("Unexpected number of remote terminal observations".into());
        }
        for (id, row) in rows {
            if !batch.contains(&id)
                || row.conversation.as_ref().is_some_and(|s| {
                    Some(s.agent()) != row.agent
                        || crate::agent::launch::ResumeSession::new(s.agent(), s.id()).is_none()
                })
            {
                return Err("Invalid remote agent observation".into());
            }
            observations.insert(id, row);
        }
    }
    Ok(observations)
}

/// Prepare the same helper that owns live PTYs before Git removes a remote worktree.
pub(crate) fn guarded_removal(
    host: &Host,
    cancel: &command::Cancellation,
) -> Result<&'static str, String> {
    super::install::ensure(host, cancel).map_err(|e| e.to_string())?;
    Ok(concat!(
        "exec \"$HOME/.hive/bin/hive-remote-",
        env!("CARGO_PKG_VERSION"),
        "\" pty remove-worktree \"$@\""
    ))
}

/// Start the process once, inside the remote working directory and login environment.
pub fn start(
    host: &Host,
    id: &Id,
    directory: &Path,
    worktree: &Path,
    program: Option<(&str, &[&str])>,
    cancel: &command::Cancellation,
) -> Result<(), String> {
    use base64::Engine as _;
    use std::os::unix::ffi::OsStrExt as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(worktree.as_os_str().as_bytes());
    // The pane's `hive agent` reaches this Hive through the relay of this name.
    let api = match host {
        Host::Ssh { target } => Some(crate::agent::api::relay::endpoint_name(
            &crate::state::hive_dir(),
            target,
        )),
        Host::Local => None,
    };
    let mut args: Vec<&str> = api
        .iter()
        .flat_map(|name| ["--api", name.as_str()])
        .collect();
    args.extend(["--worktree64", &encoded]);
    if let Some((program, arguments)) = program {
        args.push(program);
        args.extend_from_slice(arguments);
    }
    match call(host, Some(directory), "start", id, &args, cancel)? {
        Some(0) => Ok(()),
        _ => Err("The remote terminal could not be started".into()),
    }
}

/// Check the identity without starting a replacement job.
pub fn running(host: &Host, id: &Id, cancel: &command::Cancellation) -> Result<bool, String> {
    call(host, None, "status", id, &[], cancel).map(|code| code == Some(0))
}

/// Attach a local terminal to an existing remote PTY. No launch arguments travel on reconnect.
pub fn attach(host: &Host, id: &Id) -> io::Result<Command> {
    let script = format!("{HELPER}attach {id}");
    host.terminal_command(Path::new("/"), Some(("sh", &["-c", &script])))
}

/// Terminate one remote session. Closing the local SSH transport only detaches.
pub fn stop(host: &Host, id: &Id, cancel: &command::Cancellation) -> Result<(), String> {
    call(host, None, "stop", id, &[], cancel).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "desktop")]
    #[test]
    fn signals_from_an_older_helper_read_without_turns() {
        let row: Foreground = serde_json::from_str(
            r#"{"agent":"Codex","conversation":null,"signals":{"reported":"Idle","streaming":true}}"#,
        )
        .unwrap();
        let signals = row.signals.unwrap();
        assert_eq!((signals.turns, signals.streaming), (0, true));
        assert_eq!(row.agent_pid, None);
        assert!(!signals.idle_prompt);
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn older_clients_can_read_the_agent_from_a_new_foreground_report() {
        #[derive(Deserialize)]
        struct PreviousSignals {
            reported: Option<crate::agent::AgentStatus>,
        }
        #[derive(Deserialize)]
        struct Previous {
            agent: Option<crate::agent::AgentKind>,
            signals: Option<PreviousSignals>,
        }
        let report = Foreground {
            agent: Some(crate::agent::AgentKind::ClaudeCode),
            agent_pid: Some(42),
            signals: Some(Signals {
                reported: Some(crate::agent::AgentStatus::WaitingInput),
                idle_prompt: true,
                ..Signals::default()
            }),
            ..Foreground::default()
        };
        let bytes = serde_json::to_vec(&report).unwrap();
        let old: Previous = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(old.agent, report.agent);
        assert_eq!(
            old.signals.unwrap().reported,
            report.signals.unwrap().reported
        );
        let current: Foreground = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(current.agent_pid, Some(42));
        assert!(current.signals.unwrap().idle_prompt);
    }

    #[test]
    fn only_a_fixed_hex_identity_can_name_a_remote_socket() {
        let id = Id::fresh();
        assert_eq!(id.to_string().parse::<Id>().unwrap(), id);
        for bad in [
            "",
            "../tmp",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            assert!(bad.parse::<Id>().is_err());
        }
    }
}

//! Session-only MCP configuration for local agent launches. Identity is in argv, not shell env.
use super::super::AgentKind;
use serde_json::json;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io,
    path::Path,
    process::Command,
};

/// The one tool a pipeline pane's server lists: the step's typed result, bound to its grant.
const REPORT_TOOL: &str = "report";

/// Add this pane's MCP server without replacing other servers or changing permissions, except
/// that a pipeline pane may call its `report` tool without asking: the server name is new for
/// every pane, so an agent's "always allow" never carries over to the next attempt.
/// OpenCode 2 and Antigravity have no verified session-only MCP override; they retain CLI access.
pub fn attach(
    command: &mut Command,
    agent: AgentKind,
    socket: &Path,
    terminal: u64,
    executable: &Path,
) -> io::Result<()> {
    if !matches!(agent, AgentKind::Codex | AgentKind::ClaudeCode) {
        return Ok(());
    }
    let executable = executable.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Hive executable path must be UTF-8 for MCP config",
        )
    })?;
    let socket_text = socket.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Hive socket path must be UTF-8 for MCP config",
        )
    })?;
    let pipeline = command
        .get_envs()
        .any(|(key, value)| key == super::REPORT_GRANT_ENV && value.is_some());
    let args = [
        "mcp".to_owned(),
        "--socket".into(),
        socket_text.into(),
        "--terminal".into(),
        terminal.to_string(),
    ];
    let mut hash = DefaultHasher::new();
    socket.hash(&mut hash);
    let name = format!("hive_{:016x}_{terminal}", hash.finish());
    match agent {
        AgentKind::ClaudeCode => {
            let mut server = json!({"type":"stdio", "command":executable, "args":args});
            if pipeline {
                server["env"] =
                    json!({super::REPORT_GRANT_ENV: format!("${{{}}}", super::REPORT_GRANT_ENV)});
            }
            command.args([
                "--mcp-config",
                &json!({"mcpServers": {&name: server}}).to_string(),
            ]);
            if pipeline {
                command.args(["--allowedTools", &format!("mcp__{name}__{REPORT_TOOL}")]);
            }
        }
        AgentKind::Codex => {
            let prefix = format!("mcp_servers.{name}");
            if pipeline {
                command.args([
                    "-c",
                    &format!("{prefix}.env_vars={}", json!([super::REPORT_GRANT_ENV])),
                    "-c",
                    &format!("{prefix}.tools.{REPORT_TOOL}.approval_mode=\"approve\""),
                ]);
            }
            for (key, value) in [
                ("command", json!(executable)),
                ("args", json!(args)),
                ("tool_timeout_sec", json!(86405)),
            ] {
                command.args(["-c", &format!("{prefix}.{key}={value}")]);
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(agent: AgentKind, socket: &str, terminal: u64) -> Vec<String> {
        let mut command = Command::new("agent");
        command.args(["--resume", "saved"]);
        command.env("KEEP_SETTING", "yes");
        attach(
            &mut command,
            agent,
            Path::new(socket),
            terminal,
            Path::new("/Apps/Hive's app/hive"),
        )
        .unwrap();
        assert!(command.get_envs().any(
            |(key, value)| key == "KEEP_SETTING" && value == Some(std::ffi::OsStr::new("yes"))
        ));
        command
            .get_args()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect()
    }
    #[test]
    fn claude_keeps_resume_and_adds_exact_identity_without_strict_config() {
        let args = args(AgentKind::ClaudeCode, "/tmp/one/a", 42);
        assert_eq!(&args[..3], ["--resume", "saved", "--mcp-config"]);
        let config: serde_json::Value = serde_json::from_str(&args[3]).unwrap();
        let servers = config["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 1);
        let server = servers.values().next().unwrap();
        assert_eq!(
            server["args"],
            json!(["mcp", "--socket", "/tmp/one/a", "--terminal", "42"])
        );
        assert_eq!(server["command"], "/Apps/Hive's app/hive");
    }
    #[test]
    fn codex_panes_and_instances_get_distinct_configs() {
        let first = args(AgentKind::Codex, "/tmp/one/a", 1);
        assert_ne!(first, args(AgentKind::Codex, "/tmp/one/a", 2));
        assert_ne!(first, args(AgentKind::Codex, "/tmp/two/a", 1));
        assert!(first.iter().any(|arg| arg.contains("--terminal\",\"1")));
        assert!(!first.iter().any(|arg| arg.contains("approval")
            || arg.contains("sandbox")
            || arg.contains("HOME")));
    }
    #[test]
    fn pipeline_mcp_inherits_only_the_grant_variable_name_in_argv() {
        for agent in [AgentKind::Codex, AgentKind::ClaudeCode] {
            let mut command = Command::new("agent");
            command.env(super::super::REPORT_GRANT_ENV, "ephemeral-value");
            attach(
                &mut command,
                agent,
                Path::new("/tmp/one/a"),
                15,
                Path::new("/Apps/Hive"),
            )
            .unwrap();
            let args = command
                .get_args()
                .map(|a| a.to_str().unwrap())
                .collect::<Vec<_>>()
                .join(" ");
            assert!(args.contains(super::super::REPORT_GRANT_ENV));
            assert!(!args.contains("ephemeral-value"));
        }
    }
    #[test]
    fn only_pipeline_panes_preapprove_the_report_tool() {
        let launch = |agent, grant: bool| {
            let mut command = Command::new("agent");
            if grant {
                command.env(super::super::REPORT_GRANT_ENV, "grant");
            }
            attach(
                &mut command,
                agent,
                Path::new("/tmp/one/a"),
                7,
                Path::new("/Apps/Hive"),
            )
            .unwrap();
            command
                .get_args()
                .map(|a| a.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let codex = launch(AgentKind::Codex, true);
        let approval = codex
            .iter()
            .find(|arg| arg.contains(".tools.report.approval_mode"))
            .unwrap();
        assert!(approval.starts_with("mcp_servers.hive_"));
        assert!(approval.ends_with("_7.tools.report.approval_mode=\"approve\""));
        let claude = launch(AgentKind::ClaudeCode, true);
        let allowed = claude
            .iter()
            .position(|arg| arg == "--allowedTools")
            .unwrap();
        assert!(claude[allowed + 1].starts_with("mcp__hive_"));
        assert!(claude[allowed + 1].ends_with("_7__report"));
        for agent in [AgentKind::Codex, AgentKind::ClaudeCode] {
            let args = launch(agent, false).join(" ");
            assert!(!args.contains("approval_mode") && !args.contains("--allowedTools"));
        }
    }
    #[test]
    fn unverified_clients_do_not_receive_an_mcp_override() {
        assert_eq!(
            args(AgentKind::OpenCode, "/tmp/one/a", 1),
            ["--resume", "saved"]
        );
        assert_eq!(
            args(AgentKind::Antigravity, "/tmp/one/a", 1),
            ["--resume", "saved"]
        );
    }
}

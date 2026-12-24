//! Explicit local CLI launches and persisted conversation identities.
mod catalog;
pub use catalog::pipeline_models;
mod pipeline;
pub use pipeline::{
    PipelineLaunch, PipelineRole, pipeline_efforts, pipeline_modes, session_modes,
    validate_pipeline_profile,
};

use super::AgentKind;
use crate::{command, host::Host, pipeline::Profile};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Interactive CLIs Hive can launch explicitly.
pub const AGENTS: [AgentKind; 4] = [
    AgentKind::Codex,
    AgentKind::ClaudeCode,
    AgentKind::OpenCode,
    AgentKind::Antigravity,
];

/// The longest first task, in bytes. It travels as one argument, and encoded for SSH it must
/// still fit the 128 KiB a Linux server accepts in one.
pub const TASK_LIMIT: usize = 64 * 1024;

/// OpenCode rejects `--session` values without this prefix.
const OPENCODE_SESSION_PREFIX: &str = "ses_";
static NEXT_OPENCODE_SESSION: AtomicU64 = AtomicU64::new(0);

/// A supported conversation the user can explicitly resume.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResumeSession {
    agent: AgentKind,
    id: String,
}
impl ResumeSession {
    /// Capture a validated conversation identifier from an agent event.
    pub fn new(agent: AgentKind, id: &str) -> Option<Self> {
        let supported = match agent {
            AgentKind::ClaudeCode | AgentKind::Codex | AgentKind::Antigravity => true,
            AgentKind::OpenCode => id.starts_with(OPENCODE_SESSION_PREFIX),
            _ => false,
        };
        (supported && valid_session_id(id)).then(|| Self {
            agent,
            id: id.into(),
        })
    }
    /// Agent that owns this conversation.
    pub fn agent(&self) -> AgentKind {
        self.agent
    }
    /// Provider-issued conversation identifier.
    pub fn id(&self) -> &str {
        &self.id
    }
}

#[cfg(feature = "desktop")]
pub(crate) fn deserialize_saved<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ResumeSession>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    let Some(value) = value else {
        return Ok(None);
    };
    let parsed = serde_json::from_value::<ResumeSession>(value)
        .ok()
        .and_then(|session| ResumeSession::new(session.agent, &session.id));
    if parsed.is_none() {
        tracing::warn!("ignoring invalid or unsupported saved agent session");
    }
    Ok(parsed)
}

pub(super) fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A fresh id for `opencode --session`, which creates the session when it does not exist.
/// Unique per process by the counter and across processes by the pid and clock.
pub(crate) fn new_opencode_session_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "{OPENCODE_SESSION_PREFIX}hive{nanos:x}{:x}{:x}",
        std::process::id(),
        NEXT_OPENCODE_SESSION.fetch_add(1, Ordering::Relaxed)
    )
}

/// A new interactive agent or an explicit resume, always in a new PTY.
#[derive(Clone, Debug)]
pub enum Launch {
    /// Start a new conversation using the CLI's existing permissions and login.
    New(AgentKind),
    /// Start a new conversation the user set up before it starts.
    Configured {
        /// The model and permission mode; an empty model and no mode keep the CLI's own.
        profile: Profile,
        /// The first task, empty for none. It is an argument of the launch, so each CLI holds
        /// it behind its own trust and login prompts. Only this launch has it: what Hive
        /// keeps to resume a conversation is the agent and the id.
        task: String,
        /// The id preallocated for OpenCode.
        session: Option<ResumeSession>,
    },
    /// Resume exactly this conversation, never the ambiguous last session.
    Resume(ResumeSession),
    /// A project-bound pipeline step with a role and a required typed handoff.
    Pipeline(PipelineLaunch),
}
impl Launch {
    /// Check the CLI on the selected host, without starting a conversation.
    pub fn check_executable(&self, host: &Host) -> Result<(), LaunchError> {
        if host.is_local() {
            return self.executable().map(|_| ());
        }
        if !AGENTS.contains(&self.agent()) {
            return Err(LaunchError::Unsupported);
        }
        if matches!(self, Self::Pipeline(_)) {
            return Err(LaunchError::Remote(
                "Pipeline sessions require a local worktree".into(),
            ));
        }
        host.check_executable(self.agent().executable())
            .map_err(LaunchError::Remote)
    }

    /// The CLI and argv that a durable remote PTY runs in the account's login environment.
    pub fn remote_arguments(
        &self,
        host: &Host,
    ) -> Result<(&'static str, Vec<String>), LaunchError> {
        self.check_executable(host)?;
        // A pane on a host calls Hive as `HIVE_PANE`, so it needs its own server as here.
        Ok((
            self.agent().executable(),
            self.isolated(self.arguments(None)?),
        ))
    }

    /// Selected CLI provider.
    pub fn agent(&self) -> AgentKind {
        match self {
            Self::New(agent) => *agent,
            Self::Resume(session) => session.agent,
            Self::Configured { profile, .. } => profile.agent,
            Self::Pipeline(spec) => spec.profile.agent,
        }
    }
    /// Gives a new OpenCode conversation its id up front, so it is resumable from the first
    /// moment: OpenCode reports no session events Hive could capture it from later.
    pub fn with_known_session(self) -> Self {
        match self {
            Self::New(AgentKind::OpenCode) => Self::Resume(ResumeSession {
                agent: AgentKind::OpenCode,
                id: new_opencode_session_id(),
            }),
            Self::Configured {
                profile,
                task,
                session: None,
            } if profile.agent == AgentKind::OpenCode => Self::Configured {
                profile,
                task,
                session: Some(ResumeSession {
                    agent: AgentKind::OpenCode,
                    id: new_opencode_session_id(),
                }),
            },
            Self::Pipeline(mut spec)
                if spec.profile.agent == AgentKind::OpenCode && spec.resume.is_none() =>
            {
                spec.resume = Some(ResumeSession {
                    agent: AgentKind::OpenCode,
                    id: new_opencode_session_id(),
                });
                Self::Pipeline(spec)
            }
            launch => launch,
        }
    }
    /// The conversation this launch continues, when its id is known before it starts.
    pub fn session(&self) -> Option<&ResumeSession> {
        match self {
            Self::New(_) => None,
            Self::Configured { session, .. } => session.as_ref(),
            Self::Resume(session) => Some(session),
            Self::Pipeline(spec) => spec.resume.as_ref(),
        }
    }
    /// The first task this launch carries, for keeping it when the launch cannot happen.
    pub fn task(&self) -> Option<&str> {
        match self {
            Self::Configured { task, .. } if !task.is_empty() => Some(task),
            _ => None,
        }
    }
    /// Refuse a task too long to hand to a CLI, before anything is created for it.
    pub fn check_task(&self) -> Result<(), LaunchError> {
        match self {
            Self::Configured { task, .. } if task.len() > TASK_LIMIT => {
                Err(LaunchError::TaskTooLong)
            }
            _ => Ok(()),
        }
    }
    /// Blocking: discover the binary before creating a worktree or starting a terminal.
    pub fn executable(&self) -> Result<PathBuf, LaunchError> {
        let agent = self.agent();
        if !AGENTS.contains(&agent) {
            return Err(LaunchError::Unsupported);
        }
        command::executable(agent.executable()).ok_or(LaunchError::Missing(agent.name()))
    }
    /// Blocking: build a direct CLI invocation with optional session-scoped Claude hooks.
    pub fn command(
        &self,
        directory: &Path,
        hook_settings: Option<&str>,
    ) -> Result<Command, LaunchError> {
        self.command_at(&self.executable()?, directory, hook_settings)
    }

    fn command_at(
        &self,
        executable: &Path,
        directory: &Path,
        hook_settings: Option<&str>,
    ) -> Result<Command, LaunchError> {
        let args = self.local_arguments(hook_settings)?;
        let mut command = Host::Local.command(
            &executable.to_string_lossy(),
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            Some(directory),
        );
        // OpenCode mini uses PWD to select its project even after chdir into the worktree.
        if directory.is_absolute() {
            command.env("PWD", directory);
        }
        if let Some(parent) = executable.parent() {
            let mut paths = vec![parent.to_owned()];
            if let Some(path) = crate::host::environment::path() {
                paths.extend(std::env::split_paths(&path));
            }
            if let Ok(path) = std::env::join_paths(paths) {
                command.env("PATH", path);
            }
        }
        Ok(command)
    }
    fn local_arguments(&self, hook_settings: Option<&str>) -> Result<Vec<String>, LaunchError> {
        Ok(self.isolated(self.arguments(hook_settings)?))
    }
    /// Even without our API, a shared server must not reuse another pane's MCP or env.
    fn isolated(&self, mut args: Vec<String>) -> Vec<String> {
        match self.agent() {
            AgentKind::Codex => args.push("--no-daemon".into()),
            AgentKind::OpenCode => args.push("--standalone".into()),
            _ => {}
        }
        args
    }
    fn arguments(&self, hook_settings: Option<&str>) -> Result<Vec<String>, LaunchError> {
        self.check_task()?;
        let mut args = match self {
            Self::Pipeline(spec) => spec.arguments()?,
            Self::Configured {
                profile, session, ..
            } => {
                let mut args = pipeline::session_arguments(profile)?;
                if let Some(session) = session {
                    args.extend(["--session".into(), session.id.clone()]);
                }
                args
            }
            _ => Vec::new(),
        };
        if let Self::Resume(session) = self {
            if !valid_session_id(&session.id) {
                return Err(LaunchError::InvalidSession);
            }
            args.push(
                match session.agent {
                    AgentKind::ClaudeCode => "--resume",
                    AgentKind::OpenCode => "--session",
                    AgentKind::Antigravity => "--conversation",
                    _ => "resume",
                }
                .into(),
            );
            args.push(session.id.clone());
        }
        if self.agent() == AgentKind::ClaudeCode
            && let Some(settings) = hook_settings
        {
            // Only local launches get hooks, and only they reach the `hive agent` socket.
            args.extend([
                "--settings".into(),
                settings.into(),
                "--append-system-prompt".into(),
                super::api::SYSTEM_PROMPT.into(),
            ]);
        }
        if let Self::Configured { profile, task, .. } = self
            && !task.trim_end().is_empty()
        {
            pipeline::push_prompt(&mut args, profile.agent, operand(task));
        }
        Ok(args)
    }
}

/// `task` as a text no CLI takes for a flag or for one of its own subcommands: a leading space
/// makes it neither. `--` would not: Claude Code still runs `claude -- doctor`, and Hive adds
/// flags after a launch's arguments, which `--` would turn into text.
fn operand(task: &str) -> String {
    let task = task.trim_end();
    // Subcommands are single words; `/review` is a command the user means to run.
    let one_word = !task.starts_with('/') && !task.contains(char::is_whitespace);
    if task.starts_with('-') || one_word {
        format!(" {task}")
    } else {
        task.to_owned()
    }
}

/// A launch that could not be prepared; no repository is changed by discovery.
#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    /// A pipeline profile or worktree list could not be represented by this CLI.
    #[error("{0}")]
    Pipeline(String),
    /// SSH preflight or remote command preparation failed.
    #[error("{0}")]
    Remote(String),
    /// The selected CLI is not installed in a supported executable location.
    #[error("{0} CLI not found. Install it, then try again.")]
    Missing(&'static str),
    /// The first task does not fit one argument.
    #[error("The task is over {} KB, too long to give the agent. Shorten it.", TASK_LIMIT / 1024)]
    TaskTooLong,
    /// This agent does not support explicit interactive launches.
    #[error("Choose Claude Code, Codex, OpenCode, or Antigravity.")]
    Unsupported,
    /// An invalid saved session must never become CLI flags.
    #[error("The saved agent session id is invalid. Start a new session.")]
    InvalidSession,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::PermissionMode;
    #[test]
    fn interactive_agents_get_the_selected_worktree_as_both_cwd_and_pwd() {
        let cwd = Path::new("/tmp/selected worktree");
        let command = Launch::New(AgentKind::OpenCode)
            .command_at(Path::new("/bin/opencode"), cwd, None)
            .unwrap();
        assert_eq!(command.get_current_dir(), Some(cwd));
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "PWD" && value == Some(cwd.as_os_str()))
        );
    }
    #[test]
    fn new_agents_start_interactively_without_submitting_a_prompt() {
        for agent in AGENTS {
            assert!(Launch::New(agent).arguments(None).unwrap().is_empty());
        }
        assert_eq!(
            Launch::New(AgentKind::OpenCode)
                .arguments(Some("{}"))
                .unwrap(),
            Vec::<String>::new()
        );
    }
    fn configured(
        agent: AgentKind,
        model: &str,
        mode: Option<PermissionMode>,
        task: &str,
    ) -> Launch {
        Launch::Configured {
            profile: Profile {
                agent,
                model: model.into(),
                effort: String::new(),
                mode,
            },
            task: task.into(),
            session: None,
        }
    }

    #[test]
    fn a_chosen_model_and_mode_become_each_cli_flags() {
        assert_eq!(
            configured(
                AgentKind::ClaudeCode,
                "opus",
                Some(PermissionMode::AcceptEdits),
                ""
            )
            .local_arguments(None)
            .unwrap(),
            ["--model", "opus", "--permission-mode", "acceptEdits"]
        );
        assert_eq!(
            configured(
                AgentKind::Codex,
                "gpt-6-codex",
                Some(PermissionMode::Plan),
                ""
            )
            .local_arguments(None)
            .unwrap(),
            [
                "--model",
                "gpt-6-codex",
                "--sandbox",
                "read-only",
                "--no-daemon"
            ]
        );
        assert_eq!(
            configured(AgentKind::Antigravity, "", Some(PermissionMode::Bypass), "")
                .local_arguments(None)
                .unwrap(),
            ["--dangerously-skip-permissions"]
        );
        // The CLI's own defaults add nothing, so this launches as `Launch::New` does.
        for agent in [AgentKind::ClaudeCode, AgentKind::Codex] {
            assert_eq!(
                configured(agent, "", None, "")
                    .local_arguments(None)
                    .unwrap(),
                Launch::New(agent).local_arguments(None).unwrap()
            );
        }
        assert!(
            configured(AgentKind::ClaudeCode, "--resume", None, "")
                .arguments(None)
                .is_err()
        );
        // OpenCode's full screen takes neither, so a choice for it is refused, not dropped.
        assert!(session_modes(AgentKind::OpenCode).is_empty());
        assert!(
            configured(AgentKind::OpenCode, "a/b", None, "")
                .arguments(None)
                .is_err()
        );
    }
    #[test]
    fn each_cli_gets_the_first_task_as_an_argument() {
        let task = "Fix the build.\n\nKeep the tests.";
        let args = |agent, mode| {
            configured(agent, "", mode, task)
                .with_known_session()
                .local_arguments(Some("{}"))
                .unwrap()
        };
        assert_eq!(
            args(AgentKind::ClaudeCode, Some(PermissionMode::Plan)),
            [
                "--permission-mode",
                "plan",
                "--settings",
                "{}",
                "--append-system-prompt",
                crate::agent::api::SYSTEM_PROMPT,
                task
            ]
        );
        assert_eq!(args(AgentKind::Codex, None), [task, "--no-daemon"]);
        assert_eq!(
            args(AgentKind::Antigravity, None),
            ["--prompt-interactive", task]
        );
        let opencode = args(AgentKind::OpenCode, None);
        assert_eq!(opencode[0], "--session");
        assert!(opencode[1].starts_with(OPENCODE_SESSION_PREFIX));
        assert_eq!(opencode[2..], ["--prompt", task, "--standalone"]);
    }
    #[test]
    fn a_task_is_never_read_as_a_flag_or_a_subcommand() {
        for (task, argument) in [
            (
                "--dangerously-skip-permissions",
                " --dangerously-skip-permissions",
            ),
            ("- one\n- two\n", " - one\n- two"),
            ("doctor", " doctor"),
            ("/review", "/review"),
            ("run the doctor", "run the doctor"),
        ] {
            let args = configured(AgentKind::ClaudeCode, "", None, task)
                .arguments(None)
                .unwrap();
            assert_eq!(args, [argument], "{task:?}");
        }
        let long = "a ".repeat(TASK_LIMIT / 2 + 1);
        assert!(matches!(
            configured(AgentKind::ClaudeCode, "", None, &long).check_task(),
            Err(LaunchError::TaskTooLong)
        ));
    }
    #[test]
    fn no_resume_sends_the_first_task_again() {
        for agent in AGENTS {
            let launch = configured(agent, "", None, "Fix the build").with_known_session();
            // A saved pane holds OpenCode's preallocated id, or the one an agent reports later.
            let kept = launch
                .session()
                .cloned()
                .unwrap_or_else(|| ResumeSession::new(agent, "ses_reported").unwrap());
            let saved = serde_json::to_string(&kept).unwrap();
            assert_eq!(launch.task(), Some("Fix the build"));
            assert!(!saved.contains("Fix the build"), "{agent:?}: {saved}");
            let resumed = Launch::Resume(serde_json::from_str(&saved).unwrap())
                .local_arguments(None)
                .unwrap();
            assert!(
                !resumed.iter().any(|arg| arg.contains("Fix the build")
                    || arg == "--prompt"
                    || arg == "--prompt-interactive"),
                "{agent:?}: {resumed:?}"
            );
        }
    }
    #[test]
    fn a_task_reaches_a_remote_cli_as_one_unchanged_argument() {
        let task = "it's \"quoted\", $HOME `id` $(id) \\n ! *\n## Кроки\n- one";
        let args = configured(AgentKind::ClaudeCode, "", None, task)
            .arguments(None)
            .unwrap();
        // As `remote::pty::start` writes each argument into its login command.
        let words: Vec<_> = args
            .iter()
            .map(|arg| crate::remote::pty::word(arg))
            .collect();
        let script = format!("printf '%s\\0' {}", words.join(" "));
        let host = Host::Ssh {
            target: "fixture".into(),
        };
        let command = host.login_command(&script, None);
        let home = std::env::temp_dir().join(format!("hive-task-ssh-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        for shell in ["/bin/sh", "/bin/zsh", "/bin/csh"] {
            if !Path::new(shell).exists() {
                continue;
            }
            let output = crate::host::as_login_shell(&command, Path::new(shell), &home)
                .output()
                .unwrap();
            let stdout = crate::host::preamble::strip(&output.stdout).unwrap();
            assert_eq!(stdout, format!("{task}\0").as_bytes(), "{shell}");
        }
        std::fs::remove_dir_all(&home).unwrap();

        // Re-quoted by every layer, a newline alone would cost hundreds of bytes.
        let longest = format!("{}end", "it's\n".repeat((TASK_LIMIT - 3) / 5));
        let command = host.login_command(&crate::remote::pty::word(&longest), None);
        let line = command.get_args().last().unwrap().len();
        assert!(line < 128 * 1024, "{line}");
    }
    #[test]
    fn resume_is_exact_and_does_not_change_permissions() {
        let session = ResumeSession::new(AgentKind::ClaudeCode, "a1-b2").unwrap();
        assert_eq!(
            Launch::Resume(session).arguments(Some("{}")).unwrap(),
            [
                "--resume",
                "a1-b2",
                "--settings",
                "{}",
                "--append-system-prompt",
                crate::agent::api::SYSTEM_PROMPT
            ]
        );
        assert!(
            ResumeSession::new(AgentKind::ClaudeCode, "--dangerously-skip-permissions").is_none()
        );
        assert!(ResumeSession::new(AgentKind::Codex, "$(touch /tmp/no)").is_none());
    }
    #[test]
    fn antigravity_resumes_its_conversation_by_id() {
        let session = ResumeSession::new(
            AgentKind::Antigravity,
            "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
        )
        .unwrap();
        assert_eq!(
            Launch::Resume(session).arguments(Some("{}")).unwrap(),
            ["--conversation", "a1b2c3d4-e5f6-7890-abcd-ef1234567890"]
        );
        assert!(ResumeSession::new(AgentKind::Antigravity, "-c").is_none());
    }
    #[test]
    fn new_opencode_launch_owns_a_resumable_session_id() {
        let launch = Launch::New(AgentKind::OpenCode).with_known_session();
        let session = launch
            .session()
            .expect("OpenCode gets its id before start")
            .clone();
        assert_eq!(session.agent(), AgentKind::OpenCode);
        assert_eq!(
            ResumeSession::new(AgentKind::OpenCode, session.id()),
            Some(session.clone())
        );
        assert_eq!(
            launch.arguments(Some("{}")).unwrap(),
            ["--session", session.id()]
        );
        let other = Launch::New(AgentKind::OpenCode).with_known_session();
        assert_ne!(other.session(), Some(&session));
    }
    #[test]
    fn other_new_launches_keep_their_unknown_session() {
        for agent in [
            AgentKind::ClaudeCode,
            AgentKind::Codex,
            AgentKind::Antigravity,
        ] {
            assert!(Launch::New(agent).with_known_session().session().is_none());
        }
    }
    #[test]
    fn opencode_ids_without_its_prefix_are_rejected() {
        assert!(ResumeSession::new(AgentKind::OpenCode, "a1-b2").is_none());
        assert!(ResumeSession::new(AgentKind::OpenCode, "ses_--x;").is_none());
        assert!(ResumeSession::new(AgentKind::GeminiCli, "ses_abc").is_none());
    }

    #[test]
    fn local_new_and_resume_keep_their_identity_without_reusing_shared_servers() {
        for agent in AGENTS {
            let new = Launch::New(agent);
            let resumed = Launch::Resume(ResumeSession::new(agent, "ses_saved").unwrap());
            let new_args = new.local_arguments(None).unwrap();
            let resumed_args = resumed.local_arguments(None).unwrap();
            assert_eq!(&resumed_args[2..], new_args);
            match agent {
                AgentKind::Codex => assert_eq!(new_args, ["--no-daemon"]),
                AgentKind::OpenCode => assert_eq!(new_args, ["--standalone"]),
                _ => assert!(new_args.is_empty()),
            }
            let attach = |args: &[String]| {
                let mut command = Command::new("agent");
                command.args(args);
                super::super::api::mcp_config::attach(
                    &mut command,
                    agent,
                    Path::new("/tmp/instance/a"),
                    42,
                    Path::new("/Apps/hive"),
                )
                .unwrap();
                command
                    .get_args()
                    .map(|arg| arg.to_owned())
                    .collect::<Vec<_>>()
            };
            assert_eq!(&attach(&resumed_args)[2..], attach(&new_args));
            // Remote launches never receive local daemon flags or the pane's MCP identity.
            assert!(new.arguments(None).unwrap().is_empty());
        }
    }
}

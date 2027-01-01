//! Running `git` on a [`Host`] and turning its exit status into a typed error.

use crate::command::{self, Cancellation};
use crate::host::Host;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod blame;
pub mod branches;
pub mod changes;
#[cfg(feature = "desktop")]
pub mod commit_context;
#[cfg(feature = "desktop")]
pub mod conflict_merge;
pub mod conflicts;
pub mod diff;
#[cfg(feature = "desktop")]
pub mod gutter;
pub mod history;
pub mod hosting;
mod last_commit;
pub mod merge;
mod numstat;
pub mod pull_request;
mod rebase;
mod revert;
pub mod review_notes;
pub mod reviewed;
mod stash;
pub mod status;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod verification;

/// Keep persisted revision tokens compatible across digest library versions.
pub(crate) fn sha256_hex(digest: &sha2::digest::Output<sha2::Sha256>) -> String {
    std::fmt::from_fn(|formatter| {
        for byte in digest {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    })
    .to_string()
}

/// A `git` invocation that could not run or exited non-zero.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// The process could not be started (no `git`, no `ssh`, bad cwd), so nothing changed.
    #[error("failed to run `git {command}` on {host:?}: {source}")]
    Spawn {
        command: String,
        host: Host,
        #[source]
        source: std::io::Error,
    },
    /// `git` ran and exited non-zero; `stderr` is what it printed.
    #[error("`git {command}` failed on {host:?} in {cwd}: {stderr}")]
    Failed {
        command: String,
        host: Host,
        cwd: PathBuf,
        code: Option<i32>,
        stderr: String,
    },
    /// A stop, a deadline or a pipe failure ended the command; unless it was stopped before
    /// Git started, writes may already have taken effect.
    #[error("`git {command}` interrupted on {host:?} in {cwd}: {source}. {guidance}")]
    Interrupted {
        /// Arguments identifying the interrupted operation.
        command: String,
        /// Host on which Git was started.
        host: Host,
        /// Worktree containing the operation.
        cwd: PathBuf,
        /// Why the process was interrupted.
        #[source]
        source: command::Error,
        /// Whether the operation could have changed files, refs or a remote.
        mutation: bool,
        /// Recovery instructions appropriate to the operation.
        guidance: &'static str,
    },
    /// A malformed response or an operation that cannot safely proceed.
    #[error("{0}")]
    Invalid(String),
    /// A checkout Hive made for a run is gone or holds another branch.
    #[error("{0}")]
    LostCheckout(String),
    /// A bounded read exceeded the preview budget.
    #[error("Git output exceeds the {0} byte preview limit. Open this change in the terminal.")]
    TooLarge(usize),
    /// The commit succeeded locally, but its subsequent push failed.
    #[error(
        "Commit created locally on {branch}, but push did not finish normally. Inspect the remote before retrying Push.\n{source}"
    )]
    PushAfterCommit {
        /// Branch selected for the local commit.
        branch: String,
        #[source]
        source: Box<GitError>,
    },
    /// The commit succeeded locally, but the sync that followed did not finish.
    #[error(
        "Commit created locally on {branch}, but the sync did not finish. Use Sync to retry once the cause is resolved.\n{source}"
    )]
    SyncAfterCommit {
        /// Branch selected for the local commit.
        branch: String,
        #[source]
        source: Box<GitError>,
    },
}

impl GitError {
    /// A fixed diagnostic label. The full command and hook output can include user text.
    pub fn log_kind(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "spawn",
            Self::Failed { .. } => "failed",
            Self::Interrupted { .. } => "interrupted",
            Self::Invalid(_) => "invalid",
            Self::LostCheckout(_) => "lost_checkout",
            Self::TooLarge(_) => "too_large",
            Self::PushAfterCommit { .. } => "push_after_commit",
            Self::SyncAfterCommit { .. } => "sync_after_commit",
        }
    }

    /// Whether Git reported that the working directory is outside a repository.
    pub fn is_not_repository(&self) -> bool {
        matches!(self, Self::Failed { code: Some(128), stderr, .. }
            if stderr.contains("not a git repository"))
    }

    /// Whether a command was interrupted after it could have changed the repository.
    pub fn outcome_unknown(&self) -> bool {
        match self {
            Self::Interrupted { mutation, .. } => *mutation,
            Self::PushAfterCommit { source, .. } | Self::SyncAfterCommit { source, .. } => {
                source.outcome_unknown()
            }
            _ => false,
        }
    }

    /// What `git` printed on failure, empty when it never ran.
    pub fn stderr(&self) -> &str {
        match self {
            GitError::Spawn { .. }
            | GitError::Invalid(_)
            | GitError::LostCheckout(_)
            | GitError::TooLarge(_)
            | GitError::Interrupted { .. } => "",
            GitError::Failed { stderr, .. } => stderr,
            GitError::PushAfterCommit { source, .. } | GitError::SyncAfterCommit { source, .. } => {
                source.stderr()
            }
        }
    }
}

/// Blocking: runs `git args` in `cwd` on `host` and returns its trimmed stdout.
pub fn run(host: &Host, cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    Ok(
        String::from_utf8_lossy(&bytes(host, cwd, args, None, READ_LIMIT, false)?)
            .trim_end()
            .to_string(),
    )
}

const READ_LIMIT: usize = 16 * 1024 * 1024;
/// Leading options for a `git diff` of the working tree that Hive repeats while agents work.
/// Otherwise Git writes refreshed file times back into the index and holds `index.lock`
/// meanwhile, so an agent's `git add` or `commit` in that worktree fails. Only where Hive
/// polls: without the refresh, `git diff <commit> --name-only` lists a file whose time alone
/// changed.
pub(super) const WITHOUT_INDEX_REFRESH: [&str; 2] = ["-c", "diff.autoRefreshIndex=false"];
/// Deadline for queries, including anything run over ssh to inspect a worktree.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Deadline for commands that may change files, refs or a remote. Hooks and transfers take
/// minutes, so this only bounds a command nobody is watching; the user stops a stuck one.
const MUTATION_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub(crate) fn run_mutation(host: &Host, cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    run_stoppable(host, cwd, args, &Cancellation::default())
}

/// A mutation that runs hooks or talks to a remote: `stop` ends it before its deadline.
pub(crate) fn run_stoppable(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    stop: &Cancellation,
) -> Result<String, GitError> {
    Ok(String::from_utf8_lossy(&bytes_mutation(
        host, cwd, args, None, READ_LIMIT, false, stop,
    )?)
    .trim_end()
    .to_owned())
}

pub(crate) fn bytes(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    limit: usize,
    allow_exit_one: bool,
) -> Result<Vec<u8>, GitError> {
    invoke(host, cwd, args, input, limit, allow_exit_one, None)
}

/// Blocking: runs the POSIX `script` with `sh` in the environment [`bytes`] gives Git, with
/// `args` as its positional parameters. For work that would otherwise start one Git process
/// per file, which over SSH means one connection per file. A query: read deadline, no stop.
pub(crate) fn script(
    host: &Host,
    cwd: &Path,
    script: &str,
    args: &[&str],
    limit: usize,
) -> Result<Vec<u8>, GitError> {
    let mut argv = vec!["-c", script, "sh"];
    argv.extend_from_slice(args);
    let output = command::run(
        environment(host, cwd, "sh", &argv),
        &[],
        &Cancellation::default(),
        READ_TIMEOUT,
        limit,
    )
    .map_err(|source| unfinished(host, cwd, &argv, source, false))?;
    finish(host, cwd, &argv, output, false, false)
}

fn bytes_mutation(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    limit: usize,
    allow_exit_one: bool,
    stop: &Cancellation,
) -> Result<Vec<u8>, GitError> {
    invoke(host, cwd, args, input, limit, allow_exit_one, Some(stop))
}

/// `program` set up to run in `cwd` on `host` with the environment every Git command gets.
fn environment(host: &Host, cwd: &Path, program: &str, args: &[&str]) -> std::process::Command {
    let mut command = match host {
        Host::Local => host.command(program, args, Some(cwd)),
        Host::Ssh { .. } => {
            let mut remote = vec![
                "GIT_TERMINAL_PROMPT=0",
                "GIT_EDITOR=true",
                "GIT_ICASE_PATHSPECS=0",
                "LC_ALL=C",
                program,
            ];
            remote.extend_from_slice(args);
            host.command("env", &remote, Some(cwd))
        }
    };
    // Nothing here has a terminal: an editor Git opened would only hold the command until
    // its deadline. The variable outranks `core.editor`, so configuration cannot bring it back.
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        // The panel confirms exact paths, even if a login shell requests case-insensitive matches.
        .env("GIT_ICASE_PATHSPECS", "0")
        .env("LC_ALL", "C");
    command
}

/// A command that could not start, ran out of time or output, or was stopped.
fn unfinished(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    source: command::Error,
    mutation: bool,
) -> GitError {
    match source {
        // Nothing ran, so there is no outcome to doubt, whatever the command would have done.
        command::Error::Spawn(source) => GitError::Spawn {
            command: args.join(" "),
            host: host.clone(),
            source,
        },
        // Stopped before the first command of an action, or between two of them. What ran
        // before has its own result; this one did not run, so it leaves nothing to verify.
        source @ command::Error::CancelledBeforeStart => GitError::Interrupted {
            command: args.join(" "),
            host: host.clone(),
            cwd: cwd.to_owned(),
            source,
            mutation: false,
            guidance: "It changed nothing.",
        },
        command::Error::TooLarge(limit) => GitError::TooLarge(limit),
        source => GitError::Interrupted {
            command: args.join(" "),
            host: host.clone(),
            cwd: cwd.to_owned(),
            source,
            mutation,
            guidance: if mutation {
                "Outcome unknown. Refresh and inspect the index, History and remote before retrying; no automatic retry was made."
            } else {
                "Refresh to retry."
            },
        },
    }
}

fn invoke(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    limit: usize,
    allow_exit_one: bool,
    // A mutation carries its stop switch; a query has none and the shorter deadline.
    stop: Option<&Cancellation>,
) -> Result<Vec<u8>, GitError> {
    let command = if let Some(stop) = stop
        && !host.is_local()
        && args.starts_with(&["worktree", "remove"])
    {
        // The helper holds the removal lock until Git exits, closing the check/start race.
        let script = crate::remote::pty::guarded_removal(host, stop).map_err(GitError::Invalid)?;
        let mut command_args = vec!["-c", script, "sh"];
        command_args.extend_from_slice(&args[2..]);
        environment(host, cwd, "sh", &command_args)
    } else {
        environment(host, cwd, "git", args)
    };
    let input = input.unwrap_or_default();
    // Whether a stop came before Git started is the supervisor's to say: it takes the last
    // look before the process exists, and `unfinished` reads its answer.
    let output = match stop {
        // A hook prints as much as it likes. Ending Git for that would stop it halfway through
        // the change, so the command runs on and only the end of its output is kept.
        Some(stop) => command::run_keeping_tail(command, input, stop, MUTATION_TIMEOUT, limit),
        None => command::run(
            command,
            input,
            &Cancellation::default(),
            READ_TIMEOUT,
            limit,
        ),
    };
    let mutation = stop.is_some();
    let output = output.map_err(|source| unfinished(host, cwd, args, source, mutation))?;
    finish(host, cwd, args, output, allow_exit_one, mutation)
}

fn finish(
    host: &Host,
    cwd: &Path,
    args: &[&str],
    output: command::Output,
    allow_exit_one: bool,
    mutation: bool,
) -> Result<Vec<u8>, GitError> {
    if mutation && !host.is_local() && output.code == Some(255) {
        return Err(GitError::Interrupted {
            command: args.join(" "),
            host: host.clone(),
            cwd: cwd.to_owned(),
            source: command::Error::Io(std::io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            )),
            mutation: true,
            guidance: "SSH disconnected. Outcome unknown. Refresh and inspect the repository before retrying; nothing was retried.",
        });
    }
    if output.code != Some(0) && !(allow_exit_one && output.code == Some(1)) {
        return Err(GitError::Failed {
            command: args.join(" "),
            host: host.clone(),
            cwd: cwd.to_owned(),
            code: output.code,
            stderr: format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stderr),
                String::from_utf8_lossy(&output.stdout)
            )
            .trim()
            .into(),
        });
    }
    Ok(output.stdout)
}

fn text(bytes: &[u8]) -> Result<&str, GitError> {
    std::str::from_utf8(bytes).map_err(|_| {
        GitError::Invalid("Git returned non-UTF-8 content. Use the terminal for this file.".into())
    })
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    #[test]
    fn hook_output_and_commit_arguments_are_only_in_the_display_error() {
        let error = GitError::Failed {
            host: Host::Local,
            cwd: "/tmp/example".into(),
            command: "merge -m private-message".into(),
            code: Some(1),
            stderr: "private-hook-output".into(),
        };
        assert_eq!(error.log_kind(), "failed");
        assert!(error.to_string().contains("private-message"));
        assert!(error.to_string().contains("private-hook-output"));
        assert_eq!(
            GitError::PushAfterCommit {
                branch: "private-branch".into(),
                source: Box::new(error),
            }
            .log_kind(),
            "push_after_commit"
        );
    }

    #[test]
    fn only_missing_repository_diagnostics_are_classified_as_absent() {
        for host in [
            Host::Local,
            Host::Ssh {
                target: "test".into(),
            },
        ] {
            for (code, stderr, absent) in [
                (
                    128,
                    "fatal: not a git repository (or any of the parent directories): .git",
                    true,
                ),
                (
                    128,
                    "fatal: detected dubious ownership in repository",
                    false,
                ),
                (255, "not a git repository", false),
                (128, "Permission denied", false),
            ] {
                let error = GitError::Failed {
                    command: "status".into(),
                    host: host.clone(),
                    cwd: "/repo".into(),
                    code: Some(code),
                    stderr: stderr.into(),
                };
                assert_eq!(error.is_not_repository(), absent);
            }
        }
        assert!(!GitError::Invalid("not a git repository".into()).is_not_repository());
    }

    #[test]
    fn a_mutation_the_supervisor_never_started_leaves_nothing_to_verify() {
        // A Stop can land after the last look a caller took at its switch. Whatever the
        // supervisor then answers for the process it did not start is not an unknown outcome.
        let stop = Cancellation::default();
        stop.cancel();
        let never_started = |stop: &Cancellation| {
            let program = std::process::Command::new("hive-must-not-spawn");
            let source = command::run_keeping_tail(program, &[], stop, MUTATION_TIMEOUT, 1)
                .err()
                .expect("nothing by that name runs");
            unfinished(&Host::Local, Path::new("/repo"), &["commit"], source, true)
        };
        let stopped = never_started(&stop);
        assert!(!stopped.outcome_unknown(), "{stopped}");
        assert!(stopped.to_string().contains("changed nothing"), "{stopped}");
        let missing = never_started(&Cancellation::default());
        assert!(matches!(missing, GitError::Spawn { .. }), "{missing:?}");
        assert!(!missing.outcome_unknown());
    }

    #[test]
    fn ssh_disconnect_marks_writes_unknown_but_keeps_read_and_git_failures_distinct() {
        let remote = Host::Ssh {
            target: "home".into(),
        };
        let outcome = |host: &Host, mutation, code| {
            finish(
                host,
                Path::new("/repo"),
                &["operation"],
                command::Output {
                    code: Some(code),
                    stdout: vec![],
                    stderr: b"connection lost".to_vec(),
                },
                false,
                mutation,
            )
            .unwrap_err()
        };
        assert!(outcome(&remote, true, 255).outcome_unknown());
        for error in [
            outcome(&remote, false, 255),
            outcome(&remote, true, 1),
            outcome(&Host::Local, true, 255),
        ] {
            assert!(!error.outcome_unknown());
            assert!(matches!(error, GitError::Failed { .. }));
        }
    }
}

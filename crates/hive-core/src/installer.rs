//! Running an installer the user asked for (npm, rustup) in a host's login environment, where
//! the user's `npm` or `rustup` resolves as in a terminal.
use crate::command::{self, Cancellation};
use crate::host::{Host, preamble};
use std::{path::Path, process::Command, time::Duration};

/// npm and rustup download over the network; a slow link gets minutes, a hung one ends.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Installers print progress, not megabytes.
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
/// How much of the installer's last output a failure keeps: enough for npm's error block.
const TAIL_LINES: usize = 4;
const TAIL_CHARS: usize = 600;

/// Runs the shell `command` from `root` on `host`. Blocking; `cancel` stops it. A failure says
/// how the installer ended and what it printed last.
pub fn run(host: &Host, root: &Path, command: &str, cancel: &Cancellation) -> Result<(), String> {
    run_command(
        host.login_command(&format!("exec {command}"), Some(root)),
        cancel,
    )
}

fn run_command(command: Command, cancel: &Cancellation) -> Result<(), String> {
    let output = command::run(command, &[], cancel, TIMEOUT, OUTPUT_LIMIT)
        .map_err(|error| error.to_string())?;
    if output.code == Some(0) {
        return Ok(());
    }
    let status = match output.code {
        Some(code) => format!("exit status {code}"),
        None => "stopped by a signal".to_owned(),
    };
    // A login command prints a marker before the installer; only what follows is its output.
    let stdout = preamble::strip(&output.stdout).unwrap_or(&output.stdout);
    Err(match tail(&output.stderr).or_else(|| tail(stdout)) {
        Some(said) => format!("{status}: {said}"),
        None => status,
    })
}

/// The last non-empty lines of `output` on one line, bounded; `None` when it said nothing.
fn tail(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let last = lines[lines.len().saturating_sub(TAIL_LINES)..].join(" ");
    let chars = last.chars().count();
    let kept: String = last
        .chars()
        .skip(chars.saturating_sub(TAIL_CHARS))
        .filter(|character| !character.is_control())
        .collect();
    (!kept.is_empty()).then_some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn result(script: &str) -> Result<(), String> {
        run_command(shell(script), &Cancellation::default())
    }

    #[test]
    fn an_installer_that_exits_cleanly_installed_the_server() {
        assert!(result("echo added 2 packages").is_ok());
    }

    #[test]
    fn a_failed_install_says_what_the_installer_printed_last() {
        let script = "echo 'npm notice progress'; printf 'npm error code EACCES\\nnpm error path /usr/local/lib/node_modules\\n' >&2; exit 243";
        let Err(message) = result(script) else {
            panic!("a non-zero exit is a failed install");
        };
        assert_eq!(
            message,
            "exit status 243: npm error code EACCES npm error path /usr/local/lib/node_modules"
        );
    }

    #[test]
    fn a_silent_failure_reports_its_status_and_stdout_stands_in_for_stderr() {
        let Err(message) = result("exit 3") else {
            panic!("exit 3 is a failure");
        };
        assert_eq!(message, "exit status 3");
        let Err(message) = result("echo 'rustup: no toolchain'; exit 1") else {
            panic!("exit 1 is a failure");
        };
        assert_eq!(message, "exit status 1: rustup: no toolchain");
    }

    #[test]
    fn the_kept_output_is_the_last_lines_and_is_bounded() {
        let many: Vec<String> = (1..=50).map(|line| format!("line {line}")).collect();
        assert_eq!(
            tail(many.join("\n").as_bytes()).as_deref(),
            Some("line 47 line 48 line 49 line 50")
        );
        let long = format!("{}end", "x".repeat(5000));
        let kept = tail(long.as_bytes()).unwrap();
        assert_eq!(kept.chars().count(), TAIL_CHARS);
        assert!(kept.ends_with("end"));
        assert_eq!(tail(b"\n  \n"), None);
    }
}

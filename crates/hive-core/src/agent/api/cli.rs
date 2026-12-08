//! `hive agent …`: the command agents in Hive's terminals run to reach the app. The Mac app
//! and the Linux helper share it, so a pane on an SSH host takes the same words.
use super::{Address, ApiError, Call, Checkout, ErrorCode, Outcome, Request, Response};
use crate::agent::AgentKind;
use crate::agent::conversation::transcript::MAX_ANSWERS;
use crate::agent::launch::AGENTS;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

/// Time for the app to answer after the request's own deadline passed.
const ANSWER_GRACE: Duration = Duration::from_secs(5);
/// `list`, `read` and `interrupt` answer from memory.
const QUICK_TIMEOUT: Duration = Duration::from_secs(10);

/// What `hive agent --help` prints.
pub const USAGE: &str = "\
Usage:
  hive agent list
  hive agent report <ticket-json> <result-json>
  hive agent start <name> --kind <claude|codex|opencode|agy> [--prompt <task>]
                   [--tab | --worktree <worktree> | --new-worktree [--base <ref>]]
  hive agent run <name> [--tab] -- <command…>
  hive agent close <target>
  hive agent send <target> <text> [--wait]
  hive agent wait <target> [--for <text>]
  hive agent read <target> [--lines <n> | --transcript [--last <n>]]
  hive agent interrupt <target>
Every command accepts --timeout <seconds>. `hive --skill` explains how agents use them.";

/// Runs `hive agent <args>` and says how it went: 0, 1 for an error from Hive, 2 for usage.
pub fn run(args: &[OsString]) -> ExitCode {
    let args: Option<Vec<String>> = args
        .iter()
        .map(|arg| arg.to_str().map(str::to_owned))
        .collect();
    let invocation = match args.as_deref().map(parse) {
        Some(Ok(Parsed::Help)) => return print(USAGE),
        Some(Ok(Parsed::Call(invocation))) => invocation,
        Some(Err(problem)) => return usage_error(&problem),
        None => return usage_error("arguments must be UTF-8"),
    };
    match call(invocation) {
        Ok(Response::Text { text }) => print(&text),
        Ok(response) => match serde_json::to_string(&response) {
            Ok(line) => print(&line),
            Err(error) => failure(&ApiError::new(ErrorCode::Other, error.to_string())),
        },
        Err(error) => failure(&error),
    }
}

/// Reaches the app through the socket this terminal was given.
fn call(mut invocation: Invocation) -> Result<Response, ApiError> {
    let socket = std::env::var_os("HIVE_SOCKET")
        .filter(|socket| !socket.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Unavailable,
                "Not running inside a Hive terminal: HIVE_SOCKET is not set",
            )
        })?;
    let from = std::env::var("HIVE_TERMINAL")
        .ok()
        .and_then(|terminal| terminal.parse().ok());
    if let Request::Report { grant, .. } = &mut invocation.request {
        *grant = Some(super::ReportGrant::inherited().ok_or_else(|| {
            ApiError::new(
                ErrorCode::InvalidRequest,
                "Pipeline reporting is only available in the assigned pane",
            )
        })?);
    }
    let call = Call {
        from,
        pane: std::env::var("HIVE_PANE")
            .ok()
            .filter(|pane| !pane.is_empty()),
        request: invocation.request,
    };
    let outcome = super::call(Path::new(&socket), &call, invocation.timeout + ANSWER_GRACE)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ApiError::new(
                ErrorCode::Timeout,
                "Hive did not answer in time; the request may still have taken effect",
            ),
            _ => ApiError::new(
                ErrorCode::Unavailable,
                format!("Could not reach Hive: {error}"),
            ),
        })?;
    match outcome {
        Outcome::Result(response) => Ok(response),
        Outcome::Error(error) => Err(error),
    }
}

/// Writes the answer and a newline. Agents pipe it into `head`, which stops reading early:
/// that is not a failure, and `println!` would panic on it.
pub fn print(text: &str) -> ExitCode {
    match writeln!(std::io::stdout().lock(), "{text}") {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
        _ => ExitCode::SUCCESS,
    }
}

fn failure(error: &ApiError) -> ExitCode {
    let line = serde_json::to_string(&Outcome::Error(error.clone()))
        .unwrap_or_else(|_| error.message.clone());
    eprintln!("{line}");
    ExitCode::from(1)
}

fn usage_error(problem: &str) -> ExitCode {
    eprintln!("hive agent: {problem}\n\n{USAGE}");
    ExitCode::from(2)
}

#[derive(Debug, PartialEq)]
enum Parsed {
    Help,
    Call(Invocation),
}

#[derive(Debug, PartialEq)]
struct Invocation {
    request: Request,
    /// How long the caller waits; the app's deadline matches it.
    timeout: Duration,
}

/// Flags and positional words of one `hive agent` command.
#[derive(Default)]
struct Words {
    positional: Vec<String>,
    kind: Option<String>,
    prompt: Option<String>,
    lines: Option<String>,
    last: Option<String>,
    until: Option<String>,
    timeout: Option<String>,
    worktree: Option<String>,
    base: Option<String>,
    tab: bool,
    wait: bool,
    new_worktree: bool,
    transcript: bool,
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let Some((command, rest)) = args.split_first() else {
        return Ok(Parsed::Help);
    };
    if matches!(command.as_str(), "help" | "--help" | "-h") {
        return Ok(Parsed::Help);
    }
    let words = words(rest)?;
    let timeout = |default: Duration| -> Result<Duration, String> {
        match &words.timeout {
            None => Ok(default),
            Some(seconds) => seconds
                .parse::<f64>()
                .ok()
                .filter(|seconds| {
                    seconds.is_finite()
                        && *seconds > 0.0
                        && *seconds <= super::MAX_TIMEOUT.as_secs_f64()
                })
                .map(Duration::from_secs_f64)
                .ok_or_else(|| format!("--timeout expects seconds, got {seconds:?}")),
        }
    };
    let millis = |timeout: Duration| Some(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX));
    let (request, timeout, allowed): (Request, Duration, &[&str]) = match command.as_str() {
        "report" => {
            let [ticket, result] = positional(&words)?;
            let ticket =
                serde_json::from_str(&ticket).map_err(|_| "Invalid pipeline ticket JSON")?;
            let result =
                serde_json::from_str(&result).map_err(|_| "Invalid pipeline result JSON")?;
            (
                Request::Report {
                    ticket,
                    result,
                    grant: None,
                },
                timeout(QUICK_TIMEOUT)?,
                &[],
            )
        }
        "list" => {
            positional::<0>(&words)?;
            (Request::List, timeout(QUICK_TIMEOUT)?, &[])
        }
        "start" => {
            let [name] = positional(&words)?;
            if !super::valid_name(&name) {
                return Err(format!(
                    "{name:?} is not a valid name: use lowercase letters, digits, - or _, starting with a letter, at most 32 characters"
                ));
            }
            let kind = kind(words.kind.as_deref())?;
            let timeout = timeout(super::START_TIMEOUT)?;
            let request = Request::Start {
                name,
                kind,
                tab: words.tab,
                prompt: words.prompt.clone(),
                timeout_ms: millis(timeout),
                checkout: checkout(&words)?,
            };
            let allowed = &[
                "--kind",
                "--prompt",
                "--tab",
                "--worktree",
                "--new-worktree",
                "--base",
            ];
            (request, timeout, allowed)
        }
        "close" => {
            let [target] = positional(&words)?;
            let request = Request::Close {
                target: address(&target)?,
            };
            (request, timeout(QUICK_TIMEOUT)?, &[])
        }
        "send" => {
            let [to, text] = positional(&words)?;
            let timeout = timeout(if words.wait {
                super::WAIT_TIMEOUT
            } else {
                super::SEND_TIMEOUT
            })?;
            let request = Request::Send {
                to: address(&to)?,
                text,
                wait: words.wait,
                timeout_ms: millis(timeout),
            };
            (request, timeout, &["--wait"])
        }
        "wait" => {
            let [target] = positional(&words)?;
            let timeout = timeout(super::WAIT_TIMEOUT)?;
            let target = address(&target)?;
            let timeout_ms = millis(timeout);
            let request = match words.until.clone() {
                Some(text) => Request::WaitFor {
                    target,
                    text,
                    timeout_ms,
                },
                None => Request::Wait { target, timeout_ms },
            };
            (request, timeout, &["--for"])
        }
        "run" => {
            let Some((name, command)) = words.positional.split_first() else {
                return Err("run needs a name and a command after --".to_owned());
            };
            if command.is_empty() {
                return Err("run needs a command after --".to_owned());
            }
            let request = Request::Run {
                name: name.clone(),
                command: command.join(" "),
                tab: words.tab,
            };
            (request, timeout(super::START_TIMEOUT)?, &["--tab"])
        }
        "read" if words.transcript => {
            let [target] = positional(&words)?;
            let last = number(&words.last, "--last")?;
            if last.is_some_and(|last| !(1..=MAX_ANSWERS).contains(&last)) {
                return Err(format!("--last expects 1 to {MAX_ANSWERS}"));
            }
            let request = Request::Transcript {
                target: address(&target)?,
                last,
            };
            (
                request,
                timeout(QUICK_TIMEOUT)?,
                &["--transcript", "--last"],
            )
        }
        "read" => {
            let [target] = positional(&words)?;
            let request = Request::Read {
                target: address(&target)?,
                lines: number(&words.lines, "--lines")?,
            };
            (request, timeout(QUICK_TIMEOUT)?, &["--lines"])
        }
        "interrupt" => {
            let [target] = positional(&words)?;
            let request = Request::Interrupt {
                target: address(&target)?,
            };
            (request, timeout(QUICK_TIMEOUT)?, &[])
        }
        other => return Err(format!("unknown command {other:?}")),
    };
    reject_unused(&words, allowed)?;
    Ok(Parsed::Call(Invocation { request, timeout }))
}

fn words(args: &[String]) -> Result<Words, String> {
    let mut words = Words::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match arg.as_str() {
            "--" => {
                words.positional.extend(args.by_ref().cloned());
            }
            "--kind" => words.kind = Some(value("--kind")?),
            "--prompt" => words.prompt = Some(value("--prompt")?),
            "--lines" => words.lines = Some(value("--lines")?),
            "--last" => words.last = Some(value("--last")?),
            "--for" => words.until = Some(value("--for")?),
            "--transcript" => words.transcript = true,
            "--timeout" => words.timeout = Some(value("--timeout")?),
            "--worktree" => words.worktree = Some(value("--worktree")?),
            "--base" => words.base = Some(value("--base")?),
            "--new-worktree" => words.new_worktree = true,
            "--tab" => words.tab = true,
            "--wait" => words.wait = true,
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            word => words.positional.push(word.to_owned()),
        }
    }
    Ok(words)
}

fn number(value: &Option<String>, flag: &str) -> Result<Option<usize>, String> {
    value
        .as_ref()
        .map(|value| {
            value
                .parse()
                .map_err(|_| format!("{flag} expects a number, got {value:?}"))
        })
        .transpose()
}

fn positional<const N: usize>(words: &Words) -> Result<[String; N], String> {
    <[String; N]>::try_from(words.positional.clone()).map_err(|got| {
        format!(
            "expected {N} argument{}, got {}",
            if N == 1 { "" } else { "s" },
            got.len()
        )
    })
}

/// Flags that mean nothing for this command are mistakes, not something to ignore silently.
fn reject_unused(words: &Words, allowed: &[&str]) -> Result<(), String> {
    let given = [
        ("--kind", words.kind.is_some()),
        ("--prompt", words.prompt.is_some()),
        ("--lines", words.lines.is_some()),
        ("--last", words.last.is_some()),
        ("--for", words.until.is_some()),
        ("--transcript", words.transcript),
        ("--tab", words.tab),
        ("--wait", words.wait),
        ("--worktree", words.worktree.is_some()),
        ("--new-worktree", words.new_worktree),
        ("--base", words.base.is_some()),
    ];
    match given
        .into_iter()
        .find(|(flag, set)| *set && !allowed.contains(flag))
    {
        Some((flag, _)) => Err(format!("{flag} does not apply to this command")),
        None => Ok(()),
    }
}

/// Where `start` opens its agent: `--tab`, `--worktree` and `--new-worktree` each pick a place,
/// so only one may be given.
fn checkout(words: &Words) -> Result<Checkout, String> {
    let places = [words.tab, words.worktree.is_some(), words.new_worktree];
    if places.into_iter().filter(|given| *given).count() > 1 {
        return Err("choose one of --tab, --worktree and --new-worktree".into());
    }
    if words.base.is_some() && !words.new_worktree {
        return Err("--base applies only with --new-worktree".into());
    }
    Ok(match (&words.worktree, words.new_worktree) {
        (Some(worktree), _) => Checkout::Existing {
            worktree: worktree.clone(),
        },
        (None, true) => Checkout::New {
            base: words.base.clone(),
        },
        (None, false) => Checkout::Current,
    })
}

fn kind(kind: Option<&str>) -> Result<AgentKind, String> {
    let names = || {
        AGENTS
            .iter()
            .map(|agent| agent.executable())
            .collect::<Vec<_>>()
            .join("|")
    };
    let kind = kind.ok_or_else(|| format!("--kind is required: {}", names()))?;
    AgentKind::from_executable(kind)
        .filter(|agent| AGENTS.contains(agent))
        .ok_or_else(|| format!("--kind must be one of {}, got {kind:?}", names()))
}

fn address(text: &str) -> Result<Address, String> {
    text.parse().map_err(|error: ApiError| error.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(line: &[&str]) -> Result<Parsed, String> {
        parse(
            &line
                .iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>(),
        )
    }

    fn request(line: &[&str]) -> Invocation {
        match parse_words(line) {
            Ok(Parsed::Call(invocation)) => invocation,
            other => panic!("{line:?} parsed as {other:?}"),
        }
    }

    #[test]
    fn report_accepts_only_a_ticket_and_typed_result_and_never_takes_a_grant_argument() {
        let args = [
            "report",
            r#"{"run":4,"attempt":5,"lane":null}"#,
            r#"{"kind":"developed","summary":"done"}"#,
        ];
        assert!(matches!(
            request(&args).request,
            Request::Report { grant: None, .. }
        ));
        assert!(parse_words(&["report", args[1], r#"{"kind":"unexpected"}"#]).is_err());
        assert!(parse_words(&["report", args[1], args[2], "forged"]).is_err());
    }

    #[test]
    fn start_takes_a_valid_name_a_launchable_kind_and_an_optional_task() {
        let invocation = request(&[
            "start", "reviewer", "--kind", "codex", "--prompt", "Review", "--tab",
        ]);
        assert_eq!(
            invocation.request,
            Request::Start {
                name: "reviewer".into(),
                kind: AgentKind::Codex,
                tab: true,
                prompt: Some("Review".into()),
                timeout_ms: Some(90_000),
                checkout: Checkout::Current,
            }
        );
        assert!(parse_words(&["start", "Reviewer", "--kind", "codex"]).is_err());
        assert!(parse_words(&["start", "reviewer"]).is_err());
        assert!(parse_words(&["start", "reviewer", "--kind", "aider"]).is_err());
        assert!(parse_words(&["start", "reviewer", "--kind", "claude", "--wait"]).is_err());
    }

    #[test]
    fn start_places_the_helper_in_the_callers_an_existing_or_a_new_worktree() {
        let checkout = |line: &[&str]| match request(line).request {
            Request::Start { checkout, .. } => checkout,
            other => panic!("{other:?}"),
        };
        let start = ["start", "fixer", "--kind", "codex"];
        assert_eq!(checkout(&start), Checkout::Current);
        assert_eq!(
            checkout(&[&start[..], &["--worktree", "lavender"]].concat()),
            Checkout::Existing {
                worktree: "lavender".into()
            }
        );
        assert_eq!(
            checkout(&[&start[..], &["--new-worktree"]].concat()),
            Checkout::New { base: None }
        );
        assert_eq!(
            checkout(&[&start[..], &["--new-worktree", "--base", "origin/main"]].concat()),
            Checkout::New {
                base: Some("origin/main".into())
            }
        );
    }

    #[test]
    fn worktree_flags_exclude_each_other_and_a_base_needs_a_new_worktree() {
        let start = ["start", "fixer", "--kind", "codex"];
        for extra in [
            &["--tab", "--new-worktree"][..],
            &["--tab", "--worktree", "lavender"],
            &["--worktree", "lavender", "--new-worktree"],
            &["--base", "main"],
            &["--worktree", "lavender", "--base", "main"],
            &["--worktree"],
        ] {
            let line = [&start[..], extra].concat();
            assert!(parse_words(&line).is_err(), "{line:?}");
        }
        assert!(parse_words(&["send", "lead", "hi", "--new-worktree"]).is_err());
    }

    #[test]
    fn close_names_its_target() {
        assert_eq!(
            request(&["close", "reviewer"]).request,
            Request::Close {
                target: Address::Name("reviewer".into())
            }
        );
        assert!(parse_words(&["close"]).is_err());
        assert!(parse_words(&["close", "reviewer", "--tab"]).is_err());
    }

    #[test]
    fn send_waits_longer_only_when_asked_to() {
        let plain = request(&["send", "lead", "done"]);
        assert_eq!(plain.timeout, super::super::SEND_TIMEOUT);
        let waiting = request(&["send", "12", "--wait", "go", "--timeout", "2.5"]);
        assert_eq!(waiting.timeout, Duration::from_millis(2_500));
        assert_eq!(
            waiting.request,
            Request::Send {
                to: Address::Terminal(12),
                text: "go".into(),
                wait: true,
                timeout_ms: Some(2_500),
            }
        );
        assert!(parse_words(&["send", "lead", "--wait"]).is_err());
    }

    #[test]
    fn a_double_dash_lets_a_message_start_with_dashes() {
        assert_eq!(
            request(&["send", "lead", "--", "--wait is not a flag here"]).request,
            Request::Send {
                to: Address::Name("lead".into()),
                text: "--wait is not a flag here".into(),
                wait: false,
                timeout_ms: Some(60_000),
            }
        );
    }

    #[test]
    fn mistakes_are_usage_errors_not_requests() {
        for line in [
            &["send", "lead"][..],
            &["send", "Lead", "hi"],
            &["read", "lead", "--lines", "many"],
            &["wait", "lead", "--timeout", "0"],
            &["wait", "lead", "--timeout", "-1"],
            &["list", "extra"],
            &["list", "--bogus"],
            &["read"],
            &["read", "lead", "--last", "2"],
            &["run", "dev"],
            &["run", "dev", "--"],
            &["run", "dev", "--for", "x", "--", "npm"],
            &["send", "lead", "hi", "--for", "x"],
            &["read", "lead", "--transcript", "--lines", "5"],
            &["read", "lead", "--transcript", "--last", "0"],
            &["read", "lead", "--transcript", "--last", "21"],
            &["frobnicate"],
        ] {
            assert!(parse_words(line).is_err(), "{line:?}");
        }
        assert_eq!(parse_words(&[]), Ok(Parsed::Help));
        assert_eq!(parse_words(&["--help"]), Ok(Parsed::Help));
    }

    #[test]
    fn run_joins_the_words_after_the_separator_and_wait_for_watches_output() {
        assert_eq!(
            request(&["run", "dev", "--tab", "--", "npm", "run", "dev"]).request,
            Request::Run {
                name: "dev".into(),
                command: "npm run dev".into(),
                tab: true
            }
        );
        assert_eq!(
            request(&["run", "tests", "--", "cargo test --workspace"]).request,
            Request::Run {
                name: "tests".into(),
                command: "cargo test --workspace".into(),
                tab: false
            }
        );
        assert_eq!(
            request(&["wait", "dev", "--for", "ready on"]).request,
            Request::WaitFor {
                target: Address::Name("dev".into()),
                text: "ready on".into(),
                timeout_ms: Some(600_000)
            }
        );
    }

    #[test]
    fn read_from_the_transcript_asks_for_the_last_answers() {
        assert_eq!(
            request(&["read", "reviewer", "--transcript"]).request,
            Request::Transcript {
                target: Address::Name("reviewer".into()),
                last: None
            }
        );
        assert_eq!(
            request(&["read", "7", "--transcript", "--last", "3"]).request,
            Request::Transcript {
                target: Address::Terminal(7),
                last: Some(3)
            }
        );
    }

    #[test]
    fn read_and_wait_name_their_target() {
        assert_eq!(
            request(&["read", "reviewer", "--lines", "40"]).request,
            Request::Read {
                target: Address::Name("reviewer".into()),
                lines: Some(40)
            }
        );
        assert_eq!(
            request(&["wait", "7"]).request,
            Request::Wait {
                target: Address::Terminal(7),
                timeout_ms: Some(600_000)
            }
        );
        assert_eq!(
            request(&["interrupt", "reviewer"]).request,
            Request::Interrupt {
                target: Address::Name("reviewer".into())
            }
        );
        assert!(parse(&["interrupt".into(), "reviewer".into(), "--wait".into()]).is_err());
    }
}

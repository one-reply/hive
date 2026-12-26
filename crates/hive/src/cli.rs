//! Command-line modes of the Hive binary that run without a window: Claude hook forwarding,
//! `hive --skill` and `hive agent …`, which agents in Hive's terminals use to reach the app.
use hive_core::agent::api::{self, cli::print};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  hive                  Start the Hive app
  hive --help           Show this help
  hive --version        Print the version
  hive --skill          Explain how agents use `hive agent`
  hive agent <command>  Reach the agents in Hive's terminals; `hive agent --help` lists the commands
  hive skill install|uninstall|status
                        Teach agents you start yourself in a Hive pane to use `hive agent`
  hive mcp --socket <absolute-path> --terminal <id>";

/// What a bare `hive` says instead of opening a second window on the same data folder.
const RUNNING: &str = "Hive is already running, and this terminal is one of its panes.";

/// How the process was started, where that changes what its arguments mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Origin {
    /// launchd is the parent: Finder, the Dock, `open` or a relaunch started the app.
    launch_services: bool,
    /// A Hive pane started it, and a running Hive holds the data folder it would use.
    pane_of_running_hive: bool,
}

impl Origin {
    /// Blocking only for a bare `hive` typed in a Hive pane, which asks for the data folder's
    /// lock and gives it back at once.
    pub(crate) fn detect(args: &[OsString]) -> Self {
        let in_pane = || std::env::var_os("HIVE_SOCKET").is_some_and(|socket| !socket.is_empty());
        Self {
            launch_services: std::os::unix::process::parent_id() == 1,
            pane_of_running_hive: args.len() < 2
                && in_pane()
                && !hive_core::state::Access::acquire().can_write(),
        }
    }
}

/// What the arguments after the program name ask the binary to do.
#[derive(Debug, PartialEq)]
enum Mode<'a> {
    /// Open the window.
    App,
    /// A bare `hive` in a pane of the Hive that is already open.
    Running,
    Help,
    Version,
    Skill,
    Hook(&'a [OsString]),
    /// The owner of a pane's job, or the bridge that shows it; Hive starts both itself.
    Pty(&'a [OsString]),
    Mcp(&'a [OsString]),
    Agent(&'a [OsString]),
    SkillStub(&'a [OsString]),
    /// A word no mode answers to.
    Unknown(&'a OsStr),
}

/// The app starts only when nothing asks for anything else. The `hive` launcher is first on
/// every pane's `PATH`, so a guess such as `hive --help` or `hive status` must never open a
/// second Hive on the same data folder and hold the caller's shell until that window closes.
/// A bare `hive` in a pane of the Hive that is already open gets the usage for the same reason.
///
/// A launch through LaunchServices is the opposite case: `open -a Hive --args …` is deliberate
/// and its stderr leads nowhere, so a word no mode answers to still opens the window. macOS
/// itself adds no arguments; `-psn_…` is the process serial number older versions appended.
fn mode(args: &[OsString], origin: Origin) -> Mode<'_> {
    let Some((first, rest)) = args.get(1..).and_then(<[OsString]>::split_first) else {
        return if origin.pane_of_running_hive && !origin.launch_services {
            Mode::Running
        } else {
            Mode::App
        };
    };
    match first.to_str() {
        Some(serial) if serial.starts_with("-psn_") => Mode::App,
        Some("--help" | "-h" | "help") => Mode::Help,
        Some("--version" | "-V") => Mode::Version,
        Some("--skill") => Mode::Skill,
        Some("--agent-hook") => Mode::Hook(rest),
        Some("pty") => Mode::Pty(rest),
        Some("mcp") => Mode::Mcp(rest),
        Some("agent") => Mode::Agent(rest),
        Some("skill") => Mode::SkillStub(rest),
        _ if origin.launch_services => Mode::App,
        _ => Mode::Unknown(first),
    }
}

/// Runs a window-less mode named by `args`, or returns `None` to start the app.
pub(crate) fn run(args: &[OsString], origin: Origin) -> Option<ExitCode> {
    Some(match mode(args, origin) {
        Mode::App => return None,
        Mode::Running => print(&format!("{RUNNING}\n\n{USAGE}")),
        Mode::Help => print(USAGE),
        Mode::Version => print(concat!("hive ", env!("CARGO_PKG_VERSION"))),
        Mode::Skill => print(api::SKILL.trim_end()),
        Mode::Hook(args) => forward_hook(args),
        Mode::Pty(args) => pty(args),
        Mode::Mcp(args) => crate::mcp::run(args),
        Mode::Agent(args) => api::cli::run(args),
        Mode::SkillStub(args) => skill_stub(args),
        Mode::Unknown(word) => {
            eprintln!("hive: unknown argument {word:?}\n\n{USAGE}");
            ExitCode::from(2)
        }
    })
}

/// `hive skill …`: one line per skills folder, `<state> <folder>`; failures go to stderr.
fn skill_stub(args: &[OsString]) -> ExitCode {
    use hive_core::agent::api::stub::{self, StubState};
    let action = match args {
        [action] => action.to_str(),
        _ => None,
    };
    let change: fn(&Path) -> Result<(), stub::StubError> = match action {
        Some("status") => |_| Ok(()),
        Some("install") => stub::install,
        Some("uninstall") => stub::uninstall,
        _ => {
            eprintln!("hive: usage: hive skill install|uninstall|status");
            return ExitCode::from(2);
        }
    };
    let mut failed = false;
    let mut lines = Vec::new();
    for root in stub::roots() {
        if let Err(error) = change(&root) {
            eprintln!("hive: {error}");
            failed = true;
        }
        let state = match stub::status(&root) {
            StubState::Absent => "absent",
            StubState::Installed => "installed",
            StubState::Outdated => "outdated",
            StubState::Foreign => "foreign",
        };
        lines.push(format!("{state} {}", root.join(stub::STUB_NAME).display()));
    }
    match (print(&lines.join("\n")), failed) {
        (_, true) => ExitCode::from(1),
        (code, false) => code,
    }
}

fn pty(args: &[OsString]) -> ExitCode {
    match hive_core::local_pty::dispatch(args.iter().cloned()) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("hive: {error}");
            ExitCode::FAILURE
        }
    }
}

fn forward_hook(args: &[OsString]) -> ExitCode {
    let terminal = args
        .get(1)
        .and_then(|terminal| terminal.to_str())
        .and_then(|terminal| terminal.parse().ok());
    if let (Some(endpoint), Some(terminal)) = (args.first(), terminal)
        && let Err(error) =
            hive_core::agent::hooks::forward(Path::new(endpoint), terminal, std::io::stdin().lock())
    {
        eprintln!("Hive hook: {error}");
    }
    // A failing hook must never block the agent it reports on.
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    /// A command typed in a terminal that is not a pane of a running Hive.
    const SHELL: Origin = Origin {
        launch_services: false,
        pane_of_running_hive: false,
    };
    /// Finder, the Dock or `open`.
    const LAUNCH_SERVICES: Origin = Origin {
        launch_services: true,
        pane_of_running_hive: false,
    };
    /// The `hive` launcher in a pane of the Hive that holds the data folder.
    const PANE: Origin = Origin {
        launch_services: false,
        pane_of_running_hive: true,
    };

    fn from_shell(args: &[OsString]) -> Mode<'_> {
        mode(args, SHELL)
    }

    #[test]
    fn a_launch_through_launch_services_opens_the_app_whatever_follows_args() {
        // `open -a Hive --args …`: deliberate, and its stderr leads nowhere.
        for words in [
            &["hive", "-AppleLanguages", "(en)"][..],
            &["hive", "-NSDocumentRevisionsDebugMode", "YES"],
            &["hive", "status"],
        ] {
            assert_eq!(mode(&line(words), LAUNCH_SERVICES), Mode::App, "{words:?}");
        }
        assert_eq!(mode(&line(&["hive"]), LAUNCH_SERVICES), Mode::App);
        // What Hive itself answers to stays a mode: an orphaned `hive mcp` is not a launch.
        let mcp = line(&["hive", "mcp", "--socket", "/tmp/hh/a", "--terminal", "7"]);
        assert_eq!(mode(&mcp, LAUNCH_SERVICES), Mode::Mcp(&mcp[2..]));
        assert_eq!(
            mode(&line(&["hive", "--version"]), LAUNCH_SERVICES),
            Mode::Version
        );
    }

    #[test]
    fn a_bare_hive_in_a_pane_of_the_running_app_never_opens_a_second_window() {
        assert_eq!(mode(&line(&["hive"]), PANE), Mode::Running);
        assert_eq!(run(&line(&["hive"]), SHELL), None);
        // `open -n -a Hive` from a pane passes the pane's environment on, and asks for a window.
        let opened_from_pane = Origin {
            launch_services: true,
            pane_of_running_hive: true,
        };
        assert_eq!(mode(&line(&["hive"]), opened_from_pane), Mode::App);
        // In a pane everything else means what it means anywhere.
        assert_eq!(mode(&line(&["hive", "--help"]), PANE), Mode::Help);
        let unknown = line(&["hive", "status"]);
        assert_eq!(mode(&unknown, PANE), Mode::Unknown(&unknown[1]));
    }

    #[test]
    fn the_app_starts_only_without_arguments_or_with_a_process_serial_number() {
        assert_eq!(from_shell(&line(&["hive"])), Mode::App);
        assert_eq!(from_shell(&line(&["hive", "-psn_0_123"])), Mode::App);
        // A caller may exec the binary without even a program name.
        assert_eq!(from_shell(&[]), Mode::App);
        assert!(run(&line(&["hive"]), SHELL).is_none());
        assert!(run(&line(&["hive", "-psn_0_123"]), SHELL).is_none());
    }

    #[test]
    fn help_and_version_are_answered_without_a_window() {
        for flag in ["--help", "-h", "help"] {
            assert_eq!(from_shell(&line(&["hive", flag])), Mode::Help, "{flag}");
        }
        for flag in ["--version", "-V"] {
            assert_eq!(from_shell(&line(&["hive", flag])), Mode::Version, "{flag}");
        }
        assert_eq!(from_shell(&line(&["hive", "--help", "agent"])), Mode::Help);
    }

    #[test]
    fn a_window_less_mode_gets_the_words_after_its_name() {
        let agent = line(&["hive", "agent", "send", "lead", "hi"]);
        assert_eq!(from_shell(&agent), Mode::Agent(&agent[2..]));
        assert_eq!(from_shell(&line(&["hive", "agent"])), Mode::Agent(&[]));
        let mcp = line(&["hive", "mcp", "--socket", "/tmp/hh/a", "--terminal", "7"]);
        assert_eq!(from_shell(&mcp), Mode::Mcp(&mcp[2..]));
        let hook = line(&["hive", "--agent-hook", "/tmp/hh/e", "7"]);
        assert_eq!(from_shell(&hook), Mode::Hook(&hook[2..]));
        assert_eq!(from_shell(&line(&["hive", "--skill"])), Mode::Skill);
        let pty = line(&["hive", "pty", "attach", "/tmp/s"]);
        assert_eq!(from_shell(&pty), Mode::Pty(&pty[2..]));
        let stub = line(&["hive", "skill", "install"]);
        assert_eq!(from_shell(&stub), Mode::SkillStub(&stub[2..]));
    }

    #[test]
    fn an_unknown_argument_is_a_usage_error_and_never_starts_the_app() {
        for word in [
            "status",
            "--verbose",
            "--helpful",
            "Agent",
            "-psn",
            "",
            "-NSDocumentRevisionsDebugMode",
        ] {
            let args = line(&["hive", word]);
            assert_eq!(
                from_shell(&args),
                Mode::Unknown(OsStr::new(word)),
                "{word:?}"
            );
        }
        use std::os::unix::ffi::OsStringExt as _;
        let not_utf8 = [OsString::from("hive"), OsString::from_vec(vec![0xff, 0xfe])];
        assert_eq!(from_shell(&not_utf8), Mode::Unknown(&not_utf8[1]));
        assert_eq!(
            run(&line(&["hive", "status"]), SHELL),
            Some(ExitCode::from(2)),
            "a usage error, as for `hive agent`"
        );
    }
}

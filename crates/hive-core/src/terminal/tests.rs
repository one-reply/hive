use super::*;
use std::time::Duration;

mod program_requests;

fn shell() -> Terminal {
    Terminal::spawn(None, Some("/bin/sh"), TerminalSize::new(80, 24)).unwrap()
}

#[test]
fn cursor_blinks_by_default_and_follows_program_style_visibility_and_viewport() {
    use alacritty_terminal::vte::ansi::Processor;

    let terminal = Terminal::spawn(None, Some("/bin/cat"), TerminalSize::new(80, 24)).unwrap();
    let mut parser: Processor = Processor::new();
    let mut feed = |bytes: &[u8]| parser.advance(&mut *terminal.term().lock(), bytes);
    let shape = || terminal.term().lock().renderable_content().cursor.shape;

    assert!(terminal.has_blinking_cursor());
    feed(b"\x1b[2 q");
    assert!(!terminal.has_blinking_cursor());
    feed(b"\x1b[5 q");
    assert!(terminal.has_blinking_cursor());
    assert_eq!(shape(), CursorShape::Beam);
    feed(b"\x1b[?12l");
    assert!(!terminal.has_blinking_cursor());

    // Hiding the cursor keeps its blinking style for when the program shows it again.
    feed(b"\x1b[?12h\x1b[?25l");
    assert!(terminal.term().lock().cursor_style().blinking);
    assert_eq!(shape(), CursorShape::Hidden);
    assert!(!terminal.has_blinking_cursor());
    feed(b"\x1b[?25h");
    assert_eq!(shape(), CursorShape::Beam);
    assert!(terminal.has_blinking_cursor());

    // The cursor sits on the last row, so one line of history scrolls it out of the viewport.
    feed(&b"\n".repeat(30));
    assert!(terminal.has_blinking_cursor());
    terminal.scroll(1);
    assert!(!terminal.has_blinking_cursor());
    terminal.scroll_to_bottom();
    assert!(terminal.has_blinking_cursor());
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "terminal did not complete in time"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn echo_and_natural_exit_publish_final_snapshot() {
    let mut terminal = shell();
    let events = terminal.events().unwrap();
    let grid = Arc::downgrade(terminal.term());
    terminal.write(b"printf '\\033]2;natural-exit\\007'; printf 'hive-ok\\n'; exit\n".to_vec());
    assert!(
        terminal
            .control()
            .wait_until(Instant::now() + Duration::from_secs(3))
    );
    let update = events.try_recv().unwrap();
    assert!(update.exited());
    assert_eq!(update.title(), Some("natural-exit"));
    let text: String = terminal
        .term()
        .lock()
        .renderable_content()
        .display_iter
        .map(|c| c.c)
        .collect();
    assert!(text.contains("hive-ok"));
    drop(terminal);
    wait_for(|| grid.upgrade().is_none());
}

#[test]
fn missing_shell_returns_a_launch_error() {
    assert!(matches!(
        Terminal::spawn(
            None,
            Some("/nonexistent/hive-regression-shell"),
            TerminalSize::new(80, 24)
        ),
        Err(TerminalError::Pty {
            operation: "start the process",
            ..
        })
    ));
}

#[test]
fn live_shell_directory_follows_cd_without_title_sequences() {
    let terminal = shell();
    terminal.write(b"cd /private/tmp\n".to_vec());
    wait_for(|| {
        working_directory(terminal.shell_pid()).is_ok_and(|path| path == Path::new("/private/tmp"))
    });
}

#[test]
fn restored_login_shell_starts_in_requested_directory() {
    let terminal = Terminal::spawn(
        Some(Path::new("/private/tmp")),
        None,
        TerminalSize::new(80, 24),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let directory = working_directory(terminal.shell_pid());
        if directory
            .as_deref()
            .is_ok_and(|path| path == Path::new("/private/tmp"))
        {
            break;
        }
        if Instant::now() >= deadline {
            let text: String = terminal
                .term()
                .lock()
                .renderable_content()
                .display_iter
                .map(|c| c.c)
                .collect();
            panic!("directory {directory:?}; output {text}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn spawning_a_pty_does_not_install_a_sigchld_handler() {
    const ISOLATED: &str = "HIVE_TEST_SIGCHLD_ISOLATED";
    if std::env::var_os(ISOLATED).is_none() {
        let executable = std::env::current_exe().unwrap();
        let output = crate::host::Host::Local
            .command(
                executable.to_str().unwrap(),
                &[
                    "--exact",
                    "terminal::tests::spawning_a_pty_does_not_install_a_sigchld_handler",
                    "--nocapture",
                ],
                None,
            )
            .env(ISOLATED, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let handler = || unsafe {
        let mut action = std::mem::MaybeUninit::<libc::sigaction>::uninit();
        assert_eq!(
            libc::sigaction(libc::SIGCHLD, std::ptr::null(), action.as_mut_ptr()),
            0
        );
        action.assume_init().sa_sigaction
    };
    let before = handler();
    let terminal = shell();
    assert_eq!(
        handler(),
        before,
        "PTY exit is watched by kqueue, not a global signal socket"
    );
    for _ in 0..128 {
        assert!(
            crate::host::Host::Local
                .command("/usr/bin/true", &[], None)
                .status()
                .unwrap()
                .success()
        );
    }
    terminal.write(b"printf '\\033]2;after-child-exits\\007'\n".to_vec());
    wait_for(|| {
        terminal
            .events
            .as_ref()
            .unwrap()
            .try_recv()
            .is_ok_and(|update| update.title() == Some("after-child-exits"))
    });
    let control = terminal.control();
    drop(terminal);
    assert!(control.wait_until(Instant::now() + Duration::from_secs(3)));
}

#[test]
fn three_cycles_of_fifty_terminals_release_every_grid() {
    for _ in 0..3 {
        let terminals: Vec<_> = (0..50).map(|_| shell()).collect();
        let grids: Vec<_> = terminals
            .iter()
            .map(|terminal| Arc::downgrade(terminal.term()))
            .collect();
        let controls: Vec<_> = terminals.iter().map(Terminal::control).collect();
        drop(terminals);
        assert!(
            controls
                .iter()
                .all(|control| control.sender.upgrade().is_none())
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        assert!(controls.iter().all(|control| control.wait_until(deadline)));
        wait_for(|| grids.iter().all(|grid| grid.upgrade().is_none()));
    }
}

#[test]
fn shutdown_kills_hup_ignoring_session_jobs_but_leaves_another_session_alive() {
    let terminal = shell();
    let outsider = shell();
    let path = std::env::temp_dir().join(format!("hive-pty-jobs-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    // Interactive macOS sh enables history expansion; disable it before using $!.
    terminal.write(b"set +H\n".to_vec());
    // The shell, its background job and the foreground sleep all inherit ignored HUP.
    terminal.write(format!("trap '' HUP; /bin/sh -c 'trap \"\" HUP; while :; do sleep 1; done' & printf '%s %s\\n' \"$$\" \"$!\" > '{}'; sleep 60\n", path.display()).into_bytes());
    wait_for(|| {
        std::fs::read_to_string(&path).is_ok_and(|text| text.split_whitespace().count() == 2)
    });
    let pids: Vec<i32> = std::fs::read_to_string(&path)
        .unwrap()
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    let control = terminal.control();
    let grid = Arc::downgrade(terminal.term());
    let start = Instant::now();
    drop(terminal);
    assert!(control.wait_until(start + Duration::from_millis(2500)));
    assert!(!outsider.control().is_closed());
    wait_for(|| grid.upgrade().is_none());
    for pid in pids {
        let output = crate::host::Host::Local
            .command("/bin/ps", &["-p", &pid.to_string(), "-o", "stat="], None)
            .output()
            .unwrap();
        let status = String::from_utf8_lossy(&output.stdout);
        assert!(
            status.trim().is_empty() || status.trim().starts_with('Z'),
            "session process {pid} survived: {status}"
        );
    }
    std::fs::remove_file(path).unwrap();
    let outsider_control = outsider.control();
    drop(outsider);
    assert!(outsider_control.wait_until(Instant::now() + Duration::from_secs(3)));
}

fn screen_text(terminal: &Terminal) -> String {
    terminal
        .term()
        .lock()
        .renderable_content()
        .display_iter
        .map(|cell| cell.c)
        .collect()
}

#[test]
fn child_spawned_from_a_signal_blocking_thread_still_receives_resizes() {
    // Executor threads block signals; the PTY child must not inherit that mask.
    let mut terminal = std::thread::spawn(|| {
        unsafe {
            let mut blocked = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
            libc::sigfillset(blocked.as_mut_ptr());
            libc::pthread_sigmask(libc::SIG_SETMASK, blocked.as_ptr(), std::ptr::null_mut());
        }
        let mut command = std::process::Command::new("/bin/sh");
        // Non-interactive: no job control, so `sleep` shares the foreground group with the trap.
        command.args([
            "-c",
            "trap 'echo got-winch' WINCH; echo trap-set; while :; do sleep 0.05; done",
        ]);
        Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap()
    })
    .join()
    .unwrap();
    wait_for(|| screen_text(&terminal).contains("trap-set"));
    terminal.resize(TerminalSize::new(100, 30));
    wait_for(|| screen_text(&terminal).contains("got-winch"));
}

#[test]
fn program_status_reports_are_collected_and_the_support_query_is_answered() {
    use program_status::{Blocker, ProgramState};
    let mut command = std::process::Command::new("/bin/sh");
    // Raw input without echo, so the terminal's reply reaches `head` instead of the screen;
    // `tr` keeps the echoed reply from being parsed as an escape sequence again.
    command.args([
        "-c",
        r"stty -echo -icanon min 1; printf '\033]7501;state=blocked:kind=permission\033\\'; printf '\033]7501;?\007'; head -c 20 | tr '\033' E; echo; sleep 5",
    ]);
    let terminal = Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap();
    wait_for(|| screen_text(&terminal).contains("E]7501;?:states=idle"));
    assert_eq!(
        terminal.program_status().drain(),
        vec![ProgramState::Blocked(Some(Blocker::Permission))]
    );
}

#[test]
fn a_bell_and_a_notification_ring_but_a_bel_ending_another_sequence_does_not() {
    let mut command = std::process::Command::new("/bin/sh");
    // Titles and progress end in BEL, and a DCS string may hold one; then each real call.
    command.args([
        "-c",
        r"printf '\033]0;title\007\033]9;4;1;40\007\033P1$t\007\033\\'; echo quiet; read x; printf '\007'; echo belled; read x; printf '\033]9;done\007'; echo notified; sleep 5",
    ]);
    let terminal = Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap();
    let status = terminal.program_status();
    wait_for(|| screen_text(&terminal).contains("quiet"));
    assert_eq!(status.take_ring(), None);
    terminal.write(b"\r".to_vec());
    wait_for(|| screen_text(&terminal).contains("belled"));
    assert!(status.take_ring().is_some());
    terminal.write(b"\r".to_vec());
    wait_for(|| screen_text(&terminal).contains("notified"));
    assert!(status.take_ring().is_some());
}

#[test]
fn a_program_asking_for_the_background_hears_the_palette_the_app_set() {
    set_palette(Palette {
        foreground: Rgb {
            r: 0xfa,
            g: 0xfa,
            b: 0xfa,
        },
        background: Rgb {
            r: 0x12,
            g: 0x34,
            b: 0x56,
        },
        cursor: Rgb {
            r: 0xfa,
            g: 0xfa,
            b: 0xfa,
        },
        ansi: [Rgb { r: 0, g: 0, b: 0 }; 16],
    });
    let mut command = std::process::Command::new("/bin/sh");
    // As in the program status test: raw input without echo, the reply read by `head`.
    command.args([
        "-c",
        r"stty -echo -icanon min 1; printf '\033]11;?\007'; head -c 24 | tr '\033\007' EB; echo; sleep 5",
    ]);
    let terminal = Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap();
    wait_for(|| screen_text(&terminal).contains("E]11;rgb:1212/3434/5656B"));
}

/// Starts `script` on a PTY and returns once the shell is exiting: Darwin then holds it until
/// its output is read and no longer lets it be watched (`ESRCH`).
fn exiting(script: &str) -> (std::process::Child, std::fs::File) {
    use polling::os::kqueue::{PollerKqueueExt as _, Process, ProcessOps};
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    let (child, file) = process::spawn(command, TerminalSize::new(80, 24).window_size()).unwrap();
    let poller = polling::Poller::new().unwrap();
    wait_for(|| {
        // SAFETY: the filter is gone before `child` is reaped, which only the terminal does.
        let watch = || unsafe { Process::new(&child, ProcessOps::Exit) };
        match poller.add_filter(watch(), 0, polling::PollMode::Oneshot) {
            Ok(()) => {
                poller.delete_filter(watch()).unwrap();
                false
            }
            Err(error) => {
                assert_eq!(error.raw_os_error(), Some(libc::ESRCH), "{error}");
                true
            }
        }
    });
    (child, file)
}

#[test]
fn a_command_already_exiting_when_its_terminal_starts_still_shows_its_last_output() {
    let (child, file) = exiting(r"printf '\033]2;last-title\007'; printf 'hive-ok\n'");
    let mut terminal = Terminal::start(child, file, None, TerminalSize::new(80, 24)).unwrap();
    let events = terminal.events().unwrap();
    assert!(
        terminal
            .control()
            .wait_until(Instant::now() + Duration::from_secs(5)),
        "the exit was noticed"
    );
    assert!(screen_text(&terminal).contains("hive-ok"));
    let last = std::iter::from_fn(|| events.try_recv().ok())
        .last()
        .unwrap();
    assert!(last.exited());
    assert_eq!(last.title(), Some("last-title"));
}

#[test]
fn the_exit_note_counts_while_darwin_still_holds_the_exiting_shell() {
    use alacritty_terminal::tty::{ChildEvent, EventedPty as _, EventedReadWrite as _};
    use std::io::Read as _;
    let (child, file) = exiting(r"printf 'hive-ok\n'");
    let (events, _updates) = Publisher::new();
    let listener = Listener {
        events: events.clone(),
        activity: Activity::default(),
        program_status: ProgramStatus::default(),
        clipboard: Arc::default(),
        input: Arc::default(),
        size: Arc::new(std::sync::Mutex::new(
            TerminalSize::new(80, 24).window_size(),
        )),
    };
    let mut pty = ManagedPty::new(
        child,
        file,
        Arc::default(),
        events,
        listener,
        ProgramStatus::default(),
    );
    assert!(matches!(
        pty.next_child_event(),
        Some(ChildEvent::Exited(None))
    ));
    // Reading the output lets the shell finish, so dropping the PTY does not wait for it.
    let mut output = [0; 64];
    assert!(pty.reader().read(&mut output).unwrap() > 0);
}

#[test]
fn a_finished_command_reports_its_exit_code_once_its_pty_is_reaped() {
    let run = |script: &str| {
        let command = crate::host::Host::Local.command("/bin/sh", &["-c", script], None);
        let terminal = Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap();
        let control = terminal.control();
        assert!(control.wait_until(Instant::now() + Duration::from_secs(5)));
        control.exit_code()
    };
    let running = Terminal::spawn_command(
        crate::host::Host::Local.command("/bin/sh", &["-c", "sleep 5"], None),
        None,
        TerminalSize::new(80, 24),
    )
    .unwrap();
    assert_eq!(running.control().exit_code(), None);
    assert_eq!(run("printf done; exit 3"), Some(3));
    assert_eq!(run("true"), Some(0));
    // A signal is not an exit code.
    assert_eq!(run("kill -TERM $$"), None);
}

#[test]
fn automatic_replies_share_a_byte_limit_and_coalesce_under_pressure() {
    let mut input = Input::default();
    let reply = program_status::QUERY_REPLY;
    for _ in 0..10_000 {
        input.reserve_reply(reply);
    }
    assert!(input.pending < REPLY_BUDGET / 2 + reply.len());
    assert!(!input.reserve_reply(reply));
    assert!(input.reserve_reply(b"other"));
    assert!(!input.reserve_reply(&[0; REPLY_BUDGET]));
}

#[test]
fn terminal_keeps_input_in_order_after_a_burst_of_queries() {
    let command = crate::host::Host::Local.command(
        "/bin/sh",
        &["-c", r#"stty raw -echo; awk 'BEGIN{for(i=0;i<4096;i++) printf "\033]7501;?\007"}'; printf 'finished'; exec /bin/cat"#],
        None,
    );
    let terminal = Terminal::spawn_command(command, None, TerminalSize::new(80, 24)).unwrap();
    wait_for(|| screen_text(&terminal).contains("finished"));
    terminal.write(b"first".to_vec());
    terminal.write(b"second".to_vec());
    wait_for(|| screen_text(&terminal).contains("firstsecond"));
    assert_eq!(terminal.input.lock().unwrap().pending, 0);
}

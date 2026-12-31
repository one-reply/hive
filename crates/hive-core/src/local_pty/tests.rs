use super::screen::Screen;
use super::*;
use crate::program_status::QUERY_REPLY;
use crate::pty_server::Mirror as _;
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// A directory in `/tmp`, short enough for sockets, removed with the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("hp-{}", &Id::fresh().to_string()[..8]));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Owners whose sockets fit however long the temporary directory's own path is.
    fn hosts(&self) -> Hosts {
        Hosts {
            run: run_directory(&self.0),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(run_directory(&self.0));
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_long_data_directory_keeps_its_sockets_in_a_short_one_of_its_own() {
    let short = run_directory(Path::new("/Users/someone/.hive"));
    assert_eq!(short, Path::new("/Users/someone/.hive/run"));

    let long = Path::new("/Users").join("n".repeat(120)).join(".hive");
    let run = run_directory(&long);
    assert!(run.starts_with("/tmp"), "{run:?}");
    assert!(run.as_os_str().len() + SOCKET_TAIL <= MAX_SOCKET_PATH);
    assert_eq!(run, run_directory(&long), "every run of Hive finds it");
    let other = Path::new("/Users").join("m".repeat(120)).join(".hive");
    assert_ne!(run, run_directory(&other));

    // The boundary: the longest socket path is exactly as long as `sockaddr_un` takes.
    let room = MAX_SOCKET_PATH - SOCKET_TAIL - "/run".len();
    let edge = PathBuf::from(format!("/{}", "e".repeat(room - 1)));
    assert_eq!(run_directory(&edge), edge.join("run"));
    let over = PathBuf::from(format!("/{}", "e".repeat(room)));
    assert!(run_directory(&over).starts_with("/tmp"));
}

#[test]
fn a_job_without_an_owner_is_absent_and_stopping_it_clears_its_socket() {
    let scratch = Scratch::new();
    let hosts = scratch.hosts();
    let id = Id::fresh();
    assert_eq!(hosts.job(&id).unwrap(), None);
    hosts.stop(&id).unwrap();
    assert!(hosts.list().is_empty());

    // What a killed owner leaves behind.
    let socket = hosts.socket(&id);
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    drop(UnixListener::bind(&socket).unwrap());
    // A process another test is forking may hold the listener until it execs.
    while std::os::unix::net::UnixStream::connect(&socket).is_ok() {
        std::thread::yield_now();
    }
    assert_eq!(hosts.job(&id).unwrap(), None);
    assert!(hosts.list().is_empty());
    hosts.stop(&id).unwrap();
    assert!(!socket.exists());
}

#[test]
fn an_owner_that_cannot_start_is_reported_with_its_reason() {
    let scratch = Scratch::new();
    let hosts = scratch.hosts();
    let id = Id::fresh();
    let error = hosts
        .start_with(Path::new("/usr/bin/false"), &id, &Command::new("/bin/cat"))
        .unwrap_err();
    assert!(
        matches!(&error, Error::Host { source, .. } if source.to_string().contains("exited during startup")),
        "{error}"
    );
    assert_eq!(hosts.job(&id).unwrap(), None);
}

#[test]
fn an_owner_of_another_protocol_is_not_taken_for_a_missing_one() {
    let scratch = Scratch::new();
    let hosts = scratch.hosts();
    let id = Id::fresh();
    let newer = hosts.run.join("pty/v2");
    fs::create_dir_all(&newer).unwrap();
    let _listener = UnixListener::bind(newer.join(id.to_string())).unwrap();
    assert!(matches!(hosts.job(&id), Err(Error::Incompatible { .. })));
    assert!(matches!(
        hosts.start_with(Path::new("/usr/bin/false"), &id, &Command::new("/bin/cat")),
        Err(Error::Incompatible { .. })
    ));
}

#[test]
fn an_owner_that_closes_on_a_request_is_an_error_not_a_missing_one() {
    let scratch = Scratch::new();
    let hosts = scratch.hosts();
    let id = Id::fresh();
    let socket = hosts.socket(&id);
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let refuses = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut op = [0];
        client.read_exact(&mut op).unwrap();
    });
    assert!(matches!(hosts.job(&id), Err(Error::Host { .. })));
    refuses.join().unwrap();
}

#[test]
fn the_theme_travels_to_an_owner_as_one_argument() {
    let color = |i: u8| Rgb {
        r: i,
        g: 2 * i,
        b: 255 - i,
    };
    let palette = Palette {
        foreground: color(1),
        background: color(2),
        cursor: color(3),
        ansi: std::array::from_fn(|i| color(4 + i as u8)),
    };
    let text = OsString::from(encode_palette(Some(palette)));
    assert_eq!(decode_palette(&text), Some(palette));
    assert_eq!(decode_palette(OsStr::new(&encode_palette(None))), None);
    assert_eq!(decode_palette(OsStr::new(&"z".repeat(19 * 6))), None);
    assert_eq!(decode_palette(OsStr::new("ffffff")), None);
}

#[test]
fn an_owner_serves_attach_input_status_and_stop() {
    let scratch = Scratch::new();
    let hosts = scratch.hosts();
    let id = Id::fresh();
    let socket = hosts.socket(&id);
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let mut job = Command::new("/bin/sh");
    job.args(["-c", "printf 'before attach\\n'; exec /bin/cat"]);
    let (child, master) = terminal::spawn_waiting(job).unwrap();
    let pid = child.id();
    let owner = std::thread::spawn(move || {
        let _cleanup = SocketPath(&socket);
        pty_server::serve(listener, child, master, Screen::new(), io::sink())
    });

    let job_is = |rows, cols| Some(Job { pid, rows, cols });
    assert_eq!(hosts.job(&id).unwrap(), job_is(24, 80));
    assert_eq!(hosts.list(), std::slice::from_ref(&id));

    let attach = |hosts: &Hosts| -> UnixStream {
        let mut client = pty_server::request(&hosts.socket(&id), ATTACH)
            .unwrap()
            .unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        client.write_all(&[b'S', 0, 4, 0, 30, 0, 100]).unwrap();
        client
    };
    let read_until = |client: &mut UnixStream, text: &str| {
        let mut seen = Vec::new();
        let mut bytes = [0; 4096];
        while !String::from_utf8_lossy(&seen).contains(text) {
            let n = client.read(&mut bytes).expect("output before the timeout");
            assert!(n > 0, "closed before {text:?}");
            seen.extend_from_slice(&bytes[..n]);
        }
    };

    let mut first = attach(&hosts);
    read_until(&mut first, "before attach");
    first.write_all(&[b'D', 0, 5]).unwrap();
    first.write_all(b"ping\n").unwrap();
    read_until(&mut first, "ping");

    // The owner took the size the pane sent first.
    assert_eq!(hosts.job(&id).unwrap(), job_is(30, 100));

    // Another pane takes the job over, and the screen has what was typed before.
    let mut second = attach(&hosts);
    read_until(&mut second, "ping");
    let mut rest = Vec::new();
    first.read_to_end(&mut rest).expect("the first is let go");

    hosts.stop(&id).unwrap();
    owner.join().unwrap().unwrap();
    assert_eq!(hosts.job(&id).unwrap(), None);
}

#[test]
fn an_owner_answers_queries_only_while_no_pane_is_attached() {
    let mut screen = Screen::new();
    // The support query of OSC 7501, device attributes, the cursor position, the keyboard mode.
    let queries = b"\x1b]7501;?\x07\x1b[c\x1b[6n\x1b[?u";
    let answers = screen.output(queries);
    assert!(answers.starts_with(QUERY_REPLY), "{answers:?}");
    let rest = String::from_utf8_lossy(&answers[QUERY_REPLY.len()..]);
    assert_eq!(rest, "\x1b[?6c\x1b[1;1R\x1b[?0u");

    let (mine, _theirs) = UnixStream::pair().unwrap();
    let (output, _receive) = std::sync::mpsc::sync_channel(1);
    let (_finished, drained) = std::sync::mpsc::channel();
    screen.attachment().attach(mine, output, drained);
    assert_eq!(screen.output(queries), b"", "the pane answers");
}

#[test]
fn a_color_query_is_answered_with_the_theme_of_the_owner() {
    // The only test of this module that sets the theme, which is one per process.
    terminal::set_palette(Palette {
        foreground: Rgb { r: 1, g: 2, b: 3 },
        background: Rgb {
            r: 0x10,
            g: 0x20,
            b: 0x30,
        },
        cursor: Rgb { r: 7, g: 8, b: 9 },
        ansi: [Rgb { r: 0, g: 0, b: 0 }; 16],
    });
    let answers = Screen::new().output(b"\x1b]11;?\x07");
    assert_eq!(
        String::from_utf8_lossy(&answers),
        "\x1b]11;rgb:1010/2020/3030\x07"
    );
}

#[test]
fn a_reattach_hears_the_jobs_last_status_but_not_a_previous_jobs() {
    let mut screen = Screen::new();
    screen.foreground(Some(rustix::process::getpid()));
    screen.output(b"\x1b]7501;state=blocked:kind=question\x07\x1b]9;rang\x07\x07");
    let replay = String::from_utf8(screen.snapshot()).unwrap();
    assert!(replay.ends_with("\x1b]7501;state=blocked:kind=question\x07"));
    // A ring is the live program's to repeat, never the owner's.
    assert!(!replay.contains("]9;"), "{replay:?}");
    assert_eq!(replay.matches('\x07').count(), 1, "{replay:?}");

    screen.foreground(None);
    let replay = String::from_utf8(screen.snapshot()).unwrap();
    assert!(!replay.contains("7501"), "{replay:?}");
}

#[test]
fn a_hosted_pane_keeps_one_address_that_json_can_hold() {
    let id: Id = "0123456789abcdef0123456789abcdef".parse().unwrap();
    assert_eq!(address(&id), (1 << 52) + 0x4567_89ab_cdef);
    assert!(address(&Id::fresh()) < 1 << 53);
}

#[test]
fn a_detached_job_can_finish_its_output_before_reading_any_answers() {
    let scratch = Scratch::new();
    let hosts = scratch.hosts();
    let id = Id::fresh();
    let socket = hosts.socket(&id);
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let mut job = Command::new("/bin/sh");
    job.current_dir(&scratch.0).args([
        "-c",
        r#"stty raw -echo; awk 'BEGIN{for(i=0;i<4096;i++) printf "\033]7501;?\007"}'; printf 'finished'; : > ready; exec /bin/cat"#,
    ]);
    let (child, master) = terminal::spawn_waiting(job).unwrap();
    let owner = std::thread::spawn(move || {
        let _cleanup = SocketPath(&socket);
        pty_server::serve(listener, child, master, Screen::new(), io::sink())
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !scratch.0.join("ready").exists() {
        if std::time::Instant::now() >= deadline {
            hosts.stop(&id).unwrap();
            panic!("the job blocked writing queries before it could read");
        }
        std::thread::yield_now();
    }
    let mut client = pty_server::request(&hosts.socket(&id), ATTACH)
        .unwrap()
        .unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client.write_all(&[b'S', 0, 4, 0, 24, 0, 80]).unwrap();
    client.write_all(b"D\0\x04ping").unwrap();
    let mut seen = Vec::new();
    let mut bytes = [0; 4096];
    while let Ok(n @ 1..) = client.read(&mut bytes) {
        seen.extend_from_slice(&bytes[..n]);
        if seen.windows(4).any(|bytes| bytes == b"ping") {
            break;
        }
    }
    hosts.stop(&id).unwrap();
    owner.join().unwrap().unwrap();
    assert!(String::from_utf8_lossy(&seen).contains("finished"));
    assert!(String::from_utf8_lossy(&seen).contains("ping"));
}

//! One detached server per shell. Binding its private socket elects the only process allowed
//! to launch the job, including concurrent creates with the same identity.
mod bridge;
mod observe;
mod screen;
mod telemetry;
mod worktree;

use super::Id;
use rustix::termios::{Winsize, tcsetwinsize};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::net::Shutdown;
use std::os::unix::{
    fs::{DirBuilderExt, MetadataExt},
    net::{UnixListener, UnixStream},
    process::CommandExt,
};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use screen::Screen;

const ATTACH: u8 = b'A';
const STOP: u8 = b'K';
const STATUS: u8 = b'?';
const DATA: u8 = b'D';
const SIZE: u8 = b'S';
const ACK: u8 = b'+';
const CHUNK: usize = 8192;

/// Run a helper PTY operation. Status 3 identifies an absent session, distinct from SSH failure.
pub fn dispatch(mut args: impl Iterator<Item = OsString>) -> io::Result<u8> {
    let action = args.next().ok_or_else(usage)?;
    if action == "remove-worktree" {
        return worktree::remove(args.collect());
    }
    if action == "observe" {
        return observe::run(args);
    }
    if action == "history" {
        if args.next().is_some() {
            return Err(usage());
        }
        let items = crate::agent::conversation::history::list(&std::env::current_dir()?);
        serde_json::to_writer(io::stdout().lock(), &items)?;
        return Ok(0);
    }
    let id: Id = args
        .next()
        .and_then(|v| v.into_string().ok())
        .ok_or_else(usage)?
        .parse()?;
    let path = socket_path(&id)?;
    let args: Vec<_> = args.collect();
    match action.to_str() {
        Some("hook") if args.is_empty() => {
            telemetry::forward_hook(&path, io::stdin().lock())?;
            Ok(0)
        }
        Some("start") => {
            start(&id, &args)?;
            Ok(0)
        }
        Some("own") => {
            own(&id, &path, &args)?;
            Ok(0)
        }
        Some("attach" | "stop" | "status") if args.is_empty() => {
            let mut socket = match UnixStream::connect(&path) {
                Ok(socket) => socket,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    return Ok(3);
                }
                Err(e) => return Err(e),
            };
            let op = if action == "attach" {
                ATTACH
            } else if action == "stop" {
                STOP
            } else {
                STATUS
            };
            socket.set_read_timeout(Some(Duration::from_secs(10)))?;
            socket.write_all(&[op])?;
            let mut ack = [0];
            if let Err(e) = socket.read_exact(&mut ack) {
                if op == STOP && !path.try_exists()? {
                    return Ok(0);
                }
                return Err(e);
            }
            if ack != [ACK] {
                return Err(io::Error::other("remote terminal refused the request"));
            }
            if op == STOP {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while path.try_exists()? {
                    if std::time::Instant::now() >= deadline {
                        return Err(io::Error::other("remote terminal did not stop"));
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
            if op == ATTACH {
                socket.set_read_timeout(None)?;
                bridge::run(socket)?;
            }
            Ok(0)
        }
        _ => Err(usage()),
    }
}

fn usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected pty start|attach|status|stop ID",
    )
}

fn socket_path(id: &Id) -> io::Result<PathBuf> {
    Ok(private_directory()?.join(id.to_string()))
}

fn private_directory() -> io::Result<PathBuf> {
    // A fixed short directory fits sockaddr_un even when HOME exceeds the socket path limit.
    let uid = rustix::process::geteuid().as_raw();
    let dir = PathBuf::from(format!("/tmp/hive-pty-v1-{uid}"));
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "remote terminal socket directory must be private and owned by this user",
        ));
    }
    Ok(dir)
}

fn start(id: &Id, args: &[OsString]) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["pty", "own", &id.to_string()])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Disconnect before opening the job's PTY; sshd may hang up its command at any time.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    let mut owner = command.spawn()?;
    let pipe = owner
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing PTY startup handshake"))?;
    let mut response = String::new();
    io::BufReader::new(pipe.take(4096)).read_line(&mut response)?;
    if response == "READY\n" {
        return Ok(());
    }
    let _ = owner.wait();
    Err(io::Error::other(if response.is_empty() {
        "remote PTY owner exited during startup"
    } else {
        response.trim()
    }))
}

struct SocketPath<'a>(&'a Path);
impl Drop for SocketPath<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0);
    }
}

fn own(id: &Id, path: &Path, args: &[OsString]) -> io::Result<()> {
    let prepared = (|| {
        let listener = UnixListener::bind(path)?;
        let cleanup = SocketPath(path);
        let (api, args) = match args {
            [option, name, rest @ ..] if option == "--api" => (Some(api_socket(name)?), rest),
            _ => (None, args),
        };
        let (guard, command_args) = worktree::for_session(args)?;
        let (child, master) = spawn(id, command_args, api.as_deref())?;
        Ok::<_, io::Error>((listener, cleanup, guard, child, master))
    })();
    let (listener, _cleanup, _worktree, mut child, master) = match prepared {
        Ok(prepared) => prepared,
        Err(e) => {
            let _ = writeln!(io::stdout(), "{e}");
            return Err(e);
        }
    };
    let pid = rustix::process::Pid::from_child(&child);
    let lifecycle = Arc::new(Mutex::new(Some(pid)));
    let owner_lifecycle = lifecycle.clone();
    let mut reader = master.try_clone()?;
    let screen = Arc::new(Mutex::new(Screen::new()));
    let output_screen = screen.clone();
    let mut answer = master.try_clone()?;
    let (done, drained) = mpsc::channel();
    thread::Builder::new()
        .name("pty-output".into())
        .spawn(move || {
            let mut bytes = [0; CHUNK];
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let detached_query = {
                            let mut screen =
                                output_screen.lock().unwrap_or_else(|e| e.into_inner());
                            screen.foreground(rustix::termios::tcgetpgrp(&reader).ok());
                            screen.output(&bytes[..n])
                        };
                        if detached_query {
                            let _ = answer.write_all(crate::program_status::QUERY_REPLY);
                        }
                    }
                }
            }
            let _ = done.send(());
        })?;
    let final_screen = screen.clone();
    thread::Builder::new()
        .name("pty-clients".into())
        .spawn(move || {
            for incoming in listener.incoming() {
                let Ok(socket) = incoming else { break };
                let Ok(master) = master.try_clone() else {
                    break;
                };
                let screen = screen.clone();
                let lifecycle = lifecycle.clone();
                let _ = thread::Builder::new()
                    .name("pty-client".into())
                    .spawn(move || {
                        let _ = client(socket, master, &screen, &lifecycle);
                    });
            }
        })?;
    // The local requester may already be gone. Its loss never kills a successfully started job.
    let _ = writeln!(io::stdout(), "READY");
    // Keep PID ownership until a racing Stop has finished signalling this exact session.
    loop {
        match rustix::process::waitid(
            rustix::process::WaitId::Pid(pid),
            rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
        ) {
            Err(rustix::io::Errno::INTR) => continue,
            result => {
                result?;
                break;
            }
        }
    }
    {
        let mut running = owner_lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        *running = None;
        child.wait()?;
    }
    // Child exit can leave descendants holding the slave open. Never wait indefinitely for EOF.
    let _ = drained.recv_timeout(Duration::from_secs(1));
    let display = final_screen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .finish();
    if let Some(display) = display {
        let _ = display.recv_timeout(Duration::from_secs(1));
    }
    Ok(())
}

/// The relay socket a pane's `hive agent` reaches the Mac through; see
/// [`crate::agent::api::relay`]. Only names [`crate::agent::api::relay::endpoint_name`] makes.
fn api_socket(name: &OsStr) -> io::Result<PathBuf> {
    let name = name.to_str().filter(|name| {
        name.strip_prefix("api-")
            .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    Ok(private_directory()?.join(name.ok_or_else(usage)?))
}

/// The relay's socket for the `agent relay <name>` command.
pub fn relay_socket(name: &OsStr) -> io::Result<PathBuf> {
    api_socket(name)
}

fn spawn(id: &Id, args: &[OsString], api: Option<&Path>) -> io::Result<(Child, File)> {
    let size = Winsize {
        ws_col: 80,
        ws_row: 24,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let pty = rustix_openpty::openpty(None, Some(&size))?;
    let mut command = match args.split_first() {
        Some((program, args)) => {
            let mut cmd = Command::new(program);
            cmd.args(args);
            if Path::new(program).file_name() == Some(OsStr::new("claude")) {
                cmd.arg("--settings").arg(super::claude_settings(id)?);
            }
            cmd
        }
        None => {
            let shell = std::env::var_os("SHELL")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| OsStr::new("/bin/sh").to_owned());
            let mut cmd = Command::new(shell);
            cmd.arg("-l");
            cmd
        }
    };
    command
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", "hive");
    crate::agent::api::clear_environment(&mut command);
    if let Some(socket) = api {
        let executable = std::env::current_exe()?;
        // The launcher is a convenience: `HIVE_BIN` still works when linking it fails.
        let launcher = private_directory()
            .map(|dir| dir.join(concat!("bin-", env!("CARGO_PKG_VERSION"))))
            .and_then(|dir| crate::agent::api::link_launcher(&dir, &executable))
            .ok();
        let pane = id.to_string();
        crate::agent::api::remote_environment(
            &mut command,
            socket,
            &pane,
            launcher.as_deref(),
            &executable,
        );
    }
    let mut slave = Some(pty.user);
    unsafe {
        command.pre_exec(move || {
            rustix_openpty::login_tty(slave.take().expect("pre_exec runs once"))?;
            Ok(())
        });
    }
    Ok((command.spawn()?, File::from(pty.controller)))
}

fn client(
    mut socket: UnixStream,
    mut master: File,
    screen: &Arc<Mutex<Screen>>,
    lifecycle: &Mutex<Option<rustix::process::Pid>>,
) -> io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut op = [0];
    socket.read_exact(&mut op)?;
    match op[0] {
        telemetry::OBSERVE => telemetry::observe(&mut socket, &master, screen, lifecycle),
        telemetry::HOOK => telemetry::accept_hook(&mut socket, &master, screen),
        STATUS => socket.write_all(&[ACK]),
        b'P' => {
            let running = lifecycle.lock().unwrap_or_else(|e| e.into_inner());
            socket.write_all(
                &running
                    .map_or(0, |pid| pid.as_raw_nonzero().get() as u32)
                    .to_be_bytes(),
            )
        }
        STOP => {
            // Confirm receipt before the owner can exit and close this socket.
            socket.write_all(&[ACK])?;
            let running = lifecycle.lock().unwrap_or_else(|e| e.into_inner());
            let Some(shell) = *running else {
                return Ok(());
            };
            let fg = rustix::termios::tcgetpgrp(&master).ok();
            if let Some(fg) = fg.filter(|id| *id != shell) {
                let _ = rustix::process::kill_process_group(fg, rustix::process::Signal::HUP);
            }
            let _ = rustix::process::kill_process_group(shell, rustix::process::Signal::HUP);
            // Bound shutdown if the foreground application traps or ignores hangup.
            thread::sleep(Duration::from_millis(500));
            if let Some(fg) = fg.filter(|id| {
                *id != shell && rustix::process::getsid(Some(*id)).is_ok_and(|sid| sid == shell)
            }) {
                let _ = rustix::process::kill_process_group(fg, rustix::process::Signal::KILL);
            }
            rustix::process::kill_process_group(shell, rustix::process::Signal::KILL)?;
            Ok(())
        }
        ATTACH => {
            socket.write_all(&[ACK])?;
            socket.set_read_timeout(None)?;
            let mut writer = socket.try_clone()?;
            writer.set_write_timeout(Some(Duration::from_secs(10)))?;
            let (send, receive) = mpsc::sync_channel(64);
            let (finished, drained) = mpsc::channel();
            let (generation, snapshot) = {
                let mut screen = screen.lock().unwrap_or_else(|e| e.into_inner());
                screen.foreground(rustix::termios::tcgetpgrp(&master).ok());
                screen.attach(socket.try_clone()?, send, drained)
            };
            thread::Builder::new()
                .name("pty-display".into())
                .spawn(move || {
                    if writer.write_all(&snapshot).is_ok() {
                        for bytes in receive {
                            if writer.write_all(&bytes).is_err() {
                                break;
                            }
                        }
                    }
                    let _ = writer.shutdown(Shutdown::Both);
                    let _ = finished.send(());
                })?;
            let result = read_input(&mut socket, &mut master, screen, generation);
            screen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .detach(generation);
            result
        }
        _ => Err(usage()),
    }
}

fn read_input(
    socket: &mut UnixStream,
    master: &mut File,
    screen: &Mutex<Screen>,
    generation: u64,
) -> io::Result<()> {
    let mut data = [0; CHUNK];
    loop {
        let mut header = [0; 3];
        socket.read_exact(&mut header)?;
        let n = u16::from_be_bytes([header[1], header[2]]) as usize;
        if n > data.len() {
            return Err(usage());
        }
        socket.read_exact(&mut data[..n])?;
        let mut state = screen.lock().unwrap_or_else(|e| e.into_inner());
        if !state.attached(generation) {
            return Ok(());
        }
        match header[0] {
            SIZE if n == 4 => {
                let size = state.resize(
                    u16::from_be_bytes([data[0], data[1]]),
                    u16::from_be_bytes([data[2], data[3]]),
                );
                tcsetwinsize(&*master, size)?;
            }
            DATA => {
                state.input();
                drop(state);
                master.write_all(&data[..n])?;
            }
            _ => return Err(usage()),
        }
    }
}

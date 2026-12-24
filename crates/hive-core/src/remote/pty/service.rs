//! One detached server per shell. Binding its private socket elects the only process allowed
//! to launch the job, including concurrent creates with the same identity.
mod observe;
mod screen;
mod telemetry;
mod worktree;

use super::Id;
use crate::pty_server::{self, ATTACH, STATUS};
use rustix::termios::Winsize;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::{net::UnixListener, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use screen::Screen;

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
        Some("stop") if args.is_empty() => Ok(if pty_server::stop(&path)? { 0 } else { 3 }),
        Some("attach" | "status") if args.is_empty() => {
            let op = if action == "attach" { ATTACH } else { STATUS };
            let Some(socket) = pty_server::request(&path, op)? else {
                return Ok(3);
            };
            if op == ATTACH {
                pty_server::bridge(socket)?;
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
    pty_server::private_directory(&dir)?;
    Ok(dir)
}

fn start(id: &Id, args: &[OsString]) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["pty", "own", &id.to_string()]).args(args);
    pty_server::launch(command)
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
    let (listener, _cleanup, _worktree, child, master) = match prepared {
        Ok(prepared) => prepared,
        Err(e) => {
            let _ = writeln!(io::stdout(), "{e}");
            return Err(e);
        }
    };
    pty_server::serve(listener, child, master, Screen::new(), io::stdout())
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

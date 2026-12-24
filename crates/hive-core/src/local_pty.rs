//! Shells and CLIs of this Mac's panes that outlive Hive. Each runs under an owner of its own
//! (`hive pty own`), the same kind SSH panes have on their host. A pane attaches through a
//! bridge (`hive pty attach`) in an ordinary PTY, and the owner draws its screen again.

mod screen;
mod snapshot;
#[cfg(test)]
mod tests;

pub use crate::remote::pty::Id;

use crate::pty_server::{self, ATTACH, PID, SocketPath};
use crate::terminal::{self, Palette, Rgb};
use screen::Screen;
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The directory of the protocol this build's owners and clients speak. An owner outlives the
/// build that started it, so an incompatible protocol takes the next number.
const VERSION: &str = "v1";
/// Longest path `sockaddr_un` takes on macOS, without its NUL.
const MAX_SOCKET_PATH: usize = 103;
/// What follows the run directory in the longest socket path: `/pty/v1/<32 hex>`.
const SOCKET_TAIL: usize = "/pty/v1/".len() + 32;

/// Why an owner could not be reached or started.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The owner, or its socket, failed.
    #[error("terminal host at {path}: {source}")]
    Host {
        /// Its socket.
        path: PathBuf,
        /// The failure.
        #[source]
        source: io::Error,
    },
    /// The job runs, under an owner this build cannot talk to.
    #[error("the terminal host at {path} belongs to a Hive with another protocol")]
    Incompatible {
        /// Its socket.
        path: PathBuf,
    },
}

/// A running job: its process, and the size its PTY has now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// The job's process on this Mac.
    pub pid: u32,
    /// Rows of its PTY.
    pub rows: u16,
    /// Columns of its PTY.
    pub cols: u16,
}

/// The identity the job of `id` gives its hooks and `hive agent` calls, the same in every run
/// of Hive. It stays below 2^53, as JSON readers need, and above the ids of panes without an
/// owner.
pub fn address(id: &Id) -> u64 {
    let hex = id.to_string();
    let low = u64::from_str_radix(&hex[hex.len() - 12..], 16).unwrap_or_default();
    1 << 52 | low
}

/// The owners of one Hive data directory.
#[derive(Clone, Debug)]
pub struct Hosts {
    run: PathBuf,
}

impl Hosts {
    /// The owners of the Hive whose data is in `hive_dir`.
    pub fn of(hive_dir: &Path) -> Self {
        Self {
            run: run_directory(hive_dir),
        }
    }

    /// Where the sockets of this Hive live, at the same place in every run of it.
    pub fn run_directory(&self) -> &Path {
        &self.run
    }

    fn socket(&self, id: &Id) -> PathBuf {
        self.run.join("pty").join(VERSION).join(id.to_string())
    }

    /// The job of `id` while it runs. An owner that does not answer is an error, never absent:
    /// a caller that started a replacement would run the job twice.
    pub fn job(&self, id: &Id) -> Result<Option<Job>, Error> {
        let path = self.socket(id);
        let ask = || -> io::Result<Option<Option<Job>>> {
            let Some(mut socket) = pty_server::connect(&path)? else {
                return Ok(None);
            };
            socket.write_all(&[PID])?;
            let mut answer = [0; 8];
            socket.read_exact(&mut answer)?;
            let [a, b, c, d, e, f, g, h] = answer;
            let pid = u32::from_be_bytes([a, b, c, d]);
            Ok(Some((pid != 0).then(|| Job {
                pid,
                rows: u16::from_be_bytes([e, f]),
                cols: u16::from_be_bytes([g, h]),
            })))
        };
        match ask() {
            Ok(Some(job)) => Ok(job),
            Ok(None) => match self.other_protocol(id) {
                Some(path) => Err(Error::Incompatible { path }),
                None => Ok(None),
            },
            Err(source) => Err(self.failed(id, source)),
        }
    }

    /// The socket of a live owner of `id` that speaks another protocol.
    fn other_protocol(&self, id: &Id) -> Option<PathBuf> {
        fs::read_dir(self.run.join("pty"))
            .ok()?
            .flatten()
            .filter(|entry| entry.file_name() != OsStr::new(VERSION))
            .map(|entry| entry.path().join(id.to_string()))
            .find(|path| matches!(pty_server::connect(path), Ok(Some(_))))
    }

    /// Starts `job` under a new owner for `id`. The job gets the arguments, working directory
    /// and environment changes of `job`, in a PTY set up like a pane's own; a cleared
    /// environment and `pre_exec` closures do not carry over.
    pub fn start(&self, id: &Id, job: &Command) -> Result<(), Error> {
        let owner = std::env::current_exe().map_err(|source| self.failed(id, source))?;
        self.start_with(&owner, id, job)
    }

    fn start_with(&self, owner: &Path, id: &Id, job: &Command) -> Result<(), Error> {
        if self.job(id)?.is_some() {
            let taken = io::Error::new(io::ErrorKind::AlreadyExists, "the job already runs");
            return Err(self.failed(id, taken));
        }
        self.launch(owner, id, job)
            .map_err(|source| self.failed(id, source))
    }

    fn launch(&self, owner: &Path, id: &Id, job: &Command) -> io::Result<()> {
        let socket = self.socket(id);
        pty_server::private_directory(&self.run)?;
        pty_server::private_directory(&self.run.join("pty").join(VERSION))?;
        // Left by an owner that was killed, or by a reboot.
        match fs::remove_file(&socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut command = Command::new(owner);
        command
            .args(["pty", "own"])
            .arg(&socket)
            .arg(encode_palette(terminal::current_palette()))
            .arg(job.get_program())
            .args(job.get_args());
        for (key, value) in job.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        // After the job's own changes, as the pane's spawn does; the owner keeps what is left.
        terminal::remove_inherited_agent_env(&mut command);
        if let Some(directory) = job.get_current_dir() {
            command.current_dir(directory);
        }
        // Only async-signal-safe calls run before exec.
        unsafe {
            command.pre_exec(terminal::reset_signals);
        }
        crate::command::keep_only_standard_streams(&mut command);
        pty_server::launch(command)
    }

    /// Ends the job of `id` and its owner; nothing to do when there is none. Blocks until the
    /// owner left.
    pub fn stop(&self, id: &Id) -> Result<(), Error> {
        let path = self.socket(id);
        match pty_server::stop(&path) {
            Ok(true) => {}
            // A socket left behind, if any.
            Ok(false) => {
                let _ = fs::remove_file(&path);
            }
            Err(source) => return Err(Error::Host { path, source }),
        }
        Ok(())
    }

    /// What a pane runs in its PTY to show the job of `id`.
    pub fn attach_command(&self, id: &Id) -> io::Result<Command> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(["pty", "attach"]).arg(self.socket(id));
        Ok(command)
    }

    /// The jobs that run under an owner this build can talk to.
    pub fn list(&self) -> Vec<Id> {
        let Ok(entries) = fs::read_dir(self.run.join("pty").join(VERSION)) else {
            return Vec::new();
        };
        let mut ids: Vec<Id> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .filter(|id| matches!(self.job(id), Ok(Some(_))))
            .collect();
        ids.sort_by_cached_key(Id::to_string);
        ids
    }

    fn failed(&self, id: &Id, source: io::Error) -> Error {
        Error::Host {
            path: self.socket(id),
            source,
        }
    }
}

/// `<hive_dir>/run`, or a directory in `/tmp` of this data directory's own when a socket path
/// under it would not fit `sockaddr_un`.
fn run_directory(hive_dir: &Path) -> PathBuf {
    let run = hive_dir.join("run");
    if run.as_os_str().len() + SOCKET_TAIL <= MAX_SOCKET_PATH {
        return run;
    }
    // The same in every build, since owners outlive the one that started them.
    // shortcut: macOS clears `/tmp` files unused for days; keep the sockets elsewhere if an
    // owner behind such a long home directory turns out unreachable.
    let digest = Sha256::digest(hive_dir.as_os_str().as_encoded_bytes());
    let name = crate::git::sha256_hex(&digest);
    let uid = rustix::process::geteuid().as_raw();
    PathBuf::from(format!("/tmp/hive-run-{uid}-{}", &name[..16]))
}

/// Runs `hive pty own|attach`, both of which Hive starts itself.
pub fn dispatch(mut args: impl Iterator<Item = OsString>) -> io::Result<u8> {
    let action = args.next().ok_or_else(usage)?;
    let socket = PathBuf::from(args.next().ok_or_else(usage)?);
    match action.to_str() {
        Some("attach") => {
            let Some(connection) = pty_server::request(&socket, ATTACH)? else {
                return Err(io::Error::other("this terminal's host is gone"));
            };
            pty_server::bridge(connection)?;
            Ok(0)
        }
        Some("own") => {
            own(&socket, args)?;
            Ok(0)
        }
        _ => Err(usage()),
    }
}

fn usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected pty own|attach SOCKET",
    )
}

/// Serves one job at `socket` until it ends.
fn own(socket: &Path, mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    if let Some(palette) = decode_palette(&args.next().ok_or_else(usage)?) {
        terminal::set_palette(palette);
    }
    let program = args.next().ok_or_else(usage)?;
    let prepared = (|| {
        // Binding the socket elects the only owner of this identity.
        let listener = UnixListener::bind(socket)?;
        let cleanup = SocketPath(socket);
        let mut job = Command::new(&program);
        job.args(args);
        let (child, master) = terminal::spawn_waiting(job)?;
        Ok::<_, io::Error>((listener, cleanup, child, master))
    })();
    let (listener, _cleanup, child, master) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // The requester reads why; if it is gone there is nobody to tell.
            let _ = writeln!(io::stdout(), "{error}");
            return Err(error);
        }
    };
    pty_server::serve(listener, child, master, Screen::new(), io::stdout())
}

/// The theme's colors as one argument: `rrggbb` for foreground, background, cursor and the 16
/// ANSI colors; `-` before the app has a theme.
// shortcut: an owner answers color queries with the theme of its start while no pane is
// attached; send it again on attach if a theme change is found to matter then.
fn encode_palette(palette: Option<Palette>) -> String {
    let Some(palette) = palette else {
        return "-".into();
    };
    [palette.foreground, palette.background, palette.cursor]
        .into_iter()
        .chain(palette.ansi)
        .map(|c| format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b))
        .collect()
}

fn decode_palette(text: &OsStr) -> Option<Palette> {
    let text = text.to_str().filter(|text| text.len() == 19 * 6)?;
    let colors = text
        .as_bytes()
        .chunks(6)
        .map(|color| {
            let value = u32::from_str_radix(std::str::from_utf8(color).ok()?, 16).ok()?;
            let [_, r, g, b] = value.to_be_bytes();
            Some(Rgb { r, g, b })
        })
        .collect::<Option<Vec<_>>>()?;
    let (&[foreground, background, cursor], ansi) = colors.split_first_chunk()?;
    Some(Palette {
        foreground,
        background,
        cursor,
        ansi: ansi.try_into().ok()?,
    })
}

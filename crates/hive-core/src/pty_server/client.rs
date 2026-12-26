//! The requester's side of an owner: starting it, and asking it things on its socket.

use super::{ACK, STOP};
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Connects to the owner listening at `path`; `None` when there is none.
pub(crate) fn connect(path: &Path) -> io::Result<Option<UnixStream>> {
    match UnixStream::connect(path) {
        Ok(socket) => {
            socket.set_read_timeout(Some(Duration::from_secs(10)))?;
            socket.set_write_timeout(Some(Duration::from_secs(10)))?;
            Ok(Some(socket))
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// Sends `op` and waits for the owner to accept it.
pub(crate) fn request(path: &Path, op: u8) -> io::Result<Option<UnixStream>> {
    let Some(mut socket) = connect(path)? else {
        return Ok(None);
    };
    socket.write_all(&[op])?;
    let mut ack = [0];
    socket.read_exact(&mut ack)?;
    if ack != [ACK] {
        return Err(io::Error::other("the terminal refused the request"));
    }
    // An attached terminal waits as long as its job does, both ways. macOS refuses this once
    // the owner has closed an answered request, after which nothing waits on the socket.
    let _ = socket.set_read_timeout(None);
    let _ = socket.set_write_timeout(None);
    Ok(Some(socket))
}

/// Ends the job of the owner at `path` and waits for it to leave; `false` when there was none.
pub(crate) fn stop(path: &Path) -> io::Result<bool> {
    match request(path, STOP) {
        Ok(None) => return Ok(false),
        Ok(Some(_)) => {}
        // It left before answering.
        Err(_) if !path.try_exists()? => return Ok(true),
        Err(e) => return Err(e),
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while path.try_exists()? {
        if Instant::now() >= deadline {
            return Err(io::Error::other("the terminal did not stop"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(true)
}

/// Starts `command` as an owner in its own session and waits until it serves its job.
pub(crate) fn launch(mut command: Command) -> io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Leave the requester's session before opening the job's PTY, so that nothing that hangs up
    // the requester reaches the job.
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
        // Reap the owner if it ends while the requester still runs.
        std::thread::spawn(move || {
            let _ = owner.wait();
        });
        return Ok(());
    }
    let _ = owner.wait();
    Err(io::Error::other(if response.is_empty() {
        "the terminal's owner exited during startup"
    } else {
        response.trim()
    }))
}

/// Creates `directory` for this user only, or checks that an existing one is. Whoever can reach
/// an owner's socket can type into its shell.
pub(crate) fn private_directory(directory: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let metadata = fs::symlink_metadata(directory)?;
    let uid = rustix::process::geteuid().as_raw();
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the terminal socket directory must be private and owned by this user",
        ));
    }
    Ok(())
}

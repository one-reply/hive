//! Additive operations on the per-PTY socket. Old owners can still report their root PID.
use super::screen::Screen;
use crate::{
    agent::{hooks, launch::ResumeSession},
    pty_server::{ACK, Mirror as _},
    remote::pty::Signals,
};
use rustix::process::Pid;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::Mutex,
    time::Duration,
};

pub(super) const OBSERVE: u8 = b'F';
pub(super) const HOOK: u8 = b'H';
const MAX_REPORT: u64 = 4096;

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub pid: u32,
    pub group: Option<u32>,
    pub signals: Signals,
    pub conversation: Option<ResumeSession>,
}

pub(super) fn observe(
    socket: &mut UnixStream,
    master: &File,
    screen: &Mutex<Screen>,
    lifecycle: &Mutex<Option<Pid>>,
) -> io::Result<()> {
    let pid = *lifecycle.lock().unwrap_or_else(|e| e.into_inner());
    let mut screen = screen.lock().unwrap_or_else(|e| e.into_inner());
    let group = rustix::termios::tcgetpgrp(master).ok();
    screen.foreground(group);
    let (signals, conversation) = screen.observation();
    drop(screen);
    let value = Snapshot {
        pid: pid.map_or(0, |p| p.as_raw_nonzero().get() as u32),
        group: group.map(|p| p.as_raw_nonzero().get() as u32),
        signals,
        conversation,
    };
    serde_json::to_writer(socket, &value).map_err(io::Error::other)
}

pub(super) fn forward_hook(path: &Path, input: impl Read) -> io::Result<()> {
    let report = hooks::read_event(input)?;
    let mut socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    socket.write_all(&[HOOK])?;
    serde_json::to_writer(&socket, &report)?;
    socket.shutdown(Shutdown::Write)?;
    let mut reply = [0];
    socket.read_exact(&mut reply)?;
    if reply != [ACK] {
        return Err(io::Error::other("remote PTY rejected its hook"));
    }
    Ok(())
}

pub(super) fn accept_hook(
    socket: &mut UnixStream,
    master: &File,
    screen: &Mutex<Screen>,
) -> io::Result<()> {
    let report = serde_json::from_reader((&mut *socket).take(MAX_REPORT))?;
    let mut screen = screen.lock().unwrap_or_else(|e| e.into_inner());
    screen.foreground(rustix::termios::tcgetpgrp(master).ok());
    screen.hook(report);
    drop(screen);
    socket.write_all(&[ACK])
}

pub(super) fn read(path: &Path) -> io::Result<Option<(u32, Option<Snapshot>)>> {
    let Some(mut socket) = connect(path)? else {
        return Ok(None);
    };
    socket.write_all(&[OBSERVE])?;
    let mut bytes = Vec::new();
    socket.take(MAX_REPORT).read_to_end(&mut bytes)?;
    if !bytes.is_empty() {
        let snapshot: Snapshot = serde_json::from_slice(&bytes)?;
        return Ok(Some((snapshot.pid, Some(snapshot))));
    }
    // v1 owners close the connection on an unknown opcode. Ask again using the original ABI.
    let Some(mut socket) = connect(path)? else {
        return Ok(None);
    };
    socket.write_all(b"P")?;
    let mut pid = [0; 4];
    socket.read_exact(&mut pid)?;
    Ok(Some((u32::from_be_bytes(pid), None)))
}

fn connect(path: &Path) -> io::Result<Option<UnixStream>> {
    match UnixStream::connect(path) {
        Ok(socket) => {
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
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

//! The detached owner of one PTY job and the one-byte protocol its clients speak on its private
//! socket: the SSH helper's `pty own` on a host and `hive pty own` on this Mac.
//!
//! An owner outlives the build that started it, so operations are only ever added: it closes the
//! connection on one it does not know, which the client reads as a refusal.

mod bridge;
mod client;

pub(crate) use bridge::run as bridge;
#[cfg(feature = "desktop")]
pub(crate) use client::connect;
pub(crate) use client::{launch, private_directory, request, stop};

use rustix::process::{Pid, Signal};
use rustix::termios::{Winsize, tcgetpgrp, tcgetwinsize, tcsetwinsize};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

pub(crate) const ATTACH: u8 = b'A';
pub(crate) const STOP: u8 = b'K';
pub(crate) const STATUS: u8 = b'?';
/// Answered with the job's process id (four bytes, zero once it exited) and the PTY's rows and
/// columns (two bytes each).
pub(crate) const PID: u8 = b'P';
pub(crate) const ACK: u8 = b'+';
/// Frames an attached client sends: `[kind, length (2 bytes), payload]`.
const DATA: u8 = b'D';
const SIZE: u8 = b'S';
const CHUNK: usize = 8192;
/// Maximum bytes of answers to a single PTY read.
pub(crate) const REPLY_BATCH: usize = 4096;
/// A startup handshake can send several queries before the writer gets scheduled.
const REPLY_BACKLOG: usize = 8;
/// Output chunks a client may be behind by.
const BACKLOG: usize = 64;

/// Removes an owner's socket when the owner leaves.
pub(crate) struct SocketPath<'a>(pub(crate) &'a Path);
impl Drop for SocketPath<'_> {
    fn drop(&mut self) {
        // A socket already gone is what this wants.
        let _ = std::fs::remove_file(self.0);
    }
}

/// The job's process id; `None` once it exited, so that no signal reaches a reused id.
pub(crate) type Running = Mutex<Option<Pid>>;

/// What one kind of owner keeps of the job's screen.
pub(crate) trait Mirror: Send + Sized + 'static {
    /// The client runs on this Mac: the job waits for a slow one instead of losing it, the
    /// screen is drawn at the size it sends first, the job is then told to redraw, and the job's
    /// whole session ends with it, as in a pane without an owner.
    const LOCAL: bool = false;

    fn attachment(&mut self) -> &mut Attachment;

    /// Follows the job in the PTY's foreground: what a previous one reported is forgotten.
    fn foreground(&mut self, group: Option<Pid>);

    /// Takes what the job wrote and returns the answers to its queries, which are given only
    /// while no client is attached to give them.
    fn output(&mut self, bytes: &[u8]) -> Vec<u8>;

    /// The client sent keystrokes.
    fn input(&self) {}

    fn resize(&mut self, rows: u16, cols: u16) -> Winsize;

    /// Escape sequences that draw the current screen on a fresh terminal.
    fn snapshot(&mut self) -> Vec<u8>;

    /// The job ended.
    fn exited(&mut self, _status: ExitStatus) {}

    /// Ends the job: the answer to [`STOP`].
    fn stop(shell: Pid, master: &File);

    /// An operation only this kind of owner has.
    fn other(
        screen: &Mutex<Self>,
        op: u8,
        socket: UnixStream,
        master: &File,
        running: &Running,
    ) -> io::Result<()>;
}

/// The one client an owner's output goes to; a new one replaces it.
#[derive(Default)]
pub(crate) struct Attachment {
    generation: u64,
    client: Option<Client>,
}

struct Client {
    socket: UnixStream,
    output: SyncSender<Vec<u8>>,
    /// Hears when everything queued for the client has been written.
    drained: Receiver<()>,
}

impl Attachment {
    pub(crate) fn is_attached(&self) -> bool {
        self.client.is_some()
    }

    pub(crate) fn attach(
        &mut self,
        socket: UnixStream,
        output: SyncSender<Vec<u8>>,
        drained: Receiver<()>,
    ) -> u64 {
        self.disconnect();
        self.generation += 1;
        self.client = Some(Client {
            socket,
            output,
            drained,
        });
        self.generation
    }

    fn attached(&self, generation: u64) -> bool {
        self.client.is_some() && self.generation == generation
    }

    fn detach(&mut self, generation: u64) {
        if self.attached(generation) {
            self.disconnect();
        }
    }

    fn disconnect(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = client.socket.shutdown(Shutdown::Both);
        }
    }

    fn sender(&self) -> Option<(u64, SyncSender<Vec<u8>>)> {
        let client = self.client.as_ref()?;
        Some((self.generation, client.output.clone()))
    }

    /// Stops queueing and returns what tells when the queued output is written.
    fn finish(&mut self) -> Option<Receiver<()>> {
        self.client.take().map(|client| client.drained)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Serves `child` on the PTY behind `master` to the clients of `listener` until it exits.
/// `ready` is told once the job can be attached to.
pub(crate) fn serve<S: Mirror>(
    listener: UnixListener,
    mut child: Child,
    master: File,
    screen: S,
    mut ready: impl Write,
) -> io::Result<()> {
    let pid = Pid::from_child(&child);
    let running = Arc::new(Running::new(Some(pid)));
    let screen = Arc::new(Mutex::new(screen));

    let drained = forward_output(master.try_clone()?, screen.clone())?;
    let (clients_screen, clients_running) = (screen.clone(), running.clone());
    let clients_master = master.try_clone()?;
    thread::Builder::new()
        .name("pty-clients".into())
        .spawn(move || {
            for incoming in listener.incoming() {
                let Ok(socket) = incoming else { break };
                let Ok(master) = clients_master.try_clone() else {
                    break;
                };
                let screen = clients_screen.clone();
                let running = clients_running.clone();
                let _ = thread::Builder::new()
                    .name("pty-client".into())
                    .spawn(move || {
                        let _ = client(socket, master, &screen, &running);
                    });
            }
        })?;
    // The requester may already be gone. Its loss never ends a job that started.
    let _ = writeln!(ready, "READY");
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
    let status = {
        let mut running = lock(&running);
        *running = None;
        // Jobs the shell left behind end with it, while its id still names the session.
        if S::LOCAL {
            S::stop(pid, &master);
        }
        child.wait()?
    };
    // Child exit can leave descendants holding the slave open. Never wait indefinitely for EOF.
    let _ = drained.recv_timeout(Duration::from_secs(1));
    let written = {
        let mut screen = lock(&screen);
        screen.exited(status);
        screen.attachment().finish()
    };
    if let Some(written) = written {
        let _ = written.recv_timeout(Duration::from_secs(1));
    }
    Ok(())
}

/// Feeds the screen and the attached client with what the job writes, until the PTY closes.
fn forward_output<S: Mirror>(mut master: File, screen: Arc<Mutex<S>>) -> io::Result<Receiver<()>> {
    let mut answer = master.try_clone()?;
    // A detached job can fill both sides of the PTY. Never make its reader wait on a write.
    let (send, replies) = mpsc::sync_channel::<(u64, Vec<u8>)>(REPLY_BACKLOG);
    let attached = screen.clone();
    thread::Builder::new()
        .name("pty-replies".into())
        .spawn(move || {
            for (generation, reply) in replies {
                if lock(&attached).attachment().generation != generation {
                    continue;
                }
                if let Err(error) = answer.write_all(&reply) {
                    tracing::debug!(%error, "terminal stopped accepting replies");
                    break;
                }
            }
        })?;
    let (done, drained) = mpsc::channel();
    thread::Builder::new()
        .name("pty-output".into())
        .spawn(move || {
            let mut bytes = [0; CHUNK];
            loop {
                let n = match master.read(&mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let client = {
                    let mut screen = lock(&screen);
                    screen.foreground(tcgetpgrp(&master).ok());
                    let reply = screen.output(&bytes[..n]);
                    let attachment = screen.attachment();
                    if !reply.is_empty() && reply.len() <= REPLY_BATCH {
                        let _ = send.try_send((attachment.generation, reply));
                    }
                    attachment.sender()
                };
                // Sent outside the lock: a client that reads slowly holds up only this thread.
                if let Some((generation, client)) = client {
                    let chunk = bytes[..n].to_vec();
                    if S::LOCAL {
                        let _ = client.send(chunk);
                    } else if client.try_send(chunk).is_err() {
                        lock(&screen).attachment().detach(generation);
                    }
                }
            }
            let _ = done.send(());
        })?;
    Ok(drained)
}

fn client<S: Mirror>(
    mut socket: UnixStream,
    master: File,
    screen: &Mutex<S>,
    running: &Running,
) -> io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut op = [0];
    socket.read_exact(&mut op)?;
    match op[0] {
        STATUS => socket.write_all(&[ACK]),
        PID => {
            let pid = lock(running).map_or(0, |pid| pid.as_raw_nonzero().get() as u32);
            let size = tcgetwinsize(&master)?;
            let mut answer = [0; 8];
            answer[..4].copy_from_slice(&pid.to_be_bytes());
            answer[4..6].copy_from_slice(&size.ws_row.to_be_bytes());
            answer[6..].copy_from_slice(&size.ws_col.to_be_bytes());
            socket.write_all(&answer)
        }
        STOP => {
            // Confirm receipt before the owner can exit and close this socket.
            socket.write_all(&[ACK])?;
            let running = lock(running);
            if let Some(shell) = *running {
                S::stop(shell, &master);
            }
            Ok(())
        }
        ATTACH => attach(socket, master, screen, running),
        op => S::other(screen, op, socket, &master, running),
    }
}

fn attach<S: Mirror>(
    mut socket: UnixStream,
    mut master: File,
    screen: &Mutex<S>,
    running: &Running,
) -> io::Result<()> {
    socket.write_all(&[ACK])?;
    let mut data = [0; CHUNK];
    if S::LOCAL {
        // A client without a terminal sends no size; it is drawn at the current one.
        socket.set_read_timeout(Some(Duration::from_secs(1)))?;
        match frame(&mut socket, &mut data) {
            Ok((SIZE, payload)) => resize(&mut *lock(screen), &master, payload)?,
            Ok(_) => return Err(invalid_frame()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e),
        }
    }
    socket.set_read_timeout(None)?;
    let mut writer = socket.try_clone()?;
    if !S::LOCAL {
        writer.set_write_timeout(Some(Duration::from_secs(10)))?;
    }
    let (send, receive) = mpsc::sync_channel::<Vec<u8>>(BACKLOG);
    let (finished, drained) = mpsc::channel();
    let (generation, snapshot) = {
        let mut screen = lock(screen);
        screen.foreground(tcgetpgrp(&master).ok());
        let attached = socket.try_clone()?;
        let generation = screen.attachment().attach(attached, send, drained);
        (generation, screen.snapshot())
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
    if S::LOCAL {
        redraw(&master, running);
    }
    let result = read_input(&mut socket, &mut master, screen, generation, &mut data);
    lock(screen).attachment().detach(generation);
    result
}

/// Has a fullscreen program draw itself again over the restored screen.
fn redraw(master: &File, running: &Running) {
    let running = lock(running);
    if running.is_some()
        && let Ok(group) = tcgetpgrp(master)
    {
        let _ = rustix::process::kill_process_group(group, Signal::WINCH);
    }
}

fn read_input<S: Mirror>(
    socket: &mut UnixStream,
    master: &mut File,
    screen: &Mutex<S>,
    generation: u64,
    data: &mut [u8; CHUNK],
) -> io::Result<()> {
    loop {
        let (kind, payload) = frame(socket, data)?;
        let mut state = lock(screen);
        if !state.attachment().attached(generation) {
            return Ok(());
        }
        match kind {
            SIZE => resize(&mut *state, master, payload)?,
            DATA => {
                state.input();
                drop(state);
                master.write_all(payload)?;
            }
            _ => return Err(invalid_frame()),
        }
    }
}

fn frame<'a>(socket: &mut UnixStream, data: &'a mut [u8; CHUNK]) -> io::Result<(u8, &'a [u8])> {
    let mut header = [0; 3];
    socket.read_exact(&mut header)?;
    let length = u16::from_be_bytes([header[1], header[2]]) as usize;
    let payload = data.get_mut(..length).ok_or_else(invalid_frame)?;
    socket.read_exact(payload)?;
    Ok((header[0], payload))
}

fn resize<S: Mirror>(screen: &mut S, master: &File, payload: &[u8]) -> io::Result<()> {
    let [a, b, c, d] = payload else {
        return Err(invalid_frame());
    };
    let size = screen.resize(u16::from_be_bytes([*a, *b]), u16::from_be_bytes([*c, *d]));
    tcsetwinsize(master, size)?;
    Ok(())
}

fn invalid_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid terminal client frame")
}

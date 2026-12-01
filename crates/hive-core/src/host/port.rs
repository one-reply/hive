//! Loopback-only TCP forwarding through the account's existing OpenSSH configuration.
use super::Host;
use crate::command::{self, Cancellation};
use rustix::event::{PollFd, PollFlags, poll};
use std::{
    io,
    net::{Ipv4Addr, TcpListener, TcpStream},
    num::NonZeroU16,
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::Command,
    sync::Arc,
    thread,
    time::Duration,
};

const MAX_CONNECTIONS: usize = 32;

/// A bound localhost port. Dropping it stops the listener and every SSH connection it owns.
pub struct Forward {
    local: u16,
    _wake: UnixStream,
    cancel: Arc<Cancellation>,
}
impl Drop for Forward {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Forward {
    /// Bind the preferred port, using a free one when another program has taken it.
    /// Each TCP connection opens its own SSH channel, including after a network interruption.
    pub fn start(
        host: &Host,
        remote: NonZeroU16,
        preferred: NonZeroU16,
        status: impl Fn(Option<String>) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        host.validate()?;
        let Host::Ssh { target } = host else {
            return Err(io::Error::other("select an SSH project to forward a port"));
        };
        let target = target.clone();
        Self::with_channels(preferred, move || channel(&target, remote), status)
    }

    fn with_channels(
        preferred: NonZeroU16,
        channel: impl Fn() -> Command + Send + 'static,
        status: impl Fn(Option<String>) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = listen(preferred.get())?;
        let local = listener.local_addr()?.port();
        let (wake, closed) = UnixStream::pair()?;
        let cancel = Arc::new(Cancellation::default());
        let stop = cancel.clone();
        let status = Arc::new(status);
        thread::Builder::new()
            .name("ssh port listener".into())
            .spawn(move || {
                let mut workers = Vec::<thread::JoinHandle<()>>::new();
                while !stop.is_cancelled() {
                    let mut ready = [
                        PollFd::new(&listener, PollFlags::IN),
                        PollFd::new(&closed, PollFlags::IN),
                    ];
                    match poll(&mut ready, None) {
                        Err(rustix::io::Errno::INTR) => continue,
                        Err(e) => {
                            status(Some(e.to_string()));
                            break;
                        }
                        Ok(_) if !ready[1].revents().is_empty() => break,
                        Ok(_) => {}
                    }
                    let socket = match listener.accept() {
                        Ok((socket, _)) => socket,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => {
                            status(Some(e.to_string()));
                            break;
                        }
                    };
                    workers.retain(|w| !w.is_finished());
                    if workers.len() >= MAX_CONNECTIONS {
                        status(Some("Too many active connections to this port.".into()));
                        continue;
                    }
                    let (cancel, report) = (stop.clone(), status.clone());
                    let cmd = channel();
                    match thread::Builder::new()
                        .name("ssh port connection".into())
                        .spawn(move || {
                            let result = forward(cmd, socket, &cancel);
                            if !cancel.is_cancelled() {
                                report(result.err().map(|e| e.to_string()));
                            }
                        }) {
                        Ok(worker) => workers.push(worker),
                        Err(e) => status(Some(e.to_string())),
                    }
                }
                stop.cancel();
            })?;
        Ok(Self {
            local,
            _wake: wake,
            cancel,
        })
    }

    /// The actual local port, including the fallback when the preferred port was busy.
    pub fn local(&self) -> u16 {
        self.local
    }
}

fn listen(preferred: u16) -> io::Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, preferred)).or_else(|e| {
        if e.kind() == io::ErrorKind::AddrInUse {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        } else {
            Err(e)
        }
    })?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn channel(target: &str, remote: NonZeroU16) -> Command {
    let mut command = Command::new("/usr/bin/ssh");
    command
        .args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oConnectTimeout=10",
            "-oServerAliveInterval=15",
            "-oServerAliveCountMax=3",
            "-oRemoteCommand=none",
        ])
        .args(super::BATCH_OPTIONS)
        .args(["-W", &format!("127.0.0.1:{remote}"), "--", target]);
    command
}

fn forward(mut command: Command, socket: TcpStream, cancel: &Cancellation) -> io::Result<()> {
    command
        .stdin(OwnedFd::from(socket.try_clone()?))
        .stdout(OwnedFd::from(socket));
    command::relay(command, cancel, Duration::from_secs(24 * 60 * 60))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listener_falls_back_to_another_loopback_port_on_collision() {
        let first = listen(0).unwrap();
        let second = listen(first.local_addr().unwrap().port()).unwrap();
        assert_ne!(first.local_addr().unwrap(), second.local_addr().unwrap());
        assert!(second.local_addr().unwrap().ip().is_loopback());
    }
    #[test]
    fn ssh_forwards_only_to_the_chosen_hosts_loopback() {
        let cmd = channel("my-host", NonZeroU16::new(3000).unwrap());
        let args = cmd
            .get_args()
            .map(|x| x.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.ends_with(&["-W", "127.0.0.1:3000", "--", "my-host"]));
        assert!(args.contains(&"ClearAllForwardings=yes"));
    }
}

#[cfg(test)]
mod lifecycle;

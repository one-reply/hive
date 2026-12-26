//! The client a terminal runs to show an owner's job: raw bytes both ways, and the tty's size.

use super::{CHUNK, DATA, SIZE};
use rustix::termios::{self, OptionalActions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

/// Keystrokes held for an owner that is not taking them before the tty is left unread.
const PENDING: usize = 64 * 1024;

struct Restore(termios::Termios);
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
    }
}

extern "C" fn resized(_: libc::c_int) {}

/// Lets a size change interrupt the wait below instead of being noticed at its timeout.
fn wake_on_resize() {
    // A handler that does nothing is safe at any moment; without SA_RESTART `poll` returns.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = resized as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::sigaction(libc::SIGWINCH, &action, std::ptr::null_mut());
    }
}

/// ssh -tt forwards SIGWINCH to this tty. Only its raw bytes, not its line discipline,
/// travel to the durable PTY. The timed poll catches size changes even when both ends are idle.
///
/// Sending never blocks: a job that stops reading while it floods its output would otherwise
/// leave the owner and this client each waiting for the other to read.
pub(crate) fn run(mut socket: UnixStream) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let original = termios::tcgetattr(&input)?;
    let mut raw = original.clone();
    raw.make_raw();
    termios::tcsetattr(&input, OptionalActions::Now, &raw)?;
    let _restore = Restore(original);
    wake_on_resize();
    socket.set_nonblocking(true)?;
    let mut last_size = None;
    let mut bytes = [0; CHUNK];
    let mut pending = Vec::new();
    loop {
        let size = termios::tcgetwinsize(&input)?;
        if size.ws_row > 0 && size.ws_col > 0 && last_size != Some((size.ws_row, size.ws_col)) {
            let rows = size.ws_row.to_be_bytes();
            let cols = size.ws_col.to_be_bytes();
            pending.extend_from_slice(&[SIZE, 0, 4, rows[0], rows[1], cols[0], cols[1]]);
            last_size = Some((size.ws_row, size.ws_col));
        }
        let mut fds = [
            libc::pollfd {
                fd: if pending.len() < PENDING {
                    input.as_raw_fd()
                } else {
                    -1
                },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: socket.as_raw_fd(),
                events: if pending.is_empty() {
                    libc::POLLIN
                } else {
                    libc::POLLIN | libc::POLLOUT
                },
                revents: 0,
            },
        ];
        // poll only borrows our two live descriptors for the duration of this call.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, 500) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if fds[1].revents & !libc::POLLOUT != 0 {
            match socket.read(&mut bytes) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    output.write_all(&bytes[..n])?;
                    output.flush()?;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        if fds[1].revents & libc::POLLOUT != 0 {
            match socket.write(&pending) {
                Ok(n) => drop(pending.drain(..n)),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        if fds[0].revents != 0 {
            let n = input.read(&mut bytes)?;
            if n == 0 {
                return Ok(());
            }
            let size = (n as u16).to_be_bytes();
            pending.extend_from_slice(&[DATA, size[0], size[1]]);
            pending.extend_from_slice(&bytes[..n]);
        }
    }
}

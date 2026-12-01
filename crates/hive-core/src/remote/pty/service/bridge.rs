use super::{CHUNK, DATA, SIZE};
use rustix::termios::{self, OptionalActions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

struct Restore(termios::Termios);
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
    }
}

/// ssh -tt forwards SIGWINCH to this tty. Only its raw bytes, not its line discipline,
/// travel to the durable PTY. The timed poll catches size changes even when both ends are idle.
pub(super) fn run(mut socket: UnixStream) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let original = termios::tcgetattr(&input)?;
    let mut raw = original.clone();
    raw.make_raw();
    termios::tcsetattr(&input, OptionalActions::Now, &raw)?;
    let _restore = Restore(original);
    let mut last_size = None;
    let mut bytes = [0; CHUNK];
    loop {
        let size = termios::tcgetwinsize(&input)?;
        if size.ws_row > 0 && size.ws_col > 0 && last_size != Some((size.ws_row, size.ws_col)) {
            let rows = size.ws_row.to_be_bytes();
            let cols = size.ws_col.to_be_bytes();
            socket.write_all(&[SIZE, 0, 4, rows[0], rows[1], cols[0], cols[1]])?;
            last_size = Some((size.ws_row, size.ws_col));
        }
        let mut fds = [
            libc::pollfd {
                fd: input.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLIN,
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
        if fds[1].revents != 0 {
            let n = socket.read(&mut bytes)?;
            if n == 0 {
                return Ok(());
            }
            output.write_all(&bytes[..n])?;
            output.flush()?;
        }
        if fds[0].revents != 0 {
            let n = input.read(&mut bytes)?;
            if n == 0 {
                return Ok(());
            }
            let size = (n as u16).to_be_bytes();
            socket.write_all(&[DATA, size[0], size[1]])?;
            socket.write_all(&bytes[..n])?;
        }
    }
}

//! Versioned OpenSSH entry point. Protocol replies and PTY bytes have exclusive use of stdout.
use hive_core::agent::api;
use hive_core::remote;
use std::{io, process::ExitCode};

fn run() -> Result<u8, String> {
    let mut args = std::env::args_os().skip(1).peekable();
    let first = args.next();
    match first.as_deref() {
        None => remote::serve_connected(&mut io::stdin().lock(), &mut io::stdout(), watch_search)
            .map(|()| 0)
            .map_err(|e| e.to_string()),
        Some(mode) if mode == "--watch" && args.peek().is_none() => remote::watch::serve()
            .map(|()| 0)
            .map_err(|e| e.to_string()),
        Some(mode) if mode == "--transfer" && args.peek().is_none() => {
            remote::transfer::serve(&mut io::stdin().lock(), &mut io::stdout().lock())
                .map(|()| 0)
                .map_err(|e| e.to_string())
        }
        Some(mode) if mode == "pty" => remote::pty::dispatch(args).map_err(|e| e.to_string()),
        Some(mode) if mode == "pipeline" => remote::pipelines::dispatch(args),
        Some(mode) if mode == "agent" && args.peek().is_some_and(|arg| arg == "report") => {
            remote::pipelines::dispatch(args)
        }
        Some(mode) if mode == "agent" && args.peek().is_some_and(|arg| arg == "relay") => {
            args.next();
            relay(args)
        }
        _ => Err("Unknown hive-remote command".into()),
    }
}

/// `agent relay <name>`: one per Mac and host, for as long as the Mac's SSH command lasts.
fn relay(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<u8, String> {
    let (Some(name), None) = (args.next(), args.next()) else {
        return Err("expected agent relay NAME".into());
    };
    let socket = remote::pty::relay_socket(&name).map_err(|e| e.to_string())?;
    api::relay::serve(&socket, io::BufReader::new(io::stdin()), io::stdout())
        .map(|()| 0)
        .map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    // A pane's `hive agent …` and `hive --skill`, through the `hive` launcher or `$HIVE_BIN`.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.split_first() {
        Some((mode, rest))
            if mode == "agent"
                && rest
                    .first()
                    .is_none_or(|arg| arg != "report" && arg != "relay") =>
        {
            return api::cli::run(rest);
        }
        Some((mode, [])) if mode == "--skill" => return api::cli::print(api::SKILL.trim_end()),
        _ => {}
    }
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// SSH drops its reading end when the channel closes. Waiting for hangup works before the
/// first match and while a regex scans one large file, without writing heartbeat frames.
fn watch_search(cancel: std::sync::Arc<hive_core::command::Cancellation>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("hive-search-disconnect".into())
        .spawn(move || {
            if let Err(error) = wait_for_disconnect(&io::stdout()) {
                eprintln!("Monitoring SSH search: {error}");
            }
            cancel.cancel();
            // This one-shot process owns only the disconnected scan. A busy regex need not
            // finish the current file before the host can reclaim its worker threads.
            std::process::exit(0);
        })
        .map(|_| ())
}

fn wait_for_disconnect(out: &impl std::os::fd::AsFd) -> io::Result<()> {
    use rustix::event::{PollFd, PollFlags, poll};
    let mut pipe = [PollFd::new(out, PollFlags::HUP | PollFlags::ERR)];
    loop {
        match poll(&mut pipe, None) {
            Ok(_) if !pipe[0].revents().is_empty() => return Ok(()),
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn closing_the_channel_wakes_an_idle_search_without_any_result_writes() {
        let (reader, writer) = std::io::pipe().unwrap();
        let waiting = std::thread::spawn(move || super::wait_for_disconnect(&writer));
        drop(reader);
        waiting.join().unwrap().unwrap();
    }
}

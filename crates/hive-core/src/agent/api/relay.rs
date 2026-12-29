//! How panes on an SSH host reach Hive on the Mac. On the host, `hive-remote agent relay`
//! serves the panes' API socket and writes each call as one line to its stdout; the Mac answers
//! each on the relay's stdin. One long SSH command carries every call of the host, so sshd needs
//! to allow nothing beyond running a command: no socket forwarding.
use super::{ApiError, Call, ErrorCode, Incoming, Outcome, listen};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Calls of one host that wait for the Mac at once; more are refused, so a process on a shared
/// host cannot queue unbounded work on the user's Mac.
pub const MAX_PENDING: usize = 16;
/// A call carries at most one message; the socket refuses larger requests anyway.
pub const MAX_CALL_LINE: usize = 64 * 1024 + 1024;

/// A call on its way from the host to the Mac.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forwarded {
    /// The relay's number for the call, echoed by its answer.
    pub id: u64,
    /// The call as the pane made it.
    pub call: Call,
}

/// The Mac's answer to a [`Forwarded`] call.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The call's number.
    pub id: u64,
    /// What the pane gets back.
    pub outcome: Outcome,
}

/// The relay socket's name on a host, for the Hive whose data folder is `data_dir` and that
/// reaches the host as `target`: two Macs on one account, or two profiles, each get their own.
pub fn endpoint_name(data_dir: &Path, target: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(data_dir.as_os_str().as_encoded_bytes());
    hash.update([0]);
    hash.update(target.as_bytes());
    let digest = hash.finalize();
    let hex = crate::git::sha256_hex(&digest);
    format!("api-{}", &hex[..16])
}

/// A line from the relay, the Mac's untrusted input: bounded and typed, or refused.
pub fn read_forwarded(line: &str) -> Result<Forwarded, String> {
    if line.len() > MAX_CALL_LINE {
        return Err("The relay sent a call larger than 64 KiB".into());
    }
    serde_json::from_str(line).map_err(|error| format!("The relay sent no call: {error}"))
}

/// How long one relay command runs before the Mac starts a fresh one; a call still waiting
/// then gets `unavailable`.
#[cfg(feature = "desktop")]
const RELAY_LIFETIME: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// Blocking, on the Mac: runs the relay on the SSH `host` and hands each call to `forwarded`,
/// writing what `answers` yields back, until the command ends or `cancel` stops it. A line the
/// host should not have sent ends the relay: the host is not trusted with more.
#[cfg(feature = "desktop")]
pub fn connect(
    host: &crate::host::Host,
    cancel: &crate::command::Cancellation,
    mut forwarded: impl FnMut(Forwarded) + Send,
    answers: async_channel::Receiver<Answer>,
) -> io::Result<()> {
    use std::io::Read as _;
    let crate::host::Host::Ssh { target } = host else {
        return Err(io::Error::other("A relay runs only on an SSH host"));
    };
    crate::remote::ensure_helper(host, cancel).map_err(io::Error::other)?;
    let name = endpoint_name(&crate::state::hive_dir(), target);
    let script = format!(
        concat!(
            "exec \"$HOME/.hive/bin/hive-remote-",
            env!("CARGO_PKG_VERSION"),
            "\" agent relay {}"
        ),
        name
    );
    let command = host.command("sh", &["-c", &script], None);
    crate::command::exchange(command, cancel, RELAY_LIFETIME, |stream| {
        let mut writer = stream.try_clone()?;
        let closing = answers.clone();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                while let Ok(answer) = answers.recv_blocking() {
                    let Ok(mut line) = serde_json::to_vec(&answer) else {
                        continue;
                    };
                    line.push(b'\n');
                    if writer.write_all(&line).is_err() {
                        return;
                    }
                }
            });
            let mut reader = io::BufReader::new(stream);
            let read = (|| {
                if !crate::host::preamble::skip(&mut reader)? {
                    return Err(io::Error::other("The relay did not start"));
                }
                loop {
                    let mut line = String::new();
                    let limit = MAX_CALL_LINE as u64 + 1;
                    if reader.by_ref().take(limit).read_line(&mut line)? == 0 {
                        return Ok(());
                    }
                    forwarded(
                        read_forwarded(line.trim_end_matches('\n')).map_err(io::Error::other)?,
                    );
                }
            })();
            closing.close();
            read
        })
    })
}

/// Blocking, on the host: serves the panes' socket at `socket`, forwarding every call to
/// `calls` and answering it from `answers`, until the Mac hangs up. A stale socket of an
/// earlier relay is replaced; that relay ends when its own SSH command does.
pub fn serve(
    socket: &Path,
    answers: impl BufRead + Send + 'static,
    calls: impl Write,
) -> io::Result<()> {
    match std::fs::remove_file(socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    forward(socket, listen(socket)?, answers, calls)
}

fn forward(
    socket: &Path,
    incoming: async_channel::Receiver<Incoming>,
    answers: impl BufRead + Send + 'static,
    mut calls: impl Write,
) -> io::Result<()> {
    let pending: Arc<Mutex<HashMap<u64, Incoming>>> = Arc::default();
    let answered = pending.clone();
    let closing = incoming.clone();
    std::thread::Builder::new()
        .name("hive-relay-answers".into())
        .spawn(move || {
            answer(answers, &answered);
            // The Mac is gone: stop taking calls; dropping the pending ones answers them.
            closing.close();
            answered.lock().unwrap_or_else(|e| e.into_inner()).clear();
        })?;
    let mut next = 0u64;
    let result = loop {
        let Ok(call) = incoming.recv_blocking() else {
            break Ok(());
        };
        let mut waiting = pending.lock().unwrap_or_else(|e| e.into_inner());
        // A caller that hung up (a killed `hive agent wait`) frees its place.
        waiting.retain(|_, call| !call.is_abandoned());
        if waiting.len() >= MAX_PENDING {
            call.reply(Outcome::Error(ApiError::new(
                ErrorCode::Unavailable,
                "Too many calls from this host wait for Hive; try again shortly",
            )));
            continue;
        }
        next += 1;
        let mut line = match serde_json::to_vec(&Forwarded {
            id: next,
            call: call.call().clone(),
        }) {
            Ok(line) => line,
            Err(error) => break Err(io::Error::other(error)),
        };
        line.push(b'\n');
        waiting.insert(next, call);
        drop(waiting);
        if let Err(error) = calls.write_all(&line).and_then(|()| calls.flush()) {
            break Err(error);
        }
    };
    let _ = std::fs::remove_file(socket);
    result
}

/// Hands every answer line to its waiting call until `answers` ends.
fn answer(answers: impl BufRead, pending: &Mutex<HashMap<u64, Incoming>>) {
    for line in answers.lines() {
        let Ok(line) = line else {
            return;
        };
        let Ok(answer) = serde_json::from_str::<Answer>(&line) else {
            continue;
        };
        let call = pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&answer.id);
        if let Some(call) = call {
            call.reply(answer.outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, Response, call};
    use super::*;
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn scratch(name: &str) -> std::path::PathBuf {
        let directory =
            std::env::temp_dir().join(format!("hive-relay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    /// A relay on a fresh socket; the test plays the Mac on the returned streams.
    fn relay(name: &str) -> io::Result<(std::path::PathBuf, BufReader<UnixStream>, UnixStream)> {
        let socket = scratch(name).join("api-test");
        let (to_relay, relay_input) = UnixStream::pair()?;
        let (relay_output, from_relay) = UnixStream::pair()?;
        let incoming = listen(&socket)?;
        let path = socket.clone();
        std::thread::spawn(move || {
            forward(&path, incoming, BufReader::new(relay_input), relay_output).unwrap()
        });
        Ok((socket, BufReader::new(from_relay), to_relay))
    }

    #[test]
    fn relay_startup_reports_an_overlong_socket_path() {
        let error = relay(&"x".repeat(120)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    fn pane_call(socket: &Path, pane: &str) -> std::thread::JoinHandle<io::Result<Outcome>> {
        let (socket, pane) = (socket.to_owned(), pane.to_owned());
        std::thread::spawn(move || {
            let call_ = Call {
                from: None,
                pane: Some(pane),
                request: Request::List,
            };
            call(&socket, &call_, Duration::from_secs(10))
        })
    }

    fn forwarded(calls: &mut BufReader<UnixStream>) -> Forwarded {
        let mut line = String::new();
        calls.read_line(&mut line).unwrap();
        read_forwarded(line.trim_end()).unwrap()
    }

    fn send(mac: &mut UnixStream, id: u64, outcome: Outcome) {
        let mut line = serde_json::to_vec(&Answer { id, outcome }).unwrap();
        line.push(b'\n');
        mac.write_all(&line).unwrap();
    }

    fn done() -> Outcome {
        Outcome::Result(Response::Closed)
    }

    #[test]
    fn calls_reach_the_mac_with_their_pane_and_answers_find_their_caller_in_any_order() {
        let (socket, mut calls, mut mac) = relay("order").unwrap();
        let first = pane_call(&socket, "aa");
        let one = forwarded(&mut calls);
        let second = pane_call(&socket, "bb");
        let two = forwarded(&mut calls);
        assert_eq!(one.call.pane.as_deref(), Some("aa"));
        assert_eq!(two.call.pane.as_deref(), Some("bb"));
        send(
            &mut mac,
            two.id,
            Outcome::Error(ApiError::new(ErrorCode::NoAgent, "b")),
        );
        send(&mut mac, one.id, done());
        assert_eq!(first.join().unwrap().unwrap(), done());
        assert!(matches!(second.join().unwrap().unwrap(), Outcome::Error(e) if e.message == "b"));
    }

    #[test]
    fn the_mac_hanging_up_answers_waiting_calls_and_ends_the_relay() {
        let (socket, mut calls, mac) = relay("hangup").unwrap();
        let waiting = pane_call(&socket, "aa");
        forwarded(&mut calls);
        drop(mac);
        let outcome = waiting.join().unwrap().unwrap();
        assert!(matches!(outcome, Outcome::Error(e) if e.code == ErrorCode::Unavailable));
    }

    #[test]
    fn a_seventeenth_waiting_call_is_refused_and_junk_answers_are_ignored() {
        let (socket, mut calls, mut mac) = relay("limit").unwrap();
        let waiting: Vec<_> = (0..MAX_PENDING)
            .map(|_| {
                let call = pane_call(&socket, "aa");
                (call, forwarded(&mut calls).id)
            })
            .collect();
        let refused = pane_call(&socket, "aa").join().unwrap().unwrap();
        assert!(matches!(refused, Outcome::Error(e) if e.code == ErrorCode::Unavailable));
        mac.write_all(b"not json\n{\"id\":999,\"outcome\":{\"kind\":\"result\"}}\n")
            .unwrap();
        for (call, id) in waiting {
            send(&mut mac, id, done());
            assert_eq!(call.join().unwrap().unwrap(), done());
        }
    }

    #[test]
    fn a_relay_line_is_bounded_and_typed() {
        assert!(read_forwarded(&"x".repeat(MAX_CALL_LINE + 1)).is_err());
        assert!(read_forwarded("{}").is_err());
        let line = r#"{"id":3,"call":{"pane":"ab","request":{"method":"list"}}}"#;
        assert_eq!(
            read_forwarded(line).unwrap().call.pane.as_deref(),
            Some("ab")
        );
    }

    #[test]
    fn each_mac_profile_and_target_gets_its_own_short_endpoint() {
        let one = endpoint_name(Path::new("/Users/a/.hive"), "box");
        assert_eq!(one, endpoint_name(Path::new("/Users/a/.hive"), "box"));
        assert_ne!(one, endpoint_name(Path::new("/Users/a/.hive-dev"), "box"));
        assert_ne!(one, endpoint_name(Path::new("/Users/a/.hive"), "box2"));
        assert_eq!(one.len(), "api-".len() + 16);
    }
}

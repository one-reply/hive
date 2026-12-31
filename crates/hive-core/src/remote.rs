//! Files, transfers, change notifications and durable Linux jobs over the user's OpenSSH connection.
use crate::{command, files::FileError, host::Host};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

mod client;
mod install;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod pipelines;
pub mod pty;
pub mod transfer;
pub mod watch;
use crate::path_encoding as path;
mod protocol;
pub(crate) mod search;
mod service;
pub use client::definition;
pub(crate) use client::tree;
pub(crate) use client::{
    image, list_directory, list_files, mutate, paste, read, save, search_index,
};
#[cfg(feature = "desktop")]
pub(crate) use install::ensure as ensure_helper;
pub use install::prepare;
pub(crate) use protocol::Mutation;
use protocol::{Request, Response};
pub use service::{serve, serve_connected};

/// Wire compatibility, independent of the application release version.
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum encoded message, including base64 payloads.
pub const MESSAGE_LIMIT: usize = 32 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

/// A canonical remote directory and its directly browsable child directories.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Directory {
    /// Absolute directory selected on the remote machine.
    #[serde(with = "path")]
    pub path: PathBuf,
    /// Absolute paths; symlinks are not traversed by the picker.
    #[serde(with = "path::many")]
    pub children: Vec<PathBuf>,
}

/// An SSH, installation or wire failure. Mutations are never replayed automatically.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Transport or helper preparation failed.
    #[error("{0}")]
    Connection(String),
    /// A malformed, incompatible or oversized response.
    #[error("Invalid remote response: {0}")]
    Protocol(String),
    /// A remote filesystem operation failed.
    #[error(transparent)]
    File(#[from] FileError),
}

/// Resolve `~` or an absolute path on the host and list its child directories.
pub fn browse(
    host: &Host,
    directory: &Path,
    cancellation: &command::Cancellation,
) -> Result<Directory, Error> {
    match request_with(
        host,
        Request::Browse {
            path: directory.into(),
        },
        cancellation,
    )? {
        Response::Directory(directory) => Ok(directory),
        _ => Err(Error::Protocol("expected directory".into())),
    }
}

pub(crate) fn discard_versions(
    host: &Host,
    root: &Path,
    paths: &[String],
) -> Result<Vec<String>, Error> {
    let request = Request::DiscardVersions {
        root: root.into(),
        paths: paths.to_vec(),
    };
    match request_with(host, request, &command::Cancellation::default())? {
        Response::DiscardVersions(versions)
            if versions.len() == paths.len()
                && versions
                    .iter()
                    .all(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())) =>
        {
            Ok(versions)
        }
        _ => Err(Error::Protocol("invalid worktree fingerprints".into())),
    }
}

fn request_with(
    host: &Host,
    request: Request,
    cancellation: &command::Cancellation,
) -> Result<Response, Error> {
    host.validate()
        .map_err(|e| Error::Connection(e.to_string()))?;
    match request_once(host, &request, cancellation)? {
        Sent::Answered(response) => Ok(response),
        // The helper never ran, so even a mutation changed nothing: install it and send again.
        Sent::HelperMissing => {
            install::forget(host);
            match request_once(host, &request, cancellation)? {
                Sent::Answered(response) => Ok(response),
                Sent::HelperMissing => Err(transport_error(
                    host,
                    &request,
                    "the installed helper cannot be started".into(),
                )),
            }
        }
    }
}

/// How one attempt at a request went, when the helper was reached or found missing.
enum Sent {
    Answered(Response),
    HelperMissing,
}

fn helper_command(host: &Host) -> std::process::Command {
    let script = format!(
        "exec \"$HOME/.hive/bin/hive-remote-{}\"",
        env!("CARGO_PKG_VERSION")
    );
    host.command("sh", &["-c", &script], None)
}

fn request_once(
    host: &Host,
    request: &Request,
    cancellation: &command::Cancellation,
) -> Result<Sent, Error> {
    install::ensure(host, cancellation)?;
    let input = protocol::encode(request)?;
    let output = command::run(
        helper_command(host),
        &input,
        cancellation,
        TIMEOUT,
        MESSAGE_LIMIT + protocol::PREAMBLE_LIMIT + 32,
    )
    .map_err(|error| unfinished(host, request, &error))?;
    if install::helper_missing(output.code) {
        return Ok(Sent::HelperMissing);
    }
    if output.code != Some(0) {
        return Err(transport_error(
            host,
            request,
            String::from_utf8_lossy(&output.stderr).trim().into(),
        ));
    }
    let response: Result<Response, protocol::Failure> =
        protocol::decode_response(&output.stdout)
            .map_err(|error| transport_error(host, request, error.to_string()))?;
    let response = response.map_err(|failure| Error::File(failure.into_file_error(host)))?;
    if !protocol::accepts(request, &response) {
        return Err(transport_error(
            host,
            request,
            "unexpected or unsafe response".into(),
        ));
    }
    Ok(Sent::Answered(response))
}

/// A request whose `ssh` did not run to its end. One that never started was never sent, so
/// even a mutation leaves nothing on the host to inspect.
fn unfinished(host: &Host, request: &Request, error: &command::Error) -> Error {
    if error.never_started() {
        return Error::Connection(format!(
            "{host}: {error}. The request was not sent; nothing changed on the host."
        ));
    }
    transport_error(host, request, error.to_string())
}

fn transport_error(host: &Host, request: &Request, message: String) -> Error {
    let guidance = match request {
        #[cfg(any(feature = "desktop", feature = "remote-helper"))]
        Request::Pipeline(op) if op.mutation() => {
            "Outcome unknown. Reconnect and refresh the original pipeline run to inspect its checkpoint."
        }
        _ if request.is_mutation() => {
            "Outcome unknown. Refresh and inspect the remote files before retrying; nothing was retried."
        }
        _ => {
            "Check the connection. If authentication is needed, connect using ssh in a terminal first."
        }
    };
    Error::Connection(format!("{host}: {message}. {guidance}"))
}

fn file_error(host: &Host, path: &Path, error: Error) -> FileError {
    let source = match error {
        Error::File(error) => return error,
        // SSH and installer diagnostics already identify their target when appropriate.
        Error::Connection(message) => io::Error::other(message),
        error => io::Error::other(format!("{host}: {error}")),
    };
    FileError::Io {
        operation: "access remote file",
        path: path.into(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Host {
        Host::Ssh {
            target: "devbox".into(),
        }
    }

    fn delete() -> Request {
        Request::Mutate {
            root: "/srv/app".into(),
            path: "notes.txt".into(),
            mutation: Mutation::Delete,
        }
    }

    #[test]
    fn file_errors_display_the_ssh_target_once_without_debug_formatting() {
        let path = Path::new("/app/notes");
        let text = file_error(
            &host(),
            path,
            unfinished(&host(), &delete(), &command::Error::TimedOut),
        )
        .to_string();
        assert_eq!(text.matches("devbox").count(), 1);
        assert!(text.contains("/app/notes"));
        assert!(!text.contains("Ssh {"), "{text}");
    }

    #[test]
    fn a_mutation_whose_ssh_never_started_was_not_sent_and_has_no_unknown_outcome() {
        let missing = command::Error::Spawn(io::Error::from(io::ErrorKind::NotFound));
        for error in [missing, command::Error::CancelledBeforeStart] {
            let message = unfinished(&host(), &delete(), &error).to_string();
            assert!(!message.contains("Outcome unknown"), "{message}");
            assert!(message.contains("was not sent"), "{message}");
            assert!(message.contains("devbox"), "{message}");
        }
    }

    #[test]
    fn a_mutation_cut_short_after_ssh_started_still_has_an_unknown_outcome() {
        for error in [
            command::Error::Io(io::Error::from(io::ErrorKind::BrokenPipe)),
            command::Error::Cancelled,
            command::Error::TimedOut,
            command::Error::TooLarge(1),
        ] {
            let message = unfinished(&host(), &delete(), &error).to_string();
            assert!(message.contains("Outcome unknown"), "{message}");
        }
        // A read changed nothing either way: it is only told how to get through.
        let browse = Request::Browse {
            path: "/srv".into(),
        };
        let message = unfinished(&host(), &browse, &command::Error::TimedOut).to_string();
        assert!(!message.contains("Outcome unknown"), "{message}");
        assert!(message.contains("Check the connection"), "{message}");
    }
}

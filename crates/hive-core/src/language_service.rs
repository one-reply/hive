//! Installed language servers, with bounded JSON-RPC stdio and no UI/runtime dependency.
use crate::host::Host;
use std::path::PathBuf;

pub mod edits;
mod events;
mod input;
pub mod markdown;
mod paths;
pub mod position;
mod process;
#[cfg(test)]
mod tests;
mod wire;
mod worker;
pub mod workspace_edits;

/// Installs [`Family::install_command`] from `root` in the login environment of `host`, for
/// the user who asked to. Blocking; `cancel` stops it.
pub fn install(
    host: &Host,
    root: &std::path::Path,
    family: Family,
    cancel: &crate::command::Cancellation,
) -> Result<(), Error> {
    crate::installer::run(host, root, family.install_command(), cancel).map_err(|message| {
        Error::Install {
            host: host.clone(),
            family,
            message,
        }
    })
}

use lsp_types::{
    PublishDiagnosticsParams, ServerCapabilities, notification::Notification,
    request::Request as LspRequest,
};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI64, Ordering},
    mpsc,
};

/// Notifications relevant to document state; all payloads have been parsed at the boundary.
pub enum Event {
    /// The server has completed initialization and its capabilities are available.
    Ready(Box<ServerCapabilities>),
    /// A versioned diagnostics snapshot for a server-host file URI. Messages are bounded
    /// before Markdown sanitization on the worker and contain only web links; consumers
    /// must not truncate or otherwise transform that Markdown before rendering it.
    Diagnostics(PublishDiagnosticsParams),
    /// Process failure; one automatic restart may follow.
    Failed(Error),
}

enum Message {
    Request {
        id: i64,
        method: &'static str,
        params: Value,
        reply: async_channel::Sender<Result<Value, Error>>,
    },
    Notify {
        method: &'static str,
        params: Value,
    },
    Cancel(i64),
    Incoming(u8, Result<Option<wire::Incoming>, Error>),
}

struct Client {
    sender: mpsc::SyncSender<Message>,
    next_id: AtomicI64,
    stopped: Arc<AtomicBool>,
}
impl Drop for Client {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

/// A cloneable connection; dropping its last owner shuts down the owned process group.
#[derive(Clone)]
pub struct Session(Arc<Client>);

/// What the server of a [`Session::detached`] session would have received, oldest first.
#[cfg(any(test, feature = "test-support"))]
pub struct Outbox {
    receiver: mpsc::Receiver<Message>,
    stopped: Arc<AtomicBool>,
}

#[cfg(any(test, feature = "test-support"))]
impl Outbox {
    /// Whether the last client of this test server has been dropped.
    pub fn is_closed(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Receives the next request and sends a fixture as the server response.
    /// Returns its method and wire parameters so a test can verify the client contract.
    pub fn respond(&self, result: Value) -> Option<(&'static str, Value)> {
        let Message::Request {
            method,
            params,
            reply,
            ..
        } = self.receiver.try_recv().ok()?
        else {
            return None;
        };
        reply.try_send(Ok(result)).ok()?;
        Some((method, params))
    }

    /// Receive the next notification with its serialized parameters.
    pub fn notification(&self) -> Option<(&'static str, Value)> {
        let Message::Notify { method, params } = self.receiver.try_recv().ok()? else {
            return None;
        };
        Some((method, params))
    }

    /// The LSP method of the oldest message nobody took yet.
    pub fn take(&self) -> Option<&'static str> {
        match self.receiver.try_recv().ok()? {
            Message::Request { method, .. } | Message::Notify { method, .. } => Some(method),
            Message::Cancel(_) => Some("$/cancelRequest"),
            Message::Incoming(..) => None,
        }
    }
}

impl Session {
    /// A session without a server whose queue holds `capacity` messages until the test takes
    /// them from the [`Outbox`]: a full queue is then [`Error::Busy`] on demand.
    #[cfg(any(test, feature = "test-support"))]
    pub fn detached(capacity: usize) -> (Self, Outbox) {
        let (sender, receiver) = mpsc::sync_channel(capacity);
        let client = Client {
            sender,
            next_id: AtomicI64::new(1),
            stopped: Arc::new(AtomicBool::new(false)),
        };
        let outbox = Outbox {
            receiver,
            stopped: client.stopped.clone(),
        };
        (Self(Arc::new(client)), outbox)
    }

    /// Starts an installed server off-thread; no process work happens on the caller thread.
    pub fn start(
        host: Host,
        root: PathBuf,
        family: Family,
    ) -> (Self, async_channel::Receiver<Event>) {
        let (sender, receiver) = mpsc::sync_channel(32);
        let (events, incoming) = async_channel::bounded(16);
        let stopped = Arc::new(AtomicBool::new(false));
        let thread_sender = sender.clone();
        let thread_stopped = stopped.clone();
        let thread_events = events.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("hive-language-server".into())
            .spawn(move || {
                worker::run(
                    host,
                    root,
                    family,
                    thread_sender,
                    receiver,
                    thread_events,
                    thread_stopped,
                )
            })
        {
            let _ = events.try_send(Event::Failed(Error::Protocol(error.to_string())));
        }
        (
            Self(Arc::new(Client {
                sender,
                next_id: AtomicI64::new(1),
                stopped,
            })),
            incoming,
        )
    }

    /// Sends a typed LSP request with a bounded queue and cancellation on ticket drop.
    pub fn request<R: LspRequest>(&self, params: R::Params) -> Result<Request<R>, Error> {
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        if id <= 0 {
            return Err(Error::Unavailable("request id space exhausted"));
        }
        let params = serde_json::to_value(params).map_err(|e| Error::Protocol(e.to_string()))?;
        let (reply, receiver) = async_channel::bounded(1);
        self.0
            .sender
            .try_send(Message::Request {
                id,
                method: R::METHOD,
                params,
                reply,
            })
            .map_err(queue_error)?;
        Ok(Request {
            id,
            session: self.clone(),
            receiver,
            complete: false,
            marker: std::marker::PhantomData,
        })
    }

    /// Sends a typed synchronization notification. A full queue is [`Error::Busy`]: retry later.
    pub fn notify<N: Notification>(&self, params: N::Params) -> Result<(), Error> {
        let params = serde_json::to_value(params).map_err(|e| Error::Protocol(e.to_string()))?;
        self.0
            .sender
            .try_send(Message::Notify {
                method: N::METHOD,
                params,
            })
            .map_err(queue_error)
    }
}

/// A full queue is a healthy server that is behind; only a closed one has stopped.
fn queue_error(error: mpsc::TrySendError<Message>) -> Error {
    match error {
        mpsc::TrySendError::Full(_) => Error::Busy,
        mpsc::TrySendError::Disconnected(_) => Error::Unavailable("process stopped"),
    }
}

/// One response future; abandoning it asks the server to cancel the associated request.
pub struct Request<R: LspRequest> {
    id: i64,
    session: Session,
    receiver: async_channel::Receiver<Result<Value, Error>>,
    complete: bool,
    marker: std::marker::PhantomData<R>,
}
impl<R: LspRequest> Request<R> {
    /// Awaits and parses the response without blocking a runtime thread.
    pub async fn receive(mut self) -> Result<R::Result, Error> {
        let result = self
            .receiver
            .recv()
            .await
            .map_err(|_| Error::Unavailable("session ended"))?;
        self.complete = true;
        serde_json::from_value(result?).map_err(|e| Error::Protocol(e.to_string()))
    }
}
impl<R: LspRequest> Drop for Request<R> {
    fn drop(&mut self) {
        if !self.complete {
            let _ = self.session.0.sender.try_send(Message::Cancel(self.id));
        }
    }
}

/// Supported server families share a process across documents of one host/worktree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// typescript-language-server (JavaScript, JSX, TypeScript and TSX).
    TypeScript,
    /// rust-analyzer.
    Rust,
}

impl Family {
    /// Chooses a supported language family from the source extension.
    pub fn for_path(path: &std::path::Path) -> Option<Self> {
        match crate::files::lowercase_extension(path)?.as_str() {
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => Some(Self::TypeScript),
            "rs" => Some(Self::Rust),
            _ => None,
        }
    }

    /// The program Hive starts for this family, by the name a user installs it under.
    pub fn server(self) -> &'static str {
        match self {
            Self::TypeScript => "typescript-language-server",
            Self::Rust => "rust-analyzer",
        }
    }

    /// Where Hive looks for [`Self::server`].
    pub fn lookup(self) -> &'static str {
        match self {
            Self::TypeScript => "Hive looks in the worktree's node_modules/.bin, then on PATH.",
            Self::Rust => "Hive looks on PATH.",
        }
    }

    /// The shell command that installs [`Self::server`] where [`Self::lookup`] finds it, for
    /// every worktree of the host: a project's own `node_modules` is not Hive's to change.
    pub fn install_command(self) -> &'static str {
        match self {
            // TypeScript 7 is the native port without `lib/tsserver.js`, which
            // typescript-language-server needs; 6 is the last release that ships it.
            Self::TypeScript => "npm install --global typescript-language-server typescript@6",
            Self::Rust => "rustup component add rust-analyzer",
        }
    }

    /// The LSP document language identifier.
    pub fn language_id(path: &std::path::Path) -> &'static str {
        match crate::files::lowercase_extension(path).as_deref() {
            Some("jsx") => "javascriptreact",
            Some("tsx") => "typescriptreact",
            Some("js" | "mjs" | "cjs") => "javascript",
            Some("rs") => "rust",
            _ => "typescript",
        }
    }
}

/// A bounded protocol or server failure, suitable for an unavailable/retry UI.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    /// The subprocess failed or was disconnected.
    #[error("Language server on {host:?} in {root}: {message}")]
    Session {
        /// Host running the process.
        host: Host,
        /// Its worktree.
        root: PathBuf,
        /// Transport or process failure.
        message: String,
    },
    /// The shell found no server to run, or no program the server needs (a `node` script
    /// without `node`). Starting it again fails the same way until someone installs it.
    #[error("Cannot start {} on {host:?} in {root}: {output}", .family.server())]
    NotInstalled {
        /// Host whose login environment was searched.
        host: Host,
        /// The worktree the server was started in.
        root: PathBuf,
        /// The server that was asked for.
        family: Family,
        /// What the shell said it could not find.
        output: String,
    },
    /// Installing a missing server failed; the message ends with what the installer said.
    #[error("Installing {} on {host:?} failed: {message}", .family.server())]
    Install {
        /// Host the installer ran on.
        host: Host,
        /// The server it was asked to install.
        family: Family,
        /// Why it failed: a status and the installer's last lines.
        message: String,
    },
    /// Malformed or oversized input from the server.
    #[error("Invalid language-server message: {0}")]
    Protocol(String),
    /// Request was declined by the server.
    #[error("Language-server request failed ({code}): {message}")]
    Request {
        /// JSON-RPC error code.
        code: i64,
        /// Server explanation.
        message: String,
    },
    /// No ready process or a closed session.
    #[error("Language server unavailable: {0}")]
    Unavailable(&'static str),
    /// The bounded queue to a running server is full; the same message can be sent again.
    #[error("Language server is busy")]
    Busy,
    /// A request exceeded its deadline.
    #[error("Language-server request timed out")]
    TimedOut,
    /// A superseded request.
    #[error("Language-server request cancelled")]
    Cancelled,
}

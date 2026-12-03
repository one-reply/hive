use super::{
    Error, Event, Family, Message, position,
    process::Process,
    wire::{Id, Incoming},
};
use crate::host::Host;
use lsp_types::{
    ConfigurationParams, InitializeResult, PositionEncodingKind, PublishDiagnosticsParams,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

// Tests wait for a real deadline; the production value would make them minutes long.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 15 });
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(30);
const RESTART_RENEWED_AFTER: Duration = Duration::from_secs(10 * 60);
const DIAGNOSTIC_MESSAGE_CHARS: usize = 2048;
/// How soon input the pipe could not take is offered again. The queue gives no readiness
/// signal, and a server that was busy writing reads again once its output is drained.
const INPUT_RETRY: Duration = Duration::from_millis(25);
type Pending = BTreeMap<i64, (Instant, async_channel::Sender<Result<Value, Error>>)>;

pub(super) fn run(
    host: Host,
    root: PathBuf,
    family: Family,
    sender: SyncSender<Message>,
    receiver: Receiver<Message>,
    events: async_channel::Sender<Event>,
    stopped: Arc<AtomicBool>,
) {
    let physical = super::paths::physical_root(&host, &root);
    let mut generation: u8 = 0;
    let mut restart = Restart::default();
    loop {
        if stopped.load(Ordering::Acquire) {
            break;
        }
        let started = Instant::now();
        let result = Process::start(&host, &root, family, generation, sender.clone())
            .map_err(|error| (error, None, None))
            .and_then(|mut process| {
                serve(
                    &mut process,
                    &root,
                    &physical,
                    generation,
                    &receiver,
                    &events,
                    &stopped,
                )
                .map_err(|error| {
                    if matches!(error, Error::Cancelled) {
                        return (error, None, None);
                    }
                    // Waiting for its stderr to close first lets a shell that is exiting
                    // report its own status rather than the kill that `end` sends.
                    let output = process.startup_output();
                    (error, output, process.end())
                })
            });
        match result {
            Ok(()) | Err((Error::Cancelled, ..)) => break,
            Err((error, output, ended)) => {
                let error = stopped_server(&host, &root, family, error, output, ended);
                tracing::warn!(%error, generation, "language server stopped");
                let missing = matches!(error, Error::NotInstalled { .. });
                if super::events::send(&events, Event::Failed(error), &stopped).is_err()
                    || missing
                    || !restart.after(started.elapsed())
                {
                    break;
                }
                // Stamps the new process's output, so a late line of the old one is dropped.
                generation = generation.wrapping_add(1);
            }
        }
    }
}

/// Why the server of this session stopped, as the user is told. A program the shell could not
/// find, or a server that found no runtime it needs, is [`Error::NotInstalled`]; anything else
/// is a failure that a new process may not repeat.
fn stopped_server(
    host: &Host,
    root: &Path,
    family: Family,
    error: Error,
    output: Option<String>,
    ended: Option<ExitStatus>,
) -> Error {
    let not_installed = |output: String| Error::NotInstalled {
        host: host.clone(),
        root: root.into(),
        family,
        output,
    };
    if super::process::is_not_installed(ended) {
        return not_installed(
            output.unwrap_or_else(|| format!("{} was not found", family.server())),
        );
    }
    if let Some(message) = missing_runtime(family, &error) {
        return not_installed(message.to_owned());
    }
    let message = match output {
        Some(output) => format!("{family:?}: {error}: {output}"),
        None => format!("{family:?}: {error}"),
    };
    Error::Session {
        host: host.clone(),
        root: root.into(),
        message,
    }
}

/// The server's own words when it declined `initialize` because a runtime it loads is missing:
/// typescript-language-server without a `typescript` that ships `tsserver.js`. Only the
/// `initialize` reply ends a session with [`Error::Request`]; later replies go to their callers.
fn missing_runtime(family: Family, error: &Error) -> Option<&str> {
    match (family, error) {
        (Family::TypeScript, Error::Request { message, .. })
            if message.contains("Could not find a valid TypeScript installation") =>
        {
            Some(message)
        }
        _ => None,
    }
}

/// One automatic restart, for a server that fails while starting or soon after. One that ran
/// for [`RESTART_RENEWED_AFTER`] gets it back: its failure, such as a message it could not
/// frame hours into the session, is new, and the user did not ask to retry.
struct Restart {
    left: bool,
}

impl Default for Restart {
    fn default() -> Self {
        Self { left: true }
    }
}

impl Restart {
    /// Whether a server that stopped after running `ran_for` starts again.
    fn after(&mut self, ran_for: Duration) -> bool {
        if ran_for >= RESTART_RENEWED_AFTER {
            self.left = true;
        }
        std::mem::replace(&mut self.left, false)
    }
}

fn initialize(root: &Path, uri: &lsp_types::Uri) -> Value {
    json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "processId":null,"clientInfo":{"name":"Hive"},"rootUri":uri,
        "workspaceFolders":[{"uri":uri,"name":root.file_name().unwrap_or_default().to_string_lossy()}],
        "capabilities":{
            "general":{"positionEncodings":["utf-16"]},
            "workspace":{"configuration":true,"workspaceFolders":true,"applyEdit":false},
            "textDocument":{
                "synchronization":{"dynamicRegistration":false,"didSave":true},
                // rust-analyzer negotiates its resolver with a detail/documentation property
                // and separately checks additionalTextEdits before it offers import candidates.
                "completion":{"completionItem":{"snippetSupport":false,"insertReplaceSupport":false,"labelDetailsSupport":true,"resolveSupport":{"properties":["detail","additionalTextEdits"]}}},
                "signatureHelp":{"signatureInformation":{"parameterInformation":{"labelOffsetSupport":true},"activeParameterSupport":true}},
                "codeAction":{"codeActionLiteralSupport":{"codeActionKind":{"valueSet":["quickfix"]}},"dataSupport":true,"resolveSupport":{"properties":["edit"]}},
                "hover":{"contentFormat":["markdown","plaintext"]},
                "definition":{"linkSupport":true},"typeDefinition":{"linkSupport":true},
                "implementation":{"linkSupport":true},"references":{},
                "publishDiagnostics":{"versionSupport":true,"relatedInformation":true}
            }
        }
    }})
}

fn serve(
    process: &mut Process,
    root: &Path,
    physical: &Path,
    generation: u8,
    receiver: &Receiver<Message>,
    events: &async_channel::Sender<Event>,
    stopped: &AtomicBool,
) -> Result<(), Error> {
    let uri = position::uri(physical).ok_or_else(|| Error::Protocol("Invalid root URI".into()))?;
    process.write(&initialize(root, &uri))?;
    let mut ready = false;
    let initialize_deadline = Instant::now() + INITIALIZE_TIMEOUT;
    let mut pending = Pending::new();
    let result = (|| loop {
        if stopped.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        // Input the pipe could not take earlier goes out before anything new.
        process.flush()?;
        let now = Instant::now();
        let abandoned: Vec<_> = pending
            .iter()
            .filter_map(|(id, (_, reply))| reply.is_closed().then_some(*id))
            .collect();
        for id in abandoned {
            pending.remove(&id);
            cancel(process, id)?;
        }
        if !ready && now >= initialize_deadline {
            return Err(Error::TimedOut);
        }
        // A slow answer is not a dead server: restarting one that is still loading a large
        // project only makes it start over. Exit, a closed pipe or input the server stops
        // taking end a session.
        for id in expired(&pending, now) {
            if let Some((_, reply)) = pending.remove(&id) {
                let _ = reply.try_send(Err(Error::TimedOut));
            }
            cancel(process, id)?;
        }
        let wait = pending
            .values()
            .map(|(deadline, _)| deadline.saturating_duration_since(now))
            .min()
            .unwrap_or(Duration::from_secs(1))
            .min(Duration::from_secs(1));
        let wait = if process.has_pending_input() {
            wait.min(INPUT_RETRY)
        } else {
            wait
        };
        let message = match receiver.recv_timeout(wait) {
            Ok(message) => message,
            // Judged only after a wait with no message: output the server wrote while this
            // worker was busy elsewhere is still queued and counts as hearing from it.
            Err(RecvTimeoutError::Timeout) => {
                process.check_stalled()?;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return shutdown(process, receiver, generation),
        };
        match message {
            Message::Request {
                id,
                method,
                mut params,
                reply,
            } => {
                if !ready {
                    let _ = reply.try_send(Err(Error::Unavailable("initializing")));
                    continue;
                }
                if pending.len() >= 64 {
                    let _ = reply.try_send(Err(Error::Unavailable("too many requests")));
                    continue;
                }
                if reply.is_closed() {
                    continue;
                }
                super::paths::rebase(&mut params, root, physical);
                // A failing first write must deliver the transport error to this request too.
                pending.insert(id, (Instant::now() + REQUEST_TIMEOUT, reply));
                process.write(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
            }
            Message::Notify { method, mut params } if ready => {
                super::paths::rebase(&mut params, root, physical);
                process.write(&json!({"jsonrpc":"2.0","method":method,"params":params}))?
            }
            Message::Notify { .. } => {}
            Message::Cancel(id) => {
                if let Some((_, reply)) = pending.remove(&id) {
                    let _ = reply.try_send(Err(Error::Cancelled));
                    cancel(process, id)?;
                }
            }
            Message::Incoming(from, _) if from != generation => {}
            Message::Incoming(_, incoming) => {
                let incoming = incoming?.ok_or(Error::Unavailable(
                    "server closed stdout; check that the language server is installed",
                ))?;
                process.heard_from_server();
                match incoming {
                    Incoming::Response(Id::Number(0), result) if !ready => {
                        let initialized: InitializeResult = serde_json::from_value(result?)
                            .map_err(|e| Error::Protocol(e.to_string()))?;
                        if initialized
                            .capabilities
                            .position_encoding
                            .as_ref()
                            .is_some_and(|encoding| *encoding != PositionEncodingKind::UTF16)
                        {
                            return Err(Error::Protocol(
                                "Server selected unsupported position encoding".into(),
                            ));
                        }
                        process
                            .write(&json!({"jsonrpc":"2.0","method":"initialized","params":{}}))?;
                        ready = true;
                        super::events::send(
                            events,
                            Event::Ready(Box::new(initialized.capabilities)),
                            stopped,
                        )?;
                    }
                    Incoming::Response(Id::Number(id), result) => {
                        if let Some((_, reply)) = pending.remove(&id) {
                            let _ = reply.try_send(result.map(|mut value| {
                                super::paths::inbound(&mut value, physical, root);
                                value
                            }));
                        }
                    }
                    Incoming::Response(_, _) => {}
                    Incoming::Call {
                        id: Some(id),
                        method,
                        params,
                    } => server_request(process, id, &method, params, &uri)?,
                    Incoming::Call {
                        id: None,
                        method,
                        mut params,
                    } if method == "textDocument/publishDiagnostics" => {
                        super::paths::inbound(&mut params, physical, root);
                        match serde_json::from_value::<PublishDiagnosticsParams>(params) {
                            Ok(mut diagnostics) => {
                                // Parse Markdown once on this worker, never while applying it in UI.
                                for diagnostic in &mut diagnostics.diagnostics {
                                    if stopped.load(Ordering::Acquire) {
                                        return Err(Error::Cancelled);
                                    }
                                    let message: String = diagnostic
                                        .message
                                        .chars()
                                        .take(DIAGNOSTIC_MESSAGE_CHARS)
                                        .collect();
                                    diagnostic.message =
                                        super::markdown::restrict_links(&message).into_owned();
                                }
                                super::events::send(
                                    events,
                                    Event::Diagnostics(diagnostics),
                                    stopped,
                                )?
                            }
                            // One publication the client cannot type is not a dead server.
                            Err(error) => tracing::debug!(%error, "skipped unreadable diagnostics"),
                        }
                    }
                    Incoming::Call { .. } => {}
                    Incoming::Ignored(reason) => {
                        tracing::debug!(reason, "skipped a language-server message");
                    }
                }
            }
        }
    })();
    let result = if matches!(result, Err(Error::Cancelled)) {
        shutdown(process, receiver, generation)
    } else {
        result
    };
    for (_, (_, reply)) in pending {
        let _ = reply.try_send(Err(result
            .as_ref()
            .err()
            .cloned()
            .unwrap_or(Error::Cancelled)));
    }
    result
}

fn expired(pending: &Pending, now: Instant) -> Vec<i64> {
    pending
        .iter()
        .filter_map(|(id, (deadline, _))| (now >= *deadline).then_some(*id))
        .collect()
}
fn cancel(process: &mut Process, id: i64) -> Result<(), Error> {
    process.write(&json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":id}}))
}

fn server_request(
    process: &mut Process,
    id: Id,
    method: &str,
    params: Value,
    root: &lsp_types::Uri,
) -> Result<(), Error> {
    let result = match method {
        "workspace/configuration" => {
            let configuration: ConfigurationParams=serde_json::from_value(params).map_err(|e|Error::Protocol(e.to_string()))?;
            if configuration.items.len() > 256 {
                return process.write(&json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"Too many configuration sections"}}));
            }
            Value::Array(vec![Value::Null;configuration.items.len()])
        },
        "workspace/workspaceFolders"=>json!([{"uri":root,"name":"workspace"}]),
        "workspace/applyEdit"=>json!({"applied":false,"failureReason":"Hive does not apply server-initiated workspace edits"}),
        "window/showMessageRequest"=>Value::Null,
        _=>return process.write(&json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not supported"}})),
    };
    process.write(&json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn shutdown(
    process: &mut Process,
    receiver: &Receiver<Message>,
    generation: u8,
) -> Result<(), Error> {
    process.closing(&json!({"jsonrpc":"2.0","id":-1,"method":"shutdown","params":null}))?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Message::Incoming(from, Ok(Some(Incoming::Response(Id::Number(-1), _)))))
                if from == generation =>
            {
                break;
            }
            Ok(Message::Request { reply, .. }) => {
                let _ = reply.try_send(Err(Error::Cancelled));
            }
            Ok(_) => {}
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    process.closing(&json!({"jsonrpc":"2.0","method":"exit"}))?;
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Message::Incoming(from, Ok(None))) if from == generation => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advertises_both_rust_analyzer_autoimport_capabilities() {
        let root = Path::new("/project");
        let init = initialize(root, &position::uri(root).unwrap());
        let props = init.pointer("/params/capabilities/textDocument/completion/completionItem/resolveSupport/properties")
            .unwrap().as_array().unwrap();
        assert!(
            props
                .iter()
                .any(|property| property == "additionalTextEdits")
        );
        assert!(
            props
                .iter()
                .any(|property| property == "detail" || property == "documentation")
        );
    }

    #[test]
    fn deadlines_only_expire_requests_that_have_reached_their_limit() {
        let now = Instant::now();
        let (sender, _) = async_channel::bounded(1);
        let pending = Pending::from([
            (1, (now, sender.clone())),
            (2, (now + Duration::from_secs(1), sender)),
        ]);
        assert_eq!(expired(&pending, now), [1]);
    }

    #[test]
    fn only_a_program_the_shell_could_not_find_is_reported_as_not_installed() {
        use std::os::unix::process::ExitStatusExt;
        let stop = |ended: Option<ExitStatus>, output: Option<&str>| {
            stopped_server(
                &Host::Local,
                Path::new("/work"),
                Family::TypeScript,
                Error::Unavailable("server closed stdout"),
                output.map(Into::into),
                ended,
            )
        };
        // A wait status keeps the exit code in its second byte.
        let exited = |code: i32| Some(ExitStatus::from_raw(code << 8));
        let not_found = "sh: line 0: exec: typescript-language-server: not found";
        let Error::NotInstalled { output, .. } = stop(exited(127), Some(not_found)) else {
            panic!("status 127 is command not found");
        };
        assert_eq!(output, not_found);
        let Error::NotInstalled { output, .. } = stop(exited(127), None) else {
            panic!("a silent shell still found nothing");
        };
        assert_eq!(output, "typescript-language-server was not found");
        let killed = Some(ExitStatus::from_raw(9));
        for ended in [exited(1), killed, None] {
            let error = stop(ended, Some("panic"));
            assert!(
                matches!(&error, Error::Session { message, .. } if message.ends_with(": panic")),
                "{ended:?}: {error}"
            );
        }
    }

    #[test]
    fn a_typescript_server_without_typescript_is_reported_as_not_installed() {
        use std::os::unix::process::ExitStatusExt;
        // Captured from typescript-language-server 6.1.0 with only TypeScript 7 installed.
        let message = "Request initialize failed with message: Could not find a valid \
            TypeScript installation. Please ensure that the \"typescript\" dependency is \
            installed in the workspace or that a valid `tsserver.path` is specified. Exiting.";
        let stop = |family: Family, message: &str| {
            stopped_server(
                &Host::Local,
                Path::new("/work"),
                family,
                Error::Request {
                    code: -32603,
                    message: message.into(),
                },
                None,
                Some(ExitStatus::from_raw(1 << 8)),
            )
        };
        let Error::NotInstalled { family, output, .. } = stop(Family::TypeScript, message) else {
            panic!("a missing typescript is something to install");
        };
        assert_eq!((family, output.as_str()), (Family::TypeScript, message));
        for (family, message) in [
            (
                Family::TypeScript,
                "Request initialize failed with message: boom",
            ),
            (Family::Rust, message),
        ] {
            let error = stop(family, message);
            assert!(
                matches!(error, Error::Session { .. }),
                "{family:?}: {error}"
            );
        }
    }

    #[test]
    fn a_server_that_ran_long_before_failing_gets_its_restart_back() {
        let soon = Duration::from_secs(5);
        let mut restart = Restart::default();
        assert!(restart.after(soon), "the first failure restarts");
        assert!(!restart.after(soon), "a second early failure is final");
        assert!(restart.after(RESTART_RENEWED_AFTER));
        assert!(!restart.after(soon));
    }
}

use super::*;
use gpui_kit::component::input::Rope;
use hive_core::language_service::{self, Event, Family, Session, position};
use lsp_types::{
    notification::{DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument},
    *,
};
use std::collections::{HashMap, VecDeque};

pub(crate) use install::InstallOutcome;
use install::ServerInstall;

#[cfg(test)]
mod acceptance_tests;
mod diagnostics;
#[cfg(test)]
mod diagnostics_tests;
mod install;
#[cfg(test)]
mod missing_server_tests;
#[cfg(test)]
mod relocation_tests;
#[cfg(test)]
mod trust_tests;
#[cfg(test)]
mod unsent_tests;

/// How long a full queue to the server is given before documents send their text again.
const RESYNC_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

struct Synced {
    text: Rope,
    version: i32,
}

/// A notification about a whole document that a full queue refused. Unlike an edit, which the
/// next sync sends again as the full text, nothing else would ever repeat it: the server would
/// keep a closed document open, or never check a saved one.
enum Unsent {
    Close(Uri),
    Save {
        uri: Uri,
        path: PathBuf,
        text: Rope,
        include: bool,
    },
}

/// What language tools are doing for one document, or why they are not running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LanguageStatus {
    /// No language server handles this file type.
    Unsupported,
    /// Language tools are turned off in Settings → Editor.
    Disabled,
    Starting,
    Ready,
    /// The shell found no server to start; starting it again fails until it is installed.
    NotInstalled {
        family: Family,
        /// What the shell said it could not find.
        output: String,
        /// How the user's last install of it ended, if they asked for one.
        install: Option<InstallOutcome>,
    },
    /// The user asked to install the missing server, and its installer runs.
    Installing {
        family: Family,
    },
    /// The server stopped; the message says why.
    Failed(String),
}

/// What a document's session says about its server.
struct SessionState<'a> {
    error: Option<&'a language_service::Error>,
    ready: bool,
    install: &'a ServerInstall,
}

impl LanguageStatus {
    fn new(supported: bool, enabled: bool, session: Option<SessionState>) -> Self {
        let Some(session) = session else {
            return match () {
                () if !supported => Self::Unsupported,
                () if !enabled => Self::Disabled,
                // Attaching waits for the update that opened the tab or enabled the tools to end.
                () => Self::Starting,
            };
        };
        match session.error {
            Some(language_service::Error::NotInstalled { family, output, .. }) => {
                match session.install {
                    ServerInstall::Running { .. } => Self::Installing { family: *family },
                    ServerInstall::Idle | ServerInstall::Done(_) => Self::NotInstalled {
                        family: *family,
                        output: output.clone(),
                        install: session.install.outcome().cloned(),
                    },
                }
            }
            Some(error) => Self::Failed(error.to_string()),
            None if session.ready => Self::Ready,
            None => Self::Starting,
        }
    }
}

pub(crate) struct LanguageSession {
    pub host: hive_core::host::Host,
    pub root: PathBuf,
    pub family: Family,
    pub capabilities: Option<ServerCapabilities>,
    pub error: Option<language_service::Error>,
    pub diagnostics: HashMap<String, diagnostics::Publication>,
    diagnostics_limited: bool,
    client: Session,
    generation: u64,
    // A reopened URI must not accept responses for its previous didOpen on this server.
    last_version: i32,
    documents: HashMap<Uri, Synced>,
    /// Oldest first; sent before anything newer, so the server sees the editor's order.
    unsent: VecDeque<Unsent>,
    /// The user's install of a missing server; a server that starts clears what it left.
    install: ServerInstall,
    _events: Option<Task<()>>,
    _resync: Option<Task<()>>,
}

impl LanguageSession {
    pub(super) fn symbol_client(&self) -> Option<Session> {
        self.capabilities
            .as_ref()?
            .workspace_symbol_provider
            .as_ref()
            .filter(|provider| !matches!(provider, lsp_types::OneOf::Left(false)))
            .map(|_| self.client.clone())
    }

    fn saved(&mut self, uri: Uri, path: &std::path::Path, text: &Rope, cx: &mut Context<Self>) {
        let save = self
            .capabilities
            .as_ref()
            .and_then(|caps| caps.text_document_sync.as_ref())
            .and_then(|sync| match sync {
                TextDocumentSyncCapability::Options(options) => options.save.as_ref(),
                _ => None,
            });
        let include = match save {
            Some(TextDocumentSyncSaveOptions::Supported(true)) => false,
            Some(TextDocumentSyncSaveOptions::SaveOptions(options)) => {
                options.include_text.unwrap_or(false)
            }
            _ => return,
        };
        self.unsent.push_back(Unsent::Save {
            uri,
            path: path.into(),
            text: text.clone(),
            include,
        });
        self.send_unsent(cx);
    }

    /// Sends what a full queue refused earlier, oldest first; stops at the first refusal.
    fn flush_unsent(&mut self) -> Result<(), language_service::Error> {
        while let Some(unsent) = self.unsent.pop_front() {
            if let Err(error) = self.send_notification(&unsent) {
                self.unsent.push_front(unsent);
                return Err(error);
            }
        }
        Ok(())
    }

    fn send_notification(&mut self, unsent: &Unsent) -> Result<(), language_service::Error> {
        match unsent {
            Unsent::Close(uri) => {
                if self.documents.contains_key(uri) {
                    self.client
                        .notify::<DidCloseTextDocument>(DidCloseTextDocumentParams {
                            text_document: TextDocumentIdentifier { uri: uri.clone() },
                        })?;
                    self.documents.remove(uri);
                    self.diagnostics.remove(uri.as_str());
                }
                Ok(())
            }
            Unsent::Save {
                uri,
                path,
                text,
                include,
            } => {
                // A fast save can beat the edit debounce. If didSave is refused,
                // the next attempt recognizes the text it already synchronized.
                if synchronizes_buffers(
                    self.capabilities
                        .as_ref()
                        .and_then(|c| c.text_document_sync.as_ref()),
                ) {
                    self.sync_text(uri.clone(), path, text)?;
                }
                self.client
                    .notify::<lsp_types::notification::DidSaveTextDocument>(
                        DidSaveTextDocumentParams {
                            text_document: TextDocumentIdentifier { uri: uri.clone() },
                            text: include.then(|| text.to_string()),
                        },
                    )
            }
        }
    }

    /// A busy server gets the rest after [`RESYNC_DELAY`]; a stopped one needs none of it,
    /// since a new process starts with nothing open.
    fn send_unsent(&mut self, cx: &mut Context<Self>) {
        match self.flush_unsent() {
            Ok(()) => {}
            Err(language_service::Error::Busy) => self.resync_later(cx),
            Err(error) => {
                tracing::debug!(%error, "language document notification failed");
                self.unsent.clear();
            }
        }
    }
    fn new(
        host: hive_core::host::Host,
        root: PathBuf,
        family: Family,
        cx: &mut Context<Self>,
    ) -> Self {
        let (client, events) = Session::start(host.clone(), root.clone(), family);
        let mut this = Self {
            host,
            root,
            family,
            capabilities: None,
            error: None,
            diagnostics: HashMap::new(),
            diagnostics_limited: false,
            client,
            generation: 0,
            last_version: 0,
            documents: HashMap::new(),
            unsent: VecDeque::new(),
            install: ServerInstall::Idle,
            _events: None,
            _resync: None,
        };
        this.listen(events, cx);
        this
    }

    fn listen(&mut self, events: async_channel::Receiver<Event>, cx: &mut Context<Self>) {
        self._events = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| {
                        match event {
                            Event::Ready(capabilities) => {
                                this.capabilities = Some(*capabilities);
                                this.error = None;
                                this.install.forget_outcome();
                                this.reset_sync_state();
                            }
                            Event::Failed(error) => {
                                this.capabilities = None;
                                this.error = Some(error);
                                this.reset_sync_state();
                            }
                            Event::Diagnostics(params) => {
                                this.receive_diagnostics(params);
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.capabilities = None;
                this.reset_sync_state();
                if this.error.is_none() {
                    this.error = Some(language_service::Error::Unavailable(
                        "stopped; retry to reconnect",
                    ));
                }
                cx.notify();
            });
        }));
    }

    /// The queue to a healthy server was full. Documents observe the session, so one delayed
    /// notification makes each of them send its unsynced text again, after what the session
    /// itself still owes the server.
    fn resync_later(&mut self, cx: &mut Context<Self>) {
        self._resync = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESYNC_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.send_unsent(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) {
        let (client, events) = Session::start(self.host.clone(), self.root.clone(), self.family);
        self.client = client;
        self.capabilities = None;
        self.error = None;
        self.reset_sync_state();
        self.listen(events, cx);
        cx.notify();
    }

    pub(super) fn document_version(&self, uri: &Uri) -> Option<i32> {
        self.documents.get(uri).map(|document| document.version)
    }

    pub(super) fn synchronized_revision(&self, uri: &Uri) -> Option<(u64, i32)> {
        self.capabilities.as_ref()?;
        Some((self.generation, self.document_version(uri)?))
    }

    pub(super) fn synchronized_client(&self, uri: &Uri, text: &Rope) -> Option<Session> {
        (self.documents.get(uri)?.text == *text).then(|| self.client.clone())
    }

    fn reset_sync_state(&mut self) {
        // A replacement server starts a new sequence of document versions.
        self.generation = self.generation.wrapping_add(1);
        self.last_version = 0;
        self.documents.clear();
        self.unsent.clear();
        self.diagnostics.clear();
        self.diagnostics_limited = false;
    }

    pub(super) fn sync(
        &mut self,
        uri: Uri,
        path: &std::path::Path,
        text: &Rope,
    ) -> Result<Session, language_service::Error> {
        let capabilities =
            self.capabilities
                .as_ref()
                .ok_or(language_service::Error::Unavailable(
                    "initializing or stopped",
                ))?;
        if !synchronizes_buffers(capabilities.text_document_sync.as_ref()) {
            return Err(language_service::Error::Unavailable(
                "server does not synchronize buffers",
            ));
        }
        // A document closed and opened again must reach the server in that order.
        self.flush_unsent()?;
        self.sync_text(uri, path, text)?;
        Ok(self.client.clone())
    }

    fn sync_text(
        &mut self,
        uri: Uri,
        path: &std::path::Path,
        text: &Rope,
    ) -> Result<(), language_service::Error> {
        let previous = self.documents.get(&uri);
        if previous.is_some_and(|previous| previous.text == *text) {
            return Ok(());
        }
        let version =
            self.last_version
                .checked_add(1)
                .ok_or(language_service::Error::Unavailable(
                    "document version exhausted; retry",
                ))?;
        if previous.is_some() {
            self.client
                .notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier {
                        uri: uri.clone(),
                        version,
                    },
                    content_changes: vec![TextDocumentContentChangeEvent {
                        range: None,
                        range_length: None,
                        text: text.to_string(),
                    }],
                })?;
        } else {
            self.client
                .notify::<DidOpenTextDocument>(DidOpenTextDocumentParams {
                    text_document: TextDocumentItem {
                        uri: uri.clone(),
                        language_id: Family::language_id(path).into(),
                        version,
                        text: text.to_string(),
                    },
                })?;
            if let Some(publication) = self.diagnostics.get_mut(uri.as_str()) {
                publication.opened(text);
            }
        }
        self.documents.insert(
            uri,
            Synced {
                text: text.clone(),
                version,
            },
        );
        self.last_version = version;
        Ok(())
    }

    pub(super) fn close(&mut self, uri: &Uri, cx: &mut Context<Self>) {
        self.diagnostics.remove(uri.as_str());
        self.unsent.push_back(Unsent::Close(uri.clone()));
        self.send_unsent(cx);
    }
}

impl Documents {
    fn language_tools_enabled(&self, cx: &App) -> bool {
        self.store.read(cx).state.settings.files.language_tools
    }

    /// Connects a document to its worktree's language server, starting one when needed.
    /// A server runs programs the worktree controls, so nothing starts while language tools
    /// are off in settings.
    pub(super) fn attach_language(&mut self, document: &Entity<Document>, cx: &mut Context<Self>) {
        let (target, path) = {
            let d = document.read(cx);
            if !d.is_open() || d.language.is_some() || !self.language_tools_enabled(cx) {
                return;
            }
            (d.target.clone(), d.path.clone())
        };
        let Some(family) = Family::for_path(&path) else {
            return;
        };
        self.language_sessions
            .retain(|(_, _, _, session)| session.upgrade().is_some());
        let session = self
            .language_sessions
            .iter()
            .find(|(host, root, kind, _)| {
                *host == target.host && *root == target.path && *kind == family
            })
            .and_then(|(_, _, _, session)| session.upgrade())
            .unwrap_or_else(|| {
                let session = cx.new(|cx| {
                    LanguageSession::new(target.host.clone(), target.path.clone(), family, cx)
                });
                self.language_sessions.push((
                    target.host.clone(),
                    target.path.clone(),
                    family,
                    session.downgrade(),
                ));
                session
            });
        document.update(cx, |document, cx| document.attach_language(session, cx));
    }

    /// Settings changed: once language tools are on, kept tabs start their servers; once
    /// they are off, every document lets go of its session, which stops the server.
    pub(super) fn apply_language_tools(&mut self, cx: &mut Context<Self>) {
        let enabled = self.language_tools_enabled(cx);
        if self.language_tools == enabled {
            return;
        }
        self.language_tools = enabled;
        let open: Vec<_> = self.open.iter().filter_map(WeakEntity::upgrade).collect();
        for document in open {
            if enabled {
                self.attach_language(&document, cx);
            } else {
                document.update(cx, |document, cx| document.detach_language(cx));
            }
            // The editor's tools button and Format follow the setting even for a tab whose
            // server did not change (a file type no server handles).
            document.update(cx, |doc, cx| {
                doc.refresh_packages(cx);
                cx.notify()
            });
        }
    }
}

impl Document {
    pub(crate) fn language_status(&self, cx: &App) -> LanguageStatus {
        let session = self.language.as_ref().map(|session| {
            let session = session.read(cx);
            SessionState {
                error: session.error.as_ref(),
                ready: session.capabilities.is_some(),
                install: &session.install,
            }
        });
        LanguageStatus::new(
            Family::for_path(&self.path).is_some(),
            self.runs_language_tools(cx),
            session,
        )
    }

    pub(super) fn language_saved(&mut self, text: &Rope, cx: &mut Context<Self>) {
        if let Some(session) = &self.language
            && let Some(uri) = position::uri(&self.target.path.join(&self.path))
        {
            session.update(cx, |session, cx| session.saved(uri, &self.path, text, cx));
            if self.dirty {
                // Typing may already have reached the server during a slow write.
                self.sync_language(cx);
            }
        }
    }

    pub(super) fn reset_language(&mut self, cx: &mut Context<Self>) {
        self.detach_language(cx);
        self.request_language(cx);
    }

    /// Drops this document's session; the last document to do so stops the server.
    pub(super) fn detach_language(&mut self, cx: &mut Context<Self>) {
        self.import_menu = None;
        self.close_language(cx);
        self._language_subscription = None;
        self._language_sync = None;
        self.language = None;
        self.diagnostics.clear();
        self.editor.update(cx, |editor, cx| {
            if let Some(diagnostics) = editor.diagnostics_mut() {
                diagnostics.clear();
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Asks the registry to attach this document once the current update has ended; the
    /// registry decides whether a server may start.
    pub(super) fn request_language(&self, cx: &mut Context<Self>) {
        let (registry, document) = (self.registry.clone(), cx.entity());
        cx.defer(move |cx| {
            // Gone only while the app quits, when no server should start anyway.
            let _ = registry.update(cx, |documents, cx| documents.attach_language(&document, cx));
        });
    }

    fn attach_language(&mut self, session: Entity<LanguageSession>, cx: &mut Context<Self>) {
        self._language_subscription = Some(cx.observe(&session, |this, _, cx| {
            this.sync_language(cx);
            cx.notify();
        }));
        self.language = Some(session);
        self.sync_language(cx);
        cx.notify();
    }

    pub(super) fn schedule_language(&mut self, cx: &mut Context<Self>) {
        self.diagnostics.clear();
        self.editor.update(cx, |editor, cx| {
            if let Some(diagnostics) = editor.diagnostics_mut() {
                diagnostics.clear();
            }
            cx.notify();
        });
        self._language_sync = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.sync_language(cx);
            });
        }));
    }

    pub(super) fn sync_language(&mut self, cx: &mut Context<Self>) {
        // Not `loading`: it is also set by every disk poll, and a debounced sync that fires
        // during one would be dropped with nothing to send it again.
        if self.base.is_none() || self.path_busy {
            return;
        }
        let text = self.editor.read(cx).text().clone();
        let _ = self.language_client(&text, cx);
        // A session can already hold diagnostics before this buffer first synchronizes.
        self.apply_diagnostics(cx);
    }

    pub(super) fn language_client(&self, text: &Rope, cx: &mut App) -> Option<(Session, Uri)> {
        let session = self.language.as_ref()?;
        if Family::for_path(&self.path) != Some(session.read(cx).family) {
            return None;
        }
        let uri = position::uri(&self.target.path.join(&self.path))?;
        session.read(cx).capabilities.as_ref()?;
        let client = session.update(cx, |session, cx| {
            match session.sync(uri.clone(), &self.path, text) {
                Ok(client) => Some(client),
                Err(language_service::Error::Busy) => {
                    session.resync_later(cx);
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, "language buffer synchronization failed");
                    session.error = Some(error);
                    session.capabilities = None;
                    session.diagnostics.clear();
                    cx.notify();
                    None
                }
            }
        })?;
        Some((client, uri))
    }

    fn apply_diagnostics(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text().clone();
        let uri = position::uri(&self.target.path.join(&self.path));
        let diagnostics = self
            .language
            .as_ref()
            .zip(uri.as_ref())
            .map(|(session, uri)| session.read(cx).current_diagnostics(uri, &text))
            .unwrap_or_default();
        if self.diagnostics == diagnostics {
            return;
        }
        let converted = diagnostics::for_editor(&text.to_string(), &diagnostics);
        self.diagnostics = diagnostics;
        self.editor.update(cx, |editor, cx| {
            if let Some(diagnostics) = editor.diagnostics_mut() {
                diagnostics.clear();
                diagnostics.extend(converted);
            }
            cx.notify();
        });
    }

    pub(super) fn close_language(&self, cx: &mut App) {
        if let Some(session) = &self.language
            && let Some(uri) = position::uri(&self.target.path.join(&self.path))
        {
            session.update(cx, |session, cx| session.close(&uri, cx));
        }
    }
}

fn synchronizes_buffers(sync: Option<&TextDocumentSyncCapability>) -> bool {
    match sync {
        Some(TextDocumentSyncCapability::Kind(kind)) => *kind != TextDocumentSyncKind::NONE,
        Some(TextDocumentSyncCapability::Options(options)) => {
            options.open_close == Some(true)
                && options
                    .change
                    .is_some_and(|kind| kind != TextDocumentSyncKind::NONE)
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Family, InstallOutcome, LanguageStatus, ServerInstall, SessionState, language_service,
        synchronizes_buffers,
    };
    use lsp_types::{
        TextDocumentSyncCapability as Sync, TextDocumentSyncKind as Kind, TextDocumentSyncOptions,
    };
    #[test]
    fn only_servers_that_receive_unsaved_buffers_enable_language_features() {
        assert!(!synchronizes_buffers(None));
        assert!(!synchronizes_buffers(Some(&Sync::Kind(Kind::NONE))));
        assert!(synchronizes_buffers(Some(&Sync::Kind(Kind::FULL))));
        let mut options = TextDocumentSyncOptions {
            change: Some(Kind::INCREMENTAL),
            ..Default::default()
        };
        assert!(!synchronizes_buffers(Some(&Sync::Options(options.clone()))));
        options.open_close = Some(true);
        assert!(synchronizes_buffers(Some(&Sync::Options(options))));
    }

    #[test]
    fn language_status_explains_why_no_server_runs_before_reporting_one() {
        use LanguageStatus::*;
        assert_eq!(LanguageStatus::new(false, true, None), Unsupported);
        assert_eq!(LanguageStatus::new(false, false, None), Unsupported);
        assert_eq!(LanguageStatus::new(true, false, None), Disabled);
        assert_eq!(LanguageStatus::new(true, true, None), Starting);
        let idle = ServerInstall::Idle;
        let session = |error, ready, install| {
            LanguageStatus::new(
                true,
                true,
                Some(SessionState {
                    error,
                    ready,
                    install,
                }),
            )
        };
        assert_eq!(session(None, false, &idle), Starting);
        assert_eq!(session(None, true, &idle), Ready);
        let gone = language_service::Error::Unavailable("gone");
        assert_eq!(
            session(Some(&gone), true, &idle),
            Failed("Language server unavailable: gone".into())
        );
    }

    #[test]
    fn a_missing_server_reports_its_install_while_it_runs_and_after_it_ends() {
        use LanguageStatus::*;
        let missing = language_service::Error::NotInstalled {
            host: hive_core::host::Host::Local,
            root: "/work".into(),
            family: Family::TypeScript,
            output: "exec: typescript-language-server: not found".into(),
        };
        let status = |install: &ServerInstall| {
            LanguageStatus::new(
                true,
                true,
                Some(SessionState {
                    error: Some(&missing),
                    ready: false,
                    install,
                }),
            )
        };
        let not_installed = |install| NotInstalled {
            family: Family::TypeScript,
            output: "exec: typescript-language-server: not found".into(),
            install,
        };
        assert_eq!(status(&ServerInstall::Idle), not_installed(None));
        assert_eq!(
            status(&ServerInstall::Running {
                _installer: gpui_kit::Task::ready(()),
            }),
            Installing {
                family: Family::TypeScript
            }
        );
        let failed = InstallOutcome::Failed("exit status 243: EACCES".into());
        assert_eq!(
            status(&ServerInstall::Done(failed.clone())),
            not_installed(Some(failed))
        );
        assert_eq!(
            status(&ServerInstall::Done(InstallOutcome::Finished)),
            not_installed(Some(InstallOutcome::Finished))
        );
    }
}

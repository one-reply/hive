use super::*;
use super::editing::Indentation;
use crate::state::documents::InstallOutcome;
use hive_core::formatting::{Failure, Formatter};
use gpui_kit::component::input::Rope;
use hive_core::language_service::{self, Family, edits};
use lsp_types::{
    DocumentFormattingParams, FormattingOptions, OneOf, ServerCapabilities, TextDocumentIdentifier,
    TextEdit, request,
};

const FORMAT_DISABLED: &str =
    "Formatting is off: language tools are disabled in Settings → Editor.";

/// What Hive knows about the formatter a document needs.
#[derive(Default)]
pub(crate) enum FormatterSetup {
    /// Nothing is known to be missing.
    #[default]
    Available,
    /// The shell found no formatter: formatting fails the same way until it is installed.
    Missing {
        formatter: Formatter,
        /// What the shell said it could not find.
        output: String,
        /// How the user's last install of it ended.
        install: Option<InstallOutcome>,
    },
    /// The user asked to install it, and its installer runs; dropping the task stops it.
    Installing {
        formatter: Formatter,
        output: String,
        _installer: Task<()>,
    },
}

/// Why formatting produced no text.
enum FormatError {
    /// The installed formatter failed; it may be missing.
    Formatter(hive_core::formatting::Error),
    /// The language server failed or answered with edits that do not fit the document.
    Server(String),
}

impl Document {
    /// Whether Format has something to run: an installed formatter for the file's language,
    /// or else the language server, once it has said it formats documents.
    pub(crate) fn can_format(&self, cx: &App) -> bool {
        hive_core::formatting::supported(&self.path) || self.formats_with_server(cx)
    }

    /// The language server formats only files no installed formatter handles: Prettier and
    /// rustfmt follow the worktree's own configuration, which a server does not read.
    fn formats_with_server(&self, cx: &App) -> bool {
        if hive_core::formatting::supported(&self.path) {
            return false;
        }
        self.language.as_ref().is_some_and(|session| {
            let session = session.read(cx);
            Family::for_path(&self.path) == Some(session.family)
                && session.capabilities.as_ref().is_some_and(formats_documents)
        })
    }

    pub(crate) fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading
            || self.path_busy
            || self.base.is_none()
            || !self.can_format(cx)
            || matches!(self.formatter_setup, FormatterSetup::Installing { .. })
        {
            return;
        }
        // Prettier comes from `node_modules`, cargo and rustfmt follow `rust-toolchain.toml`:
        // formatting runs what the worktree chooses, exactly like a language server.
        if !self.runs_language_tools(cx) {
            self.format_error = Some(FORMAT_DISABLED.into());
            cx.notify();
            return;
        }
        let target = self.target.clone();
        let path = self.path.clone();
        let text = self.editor.read(cx).text().clone();
        let revision = self.revision;
        let server = if self.formats_with_server(cx) {
            match self.server_formatting(&text, cx) {
                Some(request) => Some(request),
                None => {
                    self.format_error = Some(SERVER_NOT_READY.into());
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        self.formatting = true;
        self.format_error = None;
        self._format = Some(cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let result = match server {
                Some(request) => server_formatted(request, text.to_string(), executor).await,
                None => {
                    let (work_target, work_path, work_text) = (target.clone(), path.clone(), text.clone());
                    crate::state::file_io::run(executor, move |cancellation| {
                        hive_core::formatting::format(&work_target.host, &work_target.path, &work_path, &work_text.to_string(), cancellation)
                    }).await.map_err(FormatError::Formatter)
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.formatting = false;
                if !accepts(revision, this.revision, &target, &this.target, &path, &this.path)
                    || this.editor.read(cx).text() != &text || this.path_busy {
                    this.format_error = Some("Formatting was not applied because the document changed. Run Format again.".into());
                    cx.notify(); return;
                }
                match result {
                    Ok(formatted) => {
                        this.formatter_setup = FormatterSetup::Available;
                        if formatted != text {
                            this.replace_preserving_view(formatted, window, cx);
                        }
                    }
                    Err(FormatError::Formatter(error)) => {
                        tracing::warn!(%error, "formatting failed");
                        this.format_error = Some(this.format_failed(&error));
                    }
                    Err(FormatError::Server(error)) => {
                        tracing::warn!(%error, "language server formatting failed");
                        this.format_error = Some(format!("The language server could not format this file: {error}"));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Document {
    /// Sends `textDocument/formatting` for `text`, synchronized first; `None` while the
    /// server cannot take it yet.
    fn server_formatting(
        &self,
        text: &Rope,
        cx: &mut App,
    ) -> Option<language_service::Request<request::Formatting>> {
        let (client, uri) = self.language_client(text, cx)?;
        let params = DocumentFormattingParams {
            text_document: TextDocumentIdentifier::new(uri),
            options: formatting_options(self.indentation),
            work_done_progress_params: Default::default(),
        };
        client
            .request::<request::Formatting>(params)
            .inspect_err(|error| tracing::warn!(%error, "formatting request not sent"))
            .ok()
    }

    /// Remembers a formatter the shell could not find, and says what failed.
    fn format_failed(&mut self, error: &hive_core::formatting::Error) -> String {
        let Failure::NotInstalled { formatter, output } = error.failure() else {
            return error.to_string();
        };
        // Still missing: what the user's last install of it ended with still holds.
        let install = match std::mem::take(&mut self.formatter_setup) {
            FormatterSetup::Missing {
                formatter: last,
                install,
                ..
            } if last == *formatter => install,
            _ => None,
        };
        self.formatter_setup = FormatterSetup::Missing {
            formatter: *formatter,
            output: output.clone(),
            install,
        };
        format!(
            "{} is not installed. {} Install it from the status bar.",
            formatter.name(),
            formatter.lookup()
        )
    }

    /// Installs the missing formatter in the host's login environment, then formats again.
    pub(crate) fn install_formatter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let FormatterSetup::Missing {
            formatter, output, ..
        } = &self.formatter_setup
        else {
            return;
        };
        let (formatter, output) = (*formatter, output.clone());
        let (host, root) = (self.target.host.clone(), self.target.path.clone());
        let installer = cx.spawn_in(window, async move |this, cx| {
            let result = crate::state::file_io::run(cx.background_executor().clone(), {
                move |cancel| hive_core::formatting::install(&host, &root, formatter, cancel)
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.formatter_installed(result, window, cx)
            });
        });
        self.formatter_setup = FormatterSetup::Installing {
            formatter,
            output,
            _installer: installer,
        };
        self.format_error = None;
        cx.notify();
    }

    /// Where the installer's result lands; tests call it in place of a real installer.
    pub(in crate::state::documents) fn formatter_installed(
        &mut self,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let FormatterSetup::Installing {
            formatter, output, ..
        } = std::mem::take(&mut self.formatter_setup)
        else {
            return;
        };
        let install = match result {
            Ok(()) => InstallOutcome::Finished,
            Err(reason) => {
                tracing::warn!(%reason, "formatter install failed");
                InstallOutcome::Failed(reason)
            }
        };
        let finished = install == InstallOutcome::Finished;
        // Kept until a format succeeds: a formatter still not found says it was installed.
        self.formatter_setup = FormatterSetup::Missing {
            formatter,
            output,
            install: Some(install),
        };
        if finished {
            self.format(window, cx);
        }
        cx.notify();
    }
}

const SERVER_NOT_READY: &str =
    "The language server is not ready to format this file yet. Try again in a moment.";

/// The server's edits applied to the text they were computed for.
async fn server_formatted(
    request: language_service::Request<request::Formatting>,
    text: String,
    executor: BackgroundExecutor,
) -> Result<String, FormatError> {
    let failed = |message: String| FormatError::Server(message);
    let edits: Vec<TextEdit> = request
        .receive()
        .await
        .map_err(|error| failed(error.to_string()))?
        .unwrap_or_default();
    executor
        .spawn(async move { edits::apply(&text, &edits) })
        .await
        .ok_or_else(|| failed("its edits do not fit the document".into()))
}

/// Whether the server answers `textDocument/formatting`.
fn formats_documents(capabilities: &ServerCapabilities) -> bool {
    capabilities
        .document_formatting_provider
        .as_ref()
        .is_some_and(|provider| !matches!(provider, OneOf::Left(false)))
}

/// The document's own indentation, so the server keeps the style the file already uses.
fn formatting_options(indentation: Indentation) -> FormattingOptions {
    let tab_size = indentation.tab_size();
    FormattingOptions {
        tab_size: u32::try_from(tab_size.tab_size).unwrap_or(4),
        insert_spaces: !tab_size.hard_tabs,
        ..Default::default()
    }
}

fn accepts(
    revision: u64,
    current: u64,
    target: &Target,
    current_target: &Target,
    path: &std::path::Path,
    current_path: &std::path::Path,
) -> bool {
    revision == current && target == current_target && path == current_path
}

#[cfg(test)]
mod tests {
    use super::{Indentation, accepts, formats_documents, formatting_options};
    use hive_core::{host::Host, projects::Target};
    use lsp_types::{DocumentFormattingOptions, OneOf, ServerCapabilities};
    use std::path::Path;

    #[test]
    fn only_a_server_that_declares_formatting_formats() {
        let with = |provider| ServerCapabilities {
            document_formatting_provider: provider,
            ..Default::default()
        };
        assert!(!formats_documents(&with(None)));
        assert!(!formats_documents(&with(Some(OneOf::Left(false)))));
        assert!(formats_documents(&with(Some(OneOf::Left(true)))));
        assert!(formats_documents(&with(Some(OneOf::Right(
            DocumentFormattingOptions::default()
        )))));
    }

    #[test]
    fn server_formatting_keeps_the_document_indentation() {
        for (indentation, tab_size, insert_spaces) in [
            (Indentation::Two, 2, true),
            (Indentation::Four, 4, true),
            (Indentation::Tabs, 4, false),
        ] {
            let options = formatting_options(indentation);
            assert_eq!(
                (options.tab_size, options.insert_spaces),
                (tab_size, insert_spaces),
                "{indentation:?}"
            );
        }
    }
    #[test]
    fn edits_renames_and_host_changes_reject_formatter_output() {
        let target = Target {
            host: Host::Local,
            project: "/work".into(),
            path: "/work".into(),
        };
        let path = Path::new("a.rs");
        assert!(accepts(1, 1, &target, &target, path, path));
        assert!(!accepts(1, 2, &target, &target, path, path));
        assert!(!accepts(1, 1, &target, &target, path, Path::new("b.rs")));
        let remote = Target {
            host: Host::Ssh {
                target: "server".into(),
            },
            ..target.clone()
        };
        assert!(!accepts(1, 1, &target, &remote, path, path));
    }
}

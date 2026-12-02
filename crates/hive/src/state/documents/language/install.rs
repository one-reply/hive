//! Installing a session's missing server when the user asks for it, then starting it.
use super::LanguageSession;
use gpui_kit::{Context, Task};
use hive_core::language_service::{self, Error};

/// How the user's install of a missing server ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstallOutcome {
    /// The installer failed; what it said.
    Failed(String),
    /// It succeeded, yet the server was still not found where Hive looks.
    Finished,
}

/// The user's install of the session's server.
#[derive(Default)]
pub(super) enum ServerInstall {
    #[default]
    Idle,
    /// The installer runs; dropping its task stops it.
    Running { _installer: Task<()> },
    /// It ended and the server is still missing.
    Done(InstallOutcome),
}

impl ServerInstall {
    pub(super) fn outcome(&self) -> Option<&InstallOutcome> {
        match self {
            Self::Done(outcome) => Some(outcome),
            Self::Idle | Self::Running { .. } => None,
        }
    }

    /// A server that started makes the last install's outcome moot; a running one goes on.
    pub(super) fn forget_outcome(&mut self) {
        if matches!(self, Self::Done(_)) {
            *self = Self::Idle;
        }
    }
}

impl LanguageSession {
    /// Runs the missing server's installer in the host's login environment, then starts the
    /// server again. Only a server reported missing installs, and one installer at a time.
    pub(crate) fn install(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.error, Some(Error::NotInstalled { .. }))
            || matches!(self.install, ServerInstall::Running { .. })
        {
            return;
        }
        let (host, root, family) = (self.host.clone(), self.root.clone(), self.family);
        let installer = cx.spawn(async move |this, cx| {
            let result = crate::state::file_io::run(cx.background_executor().clone(), {
                move |cancel| language_service::install(&host, &root, family, cancel)
            })
            .await;
            let _ = this.update(cx, |this, cx| this.installed(result, cx));
        });
        self.install = ServerInstall::Running {
            _installer: installer,
        };
        cx.notify();
    }

    /// Where the installer's result lands; tests call it in place of a real installer.
    pub(super) fn installed(&mut self, result: Result<(), Error>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                // Kept until the server starts: if it is still not found, the user learns
                // that the install went through and where Hive looks.
                self.install = ServerInstall::Done(InstallOutcome::Finished);
                self.retry(cx);
            }
            Err(error) => {
                tracing::warn!(%error, "language server install failed");
                let reason = match error {
                    Error::Install { message, .. } => message,
                    other => other.to_string(),
                };
                self.install = ServerInstall::Done(InstallOutcome::Failed(reason));
                cx.notify();
            }
        }
    }
}

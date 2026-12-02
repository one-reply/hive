use super::*;
use crate::state::documents::InstallOutcome;
use hive_core::formatting::{Failure, Formatter};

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

impl Document {
    pub(crate) fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading
            || self.path_busy
            || self.base.is_none()
            || !hive_core::formatting::supported(&self.path)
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
        self.formatting = true;
        self.format_error = None;
        self._format = Some(cx.spawn_in(window, async move |this, cx| {
            let (work_target, work_path, work_text) = (target.clone(), path.clone(), text.clone());
            let result = crate::state::file_io::run(cx.background_executor().clone(), move |cancellation| {
                hive_core::formatting::format(&work_target.host, &work_target.path, &work_path, &work_text.to_string(), cancellation)
            }).await;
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
                    Err(error) => {
                        tracing::warn!(%error, "formatting failed");
                        this.format_error = Some(this.format_failed(&error));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Document {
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
    use super::accepts;
    use hive_core::{host::Host, projects::Target};
    use std::path::Path;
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

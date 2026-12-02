//! A tool the shell could not find (a language server, a formatter): what the status bar says
//! about it, and the dialog that installs it on the document's host once the user confirms.
use super::*;
use crate::state::documents::InstallOutcome;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use hive_core::host::Host;
use std::rc::Rc;

/// What Check again runs: looking for the tool once more without installing it.
pub(super) type Recheck = Rc<dyn Fn(&mut App)>;

/// A tool the shell could not find, and how Hive would install it.
pub(super) struct MissingTool<'a> {
    /// Its name as the user knows it.
    pub(super) name: &'static str,
    /// Where Hive looks for it.
    pub(super) lookup: &'static str,
    /// The shell command that installs it for every project on the host.
    pub(super) command: &'static str,
    /// What the shell said it could not find.
    pub(super) output: &'a str,
    /// How the user's last install of it ended.
    pub(super) install: Option<&'a InstallOutcome>,
}

impl MissingTool<'_> {
    /// Whether the last install failed, which the status bar shows in red.
    pub(super) fn install_failed(&self) -> bool {
        matches!(self.install, Some(InstallOutcome::Failed(_)))
    }

    /// The status bar control's tooltip: what is missing, how the last install went and where
    /// Hive looks.
    pub(super) fn tooltip(&self) -> String {
        let last = match self.install {
            None => String::new(),
            Some(InstallOutcome::Failed(reason)) => format!("\nThe last install failed: {reason}."),
            Some(InstallOutcome::Finished) => {
                "\nIt was installed, but Hive still cannot find it.".to_owned()
            }
        };
        format!(
            "Could not start {}: {}.{last}\n{}\nClick to install it.",
            self.name, self.output, self.lookup
        )
    }

    /// What the dialog says above the command it would run on `host`.
    pub(super) fn prompt(&self, host: &Host) -> String {
        let name = self.name;
        let state = match self.install {
            None => format!("Could not start {name}: {}.", self.output),
            Some(InstallOutcome::Failed(reason)) => format!("The last install failed: {reason}."),
            Some(InstallOutcome::Finished) => {
                format!("{name} was installed, but Hive still cannot find it.")
            }
        };
        let place = match host {
            Host::Local => "this Mac".to_owned(),
            Host::Ssh { target } => target.clone(),
        };
        format!(
            "{state} {}\nHive will run this in your login shell on {place}, for every project there:",
            self.lookup
        )
    }

    /// Asks before installing, since the command changes the host for every project. Install
    /// and Enter run `install`; with `check`, a Check again button runs it instead.
    pub(super) fn ask(
        &self,
        host: &Host,
        install: impl Fn(&mut Window, &mut App) + 'static,
        check: Option<Recheck>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (title, prompt) = (format!("Install {}?", self.name), self.prompt(host));
        let command = self.command;
        let install = Rc::new(install);
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let on_enter = install.clone();
            let on_click = install.clone();
            let footer = DialogFooter::new().child(
                Button::new("install-tool-cancel")
                    .cursor_pointer()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
            let footer = match check.clone() {
                Some(check) => footer.child(
                    Button::new("install-tool-check")
                        .cursor_pointer()
                        .label("Check again")
                        .on_click(move |_, window, cx| {
                            check(cx);
                            window.close_dialog(cx);
                        }),
                ),
                None => footer,
            };
            alert
                .icon(Icon::new(Lucide::PackageX))
                .title(title.clone())
                .description(prompt.clone())
                .child(
                    div()
                        .px_2()
                        .py_1p5()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().muted)
                        .font_family(cx.theme().mono_font_family.clone())
                        // Small enough that the npm command fits the dialog on one line.
                        .text_xs()
                        .child(command),
                )
                .on_ok(move |_, window, cx| {
                    on_enter(window, cx);
                    true
                })
                .footer(
                    footer.child(
                        Button::new("install-tool")
                            .cursor_pointer()
                            .primary()
                            .icon(Lucide::Download)
                            .label("Install")
                            .on_click(move |_, window, cx| {
                                on_click(window, cx);
                                window.close_dialog(cx);
                            }),
                    ),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{InstallOutcome, MissingTool};
    use hive_core::host::Host;

    fn prettier(install: Option<&InstallOutcome>) -> MissingTool<'_> {
        MissingTool {
            name: "Prettier",
            lookup: "Hive looks in node_modules/.bin, then on PATH.",
            command: "npm install --global prettier",
            output: "sh: line 0: exec: prettier: not found",
            install,
        }
    }

    #[test]
    fn the_tooltip_names_the_tool_how_its_install_went_and_where_hive_looks() {
        assert_eq!(
            prettier(None).tooltip(),
            "Could not start Prettier: sh: line 0: exec: prettier: not found.\nHive looks in \
             node_modules/.bin, then on PATH.\nClick to install it."
        );
        let failed = InstallOutcome::Failed("exit status 243: npm error code EACCES".into());
        assert!(prettier(Some(&failed)).install_failed());
        assert!(
            prettier(Some(&failed))
                .tooltip()
                .contains("\nThe last install failed: exit status 243: npm error code EACCES.\n")
        );
        let finished = InstallOutcome::Finished;
        assert!(!prettier(Some(&finished)).install_failed());
        assert!(
            prettier(Some(&finished))
                .tooltip()
                .contains("installed, but Hive still cannot find it.\nHive looks in")
        );
    }

    #[test]
    fn the_dialog_says_where_the_command_runs() {
        assert_eq!(
            prettier(None).prompt(&Host::Local),
            "Could not start Prettier: sh: line 0: exec: prettier: not found. Hive looks in \
             node_modules/.bin, then on PATH.\nHive will run this in your login shell on this \
             Mac, for every project there:"
        );
        let remote = Host::Ssh {
            target: "build-01".into(),
        };
        let failed = InstallOutcome::Failed("exit status 1".into());
        let prompt = prettier(Some(&failed)).prompt(&remote);
        assert!(
            prompt.starts_with("The last install failed: exit status 1. Hive looks in"),
            "{prompt}"
        );
        assert!(prompt.ends_with("login shell on build-01, for every project there:"));
    }
}

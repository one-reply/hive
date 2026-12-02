//! The status bar control for the language server of the file on screen, and the dialog that
//! installs a missing one.
use super::*;
use crate::state::documents::{InstallOutcome, LanguageStatus};
use crate::ui::stepped_spinner::SteppedSpinner;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{WindowExt as _, tag::Tag, tooltip::Tooltip};
use hive_core::{host::Host, language_service::Family};

const DISABLED: &str = "Language servers and formatters are off. They run code the worktree \
                        controls: node_modules binaries, build scripts, proc macros. Click to \
                        turn them on for all worktrees (Settings → Editor).";
const PREVIEW: &str =
    "Preview tabs start no language server. Click to keep this tab open and start one.";
const SPINNER_SIZE: Rems = rems(13. / 16.);
const STATUS_BACKGROUND: f32 = 0.1;
const STATUS_BORDER: f32 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Retry,
    Enable,
    Keep,
    /// Asks whether to install the missing server.
    Install,
}

/// Shows startup progress or an action the user can take for `document` in `status`.
pub(super) fn control(
    status: LanguageStatus,
    document: &Entity<Document>,
    spinner: &SteppedSpinner,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let document = document.clone();
    render_status(status, spinner, window, cx, move |action, window, cx| {
        run(action, &document, window, cx)
    })
}

fn render_status(
    status: LanguageStatus,
    spinner: &SteppedSpinner,
    window: &mut Window,
    cx: &mut App,
    on_action: impl Fn(Action, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let theme = cx.theme();
    let (label, tooltip, action, icon, look) = match status {
        LanguageStatus::Unsupported | LanguageStatus::Ready => return None,
        LanguageStatus::Starting => {
            return Some(progress_badge(
                "Starting…",
                "Starting language tools".into(),
                spinner,
                cx,
            ));
        }
        LanguageStatus::Installing { family } => {
            let tooltip = format!("Running `{}`", family.install_command());
            return Some(progress_badge("Installing…", tooltip.into(), spinner, cx));
        }
        LanguageStatus::Disabled => (
            "Enable tools",
            SharedString::from(DISABLED),
            Action::Enable,
            Lucide::Power,
            ButtonLook::Ghost,
        ),
        LanguageStatus::Preview => (
            "Start tools",
            PREVIEW.into(),
            Action::Keep,
            Lucide::Play,
            ButtonLook::Soft(theme.info),
        ),
        LanguageStatus::NotInstalled {
            family,
            output,
            install,
        } => {
            let failed = matches!(install, Some(InstallOutcome::Failed(_)));
            (
                if failed {
                    "Install failed"
                } else {
                    "Server not installed"
                },
                not_installed(family, &output, install.as_ref()).into(),
                Action::Install,
                Lucide::PackageX,
                ButtonLook::Soft(if failed { theme.danger } else { theme.warning }),
            )
        }
        LanguageStatus::Failed(error) => (
            "Retry tools",
            error.into(),
            Action::Retry,
            Lucide::RotateCw,
            ButtonLook::Soft(theme.danger),
        ),
    };
    let hover = Hover::new("language-service", window, cx);
    Some(
        Button::new("language-service")
            .xsmall()
            .cursor_pointer()
            .icon(icon)
            .label(label)
            .tooltip(tooltip)
            .on_click(move |_, window, cx| on_action(action, window, cx))
            .smooth_hover(look, &hover, cx)
            .into_any_element(),
    )
}

/// Says which program is missing, how the last install of it went and where Hive looks.
fn not_installed(family: Family, output: &str, install: Option<&InstallOutcome>) -> String {
    let last = match install {
        None => String::new(),
        Some(InstallOutcome::Failed(reason)) => format!("\nThe last install failed: {reason}."),
        Some(InstallOutcome::Finished) => {
            "\nIt was installed, but Hive still cannot find it.".to_owned()
        }
    };
    format!(
        "Could not start {}: {output}.{last}\n{}\nClick to install it.",
        family.server(),
        family.lookup()
    )
}

/// What the install dialog says above the command it would run on `host`.
fn install_prompt(
    family: Family,
    output: &str,
    install: Option<&InstallOutcome>,
    host: &Host,
) -> String {
    let server = family.server();
    let state = match install {
        None => format!("Could not start {server}: {output}."),
        Some(InstallOutcome::Failed(reason)) => format!("The last install failed: {reason}."),
        Some(InstallOutcome::Finished) => {
            format!("{server} was installed, but Hive still cannot find it.")
        }
    };
    let place = match host {
        Host::Local => "this Mac".to_owned(),
        Host::Ssh { target } => target.clone(),
    };
    format!(
        "{state} {}\nHive will run this in your login shell on {place}, for every project there:",
        family.lookup()
    )
}

fn progress_badge(
    label: &'static str,
    tooltip: SharedString,
    spinner: &SteppedSpinner,
    cx: &App,
) -> AnyElement {
    let accent = cx.theme().info;
    div()
        .id("language-service")
        .role(Role::Status)
        .aria_label(tooltip.clone())
        .flex_none()
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(
            Tag::custom(
                accent.opacity(STATUS_BACKGROUND),
                accent,
                accent.opacity(STATUS_BORDER),
            )
            .small()
            .rounded(cx.theme().radius)
            .h_5()
            .gap_1()
            .px_1p5()
            .text_xs()
            .child(spinner.icon(cx).size(SPINNER_SIZE))
            .child(label),
        )
        .into_any_element()
}

fn run(action: Action, document: &Entity<Document>, window: &mut Window, cx: &mut App) {
    match action {
        Action::Retry => {
            if let Some(language) = document.read(cx).language.clone() {
                language.update(cx, |language, cx| language.retry(cx));
            }
        }
        Action::Enable => {
            let store = AppState::get(cx).store.clone();
            let mut settings = store.read(cx).state.settings.files.clone();
            settings.language_tools = true;
            store.update(cx, |store, cx| store.set_files_settings(settings, cx));
        }
        Action::Keep => document.update(cx, |document, cx| document.pin(cx)),
        Action::Install => open_install(document, window, cx),
    }
}

/// Asks before installing: the command changes the host for every project, not this worktree.
fn open_install(document: &Entity<Document>, window: &mut Window, cx: &mut App) {
    let document = document.read(cx);
    let LanguageStatus::NotInstalled {
        family,
        output,
        install,
    } = document.language_status(cx)
    else {
        return;
    };
    let Some(session) = document.language.clone() else {
        return;
    };
    let prompt = install_prompt(family, &output, install.as_ref(), &document.target.host);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let install = {
            let session = session.clone();
            move |cx: &mut App| session.update(cx, |session, cx| session.install(cx))
        };
        let check = session.clone();
        let on_enter = install.clone();
        alert
            .icon(Icon::new(Lucide::PackageX))
            .title(format!("Install {}?", family.server()))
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
                    .child(family.install_command()),
            )
            .on_ok(move |_, _, cx| {
                on_enter(cx);
                true
            })
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("install-server-cancel")
                            .cursor_pointer()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("install-server-check")
                            .cursor_pointer()
                            .label("Check again")
                            .on_click(move |_, window, cx| {
                                check.update(cx, |session, cx| session.retry(cx));
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("install-server")
                            .cursor_pointer()
                            .primary()
                            .icon(Lucide::Download)
                            .label("Install")
                            .on_click(move |_, window, cx| {
                                install(cx);
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Family, InstallOutcome, LanguageStatus, SteppedSpinner, install_prompt,
        not_installed, render_status,
    };
    use gpui_kit::{self as gpui, Context, Modifiers, TestAppContext, Window, div, prelude::*};
    use hive_core::host::Host;
    use std::{cell::Cell, rc::Rc};

    struct StatusHost {
        spinner: SteppedSpinner,
        status: LanguageStatus,
        clicked: Rc<Cell<Option<Action>>>,
    }

    impl Render for StatusHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let clicked = self.clicked.clone();
            let control = render_status(
                self.status.clone(),
                &self.spinner,
                window,
                cx,
                move |action, _, _| clicked.set(Some(action)),
            );
            self.spinner.keep_ticking(cx);
            div().flex().items_start().children(control.map(|control| {
                div()
                    .debug_selector(|| "tool-control".into())
                    .child(control)
            }))
        }
    }

    #[gpui::test]
    fn clicking_a_language_status_dispatches_only_the_action_it_offers(cx: &mut TestAppContext) {
        cx.update(gpui::init);
        let clicked = Rc::new(Cell::new(None));
        let (host, cx) = cx.add_window_view(|_, cx| StatusHost {
            spinner: SteppedSpinner::new(cx),
            status: LanguageStatus::Unsupported,
            clicked: clicked.clone(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("tool-control").is_none());
        for (status, action) in [
            (LanguageStatus::Disabled, Some(Action::Enable)),
            (LanguageStatus::Preview, Some(Action::Keep)),
            (
                LanguageStatus::Failed("server exited".into()),
                Some(Action::Retry),
            ),
            (
                LanguageStatus::NotInstalled {
                    family: Family::TypeScript,
                    output: "not found".into(),
                    install: None,
                },
                Some(Action::Install),
            ),
            (
                LanguageStatus::NotInstalled {
                    family: Family::TypeScript,
                    output: "not found".into(),
                    install: Some(InstallOutcome::Failed("exit status 1".into())),
                },
                Some(Action::Install),
            ),
            (LanguageStatus::Starting, None),
            (
                LanguageStatus::Installing {
                    family: Family::TypeScript,
                },
                None,
            ),
        ] {
            host.update(cx, |host, cx| {
                host.status = status;
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let point = cx
                .debug_bounds("tool-control")
                .expect("a visible control")
                .center();
            cx.simulate_click(point, Modifiers::default());
            assert_eq!(clicked.take(), action);
        }
        host.update(cx, |host, cx| {
            host.status = LanguageStatus::Ready;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("tool-control").is_none());
    }

    #[test]
    fn a_missing_server_is_named_with_where_hive_looks_and_how_its_install_went() {
        let said = "sh: line 0: exec: typescript-language-server: not found";
        let tooltip = not_installed(Family::TypeScript, said, None);
        assert_eq!(
            tooltip,
            format!(
                "Could not start typescript-language-server: {said}.\nHive looks in the \
                 worktree's node_modules/.bin, then on PATH.\nClick to install it."
            )
        );
        let failed = InstallOutcome::Failed("exit status 243: npm error code EACCES".into());
        assert!(
            not_installed(Family::TypeScript, said, Some(&failed))
                .contains("\nThe last install failed: exit status 243: npm error code EACCES.\n")
        );
        assert!(
            not_installed(Family::Rust, said, Some(&InstallOutcome::Finished))
                .contains("installed, but Hive still cannot find it.\nHive looks on PATH.")
        );
    }

    #[test]
    fn the_install_dialog_says_where_the_command_runs() {
        let said = "exec: typescript-language-server: not found";
        assert_eq!(
            install_prompt(Family::TypeScript, said, None, &Host::Local),
            format!(
                "Could not start typescript-language-server: {said}. Hive looks in the \
                 worktree's node_modules/.bin, then on PATH.\nHive will run this in your \
                 login shell on this Mac, for every project there:"
            )
        );
        let remote = Host::Ssh {
            target: "build-01".into(),
        };
        let failed = InstallOutcome::Failed("exit status 1".into());
        let prompt = install_prompt(Family::Rust, said, Some(&failed), &remote);
        assert!(
            prompt.starts_with("The last install failed: exit status 1. Hive looks on PATH."),
            "{prompt}"
        );
        assert!(prompt.ends_with("login shell on build-01, for every project there:"));
    }
}

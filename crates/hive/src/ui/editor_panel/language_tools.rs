//! The status bar control for the language server of the file on screen.
use super::install_dialog::MissingTool;
use super::*;
use crate::state::documents::{InstallOutcome, LanguageStatus};
use crate::ui::stepped_spinner::SteppedSpinner;
use gpui_kit::component::{tag::Tag, tooltip::Tooltip};
use hive_core::language_service::Family;
use std::rc::Rc;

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
                "language-service",
                "Starting…",
                "Starting language tools".into(),
                spinner,
                cx,
            ));
        }
        LanguageStatus::Installing { family } => {
            let tooltip = format!("Running `{}`", family.install_command());
            return Some(progress_badge(
                "language-service",
                "Installing…",
                tooltip.into(),
                spinner,
                cx,
            ));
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
            let missing = missing_server(family, &output, install.as_ref());
            let failed = missing.install_failed();
            (
                if failed {
                    "Install failed"
                } else {
                    "Server not installed"
                },
                missing.tooltip().into(),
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

fn missing_server<'a>(
    family: Family,
    output: &'a str,
    install: Option<&'a InstallOutcome>,
) -> MissingTool<'a> {
    MissingTool {
        name: family.server(),
        lookup: family.lookup(),
        command: family.install_command(),
        output,
        install,
    }
}

/// A status that lasts while a tool starts or installs, with its spinner.
pub(super) fn progress_badge(
    id: &'static str,
    label: &'static str,
    tooltip: SharedString,
    spinner: &SteppedSpinner,
    cx: &App,
) -> AnyElement {
    let accent = cx.theme().info;
    div()
        .id(id)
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
    let check = session.clone();
    missing_server(family, &output, install.as_ref()).ask(
        &document.target.host.clone(),
        move |_, cx| session.update(cx, |session, cx| session.install(cx)),
        Some(Rc::new(move |cx: &mut App| {
            check.update(cx, |session, cx| session.retry(cx))
        })),
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::{Action, Family, InstallOutcome, LanguageStatus, SteppedSpinner, render_status};
    use gpui_kit::{self as gpui, Context, Modifiers, TestAppContext, Window, div, prelude::*};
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
}

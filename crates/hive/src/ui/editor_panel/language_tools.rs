//! The toolbar control for the current file's language server.
use super::*;
use crate::state::documents::LanguageStatus;
use crate::ui::stepped_spinner::SteppedSpinner;
use gpui_kit::component::{tag::Tag, tooltip::Tooltip};
use hive_core::language_service::Family;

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
}

/// Shows startup progress or an action the user can take.
pub(super) fn control(
    document: &Entity<Document>,
    spinner: &SteppedSpinner,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let status = document.read(cx).language_status(cx);
    let document = document.clone();
    render_status(status, spinner, window, cx, move |action, cx| {
        run(action, &document, cx)
    })
}

fn render_status(
    status: LanguageStatus,
    spinner: &SteppedSpinner,
    window: &mut Window,
    cx: &mut App,
    on_action: impl Fn(Action, &mut App) + 'static,
) -> Option<AnyElement> {
    let theme = cx.theme();
    let (label, tooltip, action, icon, look) = match status {
        LanguageStatus::Unsupported | LanguageStatus::Ready => return None,
        LanguageStatus::Starting => return Some(starting_badge(spinner, cx)),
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
        LanguageStatus::NotInstalled { family, output } => (
            "Server not installed",
            not_installed(family, &output).into(),
            Action::Retry,
            Lucide::PackageX,
            ButtonLook::Soft(theme.warning),
        ),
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
            .small()
            .cursor_pointer()
            .icon(icon)
            .label(label)
            .tooltip(tooltip)
            .on_click(move |_, _, cx| on_action(action, cx))
            .smooth_hover(look, &hover, cx)
            .into_any_element(),
    )
}

/// Says which program is missing and how to install it: starting the server again changes
/// nothing until then, so the click only checks again.
fn not_installed(family: Family, output: &str) -> String {
    format!(
        "Could not start {}: {output}.\n{}\nClick to check again once it is installed.",
        family.server(),
        family.install_hint()
    )
}

fn starting_badge(spinner: &SteppedSpinner, cx: &App) -> AnyElement {
    let accent = cx.theme().info;
    div()
        .id("language-service")
        .role(Role::Status)
        .aria_label("Starting language tools")
        .flex_none()
        .tooltip(|window, cx| Tooltip::new("Starting language tools").build(window, cx))
        .child(
            Tag::custom(
                accent.opacity(STATUS_BACKGROUND),
                accent,
                accent.opacity(STATUS_BORDER),
            )
            .small()
            .rounded(cx.theme().radius)
            .h_6()
            .gap_1p5()
            .px_2()
            .text_sm()
            .child(spinner.icon(cx).size(SPINNER_SIZE))
            .child("Starting…"),
        )
        .into_any_element()
}

fn run(action: Action, document: &Entity<Document>, cx: &mut App) {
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
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Family, LanguageStatus, SteppedSpinner, not_installed, render_status};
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
                move |action, _| clicked.set(Some(action)),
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
                },
                Some(Action::Retry),
            ),
            (LanguageStatus::Starting, None),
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
    fn a_missing_server_is_named_with_the_command_that_installs_it() {
        let tooltip = not_installed(
            Family::TypeScript,
            "sh: line 0: exec: typescript-language-server: not found",
        );
        assert!(
            tooltip.starts_with(
                "Could not start typescript-language-server: sh: line 0: exec: \
                 typescript-language-server: not found.\n"
            ),
            "{tooltip}"
        );
        assert!(
            tooltip.contains("node_modules/.bin, then on PATH"),
            "{tooltip}"
        );
        assert!(
            tooltip.contains("npm install --global typescript-language-server typescript"),
            "{tooltip}"
        );
        assert!(
            not_installed(Family::Rust, "exec: rust-analyzer: not found")
                .contains("rustup component add rust-analyzer")
        );
    }
}

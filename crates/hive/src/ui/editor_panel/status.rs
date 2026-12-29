//! The status bar's controls for the file on screen: its problems, its language server when that
//! needs the user, the dependency versions of a `package.json`, Format and its Git changes. Each shows only for a file that has it, so a
//! terminal, a diff or a file no tool handles leaves the bar to the workspace controls.
use super::install_dialog::MissingTool;
use super::*;
use crate::state::documents::{FormatterSetup, LanguageStatus};
use crate::state::excerpts::Query;
use crate::ui::stepped_spinner::SteppedSpinner;
use crate::ui::{count, key_hint};
use lsp_types::{Diagnostic, DiagnosticSeverity};

const SEVERITY_ICON_SIZE: Rems = rems(12. / 16.);
/// Shorter than the status bar's icons, like its own group dividers.
const SPLIT_DIVIDER_HEIGHT: Pixels = px(12.);
const SPLIT_BORDER_OPACITY: f32 = 0.65;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DiagnosticCounts {
    errors: usize,
    warnings: usize,
    /// Information and hints, as the worktree Problems list counts them.
    notices: usize,
}

impl DiagnosticCounts {
    fn from_diagnostics(diagnostics: &[Diagnostic]) -> Self {
        let mut counts = Self::default();
        for diagnostic in diagnostics {
            match diagnostic.severity {
                Some(DiagnosticSeverity::ERROR) => counts.errors += 1,
                Some(DiagnosticSeverity::WARNING) => counts.warnings += 1,
                Some(_) => counts.notices += 1,
                None => {}
            }
        }
        counts
    }
}

/// Problems come from the file's language server, so they show while one starts or runs.
fn shows_problems(status: &LanguageStatus) -> bool {
    matches!(status, LanguageStatus::Starting | LanguageStatus::Ready)
}

/// How a file's Git changes are offered: not at all without any, and with a choice of side
/// when it has both staged and unstaged ones.
pub(super) fn change_choice(changes: FileChanges) -> Option<bool> {
    match changes {
        FileChanges::Unknown | FileChanges::Clean => None,
        FileChanges::One => Some(false),
        FileChanges::StagedAndUnstaged => Some(true),
    }
}

/// The controls for the file of `panel`, or `None` when it has none of them.
pub(crate) fn render(
    panel: &Entity<EditorPanel>,
    spinner: &SteppedSpinner,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (document, changes) = {
        let panel = panel.read(cx);
        (panel.document.clone(), panel.changes)
    };
    let (status, counts) = {
        let document = document.read(cx);
        (
            document.language_status(cx),
            DiagnosticCounts::from_diagnostics(&document.diagnostics),
        )
    };
    let problems = shows_problems(&status).then(|| problems_button(&document, counts, window, cx));
    let tools = language_tools::control(status, &document, spinner, window, cx);
    let versions = document
        .read(cx)
        .is_package_manifest()
        .then(|| packages::switch(&document, window, cx));
    let format = format_control(&document, spinner, window, cx);
    let changes = change_choice(changes).map(|choose| changes_button(panel, choose, window, cx));
    if problems.is_none()
        && tools.is_none()
        && versions.is_none()
        && format.is_none()
        && changes.is_none()
    {
        return None;
    }
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .items_center()
            .children(problems)
            .children(tools)
            .children(versions)
            .children(format)
            .children(changes)
            .into_any_element(),
    )
}

/// Format, for a file a formatter handles; disabled while the file loads or formats, and while
/// language tools are off, since formatters run code the worktree controls too. A formatter
/// the shell could not find offers its install instead, and shows it while it runs.
fn format_control(
    document: &Entity<Document>,
    spinner: &SteppedSpinner,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let d = document.read(cx);
    if !hive_core::formatting::supported(&d.path) {
        return None;
    }
    match &d.formatter_setup {
        FormatterSetup::Available => Some(format_button(document, window, cx).into_any_element()),
        FormatterSetup::Installing { formatter, .. } => {
            let tooltip = format!("Running `{}`", formatter.install_command());
            Some(language_tools::progress_badge(
                "file-format",
                "Installing…",
                tooltip.into(),
                spinner,
                cx,
            ))
        }
        FormatterSetup::Missing {
            formatter,
            output,
            install,
        } => {
            let missing = missing_formatter(*formatter, output, install.as_ref());
            let (failed, tooltip) = (missing.install_failed(), missing.tooltip());
            let label = if failed {
                "Install failed".to_owned()
            } else {
                format!("{} not installed", formatter.name())
            };
            let look = ButtonLook::Soft(if failed {
                cx.theme().danger
            } else {
                cx.theme().warning
            });
            let hover = Hover::new("file-format", window, cx);
            let document = document.clone();
            Some(
                Button::new("file-format")
                    .xsmall()
                    .cursor_pointer()
                    .icon(Lucide::PackageX)
                    .label(label)
                    .tooltip(tooltip)
                    .on_click(move |_, window, cx| open_formatter_install(&document, window, cx))
                    .smooth_hover(look, &hover, cx)
                    .debug_selector(|| "status-file-format-missing".into())
                    .into_any_element(),
            )
        }
    }
}

fn format_button(document: &Entity<Document>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let d = document.read(cx);
    let runs_tools = d.runs_language_tools(cx);
    let formatting = d.formatting;
    let enabled = d.base.is_some() && !d.path_busy && !formatting && runs_tools;
    let hover = Hover::new("file-format", window, cx).enabled(enabled);
    let document = document.clone();
    Button::new("file-format")
        .xsmall()
        .cursor_pointer()
        .icon(Lucide::WandSparkles)
        .accessibility_label("Format document")
        .tooltip(if runs_tools {
            key_hint::tooltip(
                "Format document",
                &FormatDocument,
                EDITOR_PANEL_CONTEXT,
                window,
            )
        } else {
            "Formatting is off with language tools (Settings → Editor)".into()
        })
        .loading(formatting)
        .disabled(!enabled)
        .on_click(move |_, window, cx| document.update(cx, |d, cx| d.format(window, cx)))
        .smooth_hover(ButtonLook::Ghost, &hover, cx)
        .debug_selector(|| "status-file-format".into())
}

fn missing_formatter<'a>(
    formatter: hive_core::formatting::Formatter,
    output: &'a str,
    install: Option<&'a crate::state::documents::InstallOutcome>,
) -> MissingTool<'a> {
    MissingTool {
        name: formatter.name(),
        lookup: formatter.lookup(),
        command: formatter.install_command(),
        output,
        install,
    }
}

fn open_formatter_install(document: &Entity<Document>, window: &mut Window, cx: &mut App) {
    let d = document.read(cx);
    let FormatterSetup::Missing {
        formatter,
        output,
        install,
    } = &d.formatter_setup
    else {
        return;
    };
    // Owned: the dialog outlives this read of the document.
    let (formatter, output, install) = (*formatter, output.clone(), install.clone());
    let host = d.target.host.clone();
    let document = document.clone();
    missing_formatter(formatter, &output, install.as_ref()).ask(
        &host,
        move |window, cx| document.update(cx, |d, cx| d.install_formatter(window, cx)),
        None,
        window,
        cx,
    );
}

fn problems_button(
    document: &Entity<Document>,
    counts: DiagnosticCounts,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let hover = Hover::new("file-problems", window, cx);
    let target = document.read(cx).target.clone();
    let theme = cx.theme();
    let button = Button::new("file-problems")
        .xsmall()
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            crate::ui::excerpts::open(Query::Problems, target.clone(), window, cx)
        });
    let (button, look, tooltip) = if counts == DiagnosticCounts::default() {
        (
            button
                .icon(Icon::new(Lucide::CircleAlert).text_color(theme.muted_foreground))
                .accessibility_label("Problems in this worktree"),
            ButtonLook::Ghost,
            "Problems in this worktree".to_owned(),
        )
    } else {
        let summary = format!(
            "Problems in this file ({}, {}, {})",
            count::counted(counts.errors, "error", "errors"),
            count::counted(counts.warnings, "warning", "warnings"),
            count::counted(counts.notices, "notice", "notices")
        );
        let button = button
            .accessibility_label(summary.clone())
            .when(counts.errors > 0, |button| {
                button.child(severity_count(Lucide::CircleX, counts.errors, theme.danger))
            })
            .when(counts.warnings > 0, |button| {
                button.child(severity_count(
                    Lucide::TriangleAlert,
                    counts.warnings,
                    theme.warning,
                ))
            })
            .when(counts.notices > 0, |button| {
                button.child(severity_count(Lucide::Info, counts.notices, theme.info))
            });
        let accent = match counts {
            DiagnosticCounts { errors: 1.., .. } => theme.danger,
            DiagnosticCounts { warnings: 1.., .. } => theme.warning,
            _ => theme.info,
        };
        (
            button,
            ButtonLook::Soft(accent),
            format!("{summary}. Show worktree problems"),
        )
    };
    button
        .tooltip(key_hint::tooltip(
            &tooltip,
            &ShowProblems,
            EDITOR_PANEL_CONTEXT,
            window,
        ))
        .smooth_hover(look, &hover, cx)
        .debug_selector(|| "status-file-problems".into())
}

fn severity_count(icon: Lucide, count: usize, color: Hsla) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .text_color(color)
        .child(Icon::new(icon).size(SEVERITY_ICON_SIZE).flex_none())
        .child(count::grouped(count))
}

/// Opens the file's diff; with `choose`, a second button picks the staged or unstaged side.
fn changes_button(
    panel: &Entity<EditorPanel>,
    choose: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let show = |choose: bool| {
        let panel = panel.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            panel.update(cx, |panel, cx| panel.show_changes(choose, window, cx))
        }
    };
    let main_hover = Hover::new("file-changes", window, cx);
    let border = cx.theme().border.opacity(SPLIT_BORDER_OPACITY);
    let main = Button::new("file-changes")
        .xsmall()
        .cursor_pointer()
        .icon(Lucide::GitCompareArrows)
        .accessibility_label("Show changes")
        .tooltip("Show changes")
        .on_click(show(false))
        .when(choose, |button| button.rounded_r(px(0.)))
        .smooth_hover(ButtonLook::Ghost, &main_hover, cx);
    let split = h_flex()
        .debug_selector(|| "status-file-changes".into())
        .flex_none()
        .items_center()
        .rounded(cx.theme().radius)
        .child(main);
    if !choose {
        return split;
    }
    let sources_hover = Hover::new("file-sources", window, cx);
    split
        .border_1()
        .border_color(border)
        .child(div().flex_none().w_px().h(SPLIT_DIVIDER_HEIGHT).bg(border))
        .child(
            Button::new("file-sources")
                .xsmall()
                .cursor_pointer()
                .rounded_l(px(0.))
                .icon(Lucide::ChevronDown)
                .accessibility_label("Choose change source")
                .tooltip("Choose unstaged or staged changes")
                .on_click(show(true))
                .smooth_hover(ButtonLook::Ghost, &sources_hover, cx)
                .debug_selector(|| "status-file-sources".into()),
        )
}

#[cfg(test)]
mod tests {
    use super::{DiagnosticCounts, change_choice, render, shows_problems};
    use crate::{
        state::{
            documents::{Documents, FormatterSetup, LanguageStatus, OpenFile},
            git::{FileChanges, Git},
            projects::Projects,
            store::Store,
        },
        ui::{editor_panel::EditorPanel, stepped_spinner::SteppedSpinner},
    };
    use gpui_kit::{
        self as gpui,
        prelude::*,
        {Context, Entity, TestAppContext, WeakEntity, Window, div},
    };
    use hive_core::{files::Snapshot, host::Host, language_service::Family, projects::Target};
    use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
    use std::path::Path;

    fn diagnostic(severity: Option<DiagnosticSeverity>) -> Diagnostic {
        Diagnostic {
            range: Range::new(Position::new(0, 0), Position::new(0, 1)),
            severity,
            message: "msg".into(),
            ..Default::default()
        }
    }

    #[test]
    fn diagnostic_counts_separates_errors_warnings_and_notices() {
        let counts = DiagnosticCounts::from_diagnostics(&[
            diagnostic(Some(DiagnosticSeverity::ERROR)),
            diagnostic(Some(DiagnosticSeverity::ERROR)),
            diagnostic(Some(DiagnosticSeverity::WARNING)),
            diagnostic(Some(DiagnosticSeverity::INFORMATION)),
            diagnostic(Some(DiagnosticSeverity::HINT)),
            diagnostic(None),
        ]);
        assert_eq!(
            counts,
            DiagnosticCounts {
                errors: 2,
                warnings: 1,
                notices: 2,
            }
        );
    }

    #[test]
    fn problems_show_only_while_a_language_server_starts_or_runs() {
        use LanguageStatus::*;
        for status in [Starting, Ready] {
            assert!(shows_problems(&status), "{status:?}");
        }
        let missing = NotInstalled {
            family: Family::TypeScript,
            output: "not found".into(),
            install: None,
        };
        let installing = Installing {
            family: Family::TypeScript,
        };
        for status in [
            Unsupported,
            Disabled,
            missing,
            installing,
            Failed("gone".into()),
        ] {
            assert!(!shows_problems(&status), "{status:?}");
        }
    }

    #[test]
    fn changes_are_offered_only_for_a_changed_file_and_a_side_only_when_both_exist() {
        assert_eq!(change_choice(FileChanges::Clean), None);
        assert_eq!(
            change_choice(FileChanges::Unknown),
            None,
            "no status yet, or no repository"
        );
        assert_eq!(change_choice(FileChanges::One), Some(false));
        assert_eq!(change_choice(FileChanges::StagedAndUnstaged), Some(true));
    }

    struct StatusHost {
        panel: Entity<EditorPanel>,
        spinner: SteppedSpinner,
        /// Whether the last render gave the status bar anything to show.
        rendered: bool,
    }

    impl Render for StatusHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let status = render(&self.panel, &self.spinner, window, cx);
            self.rendered = status.is_some();
            self.spinner.keep_ticking(cx);
            div().flex().children(status)
        }
    }

    /// A preview tab, so no language server starts in the test.
    fn open_preview<'a>(
        path: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<StatusHost>, &'a mut gpui::VisualTestContext) {
        cx.update(gpui::init);
        // Every tab, preview included, starts its server; these files are on no disk to run one.
        let store = cx.new(|cx| {
            let mut store = Store::with_held_recovery(cx);
            store.state.settings.files.language_tools = false;
            store
        });
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let git = cx.new(|cx| Git::new(projects, cx));
        let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
        let path = Path::new(path).to_owned();
        cx.add_window_view(|window, cx| {
            let request = OpenFile {
                target: Target {
                    host: Host::Local,
                    project: "/unused/project".into(),
                    path: "/unused/project".into(),
                },
                path: path.clone(),
                position: None,
                preview: true,
                placement: Default::default(),
            };
            let base = Snapshot::parse(&path, b"text\n").unwrap();
            let document = documents.update(cx, |documents, cx| {
                documents.open_edited_for_test(request, base, "text\n", window, cx)
            });
            StatusHost {
                panel: cx.new(|cx| {
                    EditorPanel::with_document(document, git, WeakEntity::new_invalid(), window, cx)
                }),
                spinner: SteppedSpinner::new(cx),
                rendered: false,
            }
        })
    }

    /// Whether the bar shows anything, then Problems, Format, Show changes and the side chooser.
    fn shown(host: &Entity<StatusHost>, cx: &mut gpui::VisualTestContext) -> (bool, [bool; 4]) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let controls = [
            "status-file-problems",
            "status-file-format",
            "status-file-changes",
            "status-file-sources",
        ]
        .map(|selector| cx.debug_bounds(selector).is_some());
        (cx.read(|cx| host.read(cx).rendered), controls)
    }

    fn set_changes(
        host: &Entity<StatusHost>,
        changes: FileChanges,
        cx: &mut gpui::VisualTestContext,
    ) {
        host.update(cx, |host, cx| {
            host.panel.update(cx, |panel, _| panel.changes = changes);
            cx.notify();
        });
    }

    #[gpui::test]
    fn a_file_no_tool_handles_shows_only_its_git_changes(cx: &mut TestAppContext) {
        let (host, cx) = open_preview("notes.txt", cx);
        assert_eq!(
            shown(&host, cx),
            (false, [false; 4]),
            "a clean file shows nothing"
        );
        for (changes, expected) in [
            (FileChanges::One, (true, [false, false, true, false])),
            (
                FileChanges::StagedAndUnstaged,
                (true, [false, false, true, true]),
            ),
            (FileChanges::Unknown, (false, [false; 4])),
        ] {
            set_changes(&host, changes, cx);
            assert_eq!(shown(&host, cx), expected, "{changes:?}");
        }
    }

    #[gpui::test]
    fn a_source_file_in_preview_offers_format_and_its_language_tools_without_problems(
        cx: &mut TestAppContext,
    ) {
        let (host, cx) = open_preview("src/analytics.js", cx);
        assert_eq!(
            cx.read(|cx| host
                .read(cx)
                .panel
                .read(cx)
                .document
                .read(cx)
                .language_status(cx)),
            LanguageStatus::Disabled
        );
        assert_eq!(
            shown(&host, cx),
            (true, [false, true, false, false]),
            "Enable tools and Format"
        );
    }

    #[gpui::test]
    fn only_a_package_manifest_offers_its_dependency_versions(cx: &mut TestAppContext) {
        let (_, cx) = open_preview("web/package.json", cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("status-file-packages").is_some());
    }

    #[gpui::test]
    fn a_source_file_offers_no_dependency_versions(cx: &mut TestAppContext) {
        let (_, cx) = open_preview("src/analytics.js", cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("status-file-packages").is_none());
    }

    #[gpui::test]
    fn a_missing_formatter_offers_its_install_in_place_of_format(cx: &mut TestAppContext) {
        let (host, cx) = open_preview("src/analytics.js", cx);
        host.update(cx, |host, cx| {
            host.panel.update(cx, |panel, cx| {
                panel.document.update(cx, |document, _| {
                    document.formatter_setup = FormatterSetup::Missing {
                        formatter: hive_core::formatting::Formatter::Prettier,
                        output: "exec: prettier: not found".into(),
                        install: None,
                    }
                })
            });
            cx.notify();
        });
        assert!(!shown(&host, cx).1[1], "no Format to fail again");
        assert!(cx.debug_bounds("status-file-format-missing").is_some());
    }
}

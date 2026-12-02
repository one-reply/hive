//! The status bar's controls for the file on screen: its problems, its language server when that
//! needs the user, and its Git changes. Each shows only for a file that has it, so a terminal,
//! a diff or a file no server handles leaves the bar to the workspace controls.
use super::*;
use crate::state::documents::LanguageStatus;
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
}

impl DiagnosticCounts {
    fn from_diagnostics(diagnostics: &[Diagnostic]) -> Self {
        let mut counts = Self::default();
        for diagnostic in diagnostics {
            match diagnostic.severity {
                Some(DiagnosticSeverity::ERROR) => counts.errors += 1,
                Some(DiagnosticSeverity::WARNING) => counts.warnings += 1,
                _ => {}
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
fn change_choice(changes: FileChanges) -> Option<bool> {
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
    let changes = change_choice(changes).map(|choose| changes_button(panel, choose, window, cx));
    if problems.is_none() && tools.is_none() && changes.is_none() {
        return None;
    }
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .items_center()
            .children(problems)
            .children(tools)
            .children(changes)
            .into_any_element(),
    )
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
                .label("Problems"),
            ButtonLook::Ghost,
            "Problems in this worktree".to_owned(),
        )
    } else {
        let summary = format!(
            "Problems in this file ({}, {})",
            count::counted(counts.errors, "error", "errors"),
            count::counted(counts.warnings, "warning", "warnings")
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
            });
        let accent = if counts.errors > 0 {
            theme.danger
        } else {
            theme.warning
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
            documents::{Documents, LanguageStatus, OpenFile},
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
    fn diagnostic_counts_separates_errors_and_warnings() {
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
                warnings: 1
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
            Preview,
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
        let store = cx.new(Store::with_held_recovery);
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

    /// Whether the bar shows anything, then Problems, Show changes and the side chooser.
    fn shown(host: &Entity<StatusHost>, cx: &mut gpui::VisualTestContext) -> (bool, [bool; 3]) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let controls = [
            "status-file-problems",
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
    fn a_file_no_server_handles_shows_only_its_git_changes(cx: &mut TestAppContext) {
        let (host, cx) = open_preview("notes.txt", cx);
        assert_eq!(
            shown(&host, cx),
            (false, [false; 3]),
            "a clean file shows nothing"
        );
        for (changes, expected) in [
            (FileChanges::One, (true, [false, true, false])),
            (FileChanges::StagedAndUnstaged, (true, [false, true, true])),
            (FileChanges::Unknown, (false, [false; 3])),
        ] {
            set_changes(&host, changes, cx);
            assert_eq!(shown(&host, cx), expected, "{changes:?}");
        }
    }

    #[gpui::test]
    fn a_source_file_in_preview_offers_its_language_tools_without_problems(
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
            LanguageStatus::Preview
        );
        assert_eq!(shown(&host, cx), (true, [false; 3]), "only Start tools");
    }
}

//! The editor header bar: compact file/symbol breadcrumbs on the left and grouped status and
//! document actions on the right.
use super::*;
use crate::ui::{count, key_hint};
use lsp_types::{Diagnostic, DiagnosticSeverity};

const DIVIDER_HEIGHT: Pixels = px(14.);
const SEVERITY_ICON_SIZE: Rems = rems(13. / 16.);
const SEGMENT_GAP: Pixels = px(2.);
const SEGMENT_TRACK_PADDING: Pixels = px(2.);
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

pub(super) fn render(
    panel: &EditorPanel,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> impl IntoElement + use<> {
    let document = panel.document.read(cx);
    let diagnostics = DiagnosticCounts::from_diagnostics(&document.diagnostics);
    let raster = document.content.is_raster();
    let ready = document.base.is_some() && !document.path_busy;
    let status = h_flex()
        .flex_none()
        .gap_1()
        .child(problems_button(diagnostics, window, cx))
        .children(language_tools::control(
            &panel.document,
            &panel.tools_spinner,
            window,
            cx,
        ));
    let actions = h_flex()
        .max_w_full()
        .flex_wrap()
        .gap_1()
        .items_center()
        .child(status)
        .when(!raster, |actions| {
            actions.child(code_actions(&panel.document, ready, window, cx))
        })
        .child(
            h_flex()
                .flex_none()
                .gap_1()
                .child(divider(cx))
                .child(changes_button(panel.changes, window, cx))
                .when(!raster, |row| {
                    row.child(save_button(&panel.document, ready, window, cx))
                }),
        );

    h_flex()
        .id("file-toolbar")
        .role(Role::Toolbar)
        .aria_label("File actions")
        .w_full()
        .min_w_0()
        .flex_wrap()
        .flex_none()
        .px_2p5()
        .py_1()
        .gap_x_2()
        .gap_y_1()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(navigation::breadcrumbs(&panel.document, window, cx))
        .child(actions)
}

fn code_actions(
    document: &Entity<Document>,
    ready: bool,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Div {
    let d = document.read(cx);
    let packages = d.is_package_manifest();
    let svg_mode = match d.content {
        Content::Svg { mode, .. } => Some(mode),
        _ => None,
    };
    let supports_format = hive_core::formatting::supported(&d.path);
    let runs_tools = d.runs_language_tools(cx);
    let formatting = d.formatting;
    let format_enabled = ready && !formatting && runs_tools;
    let selected = !d.editor.read(cx).selected_range().is_empty();
    let hover = Hover::new("selection-agent", window, cx).enabled(selected);
    h_flex()
        .flex_none()
        .gap_1()
        .child(divider(cx))
        .child(
            Button::new("selection-agent")
                .small()
                .cursor_pointer()
                .icon(Lucide::BotMessageSquare)
                .accessibility_label("Prepare agent draft from selection")
                .tooltip(if selected {
                    key_hint::tooltip(
                        "Prepare agent draft from selection",
                        &SelectionToAgent,
                        EDITOR_PANEL_CONTEXT,
                        window,
                    )
                } else {
                    "Select code to prepare an agent draft".into()
                })
                .disabled(!selected)
                .on_click(cx.listener(|this, _, window, cx| {
                    agent_context::open(&this.document, window, cx)
                }))
                .smooth_hover(ButtonLook::Ghost, &hover, cx),
        )
        .when(supports_format, |row| {
            let hover = Hover::new("file-format", window, cx).enabled(format_enabled);
            row.child(
                Button::new("file-format")
                    .small()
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
                    .disabled(!format_enabled)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.document.update(cx, |d, cx| d.format(window, cx))
                    }))
                    .smooth_hover(ButtonLook::Ghost, &hover, cx),
            )
        })
        .when(packages, |row| {
            row.child(packages::switch(document, window, cx))
                .child(packages::actions(document, cx))
        })
        .when_some(svg_mode, |row, mode| {
            row.child(svg_mode_switch(mode, ready, window, cx))
        })
}

fn changes_button(changes: FileChanges, window: &mut Window, cx: &mut Context<EditorPanel>) -> Div {
    let changed = changes != FileChanges::Clean;
    let choose = matches!(
        changes,
        FileChanges::StagedAndUnstaged | FileChanges::Unknown
    );
    let main_hover = Hover::new("file-changes", window, cx).enabled(changed);
    let sources_hover = Hover::new("file-sources", window, cx).enabled(choose);
    let border = cx.theme().border.opacity(SPLIT_BORDER_OPACITY);
    h_flex()
        .flex_none()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(if changed {
            border
        } else {
            cx.theme().transparent
        })
        .child(
            Button::new("file-changes")
                .small()
                .cursor_pointer()
                .rounded_r(px(0.))
                .icon(Lucide::GitCompareArrows)
                .accessibility_label("Show changes")
                .tooltip("Show changes")
                .disabled(!changed)
                .on_click(cx.listener(|this, _, window, cx| this.show_changes(false, window, cx)))
                .smooth_hover(ButtonLook::Ghost, &main_hover, cx),
        )
        .when(changed, |split| {
            split.child(div().flex_none().w_px().h(DIVIDER_HEIGHT).bg(border))
        })
        .child(
            Button::new("file-sources")
                .small()
                .cursor_pointer()
                .rounded_l(px(0.))
                .icon(Lucide::ChevronDown)
                .accessibility_label("Choose change source")
                .tooltip("Choose unstaged or staged changes")
                .disabled(!choose)
                .on_click(cx.listener(|this, _, window, cx| this.show_changes(true, window, cx)))
                .smooth_hover(ButtonLook::Ghost, &sources_hover, cx),
        )
}

fn save_button(
    document: &Entity<Document>,
    ready: bool,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Stateful<Div> {
    let d = document.read(cx);
    let saving = d.saving;
    let enabled = ready && d.dirty && !saving && d.conflict.is_none();
    let prominent = enabled || saving;
    let tooltip = if d.dirty {
        "Save"
    } else {
        "Save (no unsaved changes)"
    };
    let hover = Hover::new("file-save", window, cx).enabled(enabled);
    Button::new("file-save")
        .small()
        .cursor_pointer()
        .icon(Lucide::Save)
        .accessibility_label("Save")
        .tooltip(key_hint::tooltip(
            tooltip,
            &SaveFile,
            EDITOR_PANEL_CONTEXT,
            window,
        ))
        .loading(saving)
        .disabled(!enabled)
        .when(prominent, |button| button.label("Save"))
        .on_click(cx.listener(|this, _, window, cx| {
            this.document.update(cx, |d, cx| {
                d.save(None, window, cx);
            });
        }))
        .smooth_hover(
            if prominent {
                ButtonLook::Primary
            } else {
                ButtonLook::Ghost
            },
            &hover,
            cx,
        )
        .debug_selector(|| "editor-toolbar-save".into())
}

fn problems_button(
    counts: DiagnosticCounts,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Stateful<Div> {
    let hover = Hover::new("editor-problems", window, cx);
    let theme = cx.theme();
    let button = Button::new("editor-problems")
        .small()
        .cursor_pointer()
        .on_click(cx.listener(|this, _, window, cx| {
            let target = this.document.read(cx).target.clone();
            crate::ui::excerpts::open(crate::state::excerpts::Query::Problems, target, window, cx);
        }));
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
        .debug_selector(|| "editor-toolbar-problems".into())
}

fn severity_count(icon: Lucide, count: usize, color: Hsla) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .text_color(color)
        .child(Icon::new(icon).size(SEVERITY_ICON_SIZE).flex_none())
        .child(count::grouped(count))
}

fn svg_mode_switch(
    current: SvgMode,
    ready: bool,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Div {
    let theme = cx.theme();
    let track = h_flex()
        .flex_none()
        .items_center()
        .gap(SEGMENT_GAP)
        .p(SEGMENT_TRACK_PADDING)
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted);

    [SvgMode::Preview, SvgMode::Code]
        .into_iter()
        .fold(track, |track, mode| {
            let (id, label) = match mode {
                SvgMode::Preview => ("svg-preview", "Preview"),
                SvgMode::Code => ("svg-code", "Code"),
            };
            let selected = current == mode;
            let enabled = mode == SvgMode::Preview || ready;
            let hover = Hover::new(id, window, cx).enabled(enabled);
            track.child(
                Button::new(id)
                    .xsmall()
                    .cursor_pointer()
                    .label(label)
                    .selected(selected)
                    .toggled(selected)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.document
                            .update(cx, |d, cx| d.set_svg_mode(mode, window, cx));
                        if mode == SvgMode::Preview {
                            this.image_focus.focus(window, cx);
                        }
                    }))
                    .smooth_hover(ButtonLook::Segment { selected }, &hover, cx),
            )
        })
}

/// A thin vertical rule between toolbar action groups.
fn divider(cx: &App) -> Div {
    div()
        .flex_none()
        .mx_0p5()
        .w_px()
        .h(DIVIDER_HEIGHT)
        .bg(cx.theme().border)
}

#[cfg(test)]
mod tests {
    use super::{DiagnosticCounts, render};
    use crate::{
        state::{
            documents::{Documents, OpenFile},
            git::Git,
            projects::Projects,
            store::Store,
        },
        ui::editor_panel::EditorPanel,
    };
    use gpui_kit::{
        self as gpui,
        prelude::*,
        {Context, Entity, Pixels, TestAppContext, WeakEntity, Window, div, px},
    };
    use hive_core::{files::Snapshot, host::Host, projects::Target};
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

    struct ToolbarHost {
        panel: Entity<EditorPanel>,
        width: Pixels,
    }

    impl Render for ToolbarHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let toolbar = self.panel.update(cx, |panel, cx| render(panel, window, cx));
            div().w(self.width).child(toolbar)
        }
    }

    #[gpui::test]
    fn problems_and_save_stay_visible_when_a_long_path_wraps_above_the_actions(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui::init);
        let store = cx.new(Store::with_held_recovery);
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let git = cx.new(|cx| Git::new(projects, cx));
        let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
        let (host, cx) = cx.add_window_view(|window, cx| {
            let path = Path::new("packages/analytics/src/reporting/helpers/usage.js");
            let request = OpenFile {
                target: Target {
                    host: Host::Local,
                    project: "/unused/project".into(),
                    path: "/unused/project".into(),
                },
                path: path.into(),
                position: None,
                preview: true,
                placement: Default::default(),
            };
            let base = Snapshot::parse(path, b"export function track() {}\n").unwrap();
            let document = documents.update(cx, |documents, cx| {
                documents.open_edited_for_test(
                    request,
                    base,
                    "export function track() {\n  return 1;\n}\n",
                    window,
                    cx,
                )
            });
            document.update(cx, |doc, _| {
                doc.diagnostics = vec![
                    diagnostic(Some(DiagnosticSeverity::ERROR)),
                    diagnostic(Some(DiagnosticSeverity::WARNING)),
                ];
            });
            ToolbarHost {
                width: px(1000.),
                panel: cx.new(|cx| {
                    EditorPanel::with_document(document, git, WeakEntity::new_invalid(), window, cx)
                }),
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let wide_problems = cx.debug_bounds("editor-toolbar-problems").unwrap();
        let wide_save = cx.debug_bounds("editor-toolbar-save").unwrap();
        assert_eq!(wide_problems.center().y, wide_save.center().y);
        assert!(wide_problems.left() > px(192.));
        assert!(wide_save.right() <= px(1000.));

        host.update(cx, |host, cx| {
            host.width = px(240.);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let narrow_problems = cx.debug_bounds("editor-toolbar-problems").unwrap();
        let narrow_save = cx.debug_bounds("editor-toolbar-save").unwrap();
        assert!(narrow_problems.top() > wide_problems.top());
        assert!(narrow_save.top() > narrow_problems.top());
        for control in [narrow_problems, narrow_save] {
            assert!(
                control.size.width > px(0.)
                    && control.left() >= px(0.)
                    && control.right() <= px(240.)
            );
        }
    }
}

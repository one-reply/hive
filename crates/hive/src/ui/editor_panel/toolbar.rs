//! The editor header bar: compact file/symbol breadcrumbs on the left, then the actions on the
//! document. The file's problems, language server and Git changes live in the status bar
//! (`status`), which shows them only for a file that has them.
use super::*;
use crate::ui::key_hint;

const SEGMENT_GAP: Pixels = px(2.);
const SEGMENT_TRACK_PADDING: Pixels = px(2.);

pub(super) fn render(
    panel: &EditorPanel,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> impl IntoElement + use<> {
    let document = panel.document.read(cx);
    let raster = document.content.is_raster();
    let breadcrumbs = navigation::breadcrumbs(document, cx);
    let ready = document.base.is_some() && !document.path_busy;
    let actions = (!raster).then(|| code_actions(&panel.document, ready, window, cx));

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
        .child(breadcrumbs)
        .children(actions)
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
        .debug_selector(|| "editor-toolbar-actions".into())
        .flex_none()
        .gap_1()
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

#[cfg(test)]
mod tests {
    use super::render;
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
    use std::path::Path;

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
    fn document_actions_stay_visible_when_a_long_path_wraps_above_them(cx: &mut TestAppContext) {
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
            ToolbarHost {
                width: px(1000.),
                panel: cx.new(|cx| {
                    EditorPanel::with_document(document, git, WeakEntity::new_invalid(), window, cx)
                }),
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let wide = cx.debug_bounds("editor-toolbar-actions").unwrap();
        assert!(wide.left() > px(192.), "beside the breadcrumbs");
        assert!(wide.right() <= px(1000.));

        host.update(cx, |host, cx| {
            host.width = px(240.);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let narrow = cx.debug_bounds("editor-toolbar-actions").unwrap();
        assert!(narrow.top() > wide.top(), "below the wrapped path");
        assert!(
            narrow.size.width > px(0.) && narrow.left() >= px(0.) && narrow.right() <= px(240.)
        );
    }
}

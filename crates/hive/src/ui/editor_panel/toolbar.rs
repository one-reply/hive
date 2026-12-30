//! The editor header bar: compact file/symbol breadcrumbs, when Settings → Editor shows them,
//! then image zoom and the Preview / Code switch for SVG and Markdown.
//! Everything about the file's tools (problems, language server, dependency versions, Format,
//! Git changes) is in the status bar (`status`); Prepare agent draft is in the editor's
//! context menu.
use super::*;
use crate::state::documents::PreviewState;
use crate::ui::segmented::{Segment, custom_segmented};

/// `None` when there is nothing to put in the bar: the breadcrumbs are off and the file has
/// no controls of its own.
pub(super) fn render(
    panel: &EditorPanel,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Option<impl IntoElement + use<>> {
    let document = panel.document.read(cx);
    let breadcrumbs = document
        .shows_breadcrumbs()
        .then(|| navigation::breadcrumbs(document, cx));
    let ready = document.base.is_some() && !document.path_busy;
    let zoomable = document.content.shows_image()
        && document
            .content
            .preview()
            .is_some_and(|preview| matches!(preview.state, PreviewState::Ready { .. }));
    let controls = file_controls(&panel.document, ready, window, cx);
    let zoom_only = breadcrumbs.is_none() && controls.is_none();
    if zoom_only && !zoomable {
        return None;
    }
    let changes = status::change_choice(panel.changes)
        .filter(|_| !zoom_only)
        .map(|choose| {
            let hover = Hover::new("toolbar-show-changes", window, cx);
            Button::new("toolbar-show-changes")
                .cursor_pointer()
                .small()
                .icon(Lucide::GitCompareArrows)
                .label("Show changes")
                .on_click(
                    cx.listener(move |panel, _, window, cx| panel.show_changes(choose, window, cx)),
                )
                .smooth_hover(ButtonLook::Ghost, &hover, cx)
        });
    Some(
        h_flex()
            .id("file-toolbar")
            .debug_selector(|| "editor-toolbar".into())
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
            // The breadcrumbs grow to push the controls to the end; without them the controls
            // stay there.
            .when(breadcrumbs.is_none(), |bar| bar.justify_end())
            .children(breadcrumbs)
            .children(changes)
            .when(zoomable, |bar| {
                bar.child(image_preview::controls(&panel.image_zoom, window, cx))
            })
            .children(controls),
    )
}

/// `None` for a file that has no rendered form.
fn file_controls(
    document: &Entity<Document>,
    ready: bool,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Option<Div> {
    let mode = document.read(cx).content.preview_mode()?;
    Some(
        h_flex()
            .debug_selector(|| "editor-toolbar-actions".into())
            .flex_none()
            .items_center()
            .child(preview_mode_switch(mode, ready, window, cx)),
    )
}

fn preview_mode_switch(
    current: PreviewMode,
    ready: bool,
    window: &mut Window,
    cx: &mut Context<EditorPanel>,
) -> Div {
    let panel = cx.entity();
    custom_segmented(
        "editor-preview-mode",
        [
            Segment::new(PreviewMode::Preview, "Preview"),
            Segment::new(PreviewMode::Code, "Code").enabled(ready),
        ],
        current,
        move |mode, window, cx| {
            panel.update(cx, |this, cx| {
                this.document
                    .update(cx, |d, cx| d.set_preview_mode(mode, window, cx));
                if mode == PreviewMode::Preview {
                    this.image_focus.focus(window, cx);
                }
            });
        },
        window,
        cx,
    )
    .flex_none()
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::{
        state::{
            documents::{Content, Documents, OpenFile, PreviewState},
            git::Git,
            projects::Projects,
            store::Store,
        },
        ui::editor_panel::EditorPanel,
    };
    use gpui_kit::{
        self as gpui,
        prelude::*,
        {
            Context, Entity, PinchEvent, Pixels, RenderImage, ScrollDelta, ScrollEvent,
            TestAppContext, WeakEntity, Window, div, point, px,
        },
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
            div().w(self.width).children(toolbar)
        }
    }

    fn open<'a>(
        path: &'static str,
        breadcrumbs: bool,
        cx: &'a mut TestAppContext,
    ) -> (Entity<ToolbarHost>, &'a mut gpui::VisualTestContext) {
        let panel = make_panel(path, breadcrumbs, cx);
        cx.add_window_view(|window, cx| ToolbarHost {
            width: px(1000.),
            panel: cx.new(|cx| panel(window, cx)),
        })
    }

    fn make_panel(
        path: &'static str,
        breadcrumbs: bool,
        cx: &mut TestAppContext,
    ) -> impl FnOnce(&mut Window, &mut Context<EditorPanel>) -> EditorPanel + use<> {
        cx.update(gpui::init);
        let store = cx.new(|cx| {
            let mut store = Store::with_held_recovery(cx);
            store.state.settings.files.breadcrumbs = breadcrumbs;
            store
        });
        let projects = cx.new(|cx| Projects::new(&store, cx));
        let git = cx.new(|cx| Git::new(projects, cx));
        let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
        move |window, cx| {
            let path = Path::new(path);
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
            let base = Snapshot::parse(path, b"{}\n").unwrap();
            let document = documents.update(cx, |documents, cx| {
                documents.open_edited_for_test(request, base, "{ }\n", window, cx)
            });
            EditorPanel::with_document(document, git, WeakEntity::new_invalid(), window, cx)
        }
    }

    fn draw(cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui::test]
    fn image_buttons_pinch_and_wheel_control_the_same_preview(cx: &mut TestAppContext) {
        let panel = make_panel("image.png", false, cx);
        let (panel, cx) = cx.add_window_view(panel);
        let document = cx.read(|cx| panel.read(cx).document.clone());
        draw(cx);
        assert!(cx.debug_bounds("image-zoom-in").is_none());
        document.update(cx, |doc, cx| {
            let Content::Raster(preview) = &mut doc.content else {
                panic!("expected a raster")
            };
            preview.state = PreviewState::Ready {
                image: RenderImage::new(vec![::image::Frame::new(::image::RgbaImage::new(1, 1))])
                    .into(),
                omitted_resources: false,
            };
            cx.notify();
        });
        let scale = |cx: &gpui::VisualTestContext| cx.read(|cx| panel.read(cx).image_zoom.scale());
        let click = |id, cx: &mut gpui::VisualTestContext| {
            draw(cx);
            let center = cx.debug_bounds(id).unwrap().center();
            cx.simulate_click(center, Default::default());
        };
        click("image-zoom-in", cx);
        assert!(scale(cx) > 1.);
        click("image-fit", cx);
        assert_eq!(scale(cx), 1.);
        click("image-zoom-out", cx);
        assert!(scale(cx) < 1.);
        click("image-fit", cx);
        draw(cx);
        let position = cx.debug_bounds("file-image").unwrap().center();
        cx.simulate_mouse_move(position, None, Default::default());
        cx.simulate_event(PinchEvent {
            position,
            delta: 1.,
            ..Default::default()
        });
        assert_eq!(scale(cx), 2.);
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -1.)),
            ..Default::default()
        });
        assert!(scale(cx) < 2.);
    }

    #[gpui::test]
    fn a_source_file_has_no_bar_while_breadcrumbs_are_off(cx: &mut TestAppContext) {
        let (_, cx) = open("src/reporting/usage.js", false, cx);
        draw(cx);
        assert!(cx.debug_bounds("editor-toolbar").is_none());
    }

    #[gpui::test]
    fn breadcrumbs_turned_on_show_only_the_path_of_a_source_file(cx: &mut TestAppContext) {
        let (_, cx) = open("src/reporting/usage.js", true, cx);
        draw(cx);
        assert!(cx.debug_bounds("editor-toolbar").is_some());
        assert!(cx.debug_bounds("editor-toolbar-actions").is_none());
    }

    #[gpui::test]
    fn a_manifest_has_no_controls_of_its_own(cx: &mut TestAppContext) {
        let (_, cx) = open("package.json", false, cx);
        draw(cx);
        assert!(cx.debug_bounds("editor-toolbar").is_none());
    }

    #[gpui::test]
    fn svg_controls_keep_the_end_of_the_bar_without_breadcrumbs(cx: &mut TestAppContext) {
        let (_, cx) = open("assets/logo.svg", false, cx);
        draw(cx);
        let bar = cx.debug_bounds("editor-toolbar").unwrap();
        let controls = cx.debug_bounds("editor-toolbar-actions").unwrap();
        assert!(
            controls.left() > bar.center().x,
            "at the end, not the start"
        );
        assert!(controls.right() <= bar.right());
    }

    #[gpui::test]
    fn markdown_gets_the_preview_switch(cx: &mut TestAppContext) {
        let (_, cx) = open("docs/README.md", false, cx);
        draw(cx);
        assert!(cx.debug_bounds("editor-toolbar-actions").is_some());
    }

    #[gpui::test]
    fn svg_controls_stay_visible_when_a_long_path_wraps_above_them(cx: &mut TestAppContext) {
        let (host, cx) = open(
            "packages/analytics/src/reporting/helpers/logo.svg",
            true,
            cx,
        );
        draw(cx);
        let wide = cx.debug_bounds("editor-toolbar-actions").unwrap();
        assert!(wide.left() > px(192.), "beside the breadcrumbs");
        assert!(wide.right() <= px(1000.));

        host.update(cx, |host, cx| {
            host.width = px(240.);
            cx.notify();
        });
        draw(cx);
        let narrow = cx.debug_bounds("editor-toolbar-actions").unwrap();
        assert!(narrow.top() > wide.top(), "below the wrapped path");
        assert!(
            narrow.size.width > px(0.) && narrow.left() >= px(0.) && narrow.right() <= px(240.)
        );
    }
}

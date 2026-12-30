//! Frames and spacing for individual workspace panels.
use super::*;

pub(crate) const PANEL_GAP: Pixels = px(5.);
pub(super) const PANEL_RADIUS: Rems = rems(9. / 16.);
pub(super) const FRAME_BORDER: Pixels = px(1.);

// Applying the full margin before the sidebar moves resizes every PTY twice.
pub(super) fn sidebar_layout(width: Pixels, openness: f32) -> (Pixels, Pixels) {
    (width * openness, WORKSPACE_MARGIN * (1. - openness))
}

pub(super) fn sidebar_slot(
    content: impl IntoElement,
    width: Pixels,
    visible_width: Pixels,
    background: Hsla,
) -> Div {
    // GPUI keys cached views by their clip. Keep it fixed and cover the hidden rows.
    let cover = visible_width < width && background.a == 1.;
    div()
        .h_full()
        .w(visible_width)
        .flex_none()
        .when(background.a < 1., |slot| slot.overflow_hidden())
        .child(
            div()
                .relative()
                .w(width)
                .h_full()
                .overflow_hidden()
                .child(content)
                .when(cover, |panel| {
                    panel.child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(visible_width)
                            .bg(background)
                            .occlude(),
                    )
                }),
        )
}

pub(super) fn with_inspector(
    row: Div,
    center: Stateful<Div>,
    inspector: Div,
    width: Pixels,
    openness: f32,
    background: Hsla,
) -> Div {
    // Keep the gap inside the slot so it can shrink to zero in a narrow window.
    let center = v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .child(center.mr(PANEL_GAP * openness));
    let panel = inspector.h_full().w(width).flex_none().overflow_hidden();
    let slot = v_flex()
        .h_full()
        .w(width * openness)
        .flex_shrink_0()
        .items_end();
    if openness >= 1. || background.a < 1. {
        return row.child(center).child(slot.overflow_hidden().child(panel));
    }
    // Keep the inspector's clip fixed for GPUI's cache. The dock covers its hidden
    // part and takes pointer events there, even when the dock itself is fading in.
    row.flex_row_reverse()
        .justify_start()
        .child(slot.child(panel))
        .child(center.bg(background).occlude())
}

/// GPUI clips children to a rectangle. Cover their corners before the frame's border is drawn.
pub(crate) fn workspace_frame(content: Div, window: &Window, cx: &App) -> Div {
    let radius = PANEL_RADIUS.to_pixels(window.rem_size());
    // GPUI snaps stroke widths. Keep the fractional part of the radius in the curve.
    let mask_width = radius.ceil();
    content
        .relative()
        .rounded(radius)
        .bg(cx.theme().background)
        .border(FRAME_BORDER)
        .border_color(cx.theme().border)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                // Align the mask's inner edge with the outer edge of the frame.
                .inset(-(mask_width + FRAME_BORDER))
                .rounded(radius + mask_width)
                .border(mask_width)
                .border_color(cx.theme().title_bar),
        )
}

#[cfg(test)]
mod tests {
    use super::{WORKSPACE_MARGIN, sidebar_layout, workspace_frame};
    use gpui_kit as gpui;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, TestAppContext, Window, div, px, red};

    #[test]
    fn closing_sidebar_never_shrinks_the_terminal_area() {
        let width = px(280.);
        assert_eq!(sidebar_layout(width, 1.), (width, px(0.)));
        let mut previous = width;
        for openness in [0.75, 0.5, 0.25, 0.] {
            let (sidebar, margin) = sidebar_layout(width, openness);
            assert!(sidebar + margin <= previous);
            previous = sidebar + margin;
        }
        assert_eq!(previous, WORKSPACE_MARGIN);
    }

    #[derive(Default)]
    struct Panel {
        builds: usize,
        clicks: usize,
    }
    impl Render for Panel {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.builds += 1;
            div()
                .id("row")
                .size_full()
                .bg(red())
                .on_click(cx.listener(|this, _, _, _| this.clicks += 1))
        }
    }

    #[gpui::test]
    fn sliding_sidebar_reuses_its_contents_and_only_accepts_visible_clicks(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{Entity, Pixels, blue, point};

        struct Drawer(Entity<Panel>, Pixels);
        impl Render for Drawer {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let panel = super::super::cached(&self.0);
                div()
                    .size_full()
                    .flex()
                    .child(super::sidebar_slot(panel, px(200.), self.1, blue()))
            }
        }

        cx.update(gpui_kit::init);
        let (drawer, cx) =
            cx.add_window_view(|_, cx| Drawer(cx.new(|_| Panel::default()), px(200.)));
        let panel = drawer.read_with(cx, |drawer, _| drawer.0.clone());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let builds = panel.read_with(cx, |panel, _| panel.builds);
        drawer.update(cx, |drawer, cx| {
            drawer.1 = px(100.);
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(panel.read(cx).builds, builds);
            let quads = window.painted_quads();
            let row = quads.iter().find(|q| q.background == red().into()).unwrap();
            let mask = quads
                .iter()
                .find(|q| q.background == blue().into())
                .unwrap();
            assert!(row.order < mask.order);
            assert_eq!(mask.bounds.left(), row.bounds.center().x);
            assert_eq!(mask.bounds.right(), row.bounds.right());
        });
        cx.simulate_click(point(px(150.), px(10.)), Default::default());
        assert_eq!(panel.read_with(cx, |panel, _| panel.clicks), 0);
        cx.simulate_click(point(px(50.), px(10.)), Default::default());
        assert_eq!(panel.read_with(cx, |panel, _| panel.clicks), 1);
    }

    #[gpui::test]
    fn sliding_inspector_reuses_rows_and_leaves_the_dock_interactive(cx: &mut TestAppContext) {
        use gpui_kit::{Entity, Hsla, Pixels, blue, green, point};

        struct Workspace {
            panel: Entity<Panel>,
            width: Pixels,
            openness: f32,
            background: Hsla,
            clicks: usize,
        }
        impl Render for Workspace {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let center = div()
                    .id("center")
                    .flex_1()
                    .bg(green())
                    .on_click(cx.listener(|this, _, _, _| this.clicks += 1));
                super::with_inspector(
                    div().flex().w(self.width).h(px(100.)),
                    center,
                    div().child(super::super::cached(&self.panel)),
                    px(200.),
                    self.openness,
                    self.background,
                )
            }
        }

        cx.update(gpui_kit::init);
        let (workspace, cx) = cx.add_window_view(|_, cx| Workspace {
            panel: cx.new(|_| Panel::default()),
            width: px(400.),
            openness: 1.,
            background: blue(),
            clicks: 0,
        });
        let panel = workspace.read_with(cx, |ws, _| ws.panel.clone());
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let quads = window.painted_quads();
            let dock = quads
                .iter()
                .find(|q| q.background == green().into())
                .unwrap();
            let inspector = quads.iter().find(|q| q.background == red().into()).unwrap();
            assert_eq!(
                dock.bounds.right() + super::PANEL_GAP.scale(window.scale_factor()),
                inspector.bounds.left()
            );
        });
        let builds = panel.read_with(cx, |panel, _| panel.builds);
        workspace.update(cx, |ws, cx| {
            ws.openness = 0.5;
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(panel.read(cx).builds, builds);
            let quads = window.painted_quads();
            let row = quads.iter().find(|q| q.background == red().into()).unwrap();
            let dock = quads
                .iter()
                .find(|q| q.background == blue().into())
                .unwrap();
            assert!(row.order < dock.order);
            assert_eq!(dock.bounds.right(), row.bounds.center().x);
        });
        cx.simulate_click(point(px(250.), px(10.)), Default::default());
        assert_eq!(panel.read_with(cx, |panel, _| panel.clicks), 0);
        cx.simulate_click(point(px(350.), px(10.)), Default::default());
        assert_eq!(workspace.read_with(cx, |ws, _| ws.clicks), 1);
        assert_eq!(panel.read_with(cx, |panel, _| panel.clicks), 1);

        workspace.update(cx, |ws, cx| {
            ws.background.a = 0.5;
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let quads = window.painted_quads();
            let row = quads.iter().find(|q| q.background == red().into()).unwrap();
            assert_eq!(row.content_mask.bounds.left(), row.bounds.center().x);
        });

        // A slot wider than the workspace still starts at the same edge as at rest.
        workspace.update(cx, |ws, cx| {
            ws.background = blue();
            ws.width = px(80.);
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let quads = window.painted_quads();
            let row = quads.iter().find(|q| q.background == red().into()).unwrap();
            assert_eq!(row.bounds.center().x, Default::default());
        });
    }

    struct Dock;

    impl Render for Dock {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let content = div().size_full().child(div().size_full().bg(red()));
            workspace_frame(content, window, cx)
        }
    }

    #[gpui::test]
    fn mask_follows_the_frame_curve_over_square_children(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        for font_size in [12., 15., 24.] {
            let (_, cx) = cx.add_window_view(|window, _| {
                window.set_rem_size(px(font_size));
                Dock
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let quads = window.painted_quads();
                let frame = quads
                    .iter()
                    .find(|q| q.border_color == cx.theme().border)
                    .unwrap();
                let child = quads.iter().find(|q| q.background == red().into()).unwrap();
                let mask = quads
                    .iter()
                    .find(|q| q.border_color == cx.theme().title_bar)
                    .unwrap();
                assert!(child.order < mask.order && mask.order < frame.order);
                let width = mask.border_widths.top;
                assert_eq!(mask.bounds, frame.bounds.dilate(width));
                assert_eq!(
                    mask.corner_radii.top_left - width,
                    frame.corner_radii.top_left
                );
                assert_eq!(child.bounds.dilate(frame.border_widths.top), frame.bounds);
            });
        }
    }
}

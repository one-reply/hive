//! The shared frame around the dock, inspectors and Pipelines.
use super::*;

const WORKSPACE_RADIUS: Rems = rems(0.75);
const WORKSPACE_BORDER: Pixels = px(1.);

/// GPUI clips children to a rectangle. Paint the window background outside the curve
/// after the dock and drawers, before GPUI draws the frame's own translucent border.
pub(super) fn workspace_frame(content: Div, window: &Window, cx: &App) -> Div {
    let radius = WORKSPACE_RADIUS.to_pixels(window.rem_size());
    // GPUI snaps stroke widths. Keep the fractional part of the radius in the curve.
    let mask_width = radius.ceil();
    content
        .relative()
        .rounded(radius)
        .bg(cx.theme().background)
        .border(WORKSPACE_BORDER)
        .border_color(cx.theme().border)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                // Align the mask's inner edge with the outer edge of the frame.
                .inset(-(mask_width + WORKSPACE_BORDER))
                .rounded(radius + mask_width)
                .border(mask_width)
                .border_color(cx.theme().title_bar),
        )
}

#[cfg(test)]
mod tests {
    use super::workspace_frame;
    use gpui_kit as gpui;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, TestAppContext, Window, div, px, red};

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

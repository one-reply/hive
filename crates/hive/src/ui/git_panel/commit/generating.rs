//! Two lights travel around the commit field, behind the draft and its controls.
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

const LAP: Duration = Duration::from_secs(3);
const RIM: Pixels = px(1.5);
const GLOW: Pixels = px(32.);
const CORE: Pixels = px(8.);
const TINT: f32 = 0.08;
const TRACK_OPACITY: f32 = 0.22;

pub(super) fn rim() -> impl IntoElement {
    // Repeating GPUI animations hold the first frame under Reduce Motion.
    div()
        .absolute()
        .inset(-RIM)
        .overflow_hidden()
        .with_animation(
            "commit-message-rim",
            Animation::new(LAP).repeat(),
            |frame, phase| {
                let lights = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| paint_rim(bounds, phase, window, cx),
                );
                frame.child(lights.absolute().inset_0())
            },
        )
}

fn paint_rim(bounds: Bounds<Pixels>, phase: f32, window: &mut Window, cx: &App) {
    let theme = cx.theme();
    let accent = theme.ring;
    let blue = accent.blend(theme.cyan.alpha(0.55));
    let violet = accent.blend(theme.magenta.alpha(0.45));
    let position = edge_position(bounds, phase);
    let opposite = bounds.center() * 2. - position;
    window.paint_quad(fill(bounds, accent.alpha(TRACK_OPACITY)));
    for (center, color) in [(position, blue), (opposite, violet)] {
        for (spread, ink) in [(GLOW, color), (CORE, accent)] {
            window.paint_drop_shadows(
                Bounds::centered_at(center, size(spread * 2., spread * 2.)),
                spread.into(),
                &[BoxShadow::new(px(0.), px(0.), ink).blur_radius(spread / 1.5)],
            );
        }
    }

    // TextField is translucent. Leave only a faint tint under the text.
    let radius = theme.radius_lg;
    window
        .paint_quad(fill(bounds.dilate(-RIM), theme.sidebar.alpha(1. - TINT)).corner_radii(radius));
    // GPUI clips children to a rectangle. Mask the light outside the rounded rim.
    let outer = radius + RIM;
    let mask = outer.ceil();
    window.paint_quad(
        outline(bounds.dilate(mask), theme.sidebar, BorderStyle::Solid)
            .corner_radii(outer + mask)
            .border_widths(mask),
    );
}

/// Each half-lap traverses one long and one short edge at the same speed.
fn edge_position(bounds: Bounds<Pixels>, phase: f32) -> Point<Pixels> {
    let half_laps = phase.fract() * 2.;
    let distance = bounds.half_perimeter() * half_laps.fract();
    let offset = point(
        distance.min(bounds.size.width),
        (distance - bounds.size.width).max(px(0.)),
    );
    if half_laps < 1. {
        bounds.origin + offset
    } else {
        bounds.bottom_right() - offset
    }
}

#[cfg(test)]
mod tests {
    use super::{TRACK_OPACITY, edge_position, rim};
    use gpui_kit as gpui;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::prelude::*;
    use gpui_kit::{Bounds, Context, TestAppContext, Window, div, point, px, size};

    #[test]
    fn light_travels_both_axes_and_loops_without_a_jump() {
        let bounds = Bounds::new(point(px(12.), px(30.)), size(px(240.), px(80.)));
        assert_eq!(edge_position(bounds, 0.), bounds.origin);
        assert_eq!(edge_position(bounds, 0.375), bounds.top_right());
        assert_eq!(edge_position(bounds, 0.5), bounds.bottom_right());
        assert_eq!(edge_position(bounds, 0.875), bounds.bottom_left());
        assert_eq!(edge_position(bounds, 1.), bounds.origin);
    }

    struct Generating;

    impl Render for Generating {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(rim())
        }
    }

    #[gpui::test]
    fn reduced_motion_keeps_the_rim_without_requesting_frames(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|_, _| Generating);
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let track = cx.theme().ring.alpha(TRACK_OPACITY).into();
            assert!(window.painted_quads().iter().any(|q| q.background == track));
            assert_eq!(window.simulate_next_frame(cx), 0);
        });
    }
}

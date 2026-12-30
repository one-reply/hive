//! Both sidebars use the same grip as the terminal splits.
use super::*;
use gpui_kit::base::{ResizeHandle, resize_handle};
use gpui_kit::component::resizable::resize_grip_appearance;
use hive_core::settings::{clamp_git_panel_width, clamp_sidebar_width};

pub(super) struct SidebarResize {
    side: Side,
    start_x: Pixels,
    start_width: Pixels,
}

impl SidebarResize {
    // Preserve the grab offset, even when the press was near the edge of the hit area.
    fn width_at(&self, x: Pixels) -> Pixels {
        let delta = x - self.start_x;
        match self.side {
            Side::Left => px(clamp_sidebar_width((self.start_width + delta).into())),
            Side::Right => px(clamp_git_panel_width((self.start_width - delta).into())),
        }
    }
}

fn sidebar_grip(side: Side, width: Pixels) -> (Div, ResizeHandle<Side, Empty>) {
    // The grip straddles the anchor's left edge. On the left, use the tree's padding.
    let inset = (PANEL_GAP / 2.).ceil();
    let anchor = div().absolute().top_0().bottom_0().w_0();
    let (id, anchor) = match side {
        Side::Left => ("sidebar-resize", anchor.left(width - inset)),
        Side::Right => ("git-resize", anchor.right(width + inset)),
    };
    let grip = resize_handle(id, Axis::Horizontal)
        .with_appearance(resize_grip_appearance())
        .on_drag(side, |_, _, _, cx| cx.new(|_| Empty));
    (anchor, grip)
}

impl Workspace {
    pub(super) fn render_sidebar_resize_handle(&self, side: Side, cx: &mut Context<Self>) -> Div {
        let width = match side {
            Side::Left => self.sidebar_width,
            Side::Right => self.git_width,
        };
        let (anchor, grip) = sidebar_grip(side, width);
        let grip = grip
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.resizing_sidebar = Some(SidebarResize {
                        side,
                        start_x: event.position.x,
                        start_width: width,
                    });
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Side>, _, cx| {
                    if *event.drag(cx) == side
                        && let Some(drag) = &this.resizing_sidebar
                    {
                        this.resize_sidebar(side, drag.width_at(event.event.position.x), cx);
                    }
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_sidebar_resize))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_sidebar_resize));

        anchor.child(grip)
    }

    fn resize_sidebar(&mut self, side: Side, width: Pixels, cx: &mut Context<Self>) {
        let current = match side {
            Side::Left => &mut self.sidebar_width,
            Side::Right => &mut self.git_width,
        };
        if *current != width {
            *current = width;
            cx.notify();
        }
    }

    fn finish_sidebar_resize(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.resizing_sidebar.take() else {
            return;
        };
        // A quick drag can end before GPUI delivers its first drag move.
        let width = drag.width_at(event.position.x);
        self.resize_sidebar(drag.side, width, cx);
        if width == drag.start_width {
            return;
        }
        AppState::get(cx)
            .store
            .clone()
            .update(cx, |store, cx| match drag.side {
                Side::Left => store.set_sidebar_width(width.into(), cx),
                Side::Right => store.set_git_panel_width(width.into(), cx),
            });
    }
}

#[cfg(test)]
mod tests {
    use super::{Side, SidebarResize, sidebar_grip};
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, Modifiers, MouseButton, TestAppContext, Window, div, point, px};
    use hive_core::settings::{GIT_PANEL_WIDTH_MIN, SIDEBAR_WIDTH_MIN};

    #[test]
    fn dragging_from_off_center_preserves_the_grab_offset_and_width_limits() {
        for (side, direction, min) in [
            (Side::Left, 1., SIDEBAR_WIDTH_MIN),
            (Side::Right, -1., GIT_PANEL_WIDTH_MIN),
        ] {
            let drag = SidebarResize {
                side,
                start_x: px(357.),
                start_width: px(360.),
            };
            assert_eq!(drag.width_at(px(357.)), px(360.));
            assert_eq!(drag.width_at(px(357. + direction * 40.)), px(400.));
            assert_eq!(drag.width_at(px(357. - direction * 300.)), px(min));
        }
    }

    struct Sidebars;
    impl Render for Sidebars {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .w(px(900.))
                .h(px(200.))
                .children([Side::Left, Side::Right].map(|side| {
                    let (anchor, grip) = sidebar_grip(side, px(300.));
                    anchor.child(grip)
                }))
        }
    }

    #[gpui::test]
    fn only_the_hovered_grip_appears_and_lengthens_during_drag(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|_, _| Sidebars);
        let grips = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let scale = window.scale_factor();
                window
                    .painted_quads()
                    .iter()
                    .filter(|quad| quad.bounds.size.width == px(3.).scale(scale))
                    .map(|quad| (quad.bounds.left(), quad.bounds.size.height))
                    .collect::<Vec<_>>()
            })
        };
        assert!(grips(cx).is_empty());
        let scale = cx.update(|window, _| window.scale_factor());
        let none = Modifiers::none();
        for edge in [300., 600.] {
            let at = |dx| point(px(edge + dx), px(60.));
            let expected = |height| [(px(edge - 4.).scale(scale), px(height).scale(scale))];
            cx.simulate_mouse_move(at(0.), None, none);
            assert_eq!(grips(cx), expected(20.));
            cx.simulate_mouse_down(at(0.), MouseButton::Left, none);
            cx.simulate_mouse_move(at(12.), MouseButton::Left, none);
            cx.simulate_mouse_move(at(40.), MouseButton::Left, none);
            assert_eq!(grips(cx), expected(44.));
            cx.simulate_mouse_up(at(40.), MouseButton::Left, none);
            assert!(grips(cx).is_empty());
        }
    }
}

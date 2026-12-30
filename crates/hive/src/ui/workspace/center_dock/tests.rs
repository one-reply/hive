use super::{CenterDock, PANEL_GAP, frame};
use gpui_kit as gpui;
use gpui_kit::component::dock::{BasePanel, DockLayout, PanelEvent};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, TestAppContext, Window, blue, div,
    green, px, red,
};

struct Pane(FocusHandle, Hsla);

impl BasePanel for Pane {
    fn panel_name(&self) -> &'static str {
        "Pane"
    }
}

impl EventEmitter<PanelEvent> for Pane {}

impl Focusable for Pane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(self.1)
    }
}

#[gpui::test]
fn nested_groups_leave_a_gap_only_between_frames(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        let (window, _) = gpui_kit::open_window(Default::default(), cx, |window, cx| {
            let dock = CenterDock::dock_area("split", window, cx);
            let mut group =
                |color| DockLayout::tabs().panel(cx.new(|cx| Pane(cx.focus_handle(), color)));
            let right = DockLayout::v_split()
                .child(group(green()), None)
                .child(group(blue()), None);
            let layout = DockLayout::h_split()
                .child(group(red()), None)
                .child(right, None);
            dock.update(cx, |dock, cx| dock.set_center(layout, window, cx));
            dock
        })
        .unwrap();
        window
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                let scale = window.scale_factor();
                let quads = window.painted_quads();
                let pane = |color: Hsla| {
                    quads
                        .iter()
                        .find(|q| q.background == color.into())
                        .unwrap()
                        .bounds
                        .dilate(frame::FRAME_BORDER.scale(scale))
                };
                let (left, top, bottom) = (pane(red()), pane(green()), pane(blue()));
                let viewport = window.viewport_size().scale(scale);
                let gap = PANEL_GAP.scale(scale);
                let tabs = (super::super::TAB_BAR_HEIGHT + frame::FRAME_BORDER * 2.).scale(scale);
                assert_eq!(left.left(), px(0.).scale(scale));
                assert_eq!(left.top(), tabs + gap);
                assert_eq!(left.right() + gap, top.left());
                assert_eq!(top.bottom() + gap + tabs + gap, bottom.top());
                assert_eq!(bottom.right(), viewport.width);
                assert_eq!(bottom.bottom(), viewport.height);
            })
            .unwrap();
    });
}

//! Zooming, resizing, swapping and naming panes, through the actions of a drawn tab.
// Not a glob import of the panel: it would bring in GPUI's `test` attribute in place of std's.
use super::{
    FocusPaneLeft, FocusPaneRight, ResizePaneDown, ResizePaneRight, Reveal, SwapPaneRight,
    TerminalPanel, TerminalView, ToggleZoom,
};
use crate::state::terminal_session::TerminalSession;
use gpui_kit as gpui;
use gpui_kit::prelude::*;
use gpui_kit::{
    Axis, Bounds, Context, Entity, Hsla, Modifiers, MouseButton, ScaledPixels, TestAppContext,
    VisualTestContext, WeakEntity, Window, div, point, px,
};
use hive_core::host::Host;
use hive_core::state::workspace::{Layout, Tab};

/// The window shows the tab alone, without the dock around it.
struct Stage {
    panel: Entity<TerminalPanel>,
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.panel.clone())
    }
}

/// A pane with no shell: arranging panes does not depend on one.
fn pane(window: &mut Window, cx: &mut gpui_kit::App) -> Entity<TerminalView> {
    let session = cx.new(|_| TerminalSession::starting_for_test());
    cx.new(|cx| TerminalView::with_session(session, None, window, cx))
}

/// Two panes side by side, the left one active and holding the keyboard.
fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<TerminalPanel>,
    [Entity<TerminalView>; 2],
    &mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    let mut panes = None;
    let (stage, cx) = cx.add_window_view(|window, cx| {
        let (left, right) = (pane(window, cx), pane(window, cx));
        let panel = TerminalPanel::open_with_view(
            &Host::Local,
            left.clone(),
            Reveal::Requested,
            WeakEntity::new_invalid(),
            window,
            cx,
        );
        panel.update(cx, |panel, cx| {
            panel.insert_pane(right.clone(), Axis::Horizontal, window, cx);
            panel.focus_pane(left.clone(), window, cx);
        });
        panes = Some([left, right]);
        Stage { panel }
    });
    let panel = cx.read(|cx| stage.read(cx).panel.clone());
    // The first frame measures the panes, the second lays them out by those sizes.
    draw(cx);
    draw(cx);
    (panel, panes.expect("the window was built"), cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// Runs `action` as its shortcut would, from the focused pane.
fn press(action: impl gpui_kit::Action, cx: &mut VisualTestContext) {
    cx.dispatch_action(action);
    draw(cx);
}

fn widths(panel: &Entity<TerminalPanel>, cx: &mut VisualTestContext) -> Vec<f32> {
    cx.read(|cx| {
        let (state, _) = panel.read(cx).split_states.values().next().unwrap();
        state
            .read(cx)
            .sizes()
            .iter()
            .map(|s| f32::from(*s))
            .collect()
    })
}

fn zoomed(panel: &Entity<TerminalPanel>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| panel.read(cx).zoomed)
}

fn has_keyboard(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| view.read(cx).focus_handle().is_focused(window))
}

/// One border per visible tile, in reading order.
fn frames(cx: &mut VisualTestContext) -> Vec<(Bounds<ScaledPixels>, Hsla)> {
    use gpui_kit::component::ActiveTheme as _;

    cx.update(|window, cx| {
        let theme = cx.theme();
        let accent = crate::ui::theme::readable(theme.ring, theme.background);
        let mut frames = Vec::new();
        for quad in window.painted_quads() {
            assert_ne!(quad.background, accent.into(), "unexpected focus bar");
            if quad.border_widths.top == px(1.).scale(window.scale_factor())
                && quad.corner_radii.top_left == px(9.).scale(window.scale_factor())
            {
                let radius = quad.corner_radii.top_left;
                assert_eq!(quad.corner_radii.top_right, radius);
                assert_eq!(quad.corner_radii.bottom_left, radius);
                assert_eq!(quad.corner_radii.bottom_right, radius);
                frames.push((quad.bounds, quad.border_color));
            }
        }
        frames.sort_by_key(|(bounds, _)| (bounds.top(), bounds.left()));
        // GPUI paints each side of a rounded border with the same bounds and color.
        frames.dedup();
        frames
    })
}

#[gpui::test]
fn nested_splits_leave_one_gap_between_tiles_on_both_axes(cx: &mut TestAppContext) {
    let (panel, _, cx) = setup(cx);
    cx.update(|window, cx| {
        let bottom = pane(window, cx);
        panel.update(cx, |panel, cx| {
            panel.insert_pane(bottom, Axis::Vertical, window, cx)
        });
    });
    draw(cx);
    draw(cx);
    let tiles = frames(cx);
    let [(top, _), (right, _), (bottom, _)] = tiles.as_slice() else {
        panic!("expected three tiles: {tiles:?}");
    };
    let gap = cx.update(|window, _| px(5.).scale(window.scale_factor()));
    assert_eq!(top.left(), ScaledPixels(0.));
    assert_eq!(top.top(), ScaledPixels(0.));
    assert_eq!(top.right() + gap, right.left());
    assert_eq!(top.bottom() + gap, bottom.top());
    assert_eq!(bottom.right(), top.right());
    assert_eq!(right.top(), top.top());
    assert_eq!(right.bottom(), bottom.bottom());
}

#[gpui::test]
fn focus_changes_the_tile_border_without_moving_it(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;

    let (panel, [left, right], cx) = setup(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let before = frames(cx);
    let [(first, active), (second, idle)] = before.as_slice() else {
        panic!("expected two tiles: {before:?}");
    };
    assert_eq!(*idle, cx.read(|cx| cx.theme().border));
    assert_ne!(active, idle);
    assert!(has_keyboard(&left, cx));
    press(FocusPaneRight, cx);
    assert!(has_keyboard(&right, cx));
    let moved = [(*first, *idle), (*second, *active)];
    assert_eq!(frames(cx), moved);

    press(ToggleZoom, cx);
    let single = frames(cx);
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].1, *idle);
    press(ToggleZoom, cx);
    assert_eq!(frames(cx), moved);
    cx.simulate_click(point(px(50.), px(50.)), Modifiers::none());
    draw(cx);
    assert!(has_keyboard(&left, cx));
    assert_eq!(frames(cx), before);
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.close_pane(&left, Reveal::Requested, window, cx)
        })
    });
    draw(cx);
    assert!(has_keyboard(&right, cx));
    assert_eq!(frames(cx), single);
}

#[gpui::test]
fn the_focus_outline_crossfades_unless_motion_is_reduced(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (_, [left, right], cx) = setup(cx);
    let before = frames(cx);
    press(FocusPaneRight, cx);
    assert!(has_keyboard(&right, cx));
    cx.executor().advance_clock(Duration::from_millis(80));
    draw(cx);
    let middle = frames(cx);
    assert_eq!(middle.len(), 2);
    for (_, color) in middle {
        assert_ne!(color, before[0].1);
        assert_ne!(color, before[1].1);
    }
    cx.executor().advance_clock(Duration::from_millis(80));
    draw(cx);
    assert_eq!(frames(cx)[1].1, before[0].1);
    assert_eq!(frames(cx)[0].1, before[1].1);

    cx.update(|_, cx| cx.set_reduce_motion(true));
    press(FocusPaneLeft, cx);
    assert!(has_keyboard(&left, cx));
    assert_eq!(frames(cx), before);
}

#[gpui::test]
fn resize_keys_move_the_divider_beside_the_pane_and_the_sizes_are_saved(cx: &mut TestAppContext) {
    let (panel, [_, right], cx) = setup(cx);
    let before = widths(&panel, cx);

    press(ResizePaneRight, cx);
    let after = widths(&panel, cx);
    assert_eq!(after, [before[0] + 40., before[1] - 40.]);
    cx.read(|cx| {
        let Tab::Terminal {
            panes: Layout::Split { sizes, .. },
            ..
        } = panel.read(cx).snapshot(cx)
        else {
            panic!("a split");
        };
        assert_eq!(sizes, after);
    });

    // The last pane has its divider on the left: moving it right gives the left one more.
    cx.update(|window, cx| panel.update(cx, |p, cx| p.focus_pane(right.clone(), window, cx)));
    draw(cx);
    press(ResizePaneRight, cx);
    assert_eq!(widths(&panel, cx), [before[0] + 80., before[1] - 80.]);

    // No divider runs that way.
    press(ResizePaneDown, cx);
    assert_eq!(widths(&panel, cx), [before[0] + 80., before[1] - 80.]);
}

#[gpui::test]
fn a_dragged_divider_is_still_drawn_and_saved(cx: &mut TestAppContext) {
    let (panel, _, cx) = setup(cx);
    let before = widths(&panel, cx);
    let at = |x: f32| point(px(x), px(100.));
    let none = Modifiers::none();

    cx.simulate_mouse_down(at(before[0]), MouseButton::Left, none);
    // The first move starts the drag, the next ones are reported to it.
    cx.simulate_mouse_move(at(before[0] + 10.), MouseButton::Left, none);
    cx.simulate_mouse_move(at(before[0] + 100.), MouseButton::Left, none);
    cx.simulate_mouse_up(at(before[0] + 100.), MouseButton::Left, none);
    draw(cx);

    let after = widths(&panel, cx);
    assert!(after[0] > before[0] + 50., "{before:?} {after:?}");
    cx.read(|cx| {
        let Tab::Terminal {
            panes: Layout::Split { sizes, .. },
            ..
        } = panel.read(cx).snapshot(cx)
        else {
            panic!("a split");
        };
        assert_eq!(sizes, after);
    });
}

#[gpui::test]
fn a_zoom_ends_when_another_pane_is_wanted_and_keeps_the_sizes(cx: &mut TestAppContext) {
    let (panel, [left, right], cx) = setup(cx);
    press(ResizePaneRight, cx);
    let sizes = widths(&panel, cx);

    press(ToggleZoom, cx);
    assert!(zoomed(&panel, cx));
    assert!(has_keyboard(&left, cx));
    press(ToggleZoom, cx);
    assert!(!zoomed(&panel, cx));
    assert_eq!(widths(&panel, cx), sizes);

    press(ToggleZoom, cx);
    press(FocusPaneRight, cx);
    assert!(!zoomed(&panel, cx));
    assert!(has_keyboard(&right, cx));

    press(ToggleZoom, cx);
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.close_pane(&right, Reveal::Requested, window, cx)
        })
    });
    draw(cx);
    assert!(!zoomed(&panel, cx));
    press(ToggleZoom, cx);
    assert!(!zoomed(&panel, cx), "a lone pane already fills the tab");
}

#[gpui::test]
fn swapping_trades_places_and_the_keyboard_goes_with_the_pane(cx: &mut TestAppContext) {
    let (panel, [left, right], cx) = setup(cx);
    press(ResizePaneRight, cx);
    let sizes = widths(&panel, cx);

    press(SwapPaneRight, cx);
    cx.read(|cx| assert!(*panel.read(cx).panes.first_leaf() == right));
    assert!(has_keyboard(&left, cx));
    assert_eq!(widths(&panel, cx), sizes, "the sizes stay with the places");

    // The pane is at the edge now.
    press(SwapPaneRight, cx);
    cx.read(|cx| assert!(*panel.read(cx).panes.first_leaf() == right));
}

#[gpui::test]
fn the_names_of_a_tab_and_its_panes_are_saved(cx: &mut TestAppContext) {
    let (panel, [left, _], cx) = setup(cx);
    cx.update(|_, cx| {
        left.update(cx, |view, _| view.label = Some("logs".into()));
        panel.update(cx, |panel, _| panel.title = Some("api".into()));
    });
    cx.read(|cx| {
        assert_eq!(panel.read(cx).tab_title(cx), "api");
        let Tab::Terminal {
            panes: Layout::Split { children, .. },
            title,
            ..
        } = panel.read(cx).snapshot(cx)
        else {
            panic!("a split");
        };
        assert_eq!(title.as_deref(), Some("api"));
        let labels: Vec<_> = children
            .iter()
            .map(|child| match child {
                Layout::Leaf { value } => value.label.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(labels, [Some("logs"), None]);
    });

    // Without a tab name the active pane's name is the tab's.
    cx.update(|_, cx| panel.update(cx, |panel, _| panel.title = None));
    cx.read(|cx| assert_eq!(panel.read(cx).tab_title(cx), "logs"));
}

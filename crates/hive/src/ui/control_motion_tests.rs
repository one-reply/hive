//! Hive's switch and tab transitions (see `vendor/README.md`). The vendored crate's own
//! tests do not build outside upstream, so the behaviour Hive relies on is checked here.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit as gpui;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::TabBar;
use gpui_kit::{
    AppContext as _, Background, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScaledPixels, Styled as _, TestAppContext, VisualTestContext, Window, div,
};

const FRAME: Duration = Duration::from_millis(16);

struct Toggle(Rc<Cell<bool>>);

impl Render for Toggle {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(Switch::new("switch").checked(self.0.get()))
    }
}

fn open_window(
    cx: &mut TestAppContext,
    reduce_motion: bool,
) -> (Rc<Cell<bool>>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(reduce_motion);
    });
    let checked = Rc::new(Cell::new(false));
    let (_, cx) = cx.add_window_view({
        let checked = checked.clone();
        move |_, _| Toggle(checked)
    });
    frame(cx);
    (checked, cx)
}

/// Draws a frame and returns how many further frames it asked for.
fn frame(cx: &mut VisualTestContext) -> usize {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx)
    })
}

fn turn_on(checked: &Cell<bool>, cx: &mut VisualTestContext) {
    checked.set(true);
    cx.update(|window, _| window.refresh());
}

fn thumb_x(cx: &mut VisualTestContext) -> ScaledPixels {
    cx.update(|window, cx| {
        let thumb = Background::from(cx.theme().tokens.switch_thumb);
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.background == thumb)
            .expect("the thumb is painted")
            .bounds
            .origin
            .x
    })
}

/// Whether the track is painted in its off or its on color.
fn track_at_rest(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let ends = [
            Background::from(cx.theme().tokens.switch),
            Background::from(cx.theme().tokens.primary),
        ];
        window
            .painted_quads()
            .iter()
            .any(|quad| ends.contains(&quad.background))
    })
}

#[gpui::test]
fn a_switch_thumb_slides_to_its_end_in_a_fixed_time_without_passing_it(cx: &mut TestAppContext) {
    let (checked, cx) = open_window(cx, false);
    let off = thumb_x(cx);
    let travel = cx.update(|_, cx| cx.theme().motion_tokens().duration_normal);

    turn_on(&checked, cx);
    frame(cx);
    let mut path = Vec::new();
    let mut elapsed = Duration::ZERO;
    let mut blended_midway = None;
    while elapsed < travel {
        cx.executor().advance_clock(FRAME);
        elapsed += FRAME;
        frame(cx);
        path.push(thumb_x(cx));
        if blended_midway.is_none() && elapsed >= travel / 2 {
            blended_midway = Some(!track_at_rest(cx));
        }
    }
    cx.executor().advance_clock(FRAME);
    let asked = frame(cx);
    let on = thumb_x(cx);

    assert!(off < on);
    assert!(path.windows(2).all(|pair| pair[0] <= pair[1]), "{path:?}");
    assert!(
        path.iter().all(|x| *x <= on),
        "never passes its end: {path:?}"
    );
    assert_eq!(
        blended_midway,
        Some(true),
        "the track blends its colors on the way"
    );
    assert!(track_at_rest(cx), "the track rests on its on color");
    assert_eq!(asked, 0, "a settled switch asks for no frames");
}

#[gpui::test]
fn reduce_motion_puts_a_switch_thumb_at_its_end_at_once(cx: &mut TestAppContext) {
    let (checked, cx) = open_window(cx, true);
    let off = thumb_x(cx);

    turn_on(&checked, cx);
    let asked = frame(cx);
    let on = thumb_x(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    frame(cx);

    assert!(off < on);
    assert_eq!(thumb_x(cx), on, "the first frame already shows the end");
    assert_eq!(asked, 0);
}

struct SidebarTabs(usize);

impl Render for SidebarTabs {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        TabBar::new("sidebar")
            .bg(gpui::transparent_black())
            .gap_0p5()
            .selected_index(self.0)
            .child("Git")
            .child("Files")
    }
}

fn tab_fill(cx: &mut VisualTestContext) -> gpui::Bounds<ScaledPixels> {
    cx.update(|window, cx| {
        let quads = window.painted_quads();
        let mut fills = quads
            .iter()
            .filter(|quad| quad.background == cx.theme().tokens.tab_active.into());
        let fill = fills.next().expect("the active tab has a background");
        assert!(fills.next().is_none(), "only one background moves");
        fill.bounds
    })
}

#[gpui::test]
fn tab_fill_slides_and_resizes_from_its_current_position(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (tabs, cx) = cx.add_window_view(|_, _| SidebarTabs(0));
    let select = |ix, cx: &mut VisualTestContext| {
        tabs.update(cx, |tabs, cx| {
            tabs.0 = ix;
            cx.notify();
        });
        frame(cx)
    };
    let travel = cx.update(|_, cx| cx.theme().motion_tokens().duration_normal);
    frame(cx);
    let git = tab_fill(cx);
    frame(cx);
    assert_eq!(tab_fill(cx), git);

    select(1, cx);
    cx.executor().advance_clock(travel / 3);
    frame(cx);
    let moving = tab_fill(cx);

    select(0, cx);
    assert_eq!(tab_fill(cx), moving);
    cx.executor().advance_clock(travel + FRAME);
    frame(cx);
    assert_eq!(tab_fill(cx), git);

    cx.update(|_, cx| cx.set_reduce_motion(true));
    assert_eq!(select(1, cx), 0);
    let files = tab_fill(cx);
    let gap = cx.update(|window, _| gpui::px(2.).scale(window.scale_factor()));
    assert_eq!(files.left() - git.right(), gap);
    assert!(git.left() < moving.left() && moving.left() < files.left());
    assert!(git.size.width < moving.size.width && moving.size.width < files.size.width);
}

struct HoverButtons;

impl Render for HoverButtons {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        div().size_full().p_6().child(
            Button::new("action")
                .primary()
                .label("Run")
                .debug_selector(|| "hover-button".into()),
        )
    }
}

#[gpui::test]
fn a_library_button_eases_its_hover_and_settles_with_zero_idle_frames(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| HoverButtons);
    frame(cx);
    let idle = cx.update(|_, cx| Background::from(cx.theme().tokens.button_primary));
    let hovered = cx.update(|_, cx| Background::from(cx.theme().tokens.button_primary_hover));
    let center = cx.debug_bounds("hover-button").expect("button").center();

    let button_bg = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            window
                .painted_quads()
                .into_iter()
                .find(|quad| quad.background.as_solid().is_some_and(|c| c.a > 0.))
                .expect("painted button")
                .background
        })
    };
    assert_eq!(button_bg(cx), idle);

    cx.simulate_mouse_move(center, None, Default::default());
    frame(cx);
    cx.executor().advance_clock(Duration::from_millis(60));
    frame(cx);
    frame(cx);
    let midway = button_bg(cx);
    assert_ne!(midway, idle);
    assert_ne!(midway, hovered);

    cx.executor().advance_clock(Duration::from_millis(120));
    frame(cx);
    let asked = frame(cx);
    assert_eq!(button_bg(cx), hovered);
    assert_eq!(asked, 0, "a hovered button at rest asks for no frames");

    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_mouse_move(
        gpui::point(gpui::px(300.), gpui::px(300.)),
        None,
        Default::default(),
    );
    let asked = frame(cx);
    assert_eq!(button_bg(cx), idle);
    assert_eq!(asked, 0);
}

#[gpui::test]
fn an_unselected_tab_eases_its_hover_fill_and_stops_once_settled(cx: &mut TestAppContext) {
    use gpui_kit::component::tab::Tab;

    struct HoverTabs;
    impl Render for HoverTabs {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            TabBar::new("hover-tabs")
                .bg(gpui::transparent_black())
                .selected_index(0)
                .child(Tab::new().label("Git"))
                .child(
                    Tab::new()
                        .label("Files")
                        .debug_selector(|| "second-tab".into()),
                )
        }
    }

    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| HoverTabs);
    frame(cx);
    frame(cx);
    let second = cx.debug_bounds("second-tab").expect("second tab").center();
    let hovered_fill = cx.update(|_, cx| Background::from(cx.theme().list_hover));

    cx.simulate_mouse_move(second, None, Default::default());
    frame(cx);
    cx.executor().advance_clock(Duration::from_millis(60));
    frame(cx);
    frame(cx);
    let midway_quads = cx.update(|window, cx| {
        let active = Background::from(cx.theme().tokens.tab_active);
        window
            .painted_quads()
            .into_iter()
            .filter(|q| q.background != active && q.background.as_solid().is_some_and(|c| c.a > 0.))
            .map(|q| q.background)
            .collect::<Vec<_>>()
    });
    assert_eq!(midway_quads.len(), 1);
    assert_ne!(midway_quads[0], hovered_fill, "still easing toward hover");

    cx.executor().advance_clock(Duration::from_millis(120));
    frame(cx);
    let asked = frame(cx);
    let settled = cx.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .any(|q| q.background == hovered_fill)
    });
    assert!(settled);
    assert_eq!(asked, 0);
}

#[gpui::test]
fn tooltips_rise_on_enter_glide_between_nearby_triggers_and_fade_out_on_leave(
    cx: &mut TestAppContext,
) {
    use gpui_kit::base::Root;
    use gpui_kit::component::button::Button;

    struct Triggers;
    impl Render for Triggers {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    Button::new("first")
                        .absolute()
                        .left(gpui::px(20.))
                        .top(gpui::px(40.))
                        .w(gpui::px(60.))
                        .h(gpui::px(28.))
                        .label("A")
                        .tooltip("First action")
                        .tooltip_show_delay(Duration::ZERO)
                        .debug_selector(|| "first-trigger".into()),
                )
                .child(
                    Button::new("second")
                        .absolute()
                        .left(gpui::px(110.))
                        .top(gpui::px(40.))
                        .w(gpui::px(60.))
                        .h(gpui::px(28.))
                        .label("B")
                        .tooltip("Second action")
                        .tooltip_show_delay(Duration::ZERO)
                        .debug_selector(|| "second-trigger".into()),
                )
        }
    }

    cx.update(gpui_kit::init);
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |window, cx| {
            let view = cx.new(|_| Triggers);
            cx.new(|cx| Root::new(view, window, cx))
        })
        .unwrap()
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    frame(&mut cx);

    let first = cx.debug_bounds("first-trigger").unwrap().center();
    let second = cx.debug_bounds("second-trigger").unwrap().center();
    let tooltip_quad = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let popover = cx.theme().popover;
            let small = gpui::ScaledPixels(60. * window.scale_factor());
            let below = gpui::ScaledPixels(50. * window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .find(|q| {
                    q.bounds.origin.y > below
                        && q.bounds.size.height < small
                        && q.background.as_solid().is_some_and(|c| {
                            (c.h - popover.h).abs() < 0.01
                                && (c.s - popover.s).abs() < 0.01
                                && (c.l - popover.l).abs() < 0.01
                                && c.a > 0.
                        })
                })
                .map(|q| (q.bounds, q.background.as_solid().unwrap().a))
        })
    };

    // Enter: starts slightly lower and translucent, then settles at rest.
    cx.simulate_mouse_move(first, None, Default::default());
    frame(&mut cx);
    cx.executor().advance_clock(Duration::from_millis(30));
    frame(&mut cx);
    frame(&mut cx);
    let (enter_bounds, enter_alpha) = tooltip_quad(&mut cx).expect("entering tooltip");
    assert!(enter_alpha > 0. && enter_alpha < 1.);

    cx.executor().advance_clock(Duration::from_millis(200));
    frame(&mut cx);
    let asked = frame(&mut cx);
    let (rest_first, rest_alpha) = tooltip_quad(&mut cx).expect("settled tooltip");
    assert!((rest_alpha - 1.).abs() < 0.01);
    assert!(
        enter_bounds.origin.y > rest_first.origin.y,
        "rose into place"
    );
    assert_eq!(asked, 0);

    // Switch: glides horizontally from the first trigger toward the second.
    cx.simulate_mouse_move(second, None, Default::default());
    frame(&mut cx);
    cx.executor().advance_clock(Duration::from_millis(40));
    frame(&mut cx);
    frame(&mut cx);
    let (gliding, _) = tooltip_quad(&mut cx).expect("gliding tooltip");
    cx.executor().advance_clock(Duration::from_millis(200));
    frame(&mut cx);
    let asked = frame(&mut cx);
    let (rest_second, _) = tooltip_quad(&mut cx).expect("second settled");
    assert!(gliding.origin.x < rest_second.origin.x, "glided right");
    assert_eq!(asked, 0);

    // Leave: fades out before the 300ms grace period finishes and stops asking for frames.
    cx.simulate_mouse_move(
        gpui::point(gpui::px(400.), gpui::px(400.)),
        None,
        Default::default(),
    );
    frame(&mut cx);
    cx.executor().advance_clock(Duration::from_millis(50));
    frame(&mut cx);
    frame(&mut cx);
    let (_, exit_alpha) = tooltip_quad(&mut cx).expect("fading out");
    assert!(exit_alpha > 0. && exit_alpha < 1.);

    cx.executor().advance_clock(Duration::from_millis(120));
    frame(&mut cx);
    let asked = frame(&mut cx);
    assert!(
        tooltip_quad(&mut cx).is_none(),
        "faded away before grace ends"
    );
    assert_eq!(asked, 0);
}

#[gpui::test]
fn selected_tab_hover_does_not_schedule_invisible_frames(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| SidebarTabs(0));
    frame(cx);
    frame(cx);
    let away = gpui::point(gpui::px(300.), gpui::px(300.));
    cx.simulate_mouse_move(away, None, Default::default());
    frame(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    frame(cx);
    assert_eq!(frame(cx), 0);
    let selected = tab_fill(cx);
    let scale = cx.update(|window, _| window.scale_factor());
    let center = gpui::point(
        gpui::px((selected.left().0 + selected.right().0) / (2. * scale)),
        gpui::px((selected.top().0 + selected.bottom().0) / (2. * scale)),
    );
    let fills = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            window
                .painted_quads()
                .into_iter()
                .map(|q| (q.bounds, q.background, q.border_color))
                .collect::<Vec<_>>()
        })
    };
    let original = fills(cx);
    let mut samples = Vec::new();
    for pos in [gpui::point(gpui::px(400.), gpui::px(400.)), center, away] {
        cx.simulate_mouse_move(pos, None, Default::default());
        frame(cx);
        let mut requested = 0;
        for _ in 0..24 {
            cx.executor().advance_clock(Duration::from_micros(8_333));
            let callbacks = frame(cx);
            requested += usize::from(callbacks > 0);
            assert_eq!(fills(cx), original);
        }
        assert_eq!(frame(cx), 0);
        samples.push(requested);
    }
    assert_eq!(samples, [0, 0, 0]);
}

#[gpui::test]
fn reopened_tab_slot_does_not_inherit_removed_tab_hover(cx: &mut TestAppContext) {
    struct Dock {
        count: usize,
        active: usize,
        generation: u64,
    }

    impl Render for Dock {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use gpui_kit::InteractiveElement as _;
            use gpui_kit::component::{Selectable as _, tab::Tab};
            TabBar::new("tab-bar").children((0..self.count).map(|ix| {
                let selected = self.active == ix;
                Tab::new()
                    .hover_key(self.generation + ix as u64)
                    .label("Terminal")
                    .selected(selected)
                    .selection(if selected { 1. } else { 0. })
                    .debug_selector(move || format!("terminal-{ix}"))
            }))
        }
    }

    cx.update(gpui_kit::init);
    let (dock, cx) = cx.add_window_view(|_, _| Dock {
        count: 2,
        active: 0,
        generation: 0,
    });
    let settle = |cx: &mut VisualTestContext| {
        frame(cx);
        cx.executor().advance_clock(Duration::from_millis(300));
        frame(cx);
        frame(cx);
    };
    let lit = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window
                .painted_quads()
                .into_iter()
                .filter(|q| q.background == cx.theme().list_hover.into())
                .count()
        })
    };
    let change = |count, active, cx: &mut VisualTestContext| {
        dock.update(cx, |dock, cx| {
            dock.count = count;
            dock.active = active;
            cx.notify();
        });
        settle(cx);
    };
    let away = gpui::point(gpui::px(400.), gpui::px(400.));
    settle(cx);
    cx.simulate_mouse_move(away, None, Default::default());
    settle(cx);
    let original = lit(cx);
    let last = cx.debug_bounds("terminal-1").expect("second tab").center();
    cx.simulate_mouse_move(last, None, Default::default());
    settle(cx);
    assert_eq!(lit(cx), original + 1, "the second tab lights up");

    // Close the rightmost tab under the pointer, move into the pane, then use Cmd-T and Cmd-1.
    change(1, 0, cx);
    cx.simulate_mouse_move(away, None, Default::default());
    settle(cx);
    change(2, 1, cx);
    change(2, 0, cx);
    assert_eq!(lit(cx), original, "a new second tab should start unlit");

    cx.simulate_mouse_move(last, None, Default::default());
    settle(cx);
    assert_eq!(lit(cx), original + 1);
    // The active project can replace both panels in one frame without an empty bar in between.
    dock.update(cx, |dock, cx| {
        dock.generation += 2;
        cx.notify();
    });
    frame(cx);
    assert_eq!(
        lit(cx),
        original,
        "replacing both tabs resets the old hover immediately"
    );
}

struct RegressionSegments(u8);

impl Render for RegressionSegments {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::ui::segmented::{Segment, custom_segmented};
        div().p_6().child(custom_segmented(
            "git-section-tabs",
            [
                Segment::new(0, "Changes").compact(),
                Segment::new(1, "Compare").compact(),
                Segment::new(2, "History").compact(),
            ],
            self.0,
            |_, _, _| {},
            w,
            cx,
        ))
    }
}

fn segment_backdrop(cx: &mut VisualTestContext) -> gpui::Bounds<ScaledPixels> {
    cx.update(|window, cx| {
        let quads = window.painted_quads();
        let mut fills = quads
            .iter()
            .filter(|q| q.background == cx.theme().button_hover.into());
        let fill = fills.next().expect("selected segment backdrop");
        assert!(fills.next().is_none(), "only one selected segment backdrop");
        fill.bounds
    })
}

#[gpui::test]
fn segmented_static_backdrop_stops_requesting_frames_after_layout(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| RegressionSegments(0));
    frame(cx);
    frame(cx);
    let original = segment_backdrop(cx);
    let mut ticks = Vec::new();
    for i in 1..=35 {
        cx.executor().advance_clock(Duration::from_micros(8_333));
        let requested = frame(cx);
        if requested > 0 {
            ticks.push(i);
        }
        assert_eq!(segment_backdrop(cx), original);
    }
    assert_eq!(frame(cx), 0);
    assert!(
        ticks.is_empty(),
        "a stationary backdrop should have no animation"
    );
}

#[gpui::test]
fn segmented_backdrop_reverses_without_jumping(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (segments, cx) = cx.add_window_view(|_, _| RegressionSegments(0));
    let select = |ix, cx: &mut VisualTestContext| {
        segments.update(cx, |v, cx| {
            v.0 = ix;
            cx.notify();
        });
        frame(cx);
    };
    frame(cx);
    frame(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    frame(cx);
    let origin = segment_backdrop(cx);
    select(1, cx);
    cx.executor().advance_clock(Duration::from_millis(40));
    frame(cx);
    let moving = segment_backdrop(cx);
    select(0, cx);
    let reversed = segment_backdrop(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    frame(cx);
    assert_eq!(origin, segment_backdrop(cx));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    select(1, cx);
    let target = segment_backdrop(cx);
    assert!(origin.left() < moving.left() && moving.left() < target.left());
    assert_eq!(
        moving, reversed,
        "reversal at the same instant should preserve geometry"
    );
}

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
    Background, Context, IntoElement, ParentElement as _, Render, ScaledPixels, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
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
    assert!(git.left() < moving.left() && moving.left() < files.left());
    assert!(git.size.width < moving.size.width && moving.size.width < files.size.width);
}

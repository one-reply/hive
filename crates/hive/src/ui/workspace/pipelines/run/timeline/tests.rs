// Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
use super::super::actionable;
use super::{Lucide, ROW_HEIGHT, TRACK_HEIGHT, label_column, row_end, session_button, unfolding};
use crate::ui::destructive::testing::press;
use gpui_kit as gpui;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Modifiers, Pixels, TestAppContext, Window, div, px};

const WIDTH: Pixels = px(560.);

/// An unfolded detail with a row far wider than the `WIDTH` its column has.
struct Column;
impl Render for Column {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let detail = div()
            .debug_selector(|| "detail".into())
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .child(div().flex_none().w(WIDTH * 4.).h(px(10.))),
            );
        div().w(WIDTH).child(unfolding("detail", 1., detail))
    }
}

struct TimelineHarness {
    any_live: bool,
    expanded: bool,
    opened: Vec<u64>,
}

impl Render for TimelineHarness {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live_button = self.any_live.then(|| {
            session_button(3, "omna-web", w, cx, |this, _, cx| {
                this.opened.push(3);
                cx.notify();
            })
            .debug_selector(|| "live-session-button".into())
        });
        let live_row = h_flex()
            .id("live-row")
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_2()
            .gap_3()
            .child(label_column().child("omna-web"))
            .child(
                div()
                    .debug_selector(|| "live-track".into())
                    .flex_1()
                    .min_w_0()
                    .h(px(TRACK_HEIGHT)),
            )
            .child(row_end(
                self.any_live,
                live_button,
                Icon::new(Lucide::ChevronRight)
                    .size_3p5()
                    .text_color(cx.theme().muted_foreground),
            ));
        let live_row = actionable(
            live_row,
            "omna-web, Working",
            Some(self.expanded),
            cx,
            |this, cx| {
                this.expanded = !this.expanded;
                cx.notify();
            },
        );
        let idle_row = h_flex()
            .id("idle-row")
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_2()
            .gap_3()
            .child(label_column().child("omna-back"))
            .child(
                div()
                    .debug_selector(|| "idle-track".into())
                    .flex_1()
                    .min_w_0()
                    .h(px(TRACK_HEIGHT)),
            )
            .child(row_end(
                self.any_live,
                None,
                Icon::new(Lucide::ChevronRight)
                    .size_3p5()
                    .text_color(cx.theme().muted_foreground),
            ));
        let idle_row = actionable(idle_row, "omna-back, Complete", Some(false), cx, |_, _| {});
        let ticks = h_flex()
            .px_2()
            .gap_3()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(label_column())
            .child(
                h_flex()
                    .debug_selector(|| "time-ticks".into())
                    .flex_1()
                    .justify_between()
                    .child("0s")
                    .child("2h"),
            )
            .child(row_end(self.any_live, None, div().w_3p5()));
        v_flex()
            .w(WIDTH)
            .child(live_row)
            .child(idle_row)
            .child(ticks)
    }
}

#[gpui::test]
fn an_unfolded_detail_is_as_wide_as_the_timeline_whatever_it_holds(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Column);
    cx.run_until_parked();
    let detail = cx.debug_bounds("detail").expect("the unfolded detail");
    assert_eq!(detail.size.width, WIDTH);
}

#[gpui::test]
fn clicking_session_icon_opens_attempt_without_toggling_stage_details(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        any_live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.run_until_parked();

    let button = cx
        .debug_bounds("live-session-button")
        .expect("the live session button");
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();

    cx.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.opened, vec![3]);
        assert!(
            !state.expanded,
            "row must stay collapsed when opening session"
        );
    });

    let track = cx.debug_bounds("live-track").expect("the live row track");
    cx.simulate_click(track.center(), Modifiers::default());
    cx.run_until_parked();

    cx.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.opened, vec![3]);
        assert!(
            state.expanded,
            "clicking the row itself still unfolds details"
        );
    });
}

#[gpui::test]
fn tracks_and_time_scale_stay_aligned_across_live_and_idle_rows(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        any_live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.run_until_parked();

    let live_track = cx.debug_bounds("live-track").expect("live track");
    let idle_track = cx.debug_bounds("idle-track").expect("idle track");
    let ticks = cx.debug_bounds("time-ticks").expect("time ticks");
    assert_eq!(live_track.origin.x, idle_track.origin.x);
    assert_eq!(live_track.size.width, idle_track.size.width);
    assert_eq!(live_track.origin.x, ticks.origin.x);
    assert_eq!(live_track.size.width, ticks.size.width);

    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.any_live = false;
            cx.notify();
        });
    });
    cx.run_until_parked();

    let finished_track = cx.debug_bounds("idle-track").expect("finished track");
    let finished_ticks = cx.debug_bounds("time-ticks").expect("finished ticks");
    assert!(
        finished_track.size.width > live_track.size.width,
        "when no session is live, tracks reclaim the button slot"
    );
    assert_eq!(finished_track.origin.x, finished_ticks.origin.x);
    assert_eq!(finished_track.size.width, finished_ticks.size.width);
}

#[gpui::test]
fn keyboard_activation_on_session_icon_does_not_toggle_stage_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        any_live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));

    // First stop is the stage row; second stop is its Open session button inside it.
    cx.update(|w, cx| {
        w.focus_next(cx);
        w.focus_next(cx);
        w.draw(cx).clear(cx);
    });
    press("enter", cx);

    cx.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.opened, vec![3]);
        assert!(!state.expanded);
    });
}

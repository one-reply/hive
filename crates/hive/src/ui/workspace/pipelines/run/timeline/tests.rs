// Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
use super::{
    ROW_HEIGHT, TRACK_HEIGHT, controls_spacer, disclosure_button, label_column, row_controls,
    session_button,
};
use crate::ui::destructive::testing::press;
use gpui_kit as gpui;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Modifiers, Pixels, Stateful, TestAppContext, Window, div, px};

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
        div()
            .w(WIDTH)
            .child(crate::ui::disclosure::reveal("detail", 1., detail))
    }
}

struct TimelineHarness {
    live: bool,
    expanded: bool,
    opened: Vec<u64>,
}

/// One timeline row: label, controls block, track tagged `{key}-track`.
fn row(key: &'static str, controls: Div) -> Stateful<Div> {
    h_flex()
        .id(key)
        .w_full()
        .h(px(ROW_HEIGHT))
        .px_2()
        .gap_3()
        .border_1()
        .child(label_column().child(key))
        .child(controls)
        .child(
            div()
                .debug_selector(move || format!("{key}-track"))
                .flex_1()
                .min_w_0()
                .h(px(TRACK_HEIGHT)),
        )
}

impl Render for TimelineHarness {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live_button = session_button("live", self.live, "omna-web", w, cx, |this, _, cx| {
            this.opened.push(3);
            cx.notify();
        })
        .debug_selector(|| "live-session-button".into());
        let live_disclosure =
            disclosure_button(0, self.expanded, 0., "omna-web", w, cx, |this, cx| {
                this.expanded = !this.expanded;
                cx.notify();
            })
            .debug_selector(|| "live-disclosure".into());
        let idle_button = session_button("idle", false, "omna-back", w, cx, |this, _, cx| {
            this.opened.push(4);
            cx.notify();
        })
        .debug_selector(|| "idle-session-button".into());
        let idle_disclosure = disclosure_button(1, false, 0., "omna-back", w, cx, |_, _| {});
        let human_disclosure = disclosure_button(2, false, 0., "Approval", w, cx, |_, _| {})
            .debug_selector(|| "human-disclosure".into());
        let ticks = h_flex()
            .px_2()
            .gap_3()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(label_column())
            .child(controls_spacer())
            .child(
                h_flex()
                    .debug_selector(|| "time-ticks".into())
                    .flex_1()
                    .justify_between()
                    .child("0s")
                    .child("2h"),
            );
        v_flex()
            .w(WIDTH)
            .child(row(
                "live",
                row_controls(Some(live_button), live_disclosure),
            ))
            .child(row(
                "idle",
                row_controls(Some(idle_button), idle_disclosure),
            ))
            .child(row("human", row_controls(None, human_disclosure)))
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
fn only_the_chevron_unfolds_stage_details(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.run_until_parked();

    let track = cx.debug_bounds("live-track").expect("the live row track");
    let chevron = cx
        .debug_bounds("live-disclosure")
        .expect("the disclosure chevron");
    assert!(
        chevron.origin.x < track.origin.x,
        "the chevron sits before the track"
    );

    cx.simulate_click(track.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!view.read(cx).expanded, "the row itself is not clickable"));

    cx.simulate_click(chevron.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).expanded));
}

#[gpui::test]
fn clicking_session_icon_opens_attempt_without_toggling_stage_details(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        live: true,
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
}

#[gpui::test]
fn tracks_and_time_scale_stay_aligned_whatever_session_a_row_has(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.run_until_parked();

    let ticks = cx.debug_bounds("time-ticks").expect("time ticks");
    let chevron = cx.debug_bounds("live-disclosure").expect("live chevron");
    let lone_chevron = cx.debug_bounds("human-disclosure").expect("human chevron");
    assert_eq!(
        chevron.origin.x, lone_chevron.origin.x,
        "a row without a session button keeps its chevron in line"
    );
    for key in ["live-track", "idle-track", "human-track"] {
        let track = cx.debug_bounds(key).expect(key);
        assert_eq!(track.origin.x, ticks.origin.x, "{key}");
        assert_eq!(track.size.width, ticks.size.width, "{key}");
    }

    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.live = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    let ended = cx
        .debug_bounds("live-track")
        .expect("track after the session ends");
    assert_eq!(ended.origin.x, ticks.origin.x);
    assert_eq!(ended.size.width, ticks.size.width);
}

#[gpui::test]
fn a_session_that_is_not_live_cannot_be_opened(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.run_until_parked();

    let button = cx
        .debug_bounds("idle-session-button")
        .expect("the idle session button");
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).opened.is_empty()));
}

#[gpui::test]
fn keyboard_activation_on_session_icon_does_not_toggle_stage_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| TimelineHarness {
        live: true,
        expanded: false,
        opened: Vec::new(),
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));

    // The row itself takes no focus: the first stop is its Open session button.
    cx.update(|w, cx| {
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

//! A common elapsed-time scale keeps parallel attempts and repair rounds comparable.
use super::elapsed::{duration, observed_end, span, stopwatch};
use super::*;
use crate::ui::hover::{SmoothHoverBg as _, WIDE_HOVER_DURATION};
use crate::ui::stage_role::TINT_OPACITY;
use crate::ui::stepped_spinner::SteppedSpinner;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::animation::Lerp as _;
use gpui_kit::base::motion::{MotionReveal, Transition, transition};
use std::time::Duration;

const LABEL_FRACTION: f32 = 0.22;
const LABEL_MIN: f32 = 142.;
const LABEL_MAX: f32 = 190.;
/// A sub-second attempt still gets a visible bar.
const BAR_MIN_WIDTH: f32 = 3.;
/// Waiting and live bars are washed out so their stripes or playhead stay readable.
const BAR_PENDING_OPACITY: f32 = 0.21;
const BAR_DONE_OPACITY: f32 = 0.84;
const HUMAN_STRIPE_OPACITY: f32 = 0.61;
/// Narrower bars have no room for their duration label.
const BAR_LABEL_MIN_FRACTION: f32 = 0.24;
/// The stage tile is outlined in its role color, like the nodes of the recipe map.
const TILE_BORDER_OPACITY: f32 = 0.68;
/// Two small buttons and their gap.
const CONTROLS_WIDTH: f32 = 52.;
fn label_column() -> Div {
    h_flex()
        .flex_none()
        .w(relative(LABEL_FRACTION))
        .min_w(px(LABEL_MIN))
        .max_w(px(LABEL_MAX))
}
fn live_color(cx: &App) -> Hsla {
    cx.theme().magenta_light.lerp(&cx.theme().blue_light, 0.55)
}

/// A stage's detail at `progress` of its unfolding. `MotionReveal` lays its child out on
/// its own, as wide as the widest thing in it wants to be: one row that cannot shrink would
/// stretch the whole detail past the timeline and cut every line off at the edge. The
/// wrapper holds the detail to the width of the timeline.
fn unfolding(id: impl Into<ElementId>, progress: f32, detail: Div) -> MotionReveal {
    MotionReveal::new(
        id,
        progress,
        div().w_full().child(detail).into_any_element(),
    )
}

const ROW_HEIGHT: f32 = 47.;
const TRACK_HEIGHT: f32 = 23.;
const TRACK_OPACITY: f32 = 0.65;
/// A hovered row lifts only partway to `muted`, and its track sinks only partway to the
/// background, so the two separate without a hard jump in contrast.
const ROW_HOVER_OPACITY: f32 = 0.6;
const TRACK_HOVER_OPACITY: f32 = 0.55;
const GRID_PARTS: usize = 4;
const UNFOLD_DURATION: Duration = Duration::from_millis(220);
const QUARTER_TURN: f32 = std::f32::consts::FRAC_PI_2;

struct WorkingIcon(SteppedSpinner);

impl Render for WorkingIcon {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = self.0.icon(cx).size_4().text_color(live_color(cx));
        self.0.keep_ticking(cx);
        icon
    }
}

/// The turning icon of something at work, kept under `key` so it turns on across repaints.
pub(super) fn working_icon(key: impl Into<ElementId>, w: &mut Window, cx: &mut App) -> AnyElement {
    w.use_keyed_state(key, cx, |_, cx| WorkingIcon(SteppedSpinner::new(cx)))
        .into_any_element()
}

fn stripes(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let mut x = 0.;
            let mut line = PathBuilder::stroke(px(2.));
            while x < width + height {
                let left = (x - height).max(0.);
                let right = x.min(width);
                line.move_to(bounds.origin + point(px(left), px(x - left)));
                line.line_to(bounds.origin + point(px(right), px(x - right)));
                x += 7.;
            }
            if let Ok(path) = line.build() {
                w.paint_path(path, color);
            }
        },
    )
    .absolute()
    .size_full()
}

/// The controls between a timeline row's label and its track: the agent-session button and
/// the disclosure chevron, right-aligned in a slot as wide on every row as the time scale's
/// gap, so all chevrons and Gantt tracks line up.
fn row_controls(session: Option<Stateful<Div>>, chevron: Stateful<Div>) -> Div {
    controls_spacer()
        .flex()
        .justify_end()
        .gap_1()
        .children(session)
        .child(chevron)
}

/// Room the time scale leaves for the row controls above it.
fn controls_spacer() -> Div {
    div().flex_none().w(px(CONTROLS_WIDTH))
}

/// Opens the agent session of a stage, disabled until that session is live.
fn session_button<V: 'static>(
    id: impl Into<ElementId>,
    live: bool,
    stage_title: &str,
    w: &mut Window,
    cx: &mut Context<V>,
    open: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let hover = Hover::new(id.clone(), w, cx);
    Button::new(id)
        .cursor_pointer()
        .small()
        .icon(Lucide::BotMessageSquare)
        .disabled(!live)
        .accessibility_label(format!("Open session for {stage_title}"))
        .tooltip(if live {
            "Open session"
        } else {
            "No live session"
        })
        .on_click(cx.listener(move |v, _, w, cx| open(v, w, cx)))
        .smooth_hover(ButtonLook::Outline, &hover, cx)
}

/// The only control that unfolds a stage's details; the rest of the row is not clickable.
fn disclosure_button<V: 'static>(
    ix: usize,
    open: bool,
    unfolded: f32,
    stage_title: &str,
    w: &mut Window,
    cx: &mut Context<V>,
    toggle: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let id: ElementId = ("timeline-stage-disclosure", ix).into();
    let hover = Hover::new(id.clone(), w, cx);
    let action = if open { "Hide" } else { "Show" };
    Button::new(id)
        .cursor_pointer()
        .small()
        .icon(
            Icon::new(Lucide::ChevronRight)
                .rotate(radians(QUARTER_TURN * unfolded))
                .text_color(cx.theme().muted_foreground),
        )
        .toggled(open)
        .accessibility_label(format!("{action} details for {stage_title}"))
        .on_click(cx.listener(move |v, _, _, cx| toggle(v, cx)))
        .smooth_hover(ButtonLook::Outline, &hover, cx)
}

impl RunView {
    pub(super) fn timeline(
        &mut self,
        run: &Run,
        sessions: &[LiveSession],
        now: u64,
        scale: Option<(u64, u64)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut table = v_flex().min_w_0().w_full();
        for (i, stage) in Stage::recipe(run).into_iter().enumerate() {
            let rows = stage.observations(run);
            let active = stage.is_active(run);
            let current = rows
                .last()
                .copied()
                .filter(|r| active && r.end_ms.is_none() && !r.failed);
            let session = sessions.iter().find(|s| s.stage == stage);
            let agent = session.and_then(|s| s.status);
            let stage_status = stage.status(run, &rows);
            let status = agent.map_or(stage_status.label(), AgentStatus::label);
            let working = current.is_some()
                && !stage.is_human()
                && agent.is_none_or(|s| s == AgentStatus::Working);
            let open = self.selected_stage == Some(stage);
            // Sampled for every stage on every frame: keyed state that a frame skips is dropped,
            // and a closing detail must keep its progress until it has folded away.
            let unfolded = transition(
                (("stage-unfold", i), "progress"),
                if open { 1.0_f32 } else { 0. },
                Transition::new(UNFOLD_DURATION).ease(ease_in_out),
                w,
                cx,
            );
            let hover = Hover::with_duration(("stage-hover", i), WIDE_HOVER_DURATION, w, cx);
            let failed = match agent {
                Some(agent) => agent == AgentStatus::Failed,
                None => stage_status.is_failure(),
            };
            let needs_attention =
                active && stage.is_human() || agent.is_some_and(AgentStatus::needs_attention);
            let ink = if failed {
                cx.theme().danger
            } else if needs_attention {
                cx.theme().warning
            } else if active {
                live_color(cx)
            } else {
                cx.theme().muted_foreground
            };
            let subtitle = match stage {
                Stage::Develop(i) if path_name(&run.lanes()[i].project) != run.lanes()[i].name => {
                    format!("{} · {status}", path_name(&run.lanes()[i].project))
                }
                _ => status.to_owned(),
            };
            let clock = current.map(|row| stopwatch(now.saturating_sub(row.start_ms)));
            let title = stage.title(run);
            let open_session = stage.has_agent().then(|| match session {
                Some(s) => {
                    let ticket = s.ticket;
                    let id = ("open-pipeline-attempt", ticket.attempt as usize);
                    session_button(id, true, &title, w, cx, move |v, w, cx| {
                        v.terminal(ticket, w, cx);
                    })
                }
                None => session_button(
                    ("idle-stage-session", i),
                    false,
                    &title,
                    w,
                    cx,
                    |_, _, _| {},
                ),
            });
            let disclosure = disclosure_button(i, open, unfolded, &title, w, cx, move |v, cx| {
                v.selected_stage = if v.selected_stage == Some(stage) {
                    None
                } else {
                    Some(stage)
                };
                cx.notify();
            });
            let accessible = match &clock {
                Some(clock) => format!("{title}, {subtitle}, {clock} elapsed"),
                None => format!("{title}, {subtitle}"),
            };
            // Failure and a pending request outrank the role, so they still stand out.
            let tile_color = if failed || needs_attention {
                ink
            } else {
                stage.color(run, cx)
            };
            let icon = if working {
                working_icon(("working-stage-icon", i), w, cx)
            } else {
                Icon::new(stage.icon(run))
                    .size_4()
                    .text_color(tile_color)
                    .into_any_element()
            };
            let label = label_column()
                .gap_2()
                .child(
                    h_flex()
                        .size_7()
                        .flex_none()
                        .justify_center()
                        .rounded_md()
                        .border_1()
                        .border_color(tile_color.opacity(TILE_BORDER_OPACITY))
                        .bg(tile_color.opacity(TINT_OPACITY))
                        .child(icon),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().truncate().child(title))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .text_xs()
                                .text_color(ink)
                                .when_some(clock, |el, clock| {
                                    el.child(
                                        div()
                                            .flex_none()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .child(clock),
                                    )
                                })
                                .child(div().min_w_0().truncate().child(subtitle)),
                        ),
                );
            let mut track = div()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(TRACK_HEIGHT))
                .rounded_md()
                .overflow_hidden()
                // The row lifts toward `muted` under the pointer; a track of the same color would
                // dissolve into it, so the track darkens toward the background instead.
                .bg(hover.mix(
                    cx.theme().muted.opacity(TRACK_OPACITY),
                    cx.theme().background.opacity(TRACK_HOVER_OPACITY),
                ));
            if let Some(scale) = scale {
                for tick in 1..GRID_PARTS {
                    track = track.child(
                        div()
                            .absolute()
                            .h_full()
                            .w_px()
                            .left(relative(tick as f32 / GRID_PARTS as f32))
                            .bg(cx.theme().border),
                    );
                }
                for row in rows {
                    let (x, width) = span(row, scale, now);
                    let live = row.end_ms.is_none() && !row.failed;
                    let color = if row.failed {
                        cx.theme().danger
                    } else if stage.is_human() {
                        cx.theme().warning
                    } else if live {
                        ink
                    } else {
                        cx.theme().muted_foreground
                    };
                    let mut bar = div()
                        .absolute()
                        .h_full()
                        .w(relative(width))
                        .min_w(px(BAR_MIN_WIDTH))
                        .rounded_sm()
                        .overflow_hidden()
                        .bg(color.opacity(if stage.is_human() || live {
                            BAR_PENDING_OPACITY
                        } else {
                            BAR_DONE_OPACITY
                        }));
                    bar = if x >= 1. {
                        bar.right_0()
                    } else {
                        bar.left(relative(x))
                    };
                    if stage.is_human() {
                        bar = bar.child(stripes(color.opacity(HUMAN_STRIPE_OPACITY)));
                    }
                    if live {
                        bar = bar.child(
                            div()
                                .absolute()
                                .right_0()
                                .top_0()
                                .h_full()
                                .w_0p5()
                                .bg(color),
                        );
                    }
                    if !live
                        && width >= BAR_LABEL_MIN_FRACTION
                        && (!row.failed || row.end_ms.is_some())
                    {
                        bar = bar.child(
                            h_flex()
                                .absolute()
                                .inset_0()
                                .px_2()
                                .overflow_hidden()
                                .text_xs()
                                .text_color(if stage.is_human() {
                                    cx.theme().foreground
                                } else {
                                    cx.theme().background
                                })
                                .child(duration(observed_end(row, now) - row.start_ms)),
                        );
                    }
                    track = track.child(bar);
                }
            }
            table = table.child(
                h_flex()
                    .id(("timeline-stage", i))
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .px_2()
                    .gap_3()
                    .rounded_md()
                    .border_1()
                    .border_color(transparent_black())
                    .aria_label(accessible)
                    .hover_bg(
                        &hover,
                        if open {
                            cx.theme().muted.opacity(0.34)
                        } else {
                            cx.theme().background
                        },
                        cx.theme().muted.opacity(ROW_HOVER_OPACITY),
                    )
                    .child(label)
                    .child(row_controls(open_session, disclosure))
                    .child(track),
            );
            // A detail that is still folding away renders until its height reaches zero.
            if open || unfolded > 0. {
                let detail = self.stage_detail(stage, run, w, cx).opacity(unfolded);
                table = table.child(unfolding(("stage-detail", i), unfolded, detail));
            }
        }
        if let Some((a, b)) = scale {
            let mut ticks = h_flex().flex_1().justify_between();
            for i in 0..=GRID_PARTS {
                ticks = ticks.child(subtle(
                    duration((b - a).saturating_mul(i as u64) / GRID_PARTS as u64),
                    cx,
                ));
            }
            table = table.child(
                h_flex()
                    .px_2()
                    .gap_3()
                    .border_1()
                    .border_color(transparent_black())
                    .child(label_column())
                    .child(controls_spacer())
                    .child(ticks),
            );
            let mut legend = h_flex().px_2().mt_4().gap_4().flex_wrap();
            for (label, color) in [
                ("Agent work", cx.theme().muted_foreground),
                ("In progress", live_color(cx)),
                ("Human decision", cx.theme().warning),
                ("Failed", cx.theme().danger),
            ] {
                legend = legend.child(
                    h_flex()
                        .gap_1p5()
                        .child(div().w_3p5().h_1p5().rounded_full().bg(color))
                        .child(subtle(label, cx)),
                );
            }
            table = table.child(legend);
        } else {
            table = table.child(
                subtle("No timing data was recorded for this run.", cx)
                    .mt_3()
                    .px_2(),
            );
        }
        tab_body(table)
    }
}

#[cfg(test)]
mod tests;

//! Loading states that stay out of sight for a quick load and come in gently for a slow one,
//! and rows that rise in one after another when a list gets its content.
//!
//! Both drive their own frames instead of `Presence`, which jumps to visible under reduced
//! motion: that would skip the wait and flash a placeholder on every quick load.
use std::time::{Duration, Instant};

use gpui_kit::*;

/// A load quicker than this never shows its placeholder.
const PLACEHOLDER_DELAY: Duration = Duration::from_millis(150);
const PLACEHOLDER_FADE: Duration = Duration::from_millis(180);
const ROW_DURATION: Duration = Duration::from_millis(180);
const ROW_STAGGER: Duration = Duration::from_millis(24);
/// Rows past this many appear together with the last of them.
const STAGGERED_ROWS: u32 = 8;
const ROW_RISE: Pixels = px(4.);
/// When the last staggered row comes to rest.
const ARRIVAL_END: Duration =
    ROW_DURATION.saturating_add(ROW_STAGGER.saturating_mul(STAGGERED_ROWS - 1));

/// How visible the loading placeholder in `id` is, from 0 to 1. Call it on every frame the
/// placeholder would show: a frame without it starts the wait over for the next load.
pub(super) fn placeholder(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> f32 {
    let now = cx.background_executor().now();
    let since = *window
        .use_keyed_state((id.into(), "placeholder"), cx, |_, _| now)
        .read(cx);
    let opacity = placeholder_opacity(now.saturating_duration_since(since), cx.reduce_motion());
    if opacity < 1. {
        window.request_animation_frame();
    }
    opacity
}

/// The wait is kept under reduced motion, since it is not motion; only the fade is skipped.
fn placeholder_opacity(waited: Duration, reduce_motion: bool) -> f32 {
    let Some(shown) = waited.checked_sub(PLACEHOLDER_DELAY) else {
        return 0.;
    };
    if reduce_motion {
        return 1.;
    }
    ease_in_out((shown.as_secs_f32() / PLACEHOLDER_FADE.as_secs_f32()).min(1.))
}

/// How long ago a list's content arrived, while its rows are still rising.
#[derive(Clone, Copy)]
pub(super) struct Arrival(Option<Duration>);

impl Arrival {
    /// The arrival of the content of the list in `id`, which has it when `arrived`. A list
    /// that has its content the first time it shows is drawn at rest.
    pub(super) fn of(
        id: impl Into<ElementId>,
        arrived: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let now = cx.background_executor().now();
        let seen = window.use_keyed_state((id.into(), "arrival"), cx, |_, _| {
            if arrived { Seen::AtRest } else { Seen::Waiting }
        });
        let at = seen.update(cx, |seen, _| arrived_at(seen, arrived, now));
        Self::since(at, window, cx)
    }

    /// The arrival of content that came at `at`; `None` keeps the rows at rest.
    pub(super) fn since(at: Option<Instant>, window: &mut Window, cx: &App) -> Self {
        let now = cx.background_executor().now();
        let elapsed = at
            .filter(|_| !cx.reduce_motion())
            .map(|at| now.saturating_duration_since(at))
            .filter(|elapsed| *elapsed < ARRIVAL_END);
        if elapsed.is_some() {
            window.request_animation_frame();
        }
        Self(elapsed)
    }

    /// How far row `row` has risen, or `None` once it rests.
    pub(super) fn row(self, row: usize) -> Option<f32> {
        row_rise(self.0?, row)
    }
}

/// `element` lifted and faded by what is left of its rise. Only paint moves, not layout.
pub(super) fn risen<E: Styled>(element: E, progress: Option<f32>) -> E {
    match progress {
        Some(progress) => element
            .relative()
            .top(ROW_RISE * (1. - progress))
            .opacity(progress),
        None => element,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    /// No content yet: the next content arrives.
    Waiting,
    Arrived(Instant),
    /// The content was there from the start.
    AtRest,
}

/// Records whether the list has its content now and returns when it arrived, if it did
/// after a frame without it.
fn arrived_at(seen: &mut Seen, arrived: bool, now: Instant) -> Option<Instant> {
    *seen = match (*seen, arrived) {
        (_, false) => Seen::Waiting,
        (Seen::Waiting, true) => Seen::Arrived(now),
        (kept, true) => kept,
    };
    match *seen {
        Seen::Arrived(at) => Some(at),
        Seen::Waiting | Seen::AtRest => None,
    }
}

/// Eased progress of row `row` rising `elapsed` after the list arrived, or `None` once it
/// rests; rows wait their turn at zero.
fn row_rise(elapsed: Duration, row: usize) -> Option<f32> {
    let turn = row.min(STAGGERED_ROWS as usize - 1) as u32;
    let start = ROW_STAGGER * turn;
    if elapsed >= start + ROW_DURATION {
        return None;
    }
    let progress = elapsed.saturating_sub(start).as_secs_f32() / ROW_DURATION.as_secs_f32();
    Some(ease_out_quint()(progress))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the glob would bring gpui's `test` attribute in over the built-in one.
    use super::{
        ARRIVAL_END, PLACEHOLDER_DELAY, PLACEHOLDER_FADE, ROW_DURATION, ROW_STAGGER, Seen,
        arrived_at, placeholder_opacity, row_rise,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn a_placeholder_waits_unseen_then_fades_in() {
        assert_eq!(placeholder_opacity(Duration::ZERO, false), 0.);
        assert_eq!(placeholder_opacity(PLACEHOLDER_DELAY / 2, false), 0.);
        let fading = placeholder_opacity(PLACEHOLDER_DELAY + PLACEHOLDER_FADE / 2, false);
        assert!(fading > 0. && fading < 1.);
        assert_eq!(
            placeholder_opacity(PLACEHOLDER_DELAY + PLACEHOLDER_FADE, false),
            1.
        );
    }

    #[test]
    fn reduced_motion_keeps_the_wait_and_skips_the_fade() {
        assert_eq!(placeholder_opacity(PLACEHOLDER_DELAY / 2, true), 0.);
        assert_eq!(placeholder_opacity(PLACEHOLDER_DELAY, true), 1.);
    }

    #[test]
    fn content_arrives_only_after_a_frame_without_it() {
        let start = Instant::now();
        let later = start + Duration::from_secs(1);

        let mut seen = Seen::AtRest;
        assert_eq!(
            arrived_at(&mut seen, true, start),
            None,
            "there from the start"
        );

        let mut seen = Seen::Waiting;
        assert_eq!(arrived_at(&mut seen, false, start), None);
        assert_eq!(arrived_at(&mut seen, true, start), Some(start));
        assert_eq!(
            arrived_at(&mut seen, true, later),
            Some(start),
            "keeps its time"
        );

        assert_eq!(
            arrived_at(&mut seen, false, later),
            None,
            "losing it waits again"
        );
        assert_eq!(arrived_at(&mut seen, true, later), Some(later));
    }

    #[test]
    fn rows_rise_staggered_and_then_rest() {
        assert_eq!(row_rise(Duration::ZERO, 0), Some(0.));
        assert_eq!(row_rise(Duration::ZERO, 3), Some(0.));
        let first = row_rise(ROW_STAGGER, 0).unwrap();
        assert!(first > 0. && first < 1.);
        assert_eq!(row_rise(ROW_STAGGER, 1), Some(0.));
        assert_eq!(row_rise(ROW_DURATION, 0), None);
        assert!(row_rise(ROW_DURATION, 1).is_some());
        assert_eq!(
            row_rise(ARRIVAL_END, 50),
            None,
            "the last row rests by the end"
        );
    }

    #[test]
    fn late_rows_share_the_last_delay() {
        let at = ROW_STAGGER * 7 + ROW_DURATION / 2;
        assert_eq!(row_rise(at, 7), row_rise(at, 40));
        assert!(row_rise(at, 7).is_some());
    }
}

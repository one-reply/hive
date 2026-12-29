use std::time::Duration;

use gpui::{Background, Hsla, Rems, Rgba, ease_in_out, rems};
use gpui_base::{Easing, Spring, Transition};

pub(crate) const HOVER_DURATION: Duration = Duration::from_millis(140);

pub(crate) fn hover_transition() -> Transition {
    Transition::new(HOVER_DURATION).ease(ease_in_out)
}

/// Mixes two [`Hsla`] colors in RGB space so gray-to-accent fades never pass through
/// unrelated hues, returning the exact endpoints at rest.
pub(crate) fn mix_hsla(idle: Hsla, hovered: Hsla, progress: f32) -> Hsla {
    let idle = if idle.a == 0. {
        hovered.alpha(0.)
    } else {
        idle
    };
    let hovered = if hovered.a == 0. {
        idle.alpha(0.)
    } else {
        hovered
    };
    if progress <= 0. {
        return idle;
    }
    if progress >= 1. {
        return hovered;
    }
    let (from, to) = (Rgba::from(idle), Rgba::from(hovered));
    let channel = |from: f32, to: f32| from + (to - from) * progress;
    Rgba {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a: channel(from.a, to.a),
    }
    .into()
}

/// Mixes two solid [`Background`] fills, returning the exact endpoints at `0.` and `1.`.
pub(crate) fn mix_background(idle: Background, hovered: Background, progress: f32) -> Background {
    if progress <= 0. {
        return idle;
    }
    if progress >= 1. {
        return hovered;
    }
    match (idle.as_solid(), hovered.as_solid()) {
        (Some(from), Some(to)) => mix_hsla(from, to, progress).into(),
        _ if progress < 0.5 => idle,
        _ => hovered,
    }
}

/// Semantic motion policy shared by styled components.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MotionTokens {
    pub duration_instant: Duration,
    pub duration_fast: Duration,
    pub duration_normal: Duration,
    pub duration_slow: Duration,
    pub easing_enter: Easing,
    pub easing_exit: Easing,
    pub easing_move: Easing,
    pub spring_control: Spring,
    pub spring_move: Spring,
    pub distance_short: Rems,
    pub distance_medium: Rems,
}

impl Default for MotionTokens {
    fn default() -> Self {
        Self {
            duration_instant: Duration::ZERO,
            duration_fast: Duration::from_millis(120),
            duration_normal: Duration::from_millis(180),
            duration_slow: Duration::from_millis(280),
            easing_enter: Easing::cubic_bezier(0.16, 1.0, 0.3, 1.0)
                .expect("static enter curve is valid"),
            easing_exit: Easing::cubic_bezier(0.4, 0.0, 1.0, 1.0)
                .expect("static exit curve is valid"),
            easing_move: Easing::cubic_bezier(0.2, 0.0, 0.0, 1.0)
                .expect("static move curve is valid"),
            spring_control: Spring::new(Duration::from_millis(180)),
            spring_move: Spring::new(Duration::from_millis(280))
                .with_damping(0.85)
                .with_epsilon(0.1),
            distance_short: rems(0.25),
            distance_medium: rems(0.5),
        }
    }
}

impl MotionTokens {
    /// Hive patch (see `vendor/README.md`): the fixed-duration move that replaces
    /// `spring_move` in the controls Hive renders, so none overshoots or settles late.
    pub fn move_transition(&self) -> Transition {
        Transition::new(self.duration_normal).easing(self.easing_move.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_and_pixel_springs_use_unit_appropriate_tolerances() {
        let motion = MotionTokens::default();

        assert!(motion.spring_control.epsilon() < 0.01);
        assert_eq!(motion.spring_move.epsilon(), 0.1);
    }
}

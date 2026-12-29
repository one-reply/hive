//! Smooth hover: pointer state per element, eased across frames.
//!
//! GPUI's `.hover()` style and gpui-component's `Button` switch colors in a single frame.
//! [`Hover`] keeps the pointer state in keyed element state and eases a 0..1 progress with
//! `motion::transition`; callers mix their idle and hovered colors by it. Buttons get the
//! same through [`SmoothButton`], which replaces the library variant with a custom one whose
//! idle and hover colors are both the eased mix, so the library's instant swap has nothing
//! to swap. The pointer is tracked on a wrapper: a `Button` with a tooltip already owns its
//! single `on_hover` slot, and a second listener panics.
use gpui_kit::base::motion::{Transition, transition};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Colorize as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

const HOVER_DURATION: Duration = Duration::from_millis(140);
/// For [`Hover::with_duration`] on rows that span a whole panel.
pub(crate) const WIDE_HOVER_DURATION: Duration = Duration::from_millis(240);
/// How much of the primary color stays under the pointer; the rest is the page background.
const PRIMARY_HOVER_WEIGHT: f32 = 0.85;
/// The surface an unselected segment gets under the pointer and while pressed.
const SEGMENT_HOVER_OPACITY: f32 = 0.06;
const SEGMENT_ACTIVE_OPACITY: f32 = 0.1;
/// Soft semantic pill surfaces (status/retry/diagnostic buttons).
pub(crate) const SOFT_IDLE_OPACITY: f32 = 0.12;
const SOFT_HOVER_OPACITY: f32 = 0.20;
const SOFT_ACTIVE_OPACITY: f32 = 0.26;
pub(crate) const SOFT_BORDER_OPACITY: f32 = 0.24;

/// The eased hover state of one element, sampled for the frame being rendered.
#[derive(Clone)]
pub(crate) struct Hover {
    id: ElementId,
    hovered: Entity<bool>,
    progress: f32,
    enabled: bool,
}

impl Hover {
    /// `id` must be unique among the hoverable elements the current view renders.
    pub(crate) fn new(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        Self::with_duration(id, HOVER_DURATION, window, cx)
    }

    /// A wide surface changes a lot of pixels at once, so it eases over a longer `duration`
    /// than the default to avoid reading as a flash.
    pub(crate) fn with_duration(
        id: impl Into<ElementId>,
        duration: Duration,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let id: ElementId = id.into();
        let hovered = window.use_keyed_state((id.clone(), "hovered"), cx, |_, _| false);
        let target = if *hovered.read(cx) { 1. } else { 0. };
        let progress = transition(
            (id.clone(), "hover"),
            target,
            Transition::new(duration).ease(ease_in_out),
            window,
            cx,
        );
        Self {
            id,
            hovered,
            progress,
            enabled: true,
        }
    }

    /// A disabled or loading element keeps its library look and does not light up.
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(crate) fn is_hovered(&self, cx: &App) -> bool {
        *self.hovered.read(cx)
    }

    pub(crate) fn progress(&self) -> f32 {
        self.progress
    }

    /// `idle` at rest, `hovered` under the pointer, eased in between.
    pub(crate) fn mix(&self, idle: Hsla, hovered: Hsla) -> Hsla {
        mix_colors(idle, hovered, self.progress)
    }

    pub(crate) fn listener(&self) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let state = self.hovered.clone();
        move |hovered, _, cx| set_hovered(&state, *hovered, cx)
    }
}

/// The color `progress` of the way from `idle` to `hovered`.
///
/// The channels are mixed as red, green and blue. Mixing hue, saturation and lightness
/// instead turns the hue on its way from a gray to a color, so a gray border would flash
/// through unrelated colors before it reached the accent.
pub(crate) fn mix_colors(idle: Hsla, hovered: Hsla, progress: f32) -> Hsla {
    // A transparent end fades in alpha only; mixing its black channels would dim the
    // color on the way.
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
    // The resting colors are returned as given, not after a round trip through RGB.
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

fn set_hovered(state: &Entity<bool>, hovered: bool, cx: &mut App) {
    state.update(cx, |current, cx| {
        if *current != hovered {
            *current = hovered;
            cx.notify();
        }
    });
}

/// A background that eases in under the pointer, for rows and tiles.
pub(crate) trait SmoothHoverBg: StatefulInteractiveElement + Styled + Sized {
    fn hover_bg(self, hover: &Hover, idle: Hsla, hovered: Hsla) -> Self {
        self.bg(hover.mix(idle, hovered)).on_hover(hover.listener())
    }
}

impl<E: StatefulInteractiveElement + Styled> SmoothHoverBg for E {}

/// The library button looks [`SmoothButton`] reproduces.
#[derive(Clone, Copy)]
pub(crate) enum ButtonLook {
    Ghost,
    Outline,
    Primary,
    Danger,
    Info,
    /// One choice of a segmented control: the selected one is raised on the page background,
    /// the others are muted text on the track.
    Segment {
        selected: bool,
    },
    /// The chosen segment of a control whose raised backdrop is drawn beneath it and slides
    /// between choices, so the button itself stays clear.
    SegmentOnBackdrop,
    /// The chosen segment over a backdrop tinted with its color: the label wears it too.
    SegmentOnTint(Hsla),
    /// Softly tinted pill for semantic statuses (errors, warnings, info, retry).
    Soft(Hsla),
}

impl ButtonLook {
    fn colors(self, cx: &App) -> ButtonColors {
        let theme = cx.theme();
        match self {
            // gpui-component's ghost hover: the accent surface, halved in dark themes.
            Self::Ghost => ButtonColors {
                idle_bg: theme.transparent,
                hover_bg: if theme.is_dark() {
                    theme.accent.opacity(0.5)
                } else {
                    theme.accent
                },
                idle_fg: theme.secondary_foreground,
                hover_fg: theme.accent_foreground,
                active_bg: theme.button_active,
                border: None,
            },
            Self::Outline => ButtonColors {
                idle_bg: theme.input_background(),
                hover_bg: theme.input.mix_oklab(theme.transparent, 0.5),
                idle_fg: theme.button_foreground,
                hover_fg: theme.button_foreground,
                active_bg: theme.input.mix_oklab(theme.transparent, 0.7),
                border: Some(theme.input),
            },
            Self::Info => ButtonColors {
                idle_bg: theme.button_info,
                hover_bg: theme.button_info_hover,
                idle_fg: theme.button_info_foreground,
                hover_fg: theme.button_info_foreground,
                active_bg: theme.button_info_active,
                border: None,
            },
            Self::Danger => ButtonColors {
                idle_bg: theme.button_danger,
                hover_bg: theme.button_danger_hover,
                idle_fg: theme.button_danger_foreground,
                hover_fg: theme.button_danger_foreground,
                active_bg: theme.button_danger_active,
                border: None,
            },
            // Derive hover only if the palette supplies no distinct hover color.
            Self::Primary => ButtonColors {
                idle_bg: theme.button_primary,
                hover_bg: if theme.button_primary_hover == theme.button_primary {
                    theme
                        .button_primary
                        .mix_oklab(theme.background, PRIMARY_HOVER_WEIGHT)
                } else {
                    theme.button_primary_hover
                },
                idle_fg: theme.button_primary_foreground,
                hover_fg: theme.button_primary_foreground,
                active_bg: theme.button_primary_active,
                border: None,
            },
            Self::Segment { selected: true } => ButtonColors {
                idle_bg: theme.accent,
                hover_bg: theme.accent,
                idle_fg: theme.foreground,
                hover_fg: theme.foreground,
                active_bg: theme.background,
                border: Some(theme.border),
            },
            Self::SegmentOnBackdrop => ButtonColors {
                idle_bg: theme.transparent,
                hover_bg: theme.transparent,
                idle_fg: theme.foreground,
                hover_fg: theme.foreground,
                active_bg: theme.transparent,
                border: Some(theme.transparent),
            },
            Self::SegmentOnTint(tint) => ButtonColors {
                idle_bg: theme.transparent,
                hover_bg: theme.transparent,
                idle_fg: tint,
                hover_fg: tint,
                active_bg: theme.transparent,
                border: Some(theme.transparent),
            },
            // The transparent border keeps every segment the size of the selected one, so the
            // labels do not shift when the choice moves.
            Self::Segment { selected: false } => ButtonColors {
                idle_bg: theme.transparent,
                hover_bg: theme.foreground.opacity(SEGMENT_HOVER_OPACITY),
                idle_fg: theme.muted_foreground,
                hover_fg: theme.foreground,
                active_bg: theme.foreground.opacity(SEGMENT_ACTIVE_OPACITY),
                border: Some(theme.transparent),
            },
            Self::Soft(accent) => ButtonColors {
                idle_bg: accent.opacity(SOFT_IDLE_OPACITY),
                hover_bg: accent.opacity(SOFT_HOVER_OPACITY),
                idle_fg: accent,
                hover_fg: accent,
                active_bg: accent.opacity(SOFT_ACTIVE_OPACITY),
                border: Some(accent.opacity(SOFT_BORDER_OPACITY)),
            },
        }
    }

    fn library(self, button: Button) -> Button {
        match self {
            Self::Ghost => button.ghost(),
            Self::Outline => button.outline(),
            Self::Primary => button.primary(),
            Self::Danger => button.danger(),
            Self::Info => button.info(),
            Self::Segment { selected: true } => button.outline(),
            Self::Segment { selected: false }
            | Self::SegmentOnBackdrop
            | Self::SegmentOnTint(_) => button.ghost(),
            Self::Soft(_) => button.ghost(),
        }
    }
}

struct ButtonColors {
    idle_bg: Hsla,
    hover_bg: Hsla,
    idle_fg: Hsla,
    hover_fg: Hsla,
    active_bg: Hsla,
    border: Option<Hsla>,
}

/// A gpui-component `Button` whose hover eases in and out, inside a wrapper that tracks the
/// pointer.
///
/// Replaces the variant call (`.ghost()`, `.outline()`, `.primary()`) and ends the chain.
/// Not for buttons with a dropdown menu: the eased background would cover the library's
/// "open" surface.
pub(crate) trait SmoothButton {
    fn panel_toggle(self, open: bool, hover: &Hover, cx: &App) -> Stateful<Div>;
    fn smooth_hover(self, look: ButtonLook, hover: &Hover, cx: &App) -> Stateful<Div>;
}

impl SmoothButton for Button {
    fn panel_toggle(self, open: bool, hover: &Hover, cx: &App) -> Stateful<Div> {
        self.toggled(open).smooth_hover(
            if open {
                ButtonLook::Soft(cx.theme().foreground)
            } else {
                ButtonLook::Ghost
            },
            hover,
            cx,
        )
    }

    fn smooth_hover(self, look: ButtonLook, hover: &Hover, cx: &App) -> Stateful<Div> {
        div()
            .id(hover.id.clone())
            .flex()
            // Flex siblings share the row evenly only when the automatic
            // content-based minimum width is lifted.
            .min_w_0()
            .on_hover(hover.listener())
            .child(styled_button(self, look, hover, cx))
    }
}

fn styled_button(button: Button, look: ButtonLook, hover: &Hover, cx: &App) -> Button {
    if !hover.enabled {
        return look.library(button);
    }
    let colors = look.colors(cx);
    let bg = hover.mix(colors.idle_bg, colors.hover_bg);
    let fg = hover.mix(colors.idle_fg, colors.hover_fg);
    // A non-outline custom variant draws no border and uses `color` for it; the outline
    // look adds the border back with the same color in both states.
    let variant = ButtonCustomVariant::new(cx)
        .color(colors.border.unwrap_or(colors.idle_bg))
        .foreground(fg)
        .hover(bg)
        .active(colors.active_bg);
    button
        .custom(variant)
        .bg(bg)
        .when_some(colors.border, |button, border| {
            button.border_1().border_color(border)
        })
}

#[cfg(test)]
mod tests {
    use super::mix_colors;
    use gpui_kit::{Hsla, Rgba, hsla};

    fn channels(color: Hsla) -> [f32; 4] {
        let rgba = Rgba::from(color);
        [rgba.r, rgba.g, rgba.b, rgba.a]
    }

    #[test]
    fn a_gray_border_reaches_its_accent_without_passing_another_hue() {
        let gray = hsla(0., 0., 0.2, 1.);
        let blue = hsla(0.6, 1., 0.6, 0.6);
        let (from, to) = (channels(gray), channels(blue));
        for step in 1..10 {
            let mixed = channels(mix_colors(gray, blue, step as f32 / 10.));
            for ((mixed, from), to) in mixed.iter().zip(from).zip(to) {
                let (low, high) = (from.min(to) - 0.002, from.max(to) + 0.002);
                assert!(
                    (low..=high).contains(mixed),
                    "step {step}: {mixed} outside {low}..{high}"
                );
            }
        }
    }

    #[test]
    fn resting_colors_are_returned_exactly() {
        let gray = hsla(0.1, 0.03, 0.2, 1.);
        let blue = hsla(0.6, 1., 0.6, 0.6);
        assert_eq!(mix_colors(gray, blue, 0.), gray);
        assert_eq!(mix_colors(gray, blue, 1.), blue);
    }

    #[test]
    fn a_transparent_end_only_fades_the_other_color() {
        let clear = hsla(0., 0., 0., 0.);
        let blue = hsla(0.6, 1., 0.6, 1.);
        let half = channels(mix_colors(clear, blue, 0.5));
        let full = channels(blue);
        for index in 0..3 {
            assert!((half[index] - full[index]).abs() < 0.002);
        }
        assert!((half[3] - 0.5).abs() < 0.002);
        let fading = channels(mix_colors(blue, clear, 0.5));
        assert!((fading[3] - 0.5).abs() < 0.002);
    }
}

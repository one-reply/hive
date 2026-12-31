//! A choice of a few exclusive options drawn as one control, macOS's segmented control.

use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::motion::{Interpolate, Transition, transition};
use gpui_kit::component::button::Button;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{
    ActiveTheme as _, Colorize as _, Disableable as _, ElementExt as _, Icon, Selectable as _,
    Sizable as _, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ui::hover::{
    ButtonLook, Hover, SOFT_BORDER_OPACITY, SOFT_IDLE_OPACITY, SmoothButton as _,
};

/// The track and its inset segments have concentric corners.
const TRACK_PADDING: Pixels = px(2.);
const SEGMENT_GAP: Pixels = px(2.);
const SEGMENT_RADIUS: Pixels = px(12.);
/// How long the raised backdrop takes to slide under a new choice.
const SLIDE: Duration = Duration::from_millis(220);

/// One choice in a [`custom_segmented`] control, optionally carrying a badge or disabled state.
pub(crate) struct Segment<T> {
    choice: T,
    icon: Option<Lucide>,
    label: &'static str,
    tint: Option<Hsla>,
    badge: Option<AnyElement>,
    enabled: bool,
    compact: bool,
}

impl<T> Segment<T> {
    pub(crate) fn new(choice: T, label: &'static str) -> Self {
        Self {
            choice,
            icon: None,
            label,
            tint: None,
            badge: None,
            enabled: true,
            compact: false,
        }
    }

    pub(crate) fn badge(mut self, badge: impl IntoElement) -> Self {
        self.badge = Some(badge.into_any_element());
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(crate) fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

/// What a track remembers between frames to slide its backdrop.
#[derive(Default)]
struct Track {
    /// Each segment's raw window bounds, as last laid out.
    raw: Vec<Bounds<Pixels>>,
    /// Each segment's bounds relative to the first segment.
    segments: Vec<Bounds<Pixels>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Backdrop {
    bounds: Bounds<Pixels>,
    tint: Option<Hsla>,
}

impl Interpolate for Backdrop {
    fn interpolate(&self, target: &Self, progress: f32) -> Self {
        Self {
            bounds: self.bounds.interpolate(&target.bounds, progress),
            tint: match (self.tint, target.tint) {
                (Some(from), Some(to)) => Some(to.mix_oklab(from, progress)),
                _ => target.tint,
            },
        }
    }
}

fn segment_track(cx: &App) -> Div {
    h_flex()
        .relative()
        .flex_wrap()
        .gap(SEGMENT_GAP)
        .p(TRACK_PADDING)
        .rounded(SEGMENT_RADIUS + TRACK_PADDING)
        .bg(cx.theme().button)
}

fn selected_ink(theme: &Theme, tint: Option<Hsla>) -> Hsla {
    let fill = tint.map_or(theme.button_hover, |color| color.opacity(SOFT_IDLE_OPACITY));
    let surface = theme.group_box.blend(theme.button).blend(fill);
    crate::ui::theme::readable(tint.unwrap_or(theme.foreground), surface)
}

/// One button per choice on a shared track. Separate buttons keep Tab, Enter and Space.
pub(crate) fn segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    choices: impl IntoIterator<Item = (T, &'static str)>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let choices = choices
        .into_iter()
        .map(|(choice, label)| Segment::new(choice, label));
    track(id, choices.collect(), current, set, window, cx)
}

/// A [`segmented`] control with an icon before each label.
pub(crate) fn icon_segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    choices: impl IntoIterator<Item = (T, Lucide, &'static str)>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let choices = choices.into_iter().map(|(choice, icon, label)| Segment {
        icon: Some(icon),
        ..Segment::new(choice, label)
    });
    track(id, choices.collect(), current, set, window, cx)
}

/// An [`icon_segmented`] control whose choices differ in meaning enough to need a color each:
/// every icon wears its color, and the backdrop takes on the chosen one's as it slides.
pub(crate) fn tinted_segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    choices: impl IntoIterator<Item = (T, Lucide, &'static str, Hsla)>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let choices = choices
        .into_iter()
        .map(|(choice, icon, label, tint)| Segment {
            icon: Some(icon),
            tint: Some(tint),
            ..Segment::new(choice, label)
        });
    track(id, choices.collect(), current, set, window, cx)
}

/// A [`segmented`] control whose choices carry custom badges or enabled flags.
pub(crate) fn custom_segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    choices: impl IntoIterator<Item = Segment<T>>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    track(id, choices.into_iter().collect(), current, set, window, cx)
}

/// The raised backdrop is drawn apart from the buttons, under them, so it can slide from
/// the old choice to the new one. Until the segments have been laid out once, the chosen
/// button raises itself instead.
fn track<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    choices: Vec<Segment<T>>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let id: SharedString = id.into();
    let chosen = choices.iter().position(|segment| segment.choice == current);
    let count = choices.len();
    let state = window.use_keyed_state(SharedString::from(format!("{id}-track")), cx, |_, _| {
        Track::default()
    });
    let target = state.update(cx, |track, _| {
        track.raw.resize(count, Bounds::default());
        let index = chosen?;
        Some(Backdrop {
            bounds: *track.segments.get(index)?,
            tint: choices[index].tint,
        })
    });
    let mut backdrop = target.map(|target| {
        // Keep one motion channel across clicks so a reversal starts at the displayed bounds.
        let current = transition(
            (id.clone(), "backdrop"),
            target,
            Transition::new(SLIDE).ease(ease_out_quint()),
            window,
            cx,
        );
        let at = current.bounds;
        let fill = current.tint.map_or(cx.theme().button_hover, |tint| {
            tint.opacity(SOFT_IDLE_OPACITY)
        });
        div()
            .absolute()
            .rounded(SEGMENT_RADIUS)
            .left(at.origin.x)
            .top(at.origin.y)
            .w(at.size.width)
            .h(at.size.height)
            .bg(fill)
            .when_some(current.tint, |backdrop, tint| {
                backdrop
                    .border_1()
                    .border_color(tint.opacity(SOFT_BORDER_OPACITY))
            })
    });
    let view = window.current_view();
    let segments: Vec<_> = choices
        .into_iter()
        .enumerate()
        .map(
            |(
                ix,
                Segment {
                    choice,
                    icon,
                    label,
                    tint,
                    badge,
                    enabled,
                    compact,
                },
            )| {
                let hover = Hover::new((id.clone(), ix), window, cx).enabled(enabled);
                let set = set.clone();
                let selected = choice == current;
                let look = match (tint, selected) {
                    (Some(tint), true) => ButtonLook::SegmentOnTint(tint),
                    (None, true) if target.is_some() => ButtonLook::SegmentOnBackdrop,
                    _ => ButtonLook::Segment { selected },
                };
                let mut button = Button::new((id.clone(), ix))
                    .cursor_pointer()
                    .small()
                    .when(compact, |b| b.px_1p5())
                    .rounded(SEGMENT_RADIUS)
                    .font_weight(FontWeight::MEDIUM)
                    .label(label)
                    .selected(selected)
                    .toggled(selected)
                    .disabled(!enabled);
                if selected {
                    button = button.text_color(selected_ink(cx.theme(), tint));
                }
                if let Some(icon) = icon {
                    let icon = Icon::new(icon);
                    button = button.icon(match tint {
                        Some(tint) => icon.text_color(tint),
                        None => icon,
                    });
                }
                if let Some(badge) = badge {
                    button = button.child(badge);
                }
                let segment = button
                    .on_click(move |_, window, cx| set(choice, window, cx))
                    .smooth_hover(look, &hover, cx);
                // A border on the first frame would change the width measured for the backdrop.
                let segment = match tint {
                    Some(color) if selected && target.is_none() => segment
                        .rounded(SEGMENT_RADIUS)
                        .bg(color.opacity(SOFT_IDLE_OPACITY)),
                    _ => segment,
                };
                let state = state.clone();
                // Keep the backdrop inside the first segment slot so only logical segments are
                // direct children of the track, while the backdrop still paints underneath all of
                // them.
                div()
                    .relative()
                    .flex_none()
                    .when(ix == 0, |slot| slot.children(backdrop.take()))
                    .child(segment)
                    .on_prepaint(move |bounds, window, cx| {
                        let moved = state.update(cx, |track, _| {
                            if let Some(slot) = track.raw.get_mut(ix) {
                                *slot = bounds;
                            }
                            if ix + 1 < count {
                                return false;
                            }
                            let segments = segment_bounds(&track.raw);
                            let moved = track.segments != segments;
                            track.segments = segments;
                            moved
                        });
                        if moved {
                            window.on_next_frame(move |_, cx| cx.notify(view));
                        }
                    })
            },
        )
        .collect();
    segment_track(cx).children(segments)
}

/// The segments' bounds relative to the first segment.
fn segment_bounds(children: &[Bounds<Pixels>]) -> Vec<Bounds<Pixels>> {
    let Some(first) = children.first() else {
        return Vec::new();
    };
    children
        .iter()
        .map(|b| Bounds::new(b.origin - first.origin, b.size))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::segmented;
    use crate::ui::destructive::testing::press;
    use crate::ui::theme::catalog::{contrast, resolved};
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, Modifiers, TestAppContext, Window, div, point, px};
    use std::{cell::RefCell, rc::Rc};

    struct Harness {
        chosen: Rc<RefCell<Vec<u8>>>,
    }

    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let chosen = self.chosen.clone();
            let chosen_value = chosen.borrow().last().copied().unwrap_or(2);
            let set = move |choice: u8, _: &mut Window, _: &mut gpui::App| {
                chosen.borrow_mut().push(choice)
            };
            div().tab_group().child(segmented(
                "choice",
                [(1, "One"), (2, "Two")],
                chosen_value,
                set,
                window,
                cx,
            ))
        }
    }

    #[gpui::test]
    fn backdrop_only_requests_animation_after_the_selection_changes(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (control, cx) = cx.add_window_view(|_, _| Harness {
            chosen: Rc::default(),
        });
        let frame = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx)
            })
        };
        frame(cx);
        frame(cx);
        assert_eq!(frame(cx), 0);
        control.update(cx, |control, cx| {
            control.chosen.borrow_mut().push(1);
            cx.notify();
        });
        assert!(frame(cx) > 0);
    }

    #[gpui::test]
    fn a_segment_is_chosen_once_per_click_and_per_press_of_enter_or_space(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            chosen: chosen.clone(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // Inside the first segment, past the track's padding.
        cx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
        assert_eq!(*chosen.borrow(), [1]);
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        for key in ["enter", "space"] {
            press(key, cx);
        }
        assert_eq!(*chosen.borrow(), [1, 1, 1]);
    }

    #[test]
    fn the_backdrop_slides_from_the_old_segment_to_the_new_one() {
        use gpui_kit::{Bounds, point, size};
        let a = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(24.)));
        let b = Bounds::new(point(px(102.), px(0.)), size(px(60.), px(24.)));
        use super::{Backdrop, Interpolate};
        let from = Backdrop {
            bounds: a,
            tint: None,
        };
        let to = Backdrop {
            bounds: b,
            tint: None,
        };
        assert_eq!(from.interpolate(&to, 0.).bounds, a);
        assert_eq!(from.interpolate(&to, 1.).bounds, b);
        let half = from.interpolate(&to, 0.5).bounds;
        assert_eq!(half.origin.x, px(51.));
        assert_eq!(half.size.width, px(80.));
    }

    #[test]
    fn segment_bounds_are_relative_to_the_first_segment() {
        use gpui_kit::{Bounds, point, size};
        let at = |x: f32, w: f32| Bounds::new(point(px(x), px(10.)), size(px(w), px(20.)));
        let children = [at(53., 90.), at(145., 70.)];
        let segments = super::segment_bounds(&children);
        let within = |x: f32, w: f32| Bounds::new(point(px(x), px(0.)), size(px(w), px(20.)));
        assert_eq!(segments, [within(0., 90.), within(92., 70.)]);
        assert!(super::segment_bounds(&[]).is_empty());
    }

    #[test]
    fn the_track_and_the_chosen_segment_stay_visible_on_a_card_in_every_palette() {
        for (name, theme) in resolved() {
            let track = theme.group_box.blend(theme.button);
            let chosen = track.blend(theme.button_hover);
            assert!(
                contrast(track, theme.group_box) >= 1.1,
                "{name}: track on a card"
            );
            assert!(
                contrast(chosen, track) >= 1.1,
                "{name}: chosen segment on the track"
            );
            for tint in [
                None,
                Some(theme.success),
                Some(theme.danger),
                Some(theme.warning),
            ] {
                let surface = tint.map_or(chosen, |color| {
                    track.blend(color.opacity(super::SOFT_IDLE_OPACITY))
                });
                let ink = super::selected_ink(&theme, tint);
                assert!(
                    contrast(surface.blend(ink), surface) >= 4.5,
                    "{name}: chosen caption {tint:?}"
                );
            }
        }
    }
}

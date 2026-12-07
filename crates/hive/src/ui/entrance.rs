//! Content that fades in when what a slot shows changes: a page, a section, a panel, a status
//! icon.
//!
//! Only the incoming content moves; nothing keeps the outgoing one, so it is gone in the
//! frame of the switch. The first content a slot shows is drawn at rest, so nothing fades
//! in at launch or when the slot itself appears.
use gpui_kit::base::motion::{Presence, Transition};
use gpui_kit::{App, ElementId, Window, ease_out_quint};
use std::time::Duration;

const DURATION: Duration = Duration::from_millis(150);

/// How far the content under `key` has faded in, from 0 to 1. Call it on every render of
/// the slot: a frame that skips it forgets what the slot showed, and the next content
/// appears at rest.
pub(crate) fn entering<K: PartialEq + 'static>(
    slot: impl Into<ElementId>,
    key: K,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let fade = Transition::new(DURATION).ease(ease_out_quint());
    entering_with(slot, key, fade, window, cx)
}

/// [`entering`] over its own `transition`: a status icon that grows in, a tint that fades out.
pub(crate) fn entering_with<K: PartialEq + 'static>(
    slot: impl Into<ElementId>,
    key: K,
    transition: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let slot = slot.into();
    let shown = window.use_keyed_state((slot.clone(), "shown"), cx, |_, _| None::<Shown<K>>);
    let switches = shown.update(cx, |shown, _| switches_after(shown, key));
    if switches == 0 {
        return 1.;
    }
    // A fresh presence per switch starts from nothing, however far the last one got.
    Presence::new((slot, format!("entrance-{switches}")), true)
        .transition(transition)
        .sample(window, cx)
        .progress
}

struct Shown<K> {
    key: K,
    switches: u64,
}

/// Records `key` as what the slot shows and returns how many times it has changed since
/// the slot first appeared.
fn switches_after<K: PartialEq>(shown: &mut Option<Shown<K>>, key: K) -> u64 {
    match shown {
        Some(shown) if shown.key == key => shown.switches,
        Some(shown) => {
            shown.key = key;
            shown.switches += 1;
            shown.switches
        }
        None => {
            *shown = Some(Shown { key, switches: 0 });
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DURATION, entering, entering_with, switches_after};
    use gpui_kit as gpui;
    use gpui_kit::base::motion::Transition;
    use gpui_kit::{Context, Empty, IntoElement, Render, TestAppContext, Window, px, size};

    #[test]
    fn a_slot_counts_only_changes_of_what_it_shows() {
        let mut shown = None;
        assert_eq!(switches_after(&mut shown, "git"), 0, "first content");
        assert_eq!(switches_after(&mut shown, "git"), 0, "same content");
        assert_eq!(switches_after(&mut shown, "files"), 1);
        assert_eq!(switches_after(&mut shown, "files"), 1);
        assert_eq!(switches_after(&mut shown, "git"), 2);
    }

    struct Slot {
        key: u8,
        entered: f32,
        /// When set, the slot moves over this transition instead of the default fade.
        over: Option<std::time::Duration>,
    }

    impl Render for Slot {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.entered = match self.over {
                Some(duration) => {
                    entering_with("slot", self.key, Transition::new(duration), window, cx)
                }
                None => entering("slot", self.key, window, cx),
            };
            Empty
        }
    }

    fn show(window: gpui_kit::WindowHandle<Slot>, key: u8, cx: &mut TestAppContext) -> f32 {
        window
            .update(cx, |slot, window, _| {
                slot.key = key;
                window.refresh();
            })
            .unwrap();
        cx.run_until_parked();
        window.update(cx, |slot, _, _| slot.entered).unwrap()
    }

    #[gpui::test]
    fn new_content_fades_in_from_nothing_and_the_first_is_drawn_at_rest(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Slot {
            key: 0,
            entered: 0.,
            over: None,
        });
        let show = |key, cx: &mut TestAppContext| show(window, key, cx);
        assert_eq!(show(0, cx), 1., "nothing fades in at launch");

        assert_eq!(show(1, cx), 0., "a switch starts from nothing");
        cx.executor().advance_clock(DURATION / 2);
        let middle = show(1, cx);
        assert!(middle > 0. && middle < 1.);

        assert_eq!(show(2, cx), 0., "a switch midway starts over");
        cx.executor().advance_clock(DURATION * 2);
        assert_eq!(show(2, cx), 1.);

        cx.update(|cx| cx.set_reduce_motion(true));
        assert_eq!(show(3, cx), 1., "reduced motion shows the content at once");
    }

    #[gpui::test]
    fn a_slot_moves_over_its_own_transition(cx: &mut TestAppContext) {
        let long = DURATION * 4;
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Slot {
            key: 0,
            entered: 0.,
            over: Some(long),
        });
        assert_eq!(show(window, 0, cx), 1., "the first key is drawn at rest");

        assert_eq!(show(window, 1, cx), 0.);
        cx.executor().advance_clock(DURATION * 2);
        let middle = show(window, 1, cx);
        assert!(
            middle > 0. && middle < 1.,
            "still moving past the default fade"
        );
        cx.executor().advance_clock(long);
        assert_eq!(show(window, 1, cx), 1.);

        cx.update(|cx| cx.set_reduce_motion(true));
        assert_eq!(show(window, 2, cx), 1., "reduced motion lands at once");
    }
}

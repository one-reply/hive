//! A copy button's confirmation: its icon turns into a check for a moment, then back, each
//! icon fading across into the other. The label stays, so the button keeps its width.
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::motion::{Transition, transition};
use gpui_kit::component::Icon;
use gpui_kit::*;

/// How long the check stays after a copy.
const SHOWN: Duration = Duration::from_millis(1500);
/// How long one icon takes to fade across into the other.
const SWAP: Duration = Duration::from_millis(200);

/// The confirmation state of one copy button, sampled for the frame being rendered.
#[derive(Clone)]
pub(crate) struct Copied {
    /// The timer that turns the check back into the copy icon, while the check shows.
    revert: Entity<Option<Task<()>>>,
    progress: f32,
}

impl Copied {
    /// `id` must be unique among the copy buttons the current view renders. A button that
    /// stops rendering drops its timer with it.
    pub(crate) fn new(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        let id = id.into();
        let revert = window.use_keyed_state((id.clone(), "copied"), cx, |_, _| None);
        let target = if revert.read(cx).is_some() { 1. } else { 0. };
        let progress = transition(
            (id, "copied-swap"),
            target,
            Transition::new(SWAP).ease(ease_in_out),
            window,
            cx,
        );
        Self { revert, progress }
    }

    /// The button's icon: the copy icon, or the check while a copy is being confirmed.
    pub(crate) fn icon(&self) -> Icon {
        let (check, opacity) = swap(self.progress);
        Icon::new(if check { Lucide::Check } else { Lucide::Copy }).opacity(opacity)
    }

    /// Puts `text` on the clipboard and shows the check; a copy while it shows restarts it.
    pub(crate) fn copy(&self, text: impl Into<String>, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        let revert = self.revert.downgrade();
        let timer = cx.spawn(async move |cx| {
            cx.background_executor().timer(SHOWN).await;
            // A button that is gone has nothing to turn back.
            let _ = revert.update(cx, |revert, cx| {
                *revert = None;
                cx.notify();
            });
        });
        self.revert.update(cx, |revert, cx| {
            *revert = Some(timer);
            cx.notify();
        });
    }
}

/// Which icon shows `progress` of the way from copy to check, and how opaque it is: the copy
/// icon fades out over the first half, the check fades in over the second.
fn swap(progress: f32) -> (bool, f32) {
    (progress >= 0.5, (2. * progress - 1.).abs())
}

#[cfg(test)]
mod tests {
    use super::{Copied, SHOWN, SWAP, swap};
    use gpui_kit as gpui;
    use gpui_kit::{
        Context, Empty, IntoElement, Render, TestAppContext, Window, WindowHandle, px, size,
    };
    use std::time::Duration;

    #[test]
    fn the_copy_icon_fades_out_before_the_check_fades_in() {
        assert_eq!(swap(0.), (false, 1.));
        assert_eq!(swap(0.25), (false, 0.5));
        assert_eq!(swap(0.5), (true, 0.));
        assert_eq!(swap(0.75), (true, 0.5));
        assert_eq!(swap(1.), (true, 1.));
    }

    struct Button {
        copied: Option<Copied>,
    }

    impl Render for Button {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.copied = Some(Copied::new("copy", window, cx));
            Empty
        }
    }

    fn open(cx: &mut TestAppContext) -> WindowHandle<Button> {
        let window = cx.open_window(size(px(100.), px(100.)), |_, _| Button { copied: None });
        cx.run_until_parked();
        window
    }

    fn copy(window: WindowHandle<Button>, text: &str, cx: &mut TestAppContext) {
        window
            .update(cx, |button, _, cx| {
                button.copied.clone().expect("rendered").copy(text, cx)
            })
            .unwrap();
        cx.run_until_parked();
    }

    /// How far the button has gone from the copy icon to the check, as drawn now.
    fn progress(window: WindowHandle<Button>, cx: &mut TestAppContext) -> f32 {
        window.update(cx, |_, window, _| window.refresh()).unwrap();
        cx.run_until_parked();
        window
            .update(cx, |button, _, _| {
                button.copied.as_ref().expect("rendered").progress
            })
            .unwrap()
    }

    fn shows_check(window: WindowHandle<Button>, cx: &mut TestAppContext) -> bool {
        progress(window, cx) == 1.
    }

    #[gpui::test]
    fn a_copy_shows_a_check_for_a_moment_and_then_the_copy_icon_again(cx: &mut TestAppContext) {
        let window = open(cx);
        copy(window, "abc1234", cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()),
            Some("abc1234".into())
        );

        cx.executor().advance_clock(SWAP);
        assert!(shows_check(window, cx));
        cx.executor().advance_clock(SHOWN);
        cx.run_until_parked();
        cx.executor().advance_clock(SWAP);
        assert_eq!(progress(window, cx), 0., "the copy icon comes back");
    }

    #[gpui::test]
    fn a_second_copy_keeps_the_check_from_then_on(cx: &mut TestAppContext) {
        let window = open(cx);
        copy(window, "one", cx);
        cx.executor().advance_clock(Duration::from_millis(1000));
        copy(window, "two", cx);
        cx.executor().advance_clock(Duration::from_millis(1000));
        assert!(shows_check(window, cx), "the first timer no longer counts");
    }

    #[gpui::test]
    fn reduced_motion_swaps_the_icons_at_once(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = open(cx);
        copy(window, "abc", cx);
        assert!(shows_check(window, cx));
    }
}

//! Interruptible movement shared by drawers, folding lists and blocks that come and go.
use gpui_kit::base::motion::{MotionReveal, Transition, TransitionId, transition};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Rems,
    SharedString, Styled as _, Window, div, ease_in_out, rems,
};
use std::time::Duration;

const DURATION: Duration = Duration::from_millis(200);

/// Sample even while closed so the next toggle starts at the visible position.
pub(super) fn openness(
    id: impl Into<TransitionId>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    transition(
        id,
        if open { 1. } else { 0. },
        Transition::new(DURATION).ease(ease_in_out),
        window,
        cx,
    )
}

/// A block shown while `current` is `Some`, such as an error or a banner: it unfolds when a
/// value arrives and folds away after it goes, drawing the last value while it folds.
///
/// Returns the value to draw and how far the block is unfolded, for [`reveal`]. Call it on
/// every render: a frame that skips it forgets the block, which then appears without motion.
pub(super) fn lingering<T: Clone + 'static>(
    id: impl Into<ElementId>,
    current: Option<T>,
    window: &mut Window,
    cx: &mut App,
) -> Option<(T, f32)> {
    let id = id.into();
    let amount = openness((id.clone(), "open"), current.is_some(), window, cx);
    let kept = window.use_keyed_state((id, "kept"), cx, |_, _| None::<T>);
    let shown = kept.update(cx, |kept, _| {
        let shown = drawn(current, kept.take(), amount);
        kept.clone_from(&shown);
        shown
    });
    shown.map(|value| (value, amount))
}

/// The value a [`lingering`] block draws: the current one, else the last one while the block
/// is still folding away.
fn drawn<T>(current: Option<T>, kept: Option<T>, amount: f32) -> Option<T> {
    current.or(kept.filter(|_| amount > 0.))
}

/// `content` unfolded to `amount` of its height and faded in with it.
///
/// While it moves, a shield takes the pointer, so a half-folded block is not clicked; a
/// focused input inside keeps its focus. `MotionReveal` lays its child out on its own, as
/// wide as the widest thing in it wants to be: one row that cannot shrink would stretch the
/// block past its parent and cut every line off at the edge, so the content is held to the
/// parent's width, and a column parent may not squeeze the block. Spacing to a neighbour
/// belongs inside `content` as padding: a parent's gap would stay while the block is folded
/// and jump when it is gone.
pub(super) fn reveal(
    id: impl Into<ElementId>,
    amount: f32,
    content: impl IntoElement,
) -> AnyElement {
    let block = div()
        .relative()
        .w_full()
        .opacity(amount)
        .child(content)
        .when(amount < 1., |block| {
            block.child(div().absolute().inset_0().occlude())
        });
    div()
        .flex_none()
        .child(MotionReveal::new(id, amount, block.into_any_element()))
        .into_any_element()
}

/// [`reveal`] in a column whose children stand `gap` apart: the gap above the block is
/// carried inside it and cancelled outside it, so the space grows with the block instead of
/// appearing in one step.
pub(super) fn reveal_after_gap(
    id: impl Into<ElementId>,
    amount: f32,
    gap: Rems,
    content: impl IntoElement,
) -> AnyElement {
    div()
        .flex_none()
        .mt(rems(-gap.0))
        .child(reveal(id, amount, div().pt(gap).child(content)))
        .into_any_element()
}

/// An error line under the fields of a form column whose children stand `gap` apart: it
/// unfolds when the error arrives and folds away after it is cleared.
pub(super) fn inline_error(
    id: &'static str,
    error: Option<SharedString>,
    gap: Rems,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (error, amount) = lingering(id, error, window, cx)?;
    let line = div().text_sm().text_color(cx.theme().danger).child(error);
    Some(reveal_after_gap(id, amount, gap, line))
}

#[cfg(test)]
mod tests {
    use super::{DURATION, drawn, lingering, openness, reveal, reveal_after_gap};
    use gpui_kit as gpui;
    use gpui_kit::{
        Context, Empty, InteractiveElement as _, IntoElement, ParentElement as _, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, Window, div, point, px, rems,
        size,
    };
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    struct Drawer {
        open: bool,
        amount: f32,
    }

    impl Render for Drawer {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.amount = openness("drawer", self.open, window, cx);
            Empty
        }
    }

    #[gpui::test]
    fn a_drawer_restores_at_full_width_and_reverses_from_its_visible_width(
        cx: &mut TestAppContext,
    ) {
        let window = cx.open_window(size(px(320.), px(200.)), |_, _| Drawer {
            open: true,
            amount: 0.,
        });
        let sample = |open, cx: &mut TestAppContext| {
            window
                .update(cx, |drawer, window, _| {
                    drawer.open = open;
                    window.refresh();
                })
                .unwrap();
            cx.run_until_parked();
            window.update(cx, |drawer, _, _| drawer.amount).unwrap()
        };
        assert_eq!(sample(true, cx), 1.);
        assert_eq!(sample(false, cx), 1.);
        cx.executor().advance_clock(DURATION / 2);
        let middle = sample(false, cx);
        assert!(middle > 0. && middle < 1.);
        assert_eq!(sample(true, cx), middle);
        cx.executor().advance_clock(DURATION);
        assert_eq!(sample(true, cx), 1.);
        cx.update(|cx| cx.set_reduce_motion(true));
        assert_eq!(sample(false, cx), 0.);
        assert_eq!(sample(true, cx), 1.);
    }

    #[test]
    fn a_folding_block_draws_the_current_value_else_the_last_until_it_has_folded() {
        assert_eq!(drawn(Some(2), Some(1), 0.), Some(2));
        assert_eq!(drawn(None, Some(1), 0.4), Some(1));
        assert_eq!(drawn(None, Some(1), 0.), None);
        assert_eq!(drawn::<u8>(None, None, 0.4), None);
    }

    struct Banner {
        current: Option<u8>,
        shown: Option<(u8, f32)>,
    }

    impl Render for Banner {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.shown = lingering("banner", self.current, window, cx);
            Empty
        }
    }

    #[gpui::test]
    fn a_cleared_block_folds_away_showing_its_last_value(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(320.), px(200.)), |_, _| Banner {
            current: Some(1),
            shown: None,
        });
        let sample = |current, cx: &mut TestAppContext| {
            window
                .update(cx, |banner, window, _| {
                    banner.current = current;
                    window.refresh();
                })
                .unwrap();
            cx.run_until_parked();
            window.update(cx, |banner, _, _| banner.shown).unwrap()
        };
        assert_eq!(
            sample(Some(1), cx),
            Some((1, 1.)),
            "a block present at first does not move"
        );

        assert_eq!(sample(None, cx), Some((1, 1.)));
        cx.executor().advance_clock(DURATION / 2);
        let (value, middle) = sample(None, cx).expect("still folding");
        assert_eq!(value, 1, "the folding block keeps its last value");
        assert!(middle > 0. && middle < 1.);

        let (value, amount) = sample(Some(2), cx).expect("unfolds again");
        assert_eq!(
            (value, amount),
            (2, middle),
            "a new value turns back from where it was"
        );
        cx.executor().advance_clock(DURATION);
        assert_eq!(sample(Some(2), cx), Some((2, 1.)));

        sample(None, cx);
        cx.executor()
            .advance_clock(DURATION + Duration::from_millis(1));
        assert_eq!(sample(None, cx), None);

        cx.update(|cx| cx.set_reduce_motion(true));
        assert_eq!(sample(Some(3), cx), Some((3, 1.)));
        assert_eq!(sample(None, cx), None);
    }

    struct Revealed {
        amount: f32,
        clicks: Rc<Cell<usize>>,
    }

    impl Render for Revealed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div().size_full().child(reveal(
                "revealed",
                self.amount,
                div()
                    .id("button")
                    .h(px(40.))
                    .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
            ))
        }
    }

    #[gpui::test]
    fn a_block_takes_clicks_only_once_it_has_fully_unfolded(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (view, cx) = cx.add_window_view({
            let clicks = clicks.clone();
            move |_, _| Revealed {
                amount: 0.5,
                clicks,
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_click(point(px(10.), px(5.)), Default::default());
        assert_eq!(clicks.get(), 0, "half unfolded");

        view.update(cx, |view, cx| {
            view.amount = 1.;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_click(point(px(10.), px(5.)), Default::default());
        assert_eq!(clicks.get(), 1, "fully unfolded");
    }

    struct Gapped {
        amount: f32,
    }

    impl Render for Gapped {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let gap = rems(0.5);
            div()
                .flex()
                .flex_col()
                .gap(gap)
                .child(div().h(px(10.)))
                .child(reveal_after_gap(
                    "gapped",
                    self.amount,
                    gap,
                    div().h(px(20.)),
                ))
                .child(div().h(px(10.)).debug_selector(|| "after".into()))
        }
    }

    #[gpui::test]
    fn a_block_in_a_gapped_column_grows_with_its_gap_from_nothing(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Gapped { amount: 0. });
        let after = |amount, cx: &mut gpui_kit::VisualTestContext| {
            view.update(cx, |view, cx| {
                view.amount = amount;
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.debug_bounds("after").expect("drawn").origin.y
        };
        // 10px row, one 8px gap; the folded block and its gap add nothing.
        assert_eq!(after(0., cx), px(18.));
        // Unfolded, the block brings its 20px and the gap above it.
        assert_eq!(after(1., cx), px(46.));
    }
}

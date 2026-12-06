//! A list whose item that arrives unfolds into place and whose item that leaves folds away,
//! drawn from a snapshot, while its neighbours slide to close the gap.
//!
//! Only a change of exactly one item moves: the first show, a reorder, a replacement or
//! several items at once (a project switch, a filter, a rescan) redraw the list as it is.
use gpui_kit::base::motion::{Presence, Transition};
use gpui_kit::{App, ElementId, Window, ease_in_out};
use std::time::Duration;

const DURATION: Duration = Duration::from_millis(200);

/// The item that is moving and where.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Moved<T> {
    /// The item at this index of the current list is unfolding.
    Arrived(usize),
    /// An item that was at this index has left; the snapshot is what to draw while it folds.
    Left(usize, T),
}

/// The moving item of `items`, if any, and how far it is unfolded: from 0 to 1 as it
/// arrives, from 1 to 0 as it leaves. `same` tells whether two items are one item.
///
/// Call it on every render of the list: a frame that skips it forgets the list, and the
/// next change draws without motion.
pub(crate) fn moved_item<T: Clone + 'static>(
    id: impl Into<ElementId>,
    items: &[T],
    same: impl Fn(&T, &T) -> bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<(Moved<T>, f32)> {
    let id = id.into();
    let state = window.use_keyed_state((id.clone(), "list"), cx, |_, _| None::<Listed<T>>);
    let (moved, changes) = state.update(cx, |state, _| record(state, items, &same))?;
    let progress = Presence::new((id, format!("move-{changes}")), true)
        .transition(Transition::new(DURATION).ease(ease_in_out))
        .sample(window, cx)
        .progress;
    if progress >= 1. {
        state.update(cx, |state, _| {
            if let Some(state) = state.as_mut().filter(|state| state.changes == changes) {
                state.moved = None;
            }
        });
        return None;
    }
    let amount = match moved {
        Moved::Arrived(_) => progress,
        Moved::Left(..) => 1. - progress,
    };
    Some((moved, amount))
}

/// `items` with how far each is unfolded, the leaving item put back where it was.
pub(crate) fn placed<T: Clone>(items: &[T], moved: Option<(Moved<T>, f32)>) -> Vec<(T, f32)> {
    let mut placed: Vec<(T, f32)> = items.iter().map(|item| (item.clone(), 1.)).collect();
    match moved {
        Some((Moved::Arrived(ix), amount)) => {
            if let Some(item) = placed.get_mut(ix) {
                item.1 = amount;
            }
        }
        Some((Moved::Left(ix, item), amount)) => {
            placed.insert(ix.min(placed.len()), (item, amount))
        }
        None => {}
    }
    placed
}

struct Listed<T> {
    items: Vec<T>,
    moved: Option<Moved<T>>,
    /// Counts the changes that moved, so each motion starts afresh.
    changes: u64,
}

/// Records `items` as the list and returns what moves now with its change count.
fn record<T: Clone>(
    state: &mut Option<Listed<T>>,
    items: &[T],
    same: &impl Fn(&T, &T) -> bool,
) -> Option<(Moved<T>, u64)> {
    let Some(listed) = state else {
        *state = Some(Listed {
            items: items.to_vec(),
            moved: None,
            changes: 0,
        });
        return None;
    };
    let unchanged = listed.items.len() == items.len()
        && listed.items.iter().zip(items).all(|(a, b)| same(a, b));
    if !unchanged {
        listed.moved = single_change(&listed.items, items, same).map(|change| match change {
            Change::Inserted(ix) => Moved::Arrived(ix),
            Change::Removed(ix) => Moved::Left(ix, listed.items[ix].clone()),
        });
        if listed.moved.is_some() {
            listed.changes += 1;
        }
    }
    listed.items = items.to_vec();
    Some((listed.moved.clone()?, listed.changes))
}

#[derive(Debug, PartialEq)]
enum Change {
    Inserted(usize),
    Removed(usize),
}

/// The one item by which `after` differs from `before`, or `None` when they are the same
/// or differ by anything else.
fn single_change<T>(before: &[T], after: &[T], same: impl Fn(&T, &T) -> bool) -> Option<Change> {
    let (longer, shorter, change): (_, _, fn(usize) -> Change) = match after
        .len()
        .checked_sub(before.len())
    {
        Some(1) => (after, before, Change::Inserted),
        _ if before.len().checked_sub(after.len()) == Some(1) => (before, after, Change::Removed),
        _ => return None,
    };
    let ix = shorter
        .iter()
        .zip(longer)
        .position(|(a, b)| !same(a, b))
        .unwrap_or(shorter.len());
    let rest_matches = shorter[ix..]
        .iter()
        .zip(&longer[ix + 1..])
        .all(|(a, b)| same(a, b));
    rest_matches.then(|| change(ix))
}

#[cfg(test)]
mod tests {
    use super::{Change, DURATION, Moved, moved_item, placed, single_change};
    use gpui_kit as gpui;
    use gpui_kit::{Context, Empty, IntoElement, Render, TestAppContext, Window, px, size};
    use std::time::Duration;

    fn change(before: &[u8], after: &[u8]) -> Option<Change> {
        single_change(before, after, |a, b| a == b)
    }

    #[test]
    fn one_item_more_or_less_is_found_wherever_it_is() {
        assert_eq!(change(&[1, 2], &[0, 1, 2]), Some(Change::Inserted(0)));
        assert_eq!(change(&[1, 2], &[1, 9, 2]), Some(Change::Inserted(1)));
        assert_eq!(change(&[1, 2], &[1, 2, 3]), Some(Change::Inserted(2)));
        assert_eq!(change(&[], &[1]), Some(Change::Inserted(0)));
        assert_eq!(change(&[1, 2, 3], &[2, 3]), Some(Change::Removed(0)));
        assert_eq!(change(&[1, 2, 3], &[1, 3]), Some(Change::Removed(1)));
        assert_eq!(change(&[1, 2, 3], &[1, 2]), Some(Change::Removed(2)));
    }

    #[test]
    fn anything_but_one_item_more_or_less_does_not_move() {
        assert_eq!(change(&[1, 2], &[1, 2]), None, "unchanged");
        assert_eq!(change(&[1, 2], &[2, 1]), None, "reordered");
        assert_eq!(change(&[1, 2], &[1, 3]), None, "replaced");
        assert_eq!(change(&[1], &[1, 2, 3]), None, "two arrived");
        assert_eq!(
            change(&[1, 2], &[3, 1, 4]),
            None,
            "one arrived, another replaced"
        );
        assert_eq!(change(&[1, 2, 3], &[3]), None, "two left");
    }

    #[test]
    fn a_leaving_item_is_put_back_where_it_was_and_an_arriving_one_is_partly_unfolded() {
        assert_eq!(placed(&[1, 2], None), vec![(1, 1.), (2, 1.)]);
        assert_eq!(
            placed(&[1, 2], Some((Moved::Arrived(1), 0.25))),
            vec![(1, 1.), (2, 0.25)]
        );
        assert_eq!(
            placed(&[1, 3], Some((Moved::Left(1, 2), 0.5))),
            vec![(1, 1.), (2, 0.5), (3, 1.)]
        );
        assert_eq!(
            placed(&[1], Some((Moved::Left(1, 2), 0.5))),
            vec![(1, 1.), (2, 0.5)],
            "the last item leaves at the end"
        );
    }

    struct List {
        items: Vec<u8>,
        moved: Option<(Moved<u8>, f32)>,
    }

    impl Render for List {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.moved = moved_item("list", &self.items, |a, b| a == b, window, cx);
            Empty
        }
    }

    #[gpui::test]
    fn an_arriving_item_unfolds_and_a_leaving_one_folds_from_its_snapshot(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| List {
            items: vec![1, 2],
            moved: None,
        });
        let show = |items: &[u8], cx: &mut TestAppContext| {
            let items = items.to_vec();
            window
                .update(cx, |list, window, _| {
                    list.items = items;
                    window.refresh();
                })
                .unwrap();
            cx.run_until_parked();
            window.update(cx, |list, _, _| list.moved.clone()).unwrap()
        };
        let past = DURATION + Duration::from_millis(1);
        assert_eq!(show(&[1, 2], cx), None, "the first list is drawn at rest");

        assert_eq!(show(&[1, 3, 2], cx), Some((Moved::Arrived(1), 0.)));
        cx.executor().advance_clock(DURATION / 2);
        let (moved, middle) = show(&[1, 3, 2], cx).expect("still unfolding");
        assert_eq!(moved, Moved::Arrived(1));
        assert!(middle > 0. && middle < 1.);
        cx.executor().advance_clock(past);
        assert_eq!(show(&[1, 3, 2], cx), None, "at rest once unfolded");

        assert_eq!(show(&[3, 2], cx), Some((Moved::Left(0, 1), 1.)));
        cx.executor().advance_clock(past);
        assert_eq!(
            show(&[3, 2], cx),
            None,
            "the snapshot is let go once folded"
        );

        assert_eq!(show(&[2, 3], cx), None, "a reorder does not move");

        cx.update(|cx| cx.set_reduce_motion(true));
        assert_eq!(
            show(&[2, 3, 4], cx),
            None,
            "reduced motion draws the list at once"
        );
    }
}

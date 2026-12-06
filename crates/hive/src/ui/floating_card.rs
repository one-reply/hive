//! A card that floats over a view (a definition peek, a change card, a menu) and fades out
//! after it closes instead of vanishing.
//!
//! The view's `Option` would lose the content the moment the card closes, leaving nothing
//! to fade. [`Card`] keeps the closed content until the fade has run, with the same motion
//! as the library's popovers and menus (`popup_presence`, `popup_motion`).
use gpui_kit::base::motion::PresenceSample;
use gpui_kit::component::popover::popup_presence;
use gpui_kit::{App, ElementId, Window};

#[derive(Default)]
pub(crate) enum Card<T> {
    #[default]
    Closed,
    Open(T),
    /// Closed and fading out; drawn, but no longer what the view acts on.
    Closing(T),
}

impl<T> Card<T> {
    pub(crate) fn open(&mut self, content: T) {
        *self = Self::Open(content);
    }

    /// Starts the fade out; a card that is not open stays as it is.
    pub(crate) fn close(&mut self) {
        *self = match std::mem::take(self) {
            Self::Open(content) | Self::Closing(content) => Self::Closing(content),
            Self::Closed => Self::Closed,
        };
    }

    /// The open content, leaving no card to fade: for a card replaced by something larger,
    /// such as the tab it opens.
    pub(crate) fn take(&mut self) -> Option<T> {
        match std::mem::take(self) {
            Self::Open(content) => Some(content),
            Self::Closed | Self::Closing(_) => None,
        }
    }

    pub(crate) fn as_open(&self) -> Option<&T> {
        match self {
            Self::Open(content) => Some(content),
            Self::Closed | Self::Closing(_) => None,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.as_open().is_some()
    }

    /// The content to draw this frame with its fade, or `None` once a closed card has faded
    /// out, which is also when its content is let go. Call it on every render of the view
    /// while the card may be shown: the fade lives in element state under `id`.
    pub(crate) fn shown(
        &mut self,
        id: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(&T, PresenceSample)> {
        let open = match self {
            Self::Closed => return None,
            Self::Open(_) => true,
            Self::Closing(_) => false,
        };
        let sample = popup_presence(id.into(), open, window, cx);
        if !sample.should_render() {
            *self = Self::Closed;
            return None;
        }
        match self {
            Self::Open(content) | Self::Closing(content) => Some((content, sample)),
            Self::Closed => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Card;
    use gpui_kit as gpui;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{Context, Empty, IntoElement, Render, TestAppContext, Window, px, size};
    use std::time::Duration;

    #[test]
    fn a_closed_card_keeps_its_content_but_is_no_longer_open() {
        let mut card = Card::default();
        card.open(7);
        assert_eq!(card.as_open(), Some(&7));
        card.close();
        assert!(!card.is_open());
        assert!(matches!(card, Card::Closing(7)));
        card.close();
        assert!(
            matches!(card, Card::Closing(7)),
            "closing twice changes nothing"
        );
    }

    #[test]
    fn taking_a_card_leaves_nothing_to_fade() {
        let mut card = Card::default();
        card.open(7);
        assert_eq!(card.take(), Some(7));
        assert!(matches!(card, Card::Closed));
        card.open(8);
        card.close();
        assert_eq!(card.take(), None, "a closing card is not open content");
    }

    struct View {
        card: Card<u8>,
        drawn: Option<u8>,
    }

    impl Render for View {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.drawn = self
                .card
                .shown("card", window, cx)
                .map(|(content, _)| *content);
            Empty
        }
    }

    #[gpui::test]
    fn a_closed_card_is_drawn_until_it_has_faded_out(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| View {
            card: Card::default(),
            drawn: None,
        });
        let fade = cx.update(|cx| cx.theme().motion_tokens().duration_fast);
        let draw = |change: fn(&mut Card<u8>), cx: &mut TestAppContext| {
            window
                .update(cx, |view, window, _| {
                    change(&mut view.card);
                    window.refresh();
                })
                .unwrap();
            cx.run_until_parked();
            window.update(cx, |view, _, _| view.drawn).unwrap()
        };

        assert_eq!(draw(|card| card.open(3), cx), Some(3));
        cx.executor().advance_clock(fade);
        assert_eq!(
            draw(Card::close, cx),
            Some(3),
            "still drawn as the fade starts"
        );
        cx.executor().advance_clock(fade / 2);
        assert_eq!(draw(|_| {}, cx), Some(3), "still drawn halfway");
        cx.executor().advance_clock(fade + Duration::from_millis(1));
        assert_eq!(draw(|_| {}, cx), None);
        window
            .update(cx, |view, _, _| assert!(matches!(view.card, Card::Closed)))
            .unwrap();
    }
}

//! Drag-to-resize for the commit message box. The height lives only in the panel, so every
//! session starts at the natural three rows.
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::*;

/// Drag payload of the resize handle; it renders nothing under the pointer.
pub(super) struct MessageResize;

impl Render for MessageResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The message box's dragged height and what a drag needs to compute it.
#[derive(Default)]
pub(in crate::ui::git_panel) struct MessageSize {
    /// `None` keeps the natural three rows.
    height: Option<Pixels>,
    /// The natural height, the floor of a drag. Measured while `height` is `None`.
    natural: Pixels,
    /// Pointer y and box height when the current drag began.
    start: Option<(Pixels, Pixels)>,
    /// Where the box was laid out last frame.
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl MessageSize {
    pub(super) fn height(&self) -> Option<Pixels> {
        self.height
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.start.is_some()
    }

    /// An invisible overlay recording the box's bounds each frame.
    pub(super) fn measure(&self) -> impl IntoElement {
        let bounds = self.bounds.clone();
        canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
            .absolute()
            .size_full()
    }

    pub(super) fn begin(&mut self, pointer_y: Pixels) {
        let current = self.bounds.get().size.height;
        if self.height.is_none() {
            self.natural = current;
        }
        self.start = Some((pointer_y, self.height.unwrap_or(current)));
    }

    /// Follows the pointer during a drag; returns whether the height changed.
    pub(super) fn drag(&mut self, pointer_y: Pixels) -> bool {
        let Some((start_y, start_height)) = self.start else {
            return false;
        };
        let height = dragged_height(start_height + start_y - pointer_y, self.natural);
        let height = (height > self.natural).then_some(height);
        let changed = self.height != height;
        self.height = height;
        changed
    }

    pub(super) fn end(&mut self) {
        self.start = None;
    }

    /// Back to the natural three rows; returns whether anything changed.
    pub(super) fn reset(&mut self) -> bool {
        self.start = None;
        self.height.take().is_some()
    }
}

fn dragged_height(wanted: Pixels, natural: Pixels) -> Pixels {
    wanted.clamp(natural, natural * 3.)
}

#[cfg(test)]
mod tests {
    // Not a glob: `gpui_kit::*` brings GPUI's own `test` attribute.
    use super::{MessageSize, dragged_height};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn height_stays_between_the_natural_height_and_three_times_that_height() {
        let natural = px(72.);
        assert_eq!(dragged_height(px(100.), natural), px(100.));
        assert_eq!(dragged_height(px(10.), natural), natural);
        assert_eq!(dragged_height(px(700.), natural), px(216.));
    }

    #[test]
    fn drag_moves_from_the_start_and_reset_restores_natural_rows() {
        let mut message = MessageSize::default();
        message.bounds.set(Bounds::new(
            point(px(0.), px(600.)),
            size(px(300.), px(72.)),
        ));
        assert!(!message.drag(px(500.)), "no drag before begin");
        message.begin(px(590.));
        assert!(message.drag(px(550.)));
        assert_eq!(message.height(), Some(px(112.)));
        message.end();
        assert!(!message.drag(px(100.)), "no drag after end");
        message.begin(px(550.));
        assert!(message.drag(px(400.)));
        assert_eq!(message.height(), Some(px(216.)));
        assert!(!message.drag(px(390.)), "already at the maximum");
        assert!(message.reset());
        assert_eq!(message.height(), None);
    }
}

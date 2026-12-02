use super::*;
use gpui_kit::component::input::Rope;
use std::ops::Range;

pub(crate) const STICKY_SCROLL_ROWS: usize = 2;
pub(crate) const STICKY_BORDER_WIDTH: Pixels = px(1.);

pub(crate) fn sticky_row_limit(viewport_height: Pixels, line_height: Pixels) -> usize {
    if line_height <= px(0.) {
        return 0;
    }
    (((viewport_height - line_height - STICKY_BORDER_WIDTH) / line_height)
        .floor()
        .max(0.) as usize)
        .min(STICKY_SCROLL_ROWS)
}

impl Document {
    /// Whether the header shows the file's path and the symbol under the caret
    /// (Settings → Editor).
    pub(crate) fn shows_breadcrumbs(&self) -> bool {
        self.breadcrumbs
    }

    /// Settings changed: follow the breadcrumbs switch.
    pub(super) fn apply_breadcrumbs_setting(&mut self, cx: &mut Context<Self>) {
        let shown = self.store.read(cx).state.settings.files.breadcrumbs;
        if std::mem::replace(&mut self.breadcrumbs, shown) != shown {
            cx.notify();
        }
    }

    pub fn goto(
        &mut self,
        location: impl Into<FileLocation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.content.is_raster() {
            return;
        }
        let location = location.into();
        if self.base.is_none() {
            self.pending_position = Some(location);
            return;
        }
        self.set_preview_mode(PreviewMode::Code, window, cx);
        self.selection_commands = Default::default();
        let (selection, text) = self.editor.update(cx, |editor, cx| {
            match location {
                FileLocation::Cursor(position) => {
                    editor.unfold_at(position, cx);
                    editor.set_cursor_position(position, window, cx);
                }
                FileLocation::Selection(range) => {
                    editor.unfold_at(range.start, cx);
                    editor.unfold_at(range.end, cx);
                    let start = editor.text().position_to_offset(&range.start);
                    let end = editor.text().position_to_offset(&range.end);
                    editor.set_selected_range_with_direction(start..end, true, cx);
                }
            }
            (editor.selected_range(), editor.text().clone())
        });
        let document = cx.weak_entity();
        after_layout(window, move |window, cx| {
            let moved_to_line = document.update(cx, |document, cx| {
                document.reveal_navigation(&selection, &text, cx)
            });
            if matches!(moved_to_line, Ok(true)) {
                // Only visible lines have glyph bounds. Align the match once its line is drawn.
                after_layout(window, move |_, cx| {
                    let _ = document.update(cx, |document, cx| {
                        document.reveal_navigation(&selection, &text, cx)
                    });
                });
            }
        });
    }

    /// Returns true when the target line still needs to be laid out at the new scroll offset.
    fn reveal_navigation(
        &self,
        selection: &Range<usize>,
        text: &Rope,
        cx: &mut Context<Self>,
    ) -> bool {
        let sticky = self.store.read(cx).state.settings.files.sticky_scroll;
        self.editor.update(cx, |editor, cx| {
            let cursor = selection.start;
            if editor.cursor() != cursor
                || editor.selected_range() != *selection
                || editor.text() != text
            {
                return false;
            }
            let Some((caret, height)) = editor.cursor_layout() else {
                return false;
            };
            let offset = editor.scroll_offset();
            let viewport = editor.input_bounds();
            // The caret's layout Y is in content coordinates, even for an unshaped row.
            let top = caret.top() + offset.y - (height - caret.size.height) / 2.;
            if top.round() < viewport.top().round()
                || (top + height).round() > viewport.bottom().round()
            {
                let center = viewport.top() + (viewport.size.height - height) / 2.;
                editor.set_scroll_offset(point(offset.x, offset.y + center - top), cx);
                return true;
            }
            let Some(start) = editor.range_to_bounds(&(cursor..cursor)) else {
                return false;
            };
            let mut revealed = if sticky {
                reveal_below_sticky(offset, viewport, start, height)
            } else {
                offset
            };
            if !selection.is_empty() {
                // Keep both ends visible when they fit, and the beginning for wider matches.
                let line = editor.cursor_position().line as usize;
                let line_start = text.line_start_offset(line);
                let end = selection.end.min(text.line_end_offset(line));
                if let Some(origin) = editor.range_to_bounds(&(line_start..line_start))
                    && let Some(last) = editor.range_to_bounds(&(end..end))
                {
                    let left = origin.left() - offset.x;
                    let shift_left = (last.right() - viewport.right()).max(px(0.));
                    revealed.x += (left - start.left()).max(-shift_left);
                }
            }
            if revealed != offset {
                editor.set_scroll_offset(revealed, cx);
            }
            false
        })
    }
}

// Native next-frame callbacks precede draw. The second callback sees the completed layout.
fn after_layout(window: &Window, callback: impl FnOnce(&mut Window, &mut App) + 'static) {
    window.on_next_frame(move |window, _| window.on_next_frame(callback));
}

fn reveal_below_sticky(
    offset: Point<Pixels>,
    viewport: Bounds<Pixels>,
    caret: Bounds<Pixels>,
    line_height: Pixels,
) -> Point<Pixels> {
    let rows = sticky_row_limit(viewport.size.height, line_height);
    let inset = if rows == 0 {
        px(0.)
    } else {
        line_height * rows + STICKY_BORDER_WIDTH
    };
    let hidden = (viewport.top() + inset - caret.top()).max(px(0.));
    point(offset.x, (offset.y + hidden).min(px(0.)))
}

#[cfg(test)]
mod tests;

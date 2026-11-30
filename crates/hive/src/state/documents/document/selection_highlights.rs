use super::*;
use gpui_kit::component::input::{
    DisplayPoint, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, Rope,
};
use hive_core::files::content_search::selection_occurrences;
use ropey::extra::esoterica::ropes_are_instances;
use std::ops::Range;

// A drag passes through many intermediate selections before the user releases the mouse.
const SELECTION_DELAY: Duration = Duration::from_millis(60);

pub(super) struct SelectionHighlights {
    marks: RangeDecorationCollection,
    source: Option<(Range<usize>, Rope)>,
    matches: Vec<Range<usize>>,
    painted: Vec<Range<usize>>,
    task: Option<Task<()>>,
    _subscription: Subscription,
}

impl SelectionHighlights {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut Context<Document>) -> Self {
        Self {
            marks: editor.update(cx, |editor, cx| {
                editor.create_range_decorations_collection(Vec::new(), cx)
            }),
            source: None,
            matches: Vec::new(),
            painted: Vec::new(),
            task: None,
            _subscription: cx.observe(editor, |this, editor, cx| {
                this.selection_highlights.update(&editor, cx);
            }),
        }
    }

    fn update(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Document>) {
        let state = editor.read(cx);
        let selection = state.selected_range();
        if selection.is_empty() || selection.len() == state.text().len() {
            if self.source.take().is_some() {
                self.task = None;
                self.matches = Vec::new();
                self.paint(Vec::new(), cx);
            }
            return;
        }
        if self.is_current(state) {
            let visible = self.visible_matches(state);
            self.paint(visible, cx);
            return;
        }

        let text = state.text().clone();
        self.source = Some((selection.clone(), text.clone()));
        self.matches = Vec::new();
        self.paint(Vec::new(), cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SELECTION_DELAY).await;
            let matches = cx
                .background_executor()
                .spawn(async move { selection_occurrences(&text.to_string(), selection) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let editor = this.editor.read(cx);
                let highlights = &mut this.selection_highlights;
                if highlights.is_current(editor) {
                    highlights.matches = matches;
                    let visible = highlights.visible_matches(editor);
                    highlights.paint(visible, cx);
                }
            });
        }));
    }

    fn is_current(&self, editor: &EditorState) -> bool {
        self.source.as_ref().is_some_and(|(range, text)| {
            *range == editor.selected_range() && ropes_are_instances(text, editor.text())
        })
    }

    fn visible_matches(&self, editor: &EditorState) -> Vec<Range<usize>> {
        let mut visible: Vec<Range<usize>> = Vec::new();
        if self.matches.is_empty() {
            return visible;
        }
        let Some(height) = editor.line_height().filter(|h| *h > px(0.)) else {
            return visible;
        };
        let display = editor.display_map();
        let text = display.text();
        let row_start = |row| {
            if row >= display.display_row_count() {
                return text.len();
            }
            let point = display.display_pos_to_buffer_pos(DisplayPoint::new(row, 0));
            text.line_start_offset(point.line) + point.col
        };
        // A wrapped line can span many screens, and a visible fold can hide thousands of hits.
        let top = -editor.scroll_offset().y;
        let mut start = row_start((top / height).floor() as usize);
        let bottom = top + editor.input_bounds().size.height;
        let end = row_start((bottom / height).ceil() as usize + 1);
        let mut include = |start, end| {
            if start >= end {
                return;
            }
            let first = self.matches.partition_point(|r| r.end <= start);
            let last = self.matches.partition_point(|r| r.start < end);
            if first < last {
                if let Some(previous) = visible.last_mut()
                    && previous.end >= first
                {
                    previous.end = last;
                } else {
                    visible.push(first..last);
                }
            }
        };
        for fold in display.folded_ranges() {
            let hidden = text.line_start_offset(fold.start_line + 1);
            if hidden >= end {
                break;
            }
            include(start, hidden);
            start = start.max(text.line_start_offset(fold.end_line));
        }
        include(start, end);
        visible
    }

    fn paint(&mut self, visible: Vec<Range<usize>>, cx: &mut App) {
        if self.painted == visible {
            return;
        }
        let marks = visible
            .iter()
            .flat_map(|indices| &self.matches[indices.clone()])
            .map(|r| RangeDecoration::new(r.clone()).with_style(RangeDecorationStyle::Fill))
            .collect();
        self.painted = visible;
        self.marks.set(marks, cx);
    }
}

#[cfg(test)]
mod tests;

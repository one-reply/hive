//! One excerpt file as read: its text and the syntax colors of the lines the list shows.
use gpui_kit::{
    HighlightStyle,
    component::{
        Rope, RopeExt as _,
        highlighter::{HighlightTheme, LanguageRegistry, SyntaxHighlighter},
    },
};
use hive_core::files::editor_language;
use std::{collections::HashMap, ops::Range, path::Path, sync::Arc};

/// Syntax colors of one line, as byte ranges relative to the line's start.
pub(crate) type LineStyles = Vec<(Range<usize>, HighlightStyle)>;

pub(super) struct Source {
    pub text: Rope,
    syntax: HashMap<u32, LineStyles>,
    theme: Arc<HighlightTheme>,
}

impl Source {
    /// Blocking: colors the lines of `windows` with the grammar `path` names. The whole text
    /// is parsed, so a window that opens inside a block comment or string still reads right.
    pub(super) fn highlight(
        text: Rope,
        path: &Path,
        windows: &[Range<u32>],
        theme: Arc<HighlightTheme>,
    ) -> Self {
        let language = editor_language(path);
        let mut syntax = HashMap::new();
        // An unknown language would log a warning per file and color nothing.
        if LanguageRegistry::singleton().language(&language).is_some() {
            let mut highlighter = SyntaxHighlighter::new(&language);
            highlighter.update(None, &text, None);
            for window in windows {
                let end = (window.end as usize).min(text.lines_len());
                let lines: Vec<_> = (window.start as usize..end)
                    .map(|line| text.line_start_offset(line)..text.line_end_offset(line))
                    .collect();
                let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
                    continue;
                };
                let styles = highlighter
                    .styles(&(first.start..last.end), &*theme)
                    .into_iter()
                    .filter(|(_, style)| *style != HighlightStyle::default())
                    .collect();
                for (line, styles) in (window.start..).zip(split_lines(styles, &lines)) {
                    syntax.insert(line, styles);
                }
            }
        }
        Self {
            text,
            syntax,
            theme,
        }
    }

    /// Whether the colors were resolved with `theme`; a theme switch recolors from `text`.
    pub(super) fn is_styled_with(&self, theme: &Arc<HighlightTheme>) -> bool {
        Arc::ptr_eq(&self.theme, theme)
    }

    /// The colors of `line` that fall inside its first `len` bytes.
    pub(super) fn syntax(&self, line: u32, len: usize) -> LineStyles {
        self.syntax
            .get(&line)
            .into_iter()
            .flatten()
            .filter(|(range, _)| range.start < len)
            .map(|(range, style)| (range.start..range.end.min(len), *style))
            .collect()
    }
}

/// Cut document-wide `styles` at the `lines` they cross and shift each piece to its line.
/// Both inputs are sorted by offset, as the highlighter and a rope return them.
fn split_lines(
    styles: Vec<(Range<usize>, HighlightStyle)>,
    lines: &[Range<usize>],
) -> Vec<LineStyles> {
    let mut split = vec![Vec::new(); lines.len()];
    for (range, style) in styles {
        let first = lines.partition_point(|line| line.end <= range.start);
        for (line, bucket) in lines[first..].iter().zip(&mut split[first..]) {
            if line.start >= range.end {
                break;
            }
            let (start, end) = (range.start.max(line.start), range.end.min(line.end));
            if start < end {
                bucket.push((start - line.start..end - line.start, style));
            }
        }
    }
    split
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> HighlightStyle {
        HighlightStyle {
            font_weight: Some(gpui_kit::FontWeight::BOLD),
            ..Default::default()
        }
    }

    #[test]
    fn styles_spanning_lines_are_cut_and_shifted_to_each_line() {
        // "ab\ncd\nef": lines at 0..2, 3..5, 6..8; a comment runs from "b" to "e".
        let lines = [0..2, 3..5, 6..8];
        let split = split_lines(vec![(0..1, bold()), (1..7, bold())], &lines);
        let bounds: Vec<Vec<_>> = split
            .iter()
            .map(|line| {
                line.iter()
                    .map(|(range, _)| (range.start, range.end))
                    .collect()
            })
            .collect();
        assert_eq!(bounds, [vec![(0, 1), (1, 2)], vec![(0, 2)], vec![(0, 1)]]);
    }

    #[test]
    fn styles_on_newlines_or_outside_the_lines_are_dropped() {
        let split = split_lines(vec![(2..3, bold()), (9..12, bold())], &[0..2, 3..5]);
        assert!(split.iter().all(Vec::is_empty));
        assert!(split_lines(vec![(0..1, bold())], &[]).is_empty());
    }

    #[test]
    fn a_window_that_opens_inside_a_block_comment_keeps_its_colors() {
        let text = "/* opened\nstill a comment\n*/\nfn main() {}\n";
        let source = Source::highlight(
            Rope::from(text),
            Path::new("main.rs"),
            &[1..4, 9..12],
            HighlightTheme::default_dark(),
        );
        assert!(
            source.syntax(0, usize::MAX).is_empty(),
            "outside every window"
        );
        let comment = source.syntax(1, usize::MAX);
        assert_eq!(comment.first().map(|(range, _)| range.clone()), Some(0..15));
        assert!(
            source
                .syntax(3, usize::MAX)
                .iter()
                .any(|(range, _)| *range == (0..2))
        );
        assert_eq!(source.syntax(1, 5)[0].0, 0..5, "clipped to the shown text");
        assert!(source.syntax(1, 0).is_empty());
    }

    #[test]
    fn plain_text_has_no_colors_and_a_theme_switch_is_detected() {
        let theme = HighlightTheme::default_dark();
        let source = Source::highlight(
            Rope::from("fn main() {}\n"),
            Path::new("notes.txt"),
            &[0..1, 1..5],
            theme.clone(),
        );
        assert!(source.syntax(0, usize::MAX).is_empty());
        assert!(source.is_styled_with(&theme));
        assert!(!source.is_styled_with(&Arc::new(theme.as_ref().clone())));
    }
}

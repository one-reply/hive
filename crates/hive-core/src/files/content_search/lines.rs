//! Turn regex matches in one document into display lines. Pure; no I/O.
use super::LineMatch;
use regex::Regex;
use std::ops::Range;

/// Longest preview; wider than any sidebar, and it bounds minified one-line files.
const PREVIEW_MAX_BYTES: usize = 240;
/// Context kept before a match that starts far into its line, so it stays visible.
const PREVIEW_LEAD_BYTES: usize = 24;
const ELLIPSIS: &str = "…";
pub(in crate::files) const PREVIEW_WIRE_LIMIT: usize = PREVIEW_MAX_BYTES + ELLIPSIS.len() * 2;

/// The line being assembled while matches on it keep arriving.
struct Line {
    number: u32,
    start: usize,
    /// Byte offset of the line's `\n`, or the end of the document.
    end: usize,
    ranges: Vec<Range<usize>>,
}

impl Line {
    /// The preview clips multiline matches; navigation needs their original end.
    fn add(&mut self, range: Range<usize>) {
        // Non-empty matches never overlap, so a byte-limited preview can show at most this many.
        if self.ranges.len() < PREVIEW_MAX_BYTES {
            self.ranges
                .push(range.start - self.start..range.end - self.start);
        }
    }

    fn finish(self, text: &str) -> Option<LineMatch> {
        let first = self.ranges.first()?;
        let line = &text[self.start..self.end];
        let line = if self.end < text.len() {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        };
        let mut end = self.start + first.end;
        // The editor has no cursor position between the two bytes of CRLF.
        if text.as_bytes()[end - 1..].starts_with(b"\r\n") {
            end += 1;
        }
        let (extra_lines, last_line) = text[self.start..end].split('\n').enumerate().last()?;
        let (preview, ranges) = preview(line, &self.ranges);
        Some(LineMatch {
            line: self.number,
            column: u32::try_from(line[..first.start.min(line.len())].chars().count())
                .unwrap_or(u32::MAX),
            end: Some(lsp_types::Position::new(
                self.number
                    .saturating_add(u32::try_from(extra_lines).unwrap_or(u32::MAX)),
                u32::try_from(last_line.chars().count()).unwrap_or(u32::MAX),
            )),
            preview,
            ranges,
        })
    }
}

/// Collect up to `limit` matching lines in one pass over `text`. Line numbers are counted
/// incrementally between matches, so a large file costs one scan, not one per line.
pub(super) fn matches(text: &str, regex: &Regex, limit: usize) -> Vec<LineMatch> {
    let mut result = Vec::new();
    let mut current: Option<Line> = None;
    let (mut counted, mut number) = (0, 0u32);
    for found in regex.find_iter(text) {
        if found.is_empty() {
            continue;
        }
        if let Some(line) = &mut current
            && found.start() <= line.end
        {
            line.add(found.range());
            continue;
        }
        if let Some(line) = current.take().and_then(|line| line.finish(text)) {
            result.push(line);
            if result.len() == limit {
                return result;
            }
        }
        let start = text[counted..found.start()]
            .rfind('\n')
            .map_or(counted, |ix| counted + ix + 1);
        let newlines = text[counted..start].matches('\n').count();
        number = number.saturating_add(u32::try_from(newlines).unwrap_or(u32::MAX));
        counted = start;
        let end = text[start..].find('\n').map_or(text.len(), |ix| start + ix);
        let mut line = Line {
            number,
            start,
            end,
            ranges: Vec::new(),
        };
        line.add(found.range());
        current = Some(line);
    }
    if let Some(line) = current.and_then(|line| line.finish(text))
        && result.len() < limit
    {
        result.push(line);
    }
    result
}

/// Trim indentation (never past the first match), cut long leading context to a short lead,
/// cap the length, and shift `ranges` into the returned text.
fn preview(line: &str, ranges: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let first = ranges.first().map_or(0, |range| range.start);
    let indent = line.len() - line.trim_start().len();
    let mut from = indent.min(first);
    let mut prefix = "";
    if first - from > PREVIEW_LEAD_BYTES {
        from = line.floor_char_boundary(first - PREVIEW_LEAD_BYTES);
        prefix = ELLIPSIS;
    }
    let mut to = line.len();
    let mut suffix = "";
    if to - from > PREVIEW_MAX_BYTES {
        to = line.floor_char_boundary(from + PREVIEW_MAX_BYTES);
        suffix = ELLIPSIS;
    }
    let shift = prefix.len();
    let mut shifted: Vec<_> = ranges
        .iter()
        .filter_map(|range| {
            let (start, end) = (range.start.max(from), range.end.min(to));
            (start < end).then(|| start - from + shift..end - from + shift)
        })
        .collect();
    let mut text = format!("{prefix}{}{suffix}", &line[from..to]);
    // A hit on the line ending needs a visible target even on a blank line.
    if to == line.len() && ranges.last().is_some_and(|range| range.start >= to) {
        let start = text.len();
        text.push('↵');
        shifted.push(start..text.len());
    }
    (text, shifted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_lines_keep_only_ranges_that_could_fit_the_preview() {
        let text = "x".repeat(4 * PREVIEW_MAX_BYTES);
        let mut line = Line {
            start: 0,
            number: 0,
            end: text.len(),
            ranges: Vec::new(),
        };
        for start in 0..text.len() {
            line.add(start..start + 1);
        }
        assert_eq!(line.ranges.len(), PREVIEW_MAX_BYTES);
        let row = line.finish(&text).unwrap();
        assert_eq!(
            row.ranges,
            (0..PREVIEW_MAX_BYTES).map(|p| p..p + 1).collect::<Vec<_>>()
        );
    }
}

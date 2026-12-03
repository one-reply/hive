//! Bounded edit previews for literal and regex replacements.
use super::{Error, Matcher};
use regex::{Captures, Regex};
use std::{borrow::Cow, ops::Range};

impl Matcher {
    /// Replacements for review, or no edits when the whole file would stay unchanged.
    /// A changed file must fit both the edit count and the output byte budget.
    pub fn replacements(
        &self,
        text: &str,
        replacement: &str,
        max_edits: usize,
        max_output: usize,
    ) -> Result<Vec<(Range<usize>, String)>, Error> {
        let template = Replacement::new(replacement, self.expand.then_some(&self.regex));
        // A reference to the complete match copies every byte back in place.
        if template.literal.is_empty() && template.groups == [(0, 0)] {
            return Ok(Vec::new());
        }
        let mut edits = Vec::new();
        let mut remaining = Some(text);
        let (mut copied, mut written, mut count) = (0, 0usize, 0);
        let matches: Box<dyn Iterator<Item = _> + '_> = if template.groups.is_empty() {
            Box::new(self.regex.find_iter(text).map(|found| (found, None)))
        } else {
            Box::new(
                self.regex
                    .captures_iter(text)
                    .filter_map(|captures| Some((captures.get(0)?, Some(captures)))),
            )
        };
        for (found, captures) in matches.filter(|(found, _)| !found.is_empty()) {
            let skipped = &text[copied..found.start()];
            copied = found.end();
            count += 1;
            written += skipped.len();
            // The output may exceed its budget only while it could still equal the original.
            let room = max_output
                .max(text.len())
                .checked_sub(written)
                .ok_or(Error::ReplaceLimit)?;
            let new = template.expand(captures.as_ref(), room)?;
            written += new.len();
            remaining =
                remaining.and_then(|rest| rest.strip_prefix(skipped)?.strip_prefix(new.as_ref()));
            if count <= max_edits && written <= max_output {
                edits.push((found.range(), new.into_owned()));
            } else if remaining.is_none() {
                return Err(Error::ReplaceLimit);
            }
        }
        let tail = &text[copied..];
        if remaining == Some(tail) {
            return Ok(Vec::new());
        }
        if count > max_edits || written.saturating_add(tail.len()) > max_output {
            return Err(Error::ReplaceLimit);
        }
        Ok(edits)
    }
}

/// Literal text interleaved with capture references. A repeated capture stays borrowed
/// until the caller knows the entire edit fits the review budget.
struct Replacement<'a> {
    literal: Cow<'a, str>,
    groups: Vec<(usize, usize)>,
}

impl<'a> Replacement<'a> {
    fn new(replacement: &'a str, pattern: Option<&Regex>) -> Self {
        let mut groups = Vec::new();
        let literal = if let Some(regex) = pattern.filter(|_| replacement.contains('$')) {
            let mut literal = String::new();
            regex_automata::util::interpolate::string(
                replacement,
                |group, literal| groups.push((literal.len(), group)),
                |name| regex.capture_names().position(|group| group == Some(name)),
                &mut literal,
            );
            Cow::Owned(literal)
        } else {
            Cow::Borrowed(replacement)
        };
        Self { literal, groups }
    }

    fn expand(&self, captures: Option<&Captures<'_>>, room: usize) -> Result<Cow<'_, str>, Error> {
        let mut room_left = room
            .checked_sub(self.literal.len())
            .ok_or(Error::ReplaceLimit)?;
        let Some(captures) = captures else {
            return Ok(Cow::Borrowed(self.literal.as_ref()));
        };
        let group = |index| captures.get(index).map_or("", |found| found.as_str());
        for &(_, index) in &self.groups {
            room_left = room_left
                .checked_sub(group(index).len())
                .ok_or(Error::ReplaceLimit)?;
        }
        let mut expanded = String::with_capacity(room - room_left);
        let mut start = 0;
        for &(end, index) in &self.groups {
            expanded.push_str(&self.literal[start..end]);
            expanded.push_str(group(index));
            start = end;
        }
        expanded.push_str(&self.literal[start..]);
        Ok(Cow::Owned(expanded))
    }
}

/// `text` with sorted, non-overlapping byte `edits` applied.
pub fn apply_replacements(text: &str, edits: &[(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (range, new) in edits {
        out.push_str(&text[copied..range.start]);
        out.push_str(new);
        copied = range.end;
    }
    out.push_str(&text[copied..]);
    out
}

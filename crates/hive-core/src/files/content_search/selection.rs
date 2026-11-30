use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};
use std::{collections::HashMap, ops::Range};

/// Other non-overlapping literal occurrences of the selection, ignoring Unicode case.
/// Adjacent occurrences share one highlight. All ranges address the original UTF-8 bytes.
pub fn selection_occurrences(text: &str, selection: Range<usize>) -> Vec<Range<usize>> {
    let Some(needle) = text.get(selection.clone()).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if selection.len() == text.len() {
        return Vec::new();
    }

    let folds = if text.is_ascii() {
        HashMap::new()
    } else {
        case_folds(needle)
    };
    let fold = |c: char| {
        if c.is_ascii() {
            c.to_ascii_uppercase()
        } else {
            folds.get(&c).copied().unwrap_or(c)
        }
    };
    let pattern: Vec<_> = needle.chars().map(fold).collect();
    // KMP keeps a long selection with a repeated prefix linear, including failed matches.
    let mut prefix = vec![0; pattern.len()];
    for i in 1..pattern.len() {
        prefix[i] = advance(&pattern, &prefix, prefix[i - 1], pattern[i]);
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (offset, part) in [
        (0, &text[..selection.start]),
        (selection.end, &text[selection.end..]),
    ] {
        let mut matched = 0;
        for (byte, c) in part.char_indices() {
            matched = advance(&pattern, &prefix, matched, fold(c));
            if matched != pattern.len() {
                continue;
            }
            let end = byte + c.len_utf8();
            // Folded scalars can differ in byte width (K and K). Complete matches don't
            // overlap, so visiting their original scalars once more is still linear.
            let (start, _) = part[..end]
                .char_indices()
                .nth_back(matched - 1)
                .expect("matched one source scalar per pattern scalar");
            let range = offset + start..offset + end;
            if let Some(last) = ranges.last_mut().filter(|last| last.end == range.start) {
                last.end = range.end;
            } else {
                ranges.push(range);
            }
            matched = 0;
        }
    }
    ranges
}

fn advance(pattern: &[char], prefix: &[usize], mut matched: usize, c: char) -> usize {
    while matched > 0 && pattern[matched] != c {
        matched = prefix[matched - 1];
    }
    matched + usize::from(pattern[matched] == c)
}

/// Only characters equivalent to one in the selection need a mapping.
fn case_folds(needle: &str) -> HashMap<char, char> {
    let mut folds = HashMap::new();
    for c in needle.chars() {
        if folds.contains_key(&c) {
            continue;
        }
        let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
        class.case_fold_simple();
        let canonical = class.ranges()[0].start();
        for range in class.ranges() {
            for variant in range.start()..=range.end() {
                folds.insert(variant, canonical);
            }
        }
    }
    folds
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_single(text: &str, selection: Range<usize>, expected: Range<usize>) {
        assert_eq!(
            selection_occurrences(text, selection),
            std::slice::from_ref(&expected)
        );
    }

    #[test]
    fn substrings_keep_literal_punctuation_and_line_breaks_while_ignoring_case() {
        let source = "[CMS].\nX pre[cms].\nxpost [cMs]. x [cms]x\nx";
        assert_single(source, 0..8, 12..20);
    }

    #[test]
    fn unicode_folds_keep_original_offsets_including_shorter_and_longer_spellings() {
        let source = "KΣ kς! Kσ кσ"; // Cyrillic к is a different letter.
        assert_eq!(selection_occurrences(source, 0.."KΣ".len()), [6..9, 11..14]);
        assert_eq!(selection_occurrences(source, 6..9), [0..5, 11..14]);
    }

    #[test]
    fn the_active_selection_splits_repetitions_and_dense_neighbors_share_one_span() {
        assert_single("aaaaaaa", 1..3, 3..7);
        assert_eq!(selection_occurrences("AaAaAaA", 2..3), [0..2, 3..7]);
        assert_single("abABabac ABABAC!", 9..15, 2..8);
    }

    #[test]
    fn invalid_empty_or_whole_document_selections_have_no_other_occurrences() {
        for range in [0..0, 0..2, 1..2, 2..4] {
            assert!(selection_occurrences("é", range).is_empty());
        }
    }

    #[test]
    fn large_literal_selections_have_no_pattern_compilation_limit() {
        let needle = "K".repeat(90_000);
        let source = format!("{needle} {}", "k".repeat(90_000));
        assert_single(&source, 0..needle.len(), needle.len() + 1..source.len());
    }
}

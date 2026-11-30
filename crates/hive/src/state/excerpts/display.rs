//! What the list shows for each row, and the counts above it, as plain data over the snapshot.
use super::{Row, source::LineStyles};
use hive_core::files::excerpts::{File, Note};
use lsp_types::DiagnosticSeverity;
use std::{ops::Range, path::PathBuf};

/// One list row, ready to draw.
pub(crate) enum Entry {
    File(FileEntry),
    Line(LineEntry),
}

pub(crate) struct FileEntry {
    /// Relative to the worktree when the file is inside it, absolute otherwise.
    pub path: PathBuf,
    pub hits: usize,
    /// The most serious diagnostic in the file; `None` for searches and references.
    pub severity: Option<DiagnosticSeverity>,
    /// Why the file's lines cannot be shown.
    pub error: Option<String>,
}

pub(crate) struct LineEntry {
    /// Zero-based.
    pub number: u32,
    pub text: LineText,
    /// The line holds a result, not only context around one.
    pub is_hit: bool,
    /// What diagnostics say about this line, most serious first.
    pub notes: Vec<Note>,
}

pub(crate) enum LineText {
    Loading,
    Unavailable,
    Source {
        text: String,
        syntax: LineStyles,
        /// Byte ranges of the query's matches, for text search results.
        matches: Vec<Range<usize>>,
    },
}

/// Totals for the summary line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub files: usize,
    pub hits: usize,
    pub errors: usize,
    pub warnings: usize,
    /// Information and hints.
    pub notices: usize,
}

pub(super) fn tally(files: &[File]) -> Tally {
    let mut tally = Tally {
        files: files.len(),
        ..Tally::default()
    };
    for note in files
        .iter()
        .flat_map(|file| &file.hits)
        .map(|hit| &hit.note)
    {
        tally.hits += 1;
        match note.as_ref().map(|note| note.severity) {
            Some(DiagnosticSeverity::ERROR) => tally.errors += 1,
            Some(DiagnosticSeverity::WARNING) => tally.warnings += 1,
            Some(_) => tally.notices += 1,
            None => {}
        }
    }
    tally
}

/// `ERROR` is the lowest value, so the minimum is the most serious.
pub(super) fn worst_severity(file: &File) -> Option<DiagnosticSeverity> {
    file.hits
        .iter()
        .filter_map(|hit| hit.note.as_ref().map(|note| note.severity))
        .min()
}

/// The diagnostics on `line`, most serious first.
pub(super) fn notes(file: &File, line: u32) -> Vec<Note> {
    let mut notes: Vec<_> = file
        .hits
        .iter()
        .filter(|hit| hit.line == line)
        .filter_map(|hit| hit.note.clone())
        .collect();
    notes.sort();
    notes
}

/// Whether `rows[index]` resumes a file after lines that are not shown, so the list can mark
/// the jump from one context window to the next.
pub(super) fn starts_window(rows: &[Row], index: usize) -> bool {
    let Some((previous, current)) = index
        .checked_sub(1)
        .and_then(|previous| Some((rows.get(previous)?, rows.get(index)?)))
    else {
        return false;
    };
    match (previous.line, current.line) {
        (Some(previous_line), Some(line)) => {
            previous.file == current.file && previous_line.checked_add(1) != Some(line)
        }
        _ => false,
    }
}

/// The first row that holds a result, where the keyboard starts.
pub(super) fn first_hit(rows: &[Row], files: &[File]) -> Option<usize> {
    rows.iter().position(|row| {
        row.line.is_some_and(|line| {
            files
                .get(row.file)
                .is_some_and(|file| file.hits.iter().any(|hit| hit.line == line))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_core::files::excerpts::Hit;

    fn hit(line: u32, severity: Option<DiagnosticSeverity>) -> Hit {
        Hit {
            path: "/work/a.rs".into(),
            line,
            column: 0,
            end: None,
            note: severity.map(|severity| Note {
                severity,
                message: format!("at {line}"),
            }),
        }
    }

    fn file(hits: Vec<Hit>) -> File {
        File {
            path: "/work/a.rs".into(),
            hits,
            windows: Vec::new(),
        }
    }

    fn row(file: usize, line: Option<u32>) -> Row {
        Row { file, line }
    }

    #[test]
    fn tally_counts_files_results_and_each_severity() {
        let files = [
            file(vec![
                hit(1, Some(DiagnosticSeverity::ERROR)),
                hit(1, Some(DiagnosticSeverity::WARNING)),
                hit(4, Some(DiagnosticSeverity::HINT)),
            ]),
            file(vec![
                hit(2, Some(DiagnosticSeverity::INFORMATION)),
                hit(3, None),
            ]),
        ];
        assert_eq!(
            tally(&files),
            Tally {
                files: 2,
                hits: 5,
                errors: 1,
                warnings: 1,
                notices: 2,
            }
        );
        assert_eq!(tally(&[]), Tally::default());
    }

    #[test]
    fn the_worst_severity_and_notes_put_errors_first() {
        let source = file(vec![
            hit(1, Some(DiagnosticSeverity::WARNING)),
            hit(1, Some(DiagnosticSeverity::ERROR)),
            hit(2, Some(DiagnosticSeverity::HINT)),
        ]);
        assert_eq!(worst_severity(&source), Some(DiagnosticSeverity::ERROR));
        let severities: Vec<_> = notes(&source, 1).iter().map(|n| n.severity).collect();
        assert_eq!(
            severities,
            [DiagnosticSeverity::ERROR, DiagnosticSeverity::WARNING]
        );
        assert!(notes(&source, 3).is_empty());
        assert_eq!(worst_severity(&file(vec![hit(1, None)])), None);
    }

    #[test]
    fn a_window_starts_after_skipped_lines_of_the_same_file_only() {
        let rows = [
            row(0, None),
            row(0, Some(0)),
            row(0, Some(1)),
            row(0, Some(9)),
            row(1, None),
            row(1, Some(9)),
        ];
        let starts: Vec<_> = (0..rows.len() + 1)
            .filter(|&index| starts_window(&rows, index))
            .collect();
        assert_eq!(starts, [3]);
    }

    #[test]
    fn the_keyboard_starts_on_the_first_result_line() {
        let files = [file(vec![hit(2, None)])];
        let rows = [row(0, None), row(0, Some(0)), row(0, Some(2))];
        assert_eq!(first_hit(&rows, &files), Some(2));
        assert_eq!(first_hit(&rows[..2], &files), None);
        assert_eq!(first_hit(&[], &files), None);
    }
}

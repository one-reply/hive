//! Finding plain text on a terminal's screen and in its scrollback.
//!
//! The current match is the terminal's selection, so it moves with the output and ⌘C copies it.

use std::ops::RangeInclusive;
use std::sync::{Mutex, MutexGuard, PoisonError};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};

use super::Terminal;

/// How far past the screen a soft-wrapped line is followed when highlighting: one line can
/// fill the whole scrollback, and this runs on every frame.
const WRAPPED_ROWS: i32 = 100;

/// Which match to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStep {
    /// The current one if it still matches, else the nearest above: the query just changed.
    Here,
    /// The one before the current, towards older output.
    Older,
    /// The one after the current, towards newer output.
    Newer,
}

/// Plain text to look for, compiled once. It ignores case unless the text has a capital.
pub struct SearchQuery(Mutex<Box<RegexSearch>>);

impl SearchQuery {
    /// `None` for empty text, and for text too long for the search engine.
    pub fn new(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        RegexSearch::new(&regex::escape(text))
            .inspect_err(|error| tracing::warn!(%error, "terminal search text rejected"))
            .ok()
            .map(|regex| Self(Mutex::new(Box::new(regex))))
    }

    /// The cells of every match on the rows in view, in reading order.
    pub fn matches_on_screen<T>(&self, term: &Term<T>) -> Vec<RangeInclusive<Point>> {
        let top = Line(-(term.grid().display_offset() as i32));
        let bottom = top + term.screen_lines() as i32 - 1;
        let mut start = term.line_search_left(Point::new(top, Column(0)));
        let mut end = term.line_search_right(Point::new(bottom, term.last_column()));
        start.line = start.line.max(top - WRAPPED_ROWS);
        end.line = end.line.min(bottom + WRAPPED_ROWS);
        let mut regex = self.regex();
        RegexIter::new(start, end, Direction::Right, term, &mut regex)
            .skip_while(|found| found.end().line < top)
            .take_while(|found| found.start().line <= bottom)
            .collect()
    }

    fn regex(&self) -> MutexGuard<'_, Box<RegexSearch>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Terminal {
    /// Selects the match `step` leads to, wrapping around the buffer, and scrolls it into
    /// view, below the `covered` rows at the top that the search bar hides as far as the
    /// history allows. `false`, with nothing selected, when there is no match.
    // shortcut: a query with no match reads the whole scrollback on the caller's thread; move
    // it off that thread if typing lags at the largest scrollback.
    pub fn search(&self, query: &SearchQuery, step: SearchStep, covered: usize) -> bool {
        let mut term = self.term.lock();
        let current = term
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(&*term));
        let top = Line(-(term.grid().display_offset() as i32));
        let bottom = Point::new(top + term.screen_lines() as i32 - 1, term.last_column());
        let (origin, direction, side) = match (step, current) {
            (SearchStep::Here, Some(found)) => (found.start, Direction::Left, Side::Left),
            (SearchStep::Older, Some(found)) => {
                let before = found.start.sub(&*term, Boundary::None, 1);
                (before, Direction::Left, Side::Right)
            }
            (SearchStep::Newer, Some(found)) => {
                let after = found.end.add(&*term, Boundary::None, 1);
                (after, Direction::Right, Side::Left)
            }
            (SearchStep::Newer, None) => (Point::new(top, Column(0)), Direction::Right, Side::Left),
            (_, None) => (bottom, Direction::Left, Side::Right),
        };
        let found = term.search_next(&mut query.regex(), origin, direction, side, None);
        let Some(found) = found else {
            term.selection = None;
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        term.selection = Some(selection);
        let offset = term.grid().display_offset();
        let wanted = offset_showing(
            found.start().line.0,
            offset,
            term.screen_lines(),
            term.grid().history_size(),
            covered,
        );
        term.scroll_display(Scroll::Delta(wanted as i32 - offset as i32));
        true
    }

    /// The rows of the view that the selection, the current match while searching, starts and
    /// ends on: 0 is the top row, and a row outside the screen is off view.
    pub fn selection_rows(&self) -> Option<RangeInclusive<i32>> {
        let term = self.term.lock();
        let range = term.selection.as_ref()?.to_range(&*term)?;
        let offset = term.grid().display_offset() as i32;
        Some(range.start.line.0 + offset..=range.end.line.0 + offset)
    }
}

/// The scroll offset that shows grid `line`: the current one when the line is in view below
/// the `covered` rows, else the one that puts it in the middle, or just below those rows on a
/// short screen, as far as the history allows.
fn offset_showing(
    line: i32,
    offset: usize,
    screen_lines: usize,
    history: usize,
    covered: usize,
) -> usize {
    let (screen, covered) = (screen_lines as i32, covered as i32);
    if (covered..screen).contains(&(line + offset as i32)) {
        return offset;
    }
    let row = (screen / 2).max(covered).min(screen - 1);
    (row - line).clamp(0, history as i32) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::selection::tests::terminal;

    fn query(text: &str) -> SearchQuery {
        SearchQuery::new(text).expect("a searchable text")
    }

    /// The match at the current selection, as `(viewport row, column)`.
    fn at(terminal: &Terminal) -> (i32, usize) {
        let term = terminal.term().lock();
        let found = term
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(&*term))
            .expect("a selected match");
        let row = found.start.line.0 + term.grid().display_offset() as i32;
        (row, found.start.column.0)
    }

    #[test]
    fn starts_at_the_latest_match_and_walks_both_ways_around_the_buffer() {
        let terminal = terminal("one a\r\ntwo a\r\nthree a", 20, 5);
        let a = query("a");
        assert!(terminal.search(&a, SearchStep::Here, 2));
        assert_eq!(at(&terminal), (2, 6));
        assert!(terminal.search(&a, SearchStep::Older, 2));
        assert_eq!(at(&terminal), (1, 4));
        assert!(terminal.search(&a, SearchStep::Older, 2));
        assert_eq!(at(&terminal), (0, 4));
        assert!(terminal.search(&a, SearchStep::Older, 2));
        assert_eq!(at(&terminal), (2, 6), "wraps to the newest");
        assert!(terminal.search(&a, SearchStep::Newer, 2));
        assert_eq!(at(&terminal), (0, 4), "wraps to the oldest");
        assert!(terminal.search(&a, SearchStep::Newer, 2));
        assert_eq!(at(&terminal), (1, 4));
    }

    #[test]
    fn a_longer_query_keeps_the_match_being_typed() {
        let terminal = terminal("fox\r\nfog\r\nfar", 20, 5);
        assert!(terminal.search(&query("f"), SearchStep::Here, 2));
        assert!(terminal.search(&query("f"), SearchStep::Older, 2));
        assert_eq!(at(&terminal), (1, 0));
        assert!(terminal.search(&query("fog"), SearchStep::Here, 2));
        assert_eq!(at(&terminal), (1, 0));
        assert_eq!(terminal.selected_text().as_deref(), Some("fog"));
        assert!(!terminal.search(&query("fogs"), SearchStep::Here, 2));
        assert_eq!(terminal.selected_text(), None);
    }

    #[test]
    fn text_is_literal_and_case_counts_only_when_the_query_has_a_capital() {
        let terminal = terminal("axb A.B a.b", 20, 2);
        assert!(terminal.search(&query("a.b"), SearchStep::Here, 2));
        assert_eq!(at(&terminal), (0, 8));
        assert!(terminal.search(&query("a.b"), SearchStep::Older, 2));
        assert_eq!(at(&terminal), (0, 4));
        assert!(terminal.search(&query("A.B"), SearchStep::Older, 2));
        assert_eq!(at(&terminal), (0, 4), "the only capital match");
        assert!(SearchQuery::new("").is_none());
    }

    #[test]
    fn a_match_in_the_history_is_scrolled_into_view_below_the_bar() {
        let text: String = (0..40).map(|n| format!("line {n}\r\n")).collect();
        let terminal = terminal(&text, 20, 6);
        assert!(terminal.search(&query("line 3"), SearchStep::Here, 2));
        assert_eq!(terminal.selected_text().as_deref(), Some("line 3"));
        assert_eq!(
            at(&terminal).0,
            4,
            "the newest, `line 39`, is already in view"
        );
        assert!(terminal.search(&query("line 7"), SearchStep::Here, 2));
        assert_eq!(at(&terminal).0, 3, "centred");
        assert!(terminal.search(&query("line 38"), SearchStep::Here, 2));
        assert!((2..6).contains(&at(&terminal).0));
    }

    #[test]
    fn finds_text_across_a_soft_wrap_and_wide_characters() {
        let terminal = terminal("abcdefgh\r\n界界x", 6, 4);
        assert!(terminal.search(&query("efgh"), SearchStep::Here, 2));
        assert_eq!(terminal.selected_text().as_deref(), Some("efgh"));
        assert!(terminal.search(&query("界x"), SearchStep::Here, 2));
        assert_eq!(terminal.selected_text().as_deref(), Some("界x"));
    }

    #[test]
    fn highlights_cover_the_rows_in_view_only() {
        let terminal = terminal("x1\r\nx2\r\nx3\r\nx4", 10, 2);
        let x = query("x");
        let rows = |terminal: &Terminal| {
            let term = terminal.term().lock();
            x.matches_on_screen(&*term)
                .iter()
                .map(|found| found.start().line.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&terminal), [0, 1]);
        terminal.scroll(2);
        assert_eq!(rows(&terminal), [-2, -1]);
    }

    #[test]
    fn a_line_is_left_where_it_is_unless_it_is_out_of_view_or_under_the_bar() {
        let offset =
            |line, offset, screen, history| offset_showing(line, offset, screen, history, 2);
        assert_eq!(offset(3, 0, 10, 100), 0);
        assert_eq!(offset(-20, 25, 10, 100), 25);
        assert_eq!(offset(-20, 0, 10, 100), 25);
        assert_eq!(offset(-20, 20, 10, 100), 25, "under the bar");
        assert_eq!(
            offset(-99, 0, 10, 100),
            100,
            "the oldest rows stay under it"
        );
        assert_eq!(offset(1, 0, 10, 100), 4);
        assert_eq!(offset(9, 50, 10, 100), 0);
        assert_eq!(offset(1, 0, 10, 0), 0, "no history to scroll");
        assert_eq!(
            offset(-20, 0, 3, 100),
            22,
            "below the bar on a short screen"
        );
        assert_eq!(offset(-20, 0, 1, 100), 20, "a screen the bar covers whole");
        // A taller bar, at a large interface font over a small terminal one.
        assert_eq!(offset_showing(-20, 23, 10, 100, 4), 25);
    }

    #[test]
    fn the_selection_is_told_by_the_rows_of_the_view() {
        let text: String = (0..40).map(|n| format!("line {n}\r\n")).collect();
        let terminal = terminal(&text, 20, 6);
        assert_eq!(terminal.selection_rows(), None);
        assert!(terminal.search(&query("line 0"), SearchStep::Here, 2));
        assert_eq!(terminal.selection_rows(), Some(0..=0), "nothing above it");
        terminal.scroll(-3);
        assert_eq!(terminal.selection_rows(), Some(-3..=-3));
    }
}

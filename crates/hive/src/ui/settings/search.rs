//! Finding settings by their words. The Shortcuts filter matches with this rule, so a query
//! finds the same shortcuts wherever it is typed.

use gpui_kit::{Keystroke, OperatingSystem};

/// Characters that join the words of a term, as in `package.json` or `auto-reveal`.
const JOINERS: [char; 6] = ['-', '.', '_', '/', ':', '\''];

/// What was typed, ready to match: its terms, and the shortcut it spells if it spells one.
pub(super) struct Query {
    terms: Vec<String>,
    /// Normalized, so `shift-cmd-p` finds the shortcut written `cmd-shift-p`.
    keystroke: Option<String>,
}

impl Query {
    /// `None` for a blank query, which matches nothing in particular.
    pub(super) fn parse(text: &str, os: OperatingSystem) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        Some(Self {
            terms: text.split_whitespace().map(str::to_lowercase).collect(),
            keystroke: Keystroke::parse_with_os(text, os)
                .ok()
                .map(|keystroke| keystroke.unparse(os)),
        })
    }
}

/// What one setting or shortcut can be found by.
#[derive(Default)]
pub(super) struct Entry {
    /// Lowercase words, matched from their start: "comp" finds "completion", "ai" does not
    /// find "fails".
    words: Vec<String>,
    /// Whole tokens matched from their start: key labels (`⌘⇧p`) and keystrokes
    /// (`cmd-shift-p`).
    tokens: Vec<String>,
    keystroke: Option<String>,
}

impl Entry {
    /// Findable by every word of `text`.
    pub(super) fn text(mut self, text: &str) -> Self {
        self.words.extend(
            text.split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(str::to_lowercase),
        );
        self
    }

    /// Findable by its keys as shown (`⌘⇧P`) and as written (`cmd-shift-p`); `keystroke`
    /// must be normalized the way `Query` normalizes, by `Keystroke::unparse`.
    pub(super) fn keys(mut self, label: &str, keystroke: &str) -> Self {
        self.tokens.push(label.to_lowercase());
        self.tokens.push(keystroke.to_lowercase());
        self.keystroke = Some(keystroke.to_owned());
        self
    }

    /// Whether the query spells this entry's keystroke, or each of its terms starts a word
    /// or a token of the entry.
    pub(super) fn matches(&self, query: &Query) -> bool {
        if query.keystroke.is_some() && query.keystroke == self.keystroke {
            return true;
        }
        query.terms.iter().all(|term| self.has_term(term))
    }

    /// A term like `package.json` or `auto-reveal` matches when each of its parts starts a
    /// word; one with key symbols (`⌘d`) only matches a token.
    fn has_term(&self, term: &str) -> bool {
        if self.tokens.iter().any(|token| token.starts_with(term)) {
            return true;
        }
        let mut parts = term
            .split(JOINERS)
            .filter(|part| !part.is_empty())
            .peekable();
        parts.peek().is_some()
            && parts.all(|part| {
                part.chars().all(char::is_alphanumeric)
                    && self.words.iter().any(|word| word.starts_with(part))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Query};
    use gpui_kit::OperatingSystem;

    const MAC: OperatingSystem = OperatingSystem::Mac;

    fn query(text: &str) -> Query {
        Query::parse(text, MAC).expect("a query that is not blank")
    }

    fn palette() -> Entry {
        Entry::default()
            .text("Command palette")
            .text("Workspace")
            .keys("⌘⇧P", "cmd-shift-p")
    }

    #[test]
    fn a_blank_query_is_no_query() {
        assert!(Query::parse("", MAC).is_none());
        assert!(Query::parse("  \t ", MAC).is_none());
    }

    #[test]
    fn terms_match_the_start_of_words_in_any_case() {
        let completion = Entry::default().text("Code completion");
        assert!(completion.matches(&query("COMP")));
        assert!(completion.matches(&query("code comp")));
        assert!(!completion.matches(&query("pletion")));
        let fails = Entry::default().text("Shows when an agent fails");
        assert!(!fails.matches(&query("ai")));
    }

    #[test]
    fn every_term_has_to_match() {
        let entry = Entry::default().text("Move lines up");
        assert!(entry.matches(&query("move up")));
        assert!(!entry.matches(&query("move left")));
    }

    #[test]
    fn joined_terms_match_word_by_word() {
        let entry = Entry::default().text("Advisories after package.json dependencies");
        assert!(entry.matches(&query("package.json")));
        assert!(entry.matches(&query("package-json")));
    }

    #[test]
    fn shortcuts_are_found_by_their_keys_as_shown_or_written() {
        let entry = palette();
        assert!(entry.matches(&query("⌘⇧p")));
        assert!(entry.matches(&query("cmd-sh")));
        assert!(entry.matches(&query("cmd-shift-p")));
        assert!(entry.matches(&query("shift-cmd-p")));
        assert!(!entry.matches(&query("⌘d")));
        assert!(!entry.matches(&query("cmd-d")));
    }

    #[test]
    fn key_symbols_do_not_fall_back_to_letters() {
        let duplicate = Entry::default().text("Duplicate lines down");
        assert!(!duplicate.matches(&query("⌘d")));
    }
}

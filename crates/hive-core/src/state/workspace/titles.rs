//! The names a user gives terminal tabs and panes.

use serde::{Deserialize, Deserializer};

/// The longest name a tab or pane keeps, in characters.
pub const TITLE_MAX_CHARS: usize = 40;

/// The name as it is saved and shown: one line of at most [`TITLE_MAX_CHARS`], with runs of
/// spaces and control characters folded into one space. `None` for a blank name, which hands
/// the tab or pane back to its automatic title.
pub fn clean_title(name: &str) -> Option<String> {
    let words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let title: String = words.join(" ").chars().take(TITLE_MAX_CHARS).collect();
    let title = title.trim_end();
    (!title.is_empty()).then(|| title.to_owned())
}

/// A saved name that is not text, or is blank, is no name.
pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?
        .as_str()
        .and_then(clean_title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_trimmed_line_of_bounded_length() {
        assert_eq!(clean_title("  api  server \n"), Some("api server".into()));
        assert_eq!(clean_title("a\u{1b}[31mb\tc"), Some("a [31mb c".into()));
        assert_eq!(clean_title("сервер 界"), Some("сервер 界".into()));
        assert_eq!(clean_title(""), None);
        assert_eq!(clean_title(" \n\t "), None);
        let long = "є".repeat(TITLE_MAX_CHARS + 5);
        assert_eq!(clean_title(&long).unwrap().chars().count(), TITLE_MAX_CHARS);
        // A cut that lands on a space leaves no trailing one.
        let spaced = format!("{} tail", "x".repeat(TITLE_MAX_CHARS - 1));
        assert_eq!(clean_title(&spaced), Some("x".repeat(TITLE_MAX_CHARS - 1)));
    }
}

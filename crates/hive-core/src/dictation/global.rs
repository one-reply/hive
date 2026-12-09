//! Dictation anywhere: a shortcut held in any app records, and the text goes to the
//! clipboard and, when allowed, into the app in front.

use serde::{Deserialize, Serialize};

/// The settings of dictation anywhere. Recording and transcription follow
/// [`super::Recipe`]; this is only how it starts and where the text goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Global {
    /// The combination held to record, as the keymap writes it (`ctrl-space`). None turns
    /// the shortcut off; dictation still starts from the menu bar.
    shortcut: Option<String>,
    /// Also paste the text into the app in front; it lands on the clipboard either way.
    pub paste: bool,
}

impl Default for Global {
    fn default() -> Self {
        Self {
            shortcut: None,
            paste: true,
        }
    }
}

impl Global {
    pub fn shortcut(&self) -> Option<&str> {
        self.shortcut.as_deref()
    }

    /// Sets the shortcut; a blank one turns it off.
    pub fn set_shortcut(&mut self, shortcut: Option<String>) {
        self.shortcut = shortcut.filter(|keys| !keys.trim().is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::Global;

    #[test]
    fn dictation_anywhere_starts_without_a_shortcut_and_pastes() {
        let global: Global = serde_json::from_str("{}").expect("valid json");
        assert_eq!(global, Global::default());
        assert_eq!(global.shortcut(), None);
        assert!(global.paste);
    }

    #[test]
    fn a_blank_shortcut_is_no_shortcut() {
        let mut global = Global::default();
        global.set_shortcut(Some("ctrl-space".into()));
        assert_eq!(global.shortcut(), Some("ctrl-space"));
        global.set_shortcut(Some("  ".into()));
        assert_eq!(global.shortcut(), None);
    }

    #[test]
    fn the_shortcut_and_paste_survive_a_save() {
        let mut global = Global {
            paste: false,
            ..Global::default()
        };
        global.set_shortcut(Some("cmd-shift-space".into()));
        let saved = serde_json::to_string(&global).expect("serializable");
        let reloaded: Global = serde_json::from_str(&saved).expect("valid json");
        assert_eq!(reloaded, global);
    }
}

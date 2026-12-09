//! Dictation anywhere: shortcuts that work in any app record, and the text goes to the
//! clipboard and, when allowed, into the app in front.

use serde::{Deserialize, Serialize};

/// Control held alone records, as the keymap writes a lone modifier.
const DEFAULT_HOLD: &str = "control";
/// Keys that cancel by default: macOS hands Esc to Hive only while a dictation is under way.
const DEFAULT_CANCEL: &str = "escape";

/// One of the shortcuts of dictation anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Held to record; letting go sends.
    Hold,
    /// Pressed to start recording, and again to send.
    Toggle,
    /// Drops the dictation under way; it works only while one is.
    Cancel,
}

impl Key {
    /// Every shortcut, in the order Settings lists them.
    pub const ALL: [Key; 3] = [Key::Hold, Key::Toggle, Key::Cancel];
}

/// The settings of dictation anywhere. Recording and transcription follow
/// [`super::Recipe`]; this is only how it starts and where the text goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Global {
    /// [`Key::Hold`], as the keymap writes it (`ctrl-space`, or `control` for Control held
    /// alone, the default). A saved null turns it off; dictation still starts from the menu
    /// bar. The name predates the other keys.
    shortcut: Option<String>,
    /// [`Key::Toggle`]; none by default.
    toggle: Option<String>,
    /// [`Key::Cancel`]; Esc by default, and a saved null keeps it off.
    cancel: Option<String>,
    /// Also paste the text into the app in front; it lands on the clipboard either way.
    pub paste: bool,
}

impl Default for Global {
    fn default() -> Self {
        Self {
            shortcut: Some(DEFAULT_HOLD.to_owned()),
            toggle: None,
            cancel: Some(DEFAULT_CANCEL.to_owned()),
            paste: true,
        }
    }
}

impl Global {
    /// The keys of `key`, when it is on.
    pub fn keys(&self, key: Key) -> Option<&str> {
        self.slot(key).as_deref()
    }

    /// Sets the keys of `key`; blank keys turn it off.
    pub fn set_keys(&mut self, key: Key, keys: Option<String>) {
        *self.slot_mut(key) = keys.filter(|keys| !keys.trim().is_empty());
    }

    /// The shortcut held to record.
    pub fn shortcut(&self) -> Option<&str> {
        self.keys(Key::Hold)
    }

    /// Sets the shortcut held to record; a blank one turns it off.
    pub fn set_shortcut(&mut self, shortcut: Option<String>) {
        self.set_keys(Key::Hold, shortcut);
    }

    fn slot(&self, key: Key) -> &Option<String> {
        match key {
            Key::Hold => &self.shortcut,
            Key::Toggle => &self.toggle,
            Key::Cancel => &self.cancel,
        }
    }

    fn slot_mut(&mut self, key: Key) -> &mut Option<String> {
        match key {
            Key::Hold => &mut self.shortcut,
            Key::Toggle => &mut self.toggle,
            Key::Cancel => &mut self.cancel,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Global, Key};

    #[test]
    fn dictation_anywhere_starts_with_control_held_esc_to_cancel_and_pastes() {
        let global: Global = serde_json::from_str("{}").expect("valid json");
        assert_eq!(global, Global::default());
        assert_eq!(global.shortcut(), Some("control"));
        assert_eq!(global.keys(Key::Toggle), None);
        assert_eq!(global.keys(Key::Cancel), Some("escape"));
        assert!(global.paste);
    }

    #[test]
    fn a_file_from_before_the_toggle_and_cancel_keys_keeps_its_hold_shortcut() {
        let global: Global =
            serde_json::from_str(r#"{"shortcut":"ctrl-alt-d","paste":false}"#).expect("valid json");
        assert_eq!(global.keys(Key::Hold), Some("ctrl-alt-d"));
        assert_eq!(global.keys(Key::Cancel), Some("escape"));
        assert!(!global.paste);
    }

    #[test]
    fn blank_keys_are_no_keys_and_a_cancel_turned_off_stays_off() {
        let mut global = Global::default();
        global.set_shortcut(Some("ctrl-space".into()));
        assert_eq!(global.shortcut(), Some("ctrl-space"));
        global.set_shortcut(Some("  ".into()));
        assert_eq!(global.shortcut(), None);
        global.set_keys(Key::Cancel, None);
        let saved = serde_json::to_string(&global).expect("serializable");
        let reloaded: Global = serde_json::from_str(&saved).expect("valid json");
        assert_eq!(reloaded.keys(Key::Cancel), None);
        assert_eq!(reloaded.keys(Key::Hold), None);
    }

    #[test]
    fn every_key_and_paste_survive_a_save() {
        let mut global = Global {
            paste: false,
            ..Global::default()
        };
        for (key, keys) in Key::ALL
            .into_iter()
            .zip(["cmd-shift-space", "f6", "ctrl-c"])
        {
            global.set_keys(key, Some(keys.into()));
        }
        let saved = serde_json::to_string(&global).expect("serializable");
        let reloaded: Global = serde_json::from_str(&saved).expect("valid json");
        assert_eq!(reloaded, global);
    }
}

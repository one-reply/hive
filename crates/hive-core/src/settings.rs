use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod files;
mod hosting;
pub use hosting::HostingServers;
mod themes;
pub use files::{
    FILES_FONT_SIZE_DEFAULT, FILES_FONT_SIZE_MAX, FILES_FONT_SIZE_MIN, FileDensity, FileIcons,
    FilesSettings,
};
pub use themes::{DarkTheme, LightTheme};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Light,
    Dark,
    /// Follow macOS; also what an unknown theme name means.
    #[default]
    #[serde(other)]
    System,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => "System",
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
        }
    }
}

/// When scrollbars are drawn in every scrollable area.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Scrollbars {
    /// Shown while scrolling, then faded out.
    Scrolling,
    /// Shown while the pointer is over the scrollable area.
    Hover,
    /// Always shown.
    Always,
    /// Follow the macOS "Show scroll bars" preference; also what an unknown value means.
    #[default]
    #[serde(other)]
    System,
}

impl Scrollbars {
    /// Every choice, in the order the settings page shows them.
    pub const ALL: [Scrollbars; 4] = [
        Scrollbars::System,
        Scrollbars::Scrolling,
        Scrollbars::Hover,
        Scrollbars::Always,
    ];

    /// The name shown on the settings page.
    pub fn label(self) -> &'static str {
        match self {
            Scrollbars::System => "System",
            Scrollbars::Scrolling => "Scrolling",
            Scrollbars::Hover => "Hover",
            Scrollbars::Always => "Always",
        }
    }
}

/// Narrowest sidebar the user can drag to, in logical pixels.
pub const SIDEBAR_WIDTH_MIN: f32 = 180.;
/// Widest sidebar the user can drag to, in logical pixels.
pub const SIDEBAR_WIDTH_MAX: f32 = 600.;
const SIDEBAR_WIDTH_DEFAULT: f32 = 260.;

/// Minimum width of the source control sidebar.
pub const GIT_PANEL_WIDTH_MIN: f32 = 280.;
/// Maximum width of the source control sidebar.
pub const GIT_PANEL_WIDTH_MAX: f32 = 600.;
const GIT_PANEL_WIDTH_DEFAULT: f32 = 360.;

/// Narrowest stage inspector of the pipeline template editor, in rems: wide enough for a
/// mode's explanation to wrap in a few lines. Also the width before the user drags it.
pub const PIPELINE_INSPECTOR_WIDTH_MIN: f32 = 20.;
/// Widest stage inspector the user can drag to, in rems.
pub const PIPELINE_INSPECTOR_WIDTH_MAX: f32 = 36.;

/// Smallest UI font size (the rem every UI size scales from), in logical pixels.
pub const UI_FONT_SIZE_MIN: f32 = 12.;
/// Largest UI font size, in logical pixels.
pub const UI_FONT_SIZE_MAX: f32 = 24.;
/// UI font size before the user changes it, in logical pixels.
pub const UI_FONT_SIZE_DEFAULT: f32 = 16.;

/// Smallest terminal font size, in logical pixels.
pub const TERMINAL_FONT_SIZE_MIN: f32 = 11.;
/// Largest terminal font size, in logical pixels.
pub const TERMINAL_FONT_SIZE_MAX: f32 = 28.;
/// Terminal font size before the user changes it, in logical pixels.
pub const TERMINAL_FONT_SIZE_DEFAULT: f32 = 13.;

/// Fewest lines of history a terminal can be set to keep.
pub const TERMINAL_SCROLLBACK_MIN: usize = 1_000;
/// Most lines of history a terminal can be set to keep.
pub const TERMINAL_SCROLLBACK_MAX: usize = 100_000;
/// Lines of history a terminal keeps before the user changes it.
pub const TERMINAL_SCROLLBACK_DEFAULT: usize = 10_000;

/// User preferences. Persisted as part of [`crate::state::State`].
///
/// Numeric fields are private and kept within their ranges by the accessors, because
/// `state.json` may be edited by hand.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// Last selected GitHub/GitLab hosts, without secrets.
    #[serde(deserialize_with = "crate::state::lenient::or_default")]
    pub hosting_servers: HostingServers,
    /// Appearance and navigation of the Files panel.
    pub files: FilesSettings,
    /// CLI used when preparing a Git error draft in an agent terminal.
    #[serde(deserialize_with = "deserialize_default_cli_agent")]
    default_cli_agent: crate::agent::AgentKind,
    /// Global recipe for generating a staged commit message; never contains API keys.
    pub commit_message: crate::commit_message::Recipe,
    /// Global recipe for turning a voice recording into text; never contains API keys.
    pub dictation: crate::dictation::Recipe,
    /// Dictation anywhere: its shortcut and whether the text is pasted.
    pub global_dictation: crate::dictation::Global,
    pub theme: ThemeChoice,
    #[serde(deserialize_with = "themes::deserialize_theme")]
    light_theme: LightTheme,
    #[serde(deserialize_with = "themes::deserialize_theme")]
    dark_theme: DarkTheme,
    /// UI font family; `None` uses the system font.
    #[serde(deserialize_with = "deserialize_font_family")]
    ui_font_family: Option<String>,
    /// Monospace family of terminals, diffs and code; `None` uses the theme default.
    #[serde(deserialize_with = "deserialize_font_family")]
    code_font_family: Option<String>,
    pub scrollbars: Scrollbars,
    sidebar_width: f32,
    git_panel_width: f32,
    /// In rems, unlike the pixel widths above: the inspector is a form and grows with the
    /// UI font.
    pipeline_inspector_width: f32,
    /// Whether source control is visible on launch.
    pub git_panel_open: bool,
    /// Files is selected in the shared right sidebar; older snapshots default to Git.
    pub files_selected: bool,
    /// Side-by-side diff instead of the default unified presentation.
    pub diff_split: bool,
    /// Ask before ending a terminal in which a CLI agent is running: closing its pane, tab or
    /// window, or quitting the app.
    pub confirm_close_running_agent: bool,
    /// In terminals, Option with a key sends that key after ESC (Meta) instead of the
    /// character macOS puts on the combination.
    pub option_as_meta: bool,
    /// Run this Mac's shells and CLIs under owners of their own, so that they outlive Hive.
    pub keep_terminals_running: bool,
    /// Post a system notification when an agent needs input or approval, or its turn fails.
    pub agent_notifications: bool,
    /// Play the system alert sound with the same news.
    pub agent_sound: bool,
    /// Hold an idle-sleep assertion while any agent is working, so a long turn is not cut off
    /// by the Mac going to sleep. The display can still sleep.
    pub keep_awake_while_agents_work: bool,
    /// Fetch the shown local worktree's remote every few minutes, so behind counts and pull
    /// requests stay current.
    pub background_fetch: bool,
    ui_font_size: f32,
    terminal_font_size: f32,
    terminal_scrollback: usize,
    /// Shortcuts the user reassigned: action name (`"workspace::NewTerminal"`) → keystrokes
    /// (`"cmd-shift-t"`). Actions missing here use their default. The keystroke string is
    /// opaque to this crate; the app parses it and falls back to the default if it can't.
    keybindings: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            files: FilesSettings::default(),
            default_cli_agent: crate::agent::AgentKind::Codex,
            commit_message: Default::default(),
            dictation: Default::default(),
            global_dictation: Default::default(),
            hosting_servers: Default::default(),
            theme: ThemeChoice::default(),
            light_theme: LightTheme::default(),
            dark_theme: DarkTheme::default(),
            ui_font_family: None,
            code_font_family: None,
            scrollbars: Scrollbars::default(),
            sidebar_width: SIDEBAR_WIDTH_DEFAULT,
            git_panel_width: GIT_PANEL_WIDTH_DEFAULT,
            pipeline_inspector_width: PIPELINE_INSPECTOR_WIDTH_MIN,
            git_panel_open: true,
            files_selected: false,
            diff_split: false,
            confirm_close_running_agent: true,
            option_as_meta: false,
            keep_terminals_running: false,
            agent_notifications: true,
            agent_sound: false,
            keep_awake_while_agents_work: true,
            background_fetch: true,
            ui_font_size: UI_FONT_SIZE_DEFAULT,
            terminal_font_size: TERMINAL_FONT_SIZE_DEFAULT,
            terminal_scrollback: TERMINAL_SCROLLBACK_DEFAULT,
            keybindings: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// The saved palette for light mode, independent of the current appearance.
    pub fn light_theme(&self) -> LightTheme {
        self.light_theme
    }

    /// Selects the light palette without changing the appearance mode.
    pub fn set_light_theme(&mut self, theme: LightTheme) {
        self.light_theme = theme;
    }

    /// The saved palette for dark mode, independent of the current appearance.
    pub fn dark_theme(&self) -> DarkTheme {
        self.dark_theme
    }

    /// Selects the dark palette without changing the appearance mode.
    pub fn set_dark_theme(&mut self, theme: DarkTheme) {
        self.dark_theme = theme;
    }

    /// The interactive CLI that receives Git error drafts.
    pub fn default_cli_agent(&self) -> crate::agent::AgentKind {
        self.default_cli_agent
    }

    /// Select a supported interactive CLI without changing its permissions or model.
    pub fn set_default_cli_agent(
        &mut self,
        agent: crate::agent::AgentKind,
    ) -> Result<(), crate::agent::launch::LaunchError> {
        if !crate::agent::launch::AGENTS.contains(&agent) {
            return Err(crate::agent::launch::LaunchError::Unsupported);
        }
        self.default_cli_agent = agent;
        Ok(())
    }
    /// Source control width, clamped even for hand-edited state files.
    pub fn git_panel_width(&self) -> f32 {
        clamp_git_panel_width(self.git_panel_width)
    }

    /// Store a finite source control width within its supported range.
    pub fn set_git_panel_width(&mut self, width: f32) {
        self.git_panel_width = clamp_git_panel_width(width);
    }
    /// Stage inspector width of the pipeline template editor in rems, always within the
    /// allowed range.
    pub fn pipeline_inspector_width(&self) -> f32 {
        clamp_pipeline_inspector_width(self.pipeline_inspector_width)
    }

    /// Stores `width` (rems) clamped to the allowed range.
    pub fn set_pipeline_inspector_width(&mut self, width: f32) {
        self.pipeline_inspector_width = clamp_pipeline_inspector_width(width);
    }
    /// Sidebar width in logical pixels, always within the allowed range.
    pub fn sidebar_width(&self) -> f32 {
        clamp_sidebar_width(self.sidebar_width)
    }

    /// Stores `width` clamped to the allowed range.
    pub fn set_sidebar_width(&mut self, width: f32) {
        self.sidebar_width = clamp_sidebar_width(width);
    }

    /// UI font size in logical pixels, within `UI_FONT_SIZE_MIN..=UI_FONT_SIZE_MAX`.
    pub fn ui_font_size(&self) -> f32 {
        clamp_ui_font_size(self.ui_font_size)
    }

    /// Stores `size` clamped to the allowed range.
    pub fn set_ui_font_size(&mut self, size: f32) {
        self.ui_font_size = clamp_ui_font_size(size);
    }

    /// The UI font family the user chose, or `None` for the system font.
    pub fn ui_font_family(&self) -> Option<&str> {
        self.ui_font_family.as_deref()
    }

    /// Stores `family`; `None` or a blank name returns to the system font.
    pub fn set_ui_font_family(&mut self, family: Option<&str>) {
        self.ui_font_family = family.and_then(font_family);
    }

    /// The monospace family the user chose, or `None` for the theme default.
    pub fn code_font_family(&self) -> Option<&str> {
        self.code_font_family.as_deref()
    }

    /// Stores `family`; `None` or a blank name returns to the theme default.
    pub fn set_code_font_family(&mut self, family: Option<&str>) {
        self.code_font_family = family.and_then(font_family);
    }

    /// Terminal font size in logical pixels, within
    /// `TERMINAL_FONT_SIZE_MIN..=TERMINAL_FONT_SIZE_MAX`.
    pub fn terminal_font_size(&self) -> f32 {
        clamp_terminal_font_size(self.terminal_font_size)
    }

    /// Stores `size` clamped to the allowed range.
    pub fn set_terminal_font_size(&mut self, size: f32) {
        self.terminal_font_size = clamp_terminal_font_size(size);
    }

    /// Lines of history a terminal keeps, within
    /// `TERMINAL_SCROLLBACK_MIN..=TERMINAL_SCROLLBACK_MAX`.
    pub fn terminal_scrollback(&self) -> usize {
        clamp_terminal_scrollback(self.terminal_scrollback)
    }

    /// Stores `lines` clamped to the allowed range.
    pub fn set_terminal_scrollback(&mut self, lines: usize) {
        self.terminal_scrollback = clamp_terminal_scrollback(lines);
    }

    /// Keystrokes the user assigned to `action`, if they reassigned it.
    pub fn keybinding(&self, action: &str) -> Option<&str> {
        self.keybindings.get(action).map(String::as_str)
    }

    /// Every reassigned shortcut, action name → keystrokes.
    pub fn keybindings(&self) -> &BTreeMap<String, String> {
        &self.keybindings
    }

    /// Assigns `keystrokes` to `action`, replacing its default.
    pub fn set_keybinding(&mut self, action: &str, keystrokes: &str) {
        self.keybindings
            .insert(action.to_owned(), keystrokes.to_owned());
    }

    /// Returns `action` to its default shortcut. Returns whether it was reassigned.
    pub fn reset_keybinding(&mut self, action: &str) -> bool {
        self.keybindings.remove(action).is_some()
    }
}

fn deserialize_default_cli_agent<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<crate::agent::AgentKind, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    match serde_json::from_value(value) {
        Ok(agent) if crate::agent::launch::AGENTS.contains(&agent) => Ok(agent),
        _ => {
            tracing::warn!("invalid default CLI agent; using Codex");
            Ok(crate::agent::AgentKind::Codex)
        }
    }
}

/// A hand-edited family that is not a string, or is blank, means the default font.
fn deserialize_font_family<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_str().and_then(font_family))
}

fn font_family(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Clamps `width` to `SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX`; a non-finite value falls back
/// to the default.
pub fn clamp_sidebar_width(width: f32) -> f32 {
    clamp_or_default(
        width,
        SIDEBAR_WIDTH_MIN,
        SIDEBAR_WIDTH_MAX,
        SIDEBAR_WIDTH_DEFAULT,
    )
}

/// Clamp the right sidebar width, falling back for non-finite values.
pub fn clamp_git_panel_width(width: f32) -> f32 {
    clamp_or_default(
        width,
        GIT_PANEL_WIDTH_MIN,
        GIT_PANEL_WIDTH_MAX,
        GIT_PANEL_WIDTH_DEFAULT,
    )
}

/// Clamps `width` (rems) to `PIPELINE_INSPECTOR_WIDTH_MIN..=PIPELINE_INSPECTOR_WIDTH_MAX`;
/// a non-finite value falls back to the narrowest.
pub fn clamp_pipeline_inspector_width(width: f32) -> f32 {
    clamp_or_default(
        width,
        PIPELINE_INSPECTOR_WIDTH_MIN,
        PIPELINE_INSPECTOR_WIDTH_MAX,
        PIPELINE_INSPECTOR_WIDTH_MIN,
    )
}

fn clamp_ui_font_size(size: f32) -> f32 {
    clamp_or_default(
        size,
        UI_FONT_SIZE_MIN,
        UI_FONT_SIZE_MAX,
        UI_FONT_SIZE_DEFAULT,
    )
}

/// Clamps `lines` to `TERMINAL_SCROLLBACK_MIN..=TERMINAL_SCROLLBACK_MAX`.
pub fn clamp_terminal_scrollback(lines: usize) -> usize {
    lines.clamp(TERMINAL_SCROLLBACK_MIN, TERMINAL_SCROLLBACK_MAX)
}

fn clamp_terminal_font_size(size: f32) -> f32 {
    clamp_or_default(
        size,
        TERMINAL_FONT_SIZE_MIN,
        TERMINAL_FONT_SIZE_MAX,
        TERMINAL_FONT_SIZE_DEFAULT,
    )
}

fn clamp_or_default(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if !value.is_finite() {
        return default;
    }
    value.clamp(min, max)
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_cli_agent_survives_roundtrip_and_invalid_saved_choices() {
        use crate::agent::AgentKind;
        let mut settings: super::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.default_cli_agent(), AgentKind::Codex);
        for agent in crate::agent::launch::AGENTS {
            settings.set_default_cli_agent(agent).unwrap();
            let json = serde_json::to_string(&settings).unwrap();
            assert_eq!(
                serde_json::from_str::<super::Settings>(&json)
                    .unwrap()
                    .default_cli_agent(),
                agent
            );
        }
        for value in ["\"FutureAgent\"", "\"Aider\"", "null", "42"] {
            let json = format!("{{\"default_cli_agent\":{value},\"git_panel_open\":false}}");
            let settings: super::Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(settings.default_cli_agent(), AgentKind::Codex);
            assert!(!settings.git_panel_open);
        }
        assert!(settings.set_default_cli_agent(AgentKind::Aider).is_err());
    }
    use super::*;

    #[test]
    fn scrollback_is_the_default_for_older_settings_and_stays_within_bounds() {
        // As 1.0.88 wrote it: the field is absent.
        let mut settings: Settings =
            serde_json::from_str(r#"{"terminal_font_size":14.0}"#).expect("valid json");
        assert_eq!(settings.terminal_scrollback(), TERMINAL_SCROLLBACK_DEFAULT);
        for (saved, expected) in [
            (0, TERMINAL_SCROLLBACK_MIN),
            (usize::MAX, TERMINAL_SCROLLBACK_MAX),
        ] {
            let json = format!(r#"{{"terminal_scrollback":{saved}}}"#);
            let edited: Settings = serde_json::from_str(&json).expect("valid json");
            assert_eq!(edited.terminal_scrollback(), expected);
        }
        settings.set_terminal_scrollback(25_000);
        let json = serde_json::to_string(&settings).expect("serializable");
        let read: Settings = serde_json::from_str(&json).expect("valid json");
        assert_eq!(read.terminal_scrollback(), 25_000);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"theme":"dark"}"#).expect("valid json");
        assert_eq!(settings.sidebar_width(), SIDEBAR_WIDTH_DEFAULT);
        assert_eq!(settings.ui_font_size(), UI_FONT_SIZE_DEFAULT);
        assert_eq!(settings.terminal_font_size(), TERMINAL_FONT_SIZE_DEFAULT);
        assert!(settings.keybindings().is_empty());
        assert_eq!(settings.git_panel_width(), 360.);
        assert!(settings.git_panel_open);
        assert!(!settings.diff_split);
    }

    #[test]
    fn pipeline_inspector_width_defaults_narrow_round_trips_and_stays_in_range() {
        // A settings object as 1.0.39 wrote it: the field is absent.
        let mut settings: Settings =
            serde_json::from_str(r#"{"git_panel_width":400.0}"#).expect("valid json");
        assert_eq!(
            settings.pipeline_inspector_width(),
            PIPELINE_INSPECTOR_WIDTH_MIN
        );
        settings.set_pipeline_inspector_width(28.5);
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert_eq!(reloaded.pipeline_inspector_width(), 28.5);
        for (hand_edited, shown) in [
            ("-4.0", PIPELINE_INSPECTOR_WIDTH_MIN),
            ("1e9", PIPELINE_INSPECTOR_WIDTH_MAX),
        ] {
            let json = format!(r#"{{"pipeline_inspector_width":{hand_edited}}}"#);
            let settings: Settings = serde_json::from_str(&json).expect("valid json");
            assert_eq!(settings.pipeline_inspector_width(), shown);
        }
        assert_eq!(
            clamp_pipeline_inspector_width(f32::NAN),
            PIPELINE_INSPECTOR_WIDTH_MIN
        );
    }

    #[test]
    fn close_confirmation_defaults_on_and_round_trips() {
        let settings: Settings = serde_json::from_str("{}").expect("valid json");
        assert!(settings.confirm_close_running_agent);
        let settings: Settings =
            serde_json::from_str(r#"{"confirm_close_running_agent":false}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(!reloaded.confirm_close_running_agent);
    }

    #[test]
    fn terminals_end_with_hive_until_the_user_asks_otherwise() {
        // A settings object as 1.0.88 wrote it: the field is absent.
        let saved = r#"{"theme":"dark","option_as_meta":true}"#;
        let settings: Settings = serde_json::from_str(saved).expect("valid json");
        assert!(!settings.keep_terminals_running);
        let settings: Settings =
            serde_json::from_str(r#"{"keep_terminals_running":true}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(reloaded.keep_terminals_running);
    }

    #[test]
    fn option_as_meta_is_off_for_settings_saved_before_it_existed_and_round_trips() {
        // A settings object as 1.0.31 wrote it: the field is absent.
        let saved =
            r#"{"theme":"dark","confirm_close_running_agent":true,"terminal_font_size":13.0}"#;
        let settings: Settings = serde_json::from_str(saved).expect("valid json");
        assert!(!settings.option_as_meta, "Option composes characters");
        let settings: Settings =
            serde_json::from_str(r#"{"option_as_meta":true}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(reloaded.option_as_meta);
    }

    #[test]
    fn agent_notifications_default_on_and_round_trip() {
        let settings: Settings = serde_json::from_str("{}").expect("valid json");
        assert!(settings.agent_notifications);
        let settings: Settings =
            serde_json::from_str(r#"{"agent_notifications":false}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(!reloaded.agent_notifications);
    }

    #[test]
    fn agent_sound_is_off_for_older_state_and_round_trips() {
        let settings: Settings = serde_json::from_str("{}").expect("valid json");
        assert!(!settings.agent_sound);
        let settings: Settings =
            serde_json::from_str(r#"{"agent_sound":true}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(reloaded.agent_sound);
    }

    #[test]
    fn background_fetch_defaults_on_for_older_state_and_round_trips() {
        let settings: Settings = serde_json::from_str("{}").expect("valid json");
        assert!(settings.background_fetch);
        let settings: Settings =
            serde_json::from_str(r#"{"background_fetch":false}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(!reloaded.background_fetch);
    }

    #[test]
    fn keep_awake_defaults_on_and_round_trips() {
        let settings: Settings = serde_json::from_str("{}").expect("valid json");
        assert!(settings.keep_awake_while_agents_work);
        let settings: Settings =
            serde_json::from_str(r#"{"keep_awake_while_agents_work":false}"#).expect("valid json");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert!(!reloaded.keep_awake_while_agents_work);
    }

    #[test]
    fn git_preferences_round_trip_and_clamp() {
        let mut settings: Settings = serde_json::from_str(
            r#"{"git_panel_width":9000,"git_panel_open":false,"diff_split":true}"#,
        )
        .unwrap();
        assert_eq!(settings.git_panel_width(), 600.);
        settings.set_git_panel_width(1.);
        assert_eq!(settings.git_panel_width(), 280.);
        settings.set_git_panel_width(f32::NAN);
        let loaded: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(loaded.git_panel_width(), 360.);
        assert!(!loaded.git_panel_open);
        assert!(loaded.diff_split);
    }

    #[test]
    fn hand_edited_sidebar_width_is_clamped() {
        let settings: Settings =
            serde_json::from_str(r#"{"sidebar_width":5}"#).expect("valid json");
        assert_eq!(settings.sidebar_width(), SIDEBAR_WIDTH_MIN);
        let settings: Settings =
            serde_json::from_str(r#"{"sidebar_width":9000}"#).expect("valid json");
        assert_eq!(settings.sidebar_width(), SIDEBAR_WIDTH_MAX);
    }

    #[test]
    fn hand_edited_font_sizes_are_clamped() {
        let settings: Settings =
            serde_json::from_str(r#"{"ui_font_size":2,"terminal_font_size":200}"#)
                .expect("valid json");
        assert_eq!(settings.ui_font_size(), UI_FONT_SIZE_MIN);
        assert_eq!(settings.terminal_font_size(), TERMINAL_FONT_SIZE_MAX);
    }

    #[test]
    fn non_finite_values_fall_back_to_defaults() {
        assert_eq!(clamp_sidebar_width(f32::NAN), SIDEBAR_WIDTH_DEFAULT);
        assert_eq!(clamp_sidebar_width(f32::INFINITY), SIDEBAR_WIDTH_DEFAULT);
        let mut settings = Settings::default();
        settings.set_ui_font_size(f32::NAN);
        settings.set_terminal_font_size(f32::NEG_INFINITY);
        assert_eq!(settings.ui_font_size(), UI_FONT_SIZE_DEFAULT);
        assert_eq!(settings.terminal_font_size(), TERMINAL_FONT_SIZE_DEFAULT);
    }

    #[test]
    fn appearance_choices_default_round_trip_and_tolerate_bad_values() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.ui_font_family(), None);
        assert_eq!(settings.code_font_family(), None);
        assert_eq!(settings.scrollbars, Scrollbars::System);

        let mut settings = Settings::default();
        settings.set_ui_font_family(Some(" Inter "));
        settings.set_code_font_family(Some("JetBrains Mono"));
        settings.scrollbars = Scrollbars::Always;
        let loaded: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(loaded.ui_font_family(), Some("Inter"));
        assert_eq!(loaded.code_font_family(), Some("JetBrains Mono"));
        assert_eq!(loaded.scrollbars, Scrollbars::Always);

        let loaded: Settings = serde_json::from_str(
            r#"{"ui_font_family":"   ","code_font_family":42,"scrollbars":"sometimes","theme":"dark"}"#,
        )
        .unwrap();
        assert_eq!(loaded.ui_font_family(), None);
        assert_eq!(loaded.code_font_family(), None);
        assert_eq!(loaded.scrollbars, Scrollbars::System);
        assert_eq!(loaded.theme, ThemeChoice::Dark);

        settings.set_code_font_family(None);
        settings.set_ui_font_family(Some(""));
        assert_eq!(settings.code_font_family(), None);
        assert_eq!(settings.ui_font_family(), None);
    }

    #[test]
    fn dictation_defaults_to_local_and_round_trips() {
        use crate::llm::Provider;
        // A settings object as 1.0.33 wrote it: the field is absent.
        let mut settings: Settings =
            serde_json::from_str(r#"{"theme":"dark","commit_message":{}}"#).expect("valid json");
        assert_eq!(settings.dictation, crate::dictation::Recipe::default());
        assert!(!settings.dictation.is_configured());
        assert_eq!(
            settings.dictation.prompt(),
            crate::dictation::DEFAULT_PROMPT
        );

        assert!(!settings.dictation.formatting_enabled());
        settings.dictation.set_provider(Some(Provider::OpenAi));
        settings.dictation.set_model(Some("text-model".into()));
        settings.dictation.set_formatting_enabled(true);
        settings
            .dictation
            .set_prompt("Transcribe.".into())
            .expect("a valid prompt");
        let saved = serde_json::to_string(&settings).expect("serializable");
        let reloaded: Settings = serde_json::from_str(&saved).expect("valid json");
        assert_eq!(reloaded.dictation, settings.dictation);
        assert!(reloaded.dictation.is_configured());

        // A provider this build cannot use costs the selection, not the other settings.
        let foreign = saved.replace(r#""provider":"open-ai""#, r#""provider":"future-ai""#);
        assert_ne!(foreign, saved);
        let reloaded: Settings = serde_json::from_str(&foreign).expect("valid json");
        assert_eq!(reloaded.dictation.provider(), None);
        assert_eq!(reloaded.dictation.prompt(), "Transcribe.");
        assert_eq!(reloaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn an_unreadable_dictation_shortcut_costs_only_itself() {
        let value = serde_json::json!({
            "theme": "dark",
            "global_dictation": { "shortcut": 7, "paste": false },
        });
        let mut lost = Vec::new();
        let settings: Settings = crate::state::lenient::fields("settings", Some(value), &mut lost);
        // It falls back to its default: Control held alone.
        assert_eq!(settings.global_dictation.shortcut(), Some("function"));
        assert!(!settings.global_dictation.paste);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(lost, ["settings.global_dictation.shortcut"]);
    }

    #[test]
    fn keybindings_round_trip_and_reset() {
        let mut settings = Settings::default();
        settings.set_keybinding("workspace::NewTerminal", "cmd-shift-t");
        let json = serde_json::to_string(&settings).expect("serializable");
        let mut loaded: Settings = serde_json::from_str(&json).expect("valid json");
        assert_eq!(
            loaded.keybinding("workspace::NewTerminal"),
            Some("cmd-shift-t")
        );
        assert!(loaded.reset_keybinding("workspace::NewTerminal"));
        assert!(!loaded.reset_keybinding("workspace::NewTerminal"));
        assert_eq!(loaded.keybinding("workspace::NewTerminal"), None);
    }
}

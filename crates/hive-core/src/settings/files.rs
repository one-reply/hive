use serde::{Deserialize, Serialize};

/// File-type icon treatment; unknown future values use colored icons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIcons {
    /// Theme foreground for every icon.
    Monochrome,
    /// Hide file and folder icons, retaining disclosure controls.
    Off,
    /// Language colors for files and named folders.
    #[default]
    #[serde(other)]
    Colored,
}

/// Vertical spacing of file rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileDensity {
    /// More space between adjacent rows.
    Comfortable,
    /// Compact desktop rows.
    #[default]
    #[serde(other)]
    Compact,
}

/// Files font size before the user changes it, in logical pixels.
pub const FILES_FONT_SIZE_DEFAULT: f32 = 14.;
/// Smallest Files font size, in logical pixels at the default UI scale.
pub const FILES_FONT_SIZE_MIN: f32 = 11.;
/// Largest Files font size, in logical pixels at the default UI scale.
pub const FILES_FONT_SIZE_MAX: f32 = 20.;
/// Font size the row heights are designed at; rows scale relative to it.
const ROW_REFERENCE_FONT_SIZE: f32 = 13.;

/// Global Files preferences. Sizes are at the default 16px UI scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesSettings {
    /// File-type icon visibility and coloring.
    pub icons: FileIcons,
    /// Vertical row spacing.
    pub density: FileDensity,
    /// Show index/worktree status and changed-folder indicators.
    pub git_decorations: bool,
    /// Reveal the active editor without moving keyboard focus.
    pub auto_reveal: bool,
    /// Include dotfiles and dot-directories, excluding Git internals.
    pub show_hidden: bool,
    /// Include ignored paths, rendered with subdued labels.
    pub show_ignored: bool,
    /// Glob patterns kept out of name and content search, read by
    /// `files::exclusions::Exclusions`. The tree still shows the paths they match.
    #[serde(deserialize_with = "crate::state::lenient::elements")]
    pub search_exclude: Vec<String>,
    /// Also search Git-ignored files of local worktrees, except the excluded ones.
    pub search_ignored: bool,
    /// Save a dirty editor buffer when keyboard focus leaves it, and on close
    /// instead of asking.
    pub save_on_focus_change: bool,
    /// Suggest names from the open file and import paths while typing in the editor.
    pub code_completion: bool,
    /// Show who last changed the line under the editor caret.
    pub inline_blame: bool,
    /// Keep up to two enclosing declarations visible while scrolling source code.
    pub sticky_scroll: bool,
    /// Show the open file's path and the symbol under the caret above the editor.
    pub breadcrumbs: bool,
    /// Wrap lines longer than the editor is wide instead of scrolling sideways.
    pub soft_wrap: bool,
    /// Start language servers and formatters for open files. They run programs the
    /// worktree controls (`node_modules/.bin`, build scripts, proc macros), so turning
    /// this off is the only way to open untrusted code without executing any of it.
    pub language_tools: bool,
    /// Look up newer releases and known advisories for the dependencies of an open
    /// `package.json` and show them after each entry. Off, no registry client runs.
    pub package_versions: bool,
    font_size: f32,
}

impl Default for FilesSettings {
    fn default() -> Self {
        Self {
            icons: FileIcons::Colored,
            density: FileDensity::Compact,
            git_decorations: true,
            auto_reveal: true,
            show_hidden: true,
            show_ignored: true,
            search_exclude: vec!["node_modules".to_owned()],
            search_ignored: false,
            save_on_focus_change: true,
            code_completion: true,
            inline_blame: true,
            sticky_scroll: true,
            breadcrumbs: false,
            soft_wrap: true,
            language_tools: true,
            package_versions: true,
            font_size: FILES_FONT_SIZE_DEFAULT,
        }
    }
}

impl FilesSettings {
    /// Font size clamped to `FILES_FONT_SIZE_MIN..=FILES_FONT_SIZE_MAX` logical pixels at the
    /// default UI scale.
    pub fn font_size(&self) -> f32 {
        super::clamp_or_default(
            self.font_size,
            FILES_FONT_SIZE_MIN,
            FILES_FONT_SIZE_MAX,
            FILES_FONT_SIZE_DEFAULT,
        )
    }

    /// Store a finite, bounded font size.
    pub fn set_font_size(&mut self, size: f32) {
        self.font_size = super::clamp_or_default(
            size,
            FILES_FONT_SIZE_MIN,
            FILES_FONT_SIZE_MAX,
            FILES_FONT_SIZE_DEFAULT,
        );
    }

    /// The file tree's preferences back to their defaults; the editor's stay as they are.
    pub fn reset_tree(&mut self) {
        let defaults = Self::default();
        self.icons = defaults.icons;
        self.density = defaults.density;
        self.font_size = defaults.font_size;
        self.git_decorations = defaults.git_decorations;
        self.auto_reveal = defaults.auto_reveal;
        self.show_hidden = defaults.show_hidden;
        self.show_ignored = defaults.show_ignored;
        self.search_exclude = defaults.search_exclude;
        self.search_ignored = defaults.search_ignored;
    }

    /// The editor's preferences back to their defaults; the file tree's stay as they are.
    pub fn reset_editor(&mut self) {
        let defaults = Self::default();
        self.save_on_focus_change = defaults.save_on_focus_change;
        self.code_completion = defaults.code_completion;
        self.inline_blame = defaults.inline_blame;
        self.sticky_scroll = defaults.sticky_scroll;
        self.breadcrumbs = defaults.breadcrumbs;
        self.soft_wrap = defaults.soft_wrap;
        self.language_tools = defaults.language_tools;
        self.package_versions = defaults.package_versions;
    }

    /// Whether every file tree preference is at its default.
    pub fn is_tree_default(&self) -> bool {
        let mut reset = self.clone();
        reset.reset_tree();
        reset == *self
    }

    /// Whether every editor preference is at its default.
    pub fn is_editor_default(&self) -> bool {
        let mut reset = self.clone();
        reset.reset_editor();
        reset == *self
    }

    /// Row height scaled proportionally to the Files font size.
    pub fn row_height(&self) -> f32 {
        let base = match self.density {
            FileDensity::Compact => 22.,
            FileDensity::Comfortable => 26.,
        };
        base * self.font_size() / ROW_REFERENCE_FONT_SIZE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every preference away from its default. A literal without `..`, so a new field does
    /// not compile here until it is given a value, and then fails the tests below until it
    /// joins the tree's or the editor's group.
    fn nothing_default() -> FilesSettings {
        FilesSettings {
            icons: FileIcons::Off,
            density: FileDensity::Comfortable,
            git_decorations: false,
            auto_reveal: false,
            show_hidden: false,
            show_ignored: false,
            search_exclude: vec!["dist".to_owned()],
            search_ignored: true,
            save_on_focus_change: false,
            code_completion: false,
            inline_blame: false,
            sticky_scroll: false,
            breadcrumbs: true,
            soft_wrap: false,
            language_tools: false,
            package_versions: false,
            font_size: 18.,
        }
    }

    #[test]
    fn resetting_the_tree_keeps_the_editor_preferences() {
        let mut settings = nothing_default();
        settings.reset_tree();
        assert!(settings.is_tree_default());
        assert!(!settings.is_editor_default());
        assert!(!settings.language_tools && !settings.inline_blame);
    }

    #[test]
    fn resetting_the_editor_keeps_the_tree_preferences() {
        let mut settings = nothing_default();
        settings.reset_editor();
        assert!(settings.is_editor_default());
        assert!(!settings.is_tree_default());
        assert_eq!(settings.icons, FileIcons::Off);
        assert_eq!(settings.font_size(), 18.);
    }

    #[test]
    fn the_tree_and_the_editor_groups_cover_every_preference() {
        let mut settings = nothing_default();
        assert!(!settings.is_tree_default() && !settings.is_editor_default());
        settings.reset_tree();
        settings.reset_editor();
        assert_eq!(settings, FilesSettings::default());
        assert!(FilesSettings::default().is_tree_default());
        assert!(FilesSettings::default().is_editor_default());
    }

    #[test]
    fn search_exclusions_default_to_node_modules_and_keep_an_emptied_list() {
        let old: FilesSettings = serde_json::from_str(r#"{"show_hidden":false}"#).unwrap();
        assert_eq!(old.search_exclude, ["node_modules"]);
        assert!(
            !old.search_ignored,
            "older settings keep ignored files out of search"
        );
        let emptied: FilesSettings = serde_json::from_str(r#"{"search_exclude":[]}"#).unwrap();
        let saved = serde_json::to_string(&emptied).unwrap();
        let reloaded: FilesSettings = serde_json::from_str(&saved).unwrap();
        assert!(reloaded.search_exclude.is_empty());
        let mixed: FilesSettings =
            serde_json::from_str(r#"{"search_exclude":["dist",7,null,"*.min.js"]}"#).unwrap();
        assert_eq!(mixed.search_exclude, ["dist", "*.min.js"]);
    }

    #[test]
    fn old_settings_and_future_enum_values_keep_defaults() {
        let old: crate::settings::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.files, FilesSettings::default());
        let future: FilesSettings = serde_json::from_str(
            r#"{"icons":"future","density":"future","font_size":100,"show_hidden":false}"#,
        )
        .unwrap();
        assert_eq!(future.icons, FileIcons::Colored);
        assert_eq!(future.density, FileDensity::Compact);
        assert_eq!(future.font_size(), 20.);
        assert!(!future.show_hidden);
        assert!(future.save_on_focus_change);
        assert!(
            future.code_completion,
            "settings saved before completion turn it on"
        );
        assert!(
            future.inline_blame,
            "settings saved before blame turn it on"
        );
        let opted_out: FilesSettings =
            serde_json::from_str(r#"{"save_on_focus_change":false,"code_completion":false}"#)
                .unwrap();
        assert!(!opted_out.save_on_focus_change);
        assert!(!opted_out.code_completion);
        let no_blame: FilesSettings = serde_json::from_str(r#"{"inline_blame":false}"#).unwrap();
        assert!(!no_blame.inline_blame);
        assert!(future.sticky_scroll);
        let no_sticky: FilesSettings =
            serde_json::from_str(r#"{"sticky_scroll":false,"future":true}"#).unwrap();
        assert!(!no_sticky.sticky_scroll);
        assert!(
            !serde_json::from_str::<FilesSettings>(&serde_json::to_string(&no_sticky).unwrap())
                .unwrap()
                .sticky_scroll
        );
        assert!(
            future.language_tools,
            "settings saved before the switch keep starting language tools"
        );
        assert!(
            future.package_versions,
            "settings saved before the switch keep showing versions"
        );
        let hidden: FilesSettings = serde_json::from_str(r#"{"package_versions":false}"#).unwrap();
        assert!(
            !serde_json::from_str::<FilesSettings>(&serde_json::to_string(&hidden).unwrap())
                .unwrap()
                .package_versions
        );
        assert!(
            !future.breadcrumbs,
            "settings saved before the switch keep the editor without breadcrumbs"
        );
        let crumbs: FilesSettings = serde_json::from_str(r#"{"breadcrumbs":true}"#).unwrap();
        assert!(
            serde_json::from_str::<FilesSettings>(&serde_json::to_string(&crumbs).unwrap())
                .unwrap()
                .breadcrumbs
        );
        assert!(
            future.soft_wrap,
            "settings saved before the switch keep wrapping long lines, as the editor did"
        );
        let unwrapped: FilesSettings = serde_json::from_str(r#"{"soft_wrap":false}"#).unwrap();
        assert!(
            !serde_json::from_str::<FilesSettings>(&serde_json::to_string(&unwrapped).unwrap())
                .unwrap()
                .soft_wrap
        );
        let no_tools: FilesSettings = serde_json::from_str(r#"{"language_tools":false}"#).unwrap();
        assert!(!no_tools.language_tools);
        assert!(
            !serde_json::from_str::<FilesSettings>(&serde_json::to_string(&no_tools).unwrap())
                .unwrap()
                .language_tools
        );
        let mut settings = FilesSettings::default();
        settings.set_font_size(f32::NAN);
        assert_eq!(settings.font_size(), FILES_FONT_SIZE_DEFAULT);
        settings.set_font_size(0.);
        assert_eq!(settings.font_size(), 11.);
    }
}

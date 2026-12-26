//! Hive's own shortcuts: their defaults, the user's reassignments from `Settings`, and
//! installing both into GPUI's keymap. Bindings of other layers (inputs, terminal) are kept.

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use gpui_kit::*;
use hive_core::dictation::{Global, GlobalKey};
use hive_core::settings::Settings;

use crate::app::AppState;
use crate::terminal::panel::{
    ClosePane, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, RenamePane, RenameTab,
    ResizePaneDown, ResizePaneLeft, ResizePaneRight, ResizePaneUp, SplitDown, SplitRight,
    SwapPaneDown, SwapPaneLeft, SwapPaneRight, SwapPaneUp, ToggleZoom,
};
use crate::terminal::view::{Copy, Find, Paste};
use crate::ui::app_menu::{self, AddProject, CloseWindow, ToggleFullScreen};
use crate::ui::code_reference::CopyCodeReference;
use crate::ui::editor_panel::{
    CloseFile, EDITOR_PANEL_CONTEXT, GoToSymbol, OpenFileSearch, SaveFile, SearchInFiles,
};
use crate::ui::files_panel::{
    CancelFileEdit, CopyFiles, DeleteSelectedFile, ExtendFileSelectionDown, ExtendFileSelectionUp,
    OpenSelectedFile, PasteFiles, RenameSelectedFile,
};
use crate::ui::git_panel::{
    CommitChanges, CreatePullRequest, Fetch, PopStash, Pull, Push, StageAll, StashChanges,
    SwitchBranch, WriteCommitMessage,
};
use crate::ui::settings::OpenSettings;
use crate::ui::workspace::{
    GoToLastTab, GoToTab1, GoToTab2, GoToTab3, GoToTab4, GoToTab5, GoToTab6, GoToTab7, GoToTab8,
    NewTerminal, NextTab, NextWaiting, OpenHistory, PreviousTab, QuickSwitch, ShowAttention,
    ShowFilesPanel, ShowGitPanel, ToggleGitPanel, TogglePipelines, ToggleSidebar,
};

/// Key context of window-wide shortcuts: the main window's root.
pub(crate) const CONTEXT: &str = "Workspace";
// Match the input dispatch node too, where Textarea binds its own Cmd-Enter.
pub(crate) const COMMIT_CONTEXT: &str = "(SourceControl > Input) || SourceControl";
/// Key context of a file's tab (an editor, a diff or a conflict resolver), which "Close file"
/// closes.
pub(crate) const FILE_TAB_CONTEXT: &str = "EditorPanel || DiffPanel || ConflictPanel";
/// Key context of a focused code editor, gpui-component's `Input mode=editor`.
pub(crate) const CODE_EDITOR_CONTEXT: &str = "Input && mode == editor";
/// The editable file panel's input, narrower than unrelated code inputs in dialogs.
pub(crate) const FILE_EDITOR_INPUT_CONTEXT: &str = "EditorPanel > (Input && mode == editor)";
/// Key context of the Files tree while no file name is being edited.
pub(crate) const FILES_TREE_CONTEXT: &str = "(FilesPanel > Tree) && !Input";
/// Match the input dispatch node too, where gpui-base binds ⌘⇧F to the editor's Replace.
pub(crate) const SEARCH_IN_FILES_CONTEXT: &str = "Workspace || (Workspace > Input)";
/// Key context of the focused content search results.
pub(crate) const CONTENT_RESULTS_CONTEXT: &str = "ContentResults";
/// Key context of pane shortcuts: a focused terminal tab.
pub(crate) const TERMINAL_CONTEXT: &str = "TerminalPanel";
/// Key context of a focused terminal pane's own shortcuts.
pub(crate) const TERMINAL_VIEW_CONTEXT: &str = "Terminal";

/// The group a shortcut is listed under on the Shortcuts page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Workspace,
    Terminal,
    SourceControl,
    Files,
}

impl Category {
    /// Every category, in the order the Shortcuts page shows them.
    pub const ALL: [Category; 4] = [
        Category::Workspace,
        Category::Terminal,
        Category::SourceControl,
        Category::Files,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Workspace => "Workspace",
            Category::Terminal => "Terminal",
            Category::SourceControl => "Source control",
            Category::Files => "Files",
        }
    }
}

/// A part of the window a shortcut is confined to. Focus is in one of them at a time, so
/// shortcuts of different areas can share keys: ⌘W closes a file or a pane, ⌘↓ opens the
/// selected file or moves to the pane below.
#[derive(PartialEq, Eq)]
enum FocusArea {
    FileTab,
    Terminal,
    FilesTree,
}

fn focus_area(context: &str) -> Option<FocusArea> {
    match context {
        "EditorPanel" | FILE_TAB_CONTEXT | FILE_EDITOR_INPUT_CONTEXT => Some(FocusArea::FileTab),
        TERMINAL_CONTEXT | TERMINAL_VIEW_CONTEXT => Some(FocusArea::Terminal),
        FILES_TREE_CONTEXT => Some(FocusArea::FilesTree),
        _ => None,
    }
}

/// An action the user can reassign.
pub(crate) struct Shortcut {
    pub label: &'static str,
    /// Empty for a command that has no keys until the user assigns some; the palette and
    /// Settings → Shortcuts still list it.
    pub default: &'static str,
    pub category: Category,
    /// Where the binding applies; narrower than `CONTEXT` when a wider one would steal keys.
    pub context: &'static str,
    action: fn() -> Box<dyn Action>,
}

impl Shortcut {
    pub fn action(&self) -> Box<dyn Action> {
        (self.action)()
    }

    /// Stable name (`"workspace::NewTerminal"`), the key under which `Settings` stores it.
    pub fn name(&self) -> &'static str {
        self.action().name()
    }

    /// The keystrokes in effect: the user's, or the default.
    pub fn keystrokes<'a>(&self, settings: &'a Settings) -> &'a str {
        settings.keybinding(self.name()).unwrap_or(self.default)
    }
}

const fn workspace_shortcut(
    label: &'static str,
    default: &'static str,
    context: &'static str,
    action: fn() -> Box<dyn Action>,
) -> Shortcut {
    Shortcut {
        label,
        default,
        category: Category::Workspace,
        context,
        action,
    }
}

/// A Git command for the whole window, without default keys: Git takes none from the editor
/// or the terminal unless the user assigns them.
const fn git_command(label: &'static str, action: fn() -> Box<dyn Action>) -> Shortcut {
    Shortcut {
        label,
        default: "",
        category: Category::SourceControl,
        context: CONTEXT,
        action,
    }
}

pub(crate) static SHORTCUTS: &[Shortcut] = &[
    workspace_shortcut("Command palette", "cmd-shift-p", CONTEXT, || {
        Box::new(crate::ui::workspace::ShowCommands)
    }),
    workspace_shortcut(
        "Select next occurrence",
        "cmd-d",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::SelectNextOccurrence),
    ),
    workspace_shortcut("Toggle comment", "cmd-/", FILE_EDITOR_INPUT_CONTEXT, || {
        Box::new(crate::ui::editor_panel::ToggleComment)
    }),
    workspace_shortcut("Move lines up", "alt-up", FILE_EDITOR_INPUT_CONTEXT, || {
        Box::new(crate::ui::editor_panel::MoveLinesUp)
    }),
    workspace_shortcut(
        "Move lines down",
        "alt-down",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::MoveLinesDown),
    ),
    workspace_shortcut(
        "Duplicate lines up",
        "alt-shift-up",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::DuplicateLinesUp),
    ),
    workspace_shortcut(
        "Duplicate lines down",
        "alt-shift-down",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::DuplicateLinesDown),
    ),
    workspace_shortcut(
        "Uppercase selection",
        "cmd-shift-u",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::UppercaseSelection),
    ),
    workspace_shortcut(
        "Lowercase selection",
        "cmd-u",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::LowercaseSelection),
    ),
    workspace_shortcut(
        "Add cursor above",
        "cmd-alt-up",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(gpui_kit::base::input::AddCursorAbove),
    ),
    workspace_shortcut(
        "Add cursor below",
        "cmd-alt-down",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(gpui_kit::base::input::AddCursorBelow),
    ),
    workspace_shortcut(
        "Go to line and column",
        "ctrl-g",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::GoToLine),
    ),
    workspace_shortcut("Go to definition", "f12", FILE_EDITOR_INPUT_CONTEXT, || {
        Box::new(gpui_kit::component::input::GoToDefinition)
    }),
    workspace_shortcut("Switch recent tab", "ctrl-tab", CONTEXT, || {
        Box::new(crate::ui::editor_panel::SwitchRecentTab)
    }),
    Shortcut {
        label: "Next tab",
        default: "cmd-}",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(NextTab),
    },
    Shortcut {
        label: "Previous tab",
        default: "cmd-{",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(PreviousTab),
    },
    Shortcut {
        label: "Go to tab 1",
        default: "cmd-1",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab1),
    },
    Shortcut {
        label: "Go to tab 2",
        default: "cmd-2",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab2),
    },
    Shortcut {
        label: "Go to tab 3",
        default: "cmd-3",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab3),
    },
    Shortcut {
        label: "Go to tab 4",
        default: "cmd-4",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab4),
    },
    Shortcut {
        label: "Go to tab 5",
        default: "cmd-5",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab5),
    },
    Shortcut {
        label: "Go to tab 6",
        default: "cmd-6",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab6),
    },
    Shortcut {
        label: "Go to tab 7",
        default: "cmd-7",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab7),
    },
    Shortcut {
        label: "Go to tab 8",
        default: "cmd-8",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToTab8),
    },
    Shortcut {
        label: "Go to last tab",
        default: "cmd-9",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(GoToLastTab),
    },
    workspace_shortcut("Reopen closed file", "cmd-shift-t", CONTEXT, || {
        Box::new(crate::ui::editor_panel::ReopenClosedFile)
    }),
    workspace_shortcut(
        "Go to last edit",
        "ctrl-alt--",
        EDITOR_PANEL_CONTEXT,
        || Box::new(crate::ui::editor_panel::LastEditLocation),
    ),
    workspace_shortcut("Rename symbol", "f2", FILE_EDITOR_INPUT_CONTEXT, || {
        Box::new(crate::ui::editor_panel::RenameSymbol)
    }),
    workspace_shortcut("Search worktree symbols", "cmd-alt-o", CONTEXT, || {
        Box::new(crate::ui::editor_panel::WorkspaceSymbols)
    }),
    workspace_shortcut("Next changed block", "alt-f5", EDITOR_PANEL_CONTEXT, || {
        Box::new(crate::ui::editor_panel::NextChange)
    }),
    workspace_shortcut(
        "Previous changed block",
        "alt-shift-f5",
        EDITOR_PANEL_CONTEXT,
        || Box::new(crate::ui::editor_panel::PreviousChange),
    ),
    workspace_shortcut("Show changed block", "alt-f3", EDITOR_PANEL_CONTEXT, || {
        Box::new(crate::ui::editor_panel::ShowChange)
    }),
    workspace_shortcut(
        "Revert changed block",
        "cmd-alt-z",
        EDITOR_PANEL_CONTEXT,
        || Box::new(crate::ui::editor_panel::RevertChange),
    ),
    workspace_shortcut("Next diagnostic", "f8", FILE_EDITOR_INPUT_CONTEXT, || {
        Box::new(crate::ui::editor_panel::NextDiagnostic)
    }),
    workspace_shortcut(
        "Previous diagnostic",
        "shift-f8",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::PreviousDiagnostic),
    ),
    workspace_shortcut(
        "Show signature",
        "cmd-shift-space",
        FILE_EDITOR_INPUT_CONTEXT,
        || Box::new(crate::ui::editor_panel::ShowSignature),
    ),
    workspace_shortcut("Quick fix", "cmd-.", FILE_EDITOR_INPUT_CONTEXT, || {
        Box::new(gpui_kit::base::input::ToggleCodeActions)
    }),
    Shortcut {
        label: "Find references",
        default: "shift-f12",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(crate::ui::editor_panel::FindReferences),
    },
    Shortcut {
        label: "Show problems",
        default: "cmd-shift-m",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(crate::ui::editor_panel::ShowProblems),
    },
    Shortcut {
        label: "Go to type definition",
        default: "cmd-shift-f12",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(crate::ui::editor_panel::GoToTypeDefinition),
    },
    Shortcut {
        label: "Go to implementations",
        default: "cmd-f12",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(crate::ui::editor_panel::GoToImplementation),
    },
    Shortcut {
        label: "Peek definition",
        default: "alt-f12",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(crate::ui::editor_panel::PeekDefinition),
    },
    Shortcut {
        label: "Package versions",
        default: "cmd-alt-v",
        category: Category::Workspace,
        context: "PackageManifest",
        action: || Box::new(crate::ui::editor_panel::TogglePackageVersions),
    },
    Shortcut {
        label: "Format document",
        default: "alt-shift-f",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(crate::ui::editor_panel::FormatDocument),
    },
    Shortcut {
        label: "Navigate back",
        default: "ctrl--",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(crate::ui::editor_panel::NavigateBack),
    },
    Shortcut {
        label: "Navigate forward",
        // macOS reports Shift with a symbol key as the shifted symbol, without the modifier.
        default: "ctrl-_",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(crate::ui::editor_panel::NavigateForward),
    },
    Shortcut {
        label: "Go to symbol",
        default: "cmd-shift-o",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(GoToSymbol),
    },
    Shortcut {
        label: "Open file",
        default: "cmd-p",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(OpenFileSearch),
    },
    Shortcut {
        label: "Search in files",
        default: "cmd-shift-f",
        category: Category::Workspace,
        context: SEARCH_IN_FILES_CONTEXT,
        action: || Box::new(SearchInFiles),
    },
    Shortcut {
        label: "Save file",
        default: "cmd-s",
        category: Category::Workspace,
        context: EDITOR_PANEL_CONTEXT,
        action: || Box::new(SaveFile),
    },
    Shortcut {
        label: "Show suggestions",
        // VS Code's and Zed's key; macOS may keep it for switching input sources.
        default: "ctrl-space",
        category: Category::Workspace,
        context: CODE_EDITOR_CONTEXT,
        action: || Box::new(gpui_kit::component::input::ShowCompletions),
    },
    Shortcut {
        label: "Copy lines for agent",
        default: "cmd-shift-c",
        category: Category::Workspace,
        context: FILE_TAB_CONTEXT,
        action: || Box::new(CopyCodeReference),
    },
    Shortcut {
        label: "Close file",
        default: "cmd-w",
        category: Category::Workspace,
        context: FILE_TAB_CONTEXT,
        action: || Box::new(CloseFile),
    },
    Shortcut {
        label: "New terminal",
        default: "cmd-t",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(NewTerminal),
    },
    Shortcut {
        label: "Toggle pipelines",
        // Deliberately wins over a focused terminal, which then never sees NUL: toggling from
        // a terminal is the common case, and emacs or tmux users can reassign the shortcut.
        default: "ctrl-`",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(TogglePipelines),
    },
    Shortcut {
        label: "Toggle left sidebar",
        default: "cmd-shift-\\",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(ToggleSidebar),
    },
    Shortcut {
        label: "Toggle right sidebar",
        default: "cmd-\\",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(ToggleGitPanel),
    },
    Shortcut {
        label: "Show Git",
        default: "cmd-shift-g",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(ShowGitPanel),
    },
    Shortcut {
        label: "Show Files",
        default: "cmd-shift-e",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(ShowFilesPanel),
    },
    Shortcut {
        label: "Open settings",
        default: "cmd-,",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(OpenSettings),
    },
    Shortcut {
        label: "Add project",
        default: "cmd-o",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(AddProject),
    },
    Shortcut {
        label: "Close window",
        // Not cmd-w: a focused terminal closes its pane with it.
        default: "cmd-shift-w",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(CloseWindow),
    },
    Shortcut {
        label: "Toggle full screen",
        default: "ctrl-cmd-f",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(ToggleFullScreen),
    },
    Shortcut {
        label: "Go to workspace or agent",
        default: "cmd-k",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(QuickSwitch),
    },
    Shortcut {
        label: "Conversation history",
        default: "cmd-shift-h",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(OpenHistory),
    },
    Shortcut {
        label: "Needs attention",
        default: "cmd-shift-a",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(ShowAttention),
    },
    Shortcut {
        label: "Next waiting agent",
        default: "cmd-j",
        category: Category::Workspace,
        context: CONTEXT,
        action: || Box::new(NextWaiting),
    },
    Shortcut {
        label: "Split terminal right",
        default: "cmd-d",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(SplitRight),
    },
    Shortcut {
        label: "Split terminal down",
        default: "cmd-shift-d",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(SplitDown),
    },
    Shortcut {
        label: "Close terminal pane",
        default: "cmd-w",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(ClosePane),
    },
    Shortcut {
        label: "Focus pane on the left",
        default: "cmd-left",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(FocusPaneLeft),
    },
    Shortcut {
        label: "Focus pane on the right",
        default: "cmd-right",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(FocusPaneRight),
    },
    Shortcut {
        label: "Focus pane above",
        default: "cmd-up",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(FocusPaneUp),
    },
    Shortcut {
        label: "Focus pane below",
        default: "cmd-down",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(FocusPaneDown),
    },
    Shortcut {
        label: "Zoom terminal pane",
        default: "cmd-shift-enter",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(ToggleZoom),
    },
    Shortcut {
        label: "Resize pane left",
        default: "ctrl-cmd-left",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(ResizePaneLeft),
    },
    Shortcut {
        label: "Resize pane right",
        default: "ctrl-cmd-right",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(ResizePaneRight),
    },
    Shortcut {
        label: "Resize pane up",
        default: "ctrl-cmd-up",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(ResizePaneUp),
    },
    Shortcut {
        label: "Resize pane down",
        default: "ctrl-cmd-down",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(ResizePaneDown),
    },
    Shortcut {
        label: "Swap pane left",
        default: "cmd-shift-left",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(SwapPaneLeft),
    },
    Shortcut {
        label: "Swap pane right",
        default: "cmd-shift-right",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(SwapPaneRight),
    },
    Shortcut {
        label: "Swap pane up",
        default: "cmd-shift-up",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(SwapPaneUp),
    },
    Shortcut {
        label: "Swap pane down",
        default: "cmd-shift-down",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(SwapPaneDown),
    },
    Shortcut {
        label: "Rename terminal tab",
        default: "",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(RenameTab),
    },
    Shortcut {
        label: "Rename terminal pane",
        default: "",
        category: Category::Terminal,
        context: TERMINAL_CONTEXT,
        action: || Box::new(RenamePane),
    },
    Shortcut {
        label: "Find in terminal",
        default: "cmd-f",
        category: Category::Terminal,
        context: TERMINAL_VIEW_CONTEXT,
        action: || Box::new(Find),
    },
    Shortcut {
        label: "Copy from terminal",
        default: "cmd-c",
        category: Category::Terminal,
        context: TERMINAL_VIEW_CONTEXT,
        action: || Box::new(Copy),
    },
    Shortcut {
        label: "Paste into terminal",
        default: "cmd-v",
        category: Category::Terminal,
        context: TERMINAL_VIEW_CONTEXT,
        action: || Box::new(Paste),
    },
    Shortcut {
        label: "Commit staged changes",
        default: "cmd-enter",
        category: Category::SourceControl,
        context: COMMIT_CONTEXT,
        action: || Box::new(CommitChanges),
    },
    git_command("Git: Switch branch", || Box::new(SwitchBranch)),
    git_command("Git: Fetch", || Box::new(Fetch)),
    git_command("Git: Pull", || Box::new(Pull)),
    git_command("Git: Push", || Box::new(Push)),
    git_command("Git: Stage all changes", || Box::new(StageAll)),
    git_command("Git: Stash changes", || Box::new(StashChanges)),
    git_command("Git: Pop stash", || Box::new(PopStash)),
    git_command("Git: Create pull request", || Box::new(CreatePullRequest)),
    git_command("Git: Write commit message", || Box::new(WriteCommitMessage)),
    Shortcut {
        label: "Open selected file",
        // VS Code's macOS keys: Enter renames the selected entry, Cmd-Down opens it.
        default: "cmd-down",
        category: Category::Files,
        context: FILES_TREE_CONTEXT,
        action: || Box::new(OpenSelectedFile),
    },
    Shortcut {
        label: "Rename file",
        default: "enter",
        category: Category::Files,
        context: FILES_TREE_CONTEXT,
        action: || Box::new(RenameSelectedFile),
    },
    Shortcut {
        label: "Delete file permanently",
        default: "cmd-backspace",
        category: Category::Files,
        context: FILES_TREE_CONTEXT,
        action: || Box::new(DeleteSelectedFile),
    },
    Shortcut {
        label: "Copy files",
        default: "cmd-c",
        category: Category::Files,
        context: FILES_TREE_CONTEXT,
        action: || Box::new(CopyFiles),
    },
    Shortcut {
        label: "Paste files",
        default: "cmd-v",
        category: Category::Files,
        context: FILES_TREE_CONTEXT,
        action: || Box::new(PasteFiles),
    },
    Shortcut {
        label: "Cancel file name edit",
        default: "escape",
        category: Category::Files,
        context: "FileNameEdit > Input",
        action: || Box::new(CancelFileEdit),
    },
];

/// The Shortcuts page's label of `action`, so other screens name it the same way.
pub(crate) fn label(action: &dyn Action) -> Option<&'static str> {
    SHORTCUTS
        .iter()
        .find(|shortcut| shortcut.name() == action.name())
        .map(|shortcut| shortcut.label)
}

/// Installs the shortcuts now and again whenever the user reassigns one.
pub fn init(cx: &mut App) {
    super::diff_view::bind_keys(cx);
    cx.bind_keys(terminal_input_bindings());
    cx.bind_keys([KeyBinding::new(
        "down",
        crate::ui::files_panel::FocusFileResults,
        Some("FileSearch > Input"),
    )]);
    cx.bind_keys(content_results_bindings());
    cx.bind_keys(crate::ui::git_panel::changes_bindings());
    cx.bind_keys(file_selection_bindings());
    cx.bind_keys(crate::ui::workspace::task_key_bindings());
    let store = AppState::get(cx).store.clone();
    let mut installed = store.read(cx).state.settings.keybindings().clone();
    install(cx);
    cx.observe(&store, move |store, cx| {
        let keybindings = store.read(cx).state.settings.keybindings();
        if *keybindings != installed {
            installed = keybindings.clone();
            install(cx);
        }
    })
    .detach();
}

pub(super) fn file_selection_bindings() -> [KeyBinding; 2] {
    let tree = Some(FILES_TREE_CONTEXT);
    [
        KeyBinding::new("shift-up", ExtendFileSelectionUp, tree),
        KeyBinding::new("shift-down", ExtendFileSelectionDown, tree),
    ]
}

/// Arrow keys, Enter and Escape in the content search results, plus a key for the editor's
/// Replace now that ⌘⇧F searches in files (⌥⌘F, as in VS Code).
fn content_results_bindings() -> [KeyBinding; 7] {
    use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
    let results = Some(CONTENT_RESULTS_CONTEXT);
    [
        KeyBinding::new("up", SelectUp, results),
        KeyBinding::new("down", SelectDown, results),
        KeyBinding::new("left", SelectLeft, results),
        KeyBinding::new("right", SelectRight, results),
        KeyBinding::new("enter", Confirm { secondary: false }, results),
        KeyBinding::new("escape", Cancel, results),
        KeyBinding::new(
            "cmd-alt-f",
            gpui_kit::component::input::Replace,
            Some(CODE_EDITOR_CONTEXT),
        ),
    ]
}

fn terminal_input_bindings() -> [KeyBinding; 4] {
    // Bindings run before on_key_down. A focused PTY keeps Tab from Root's focus traversal and
    // ^_ (undo in readline, zle and agent prompts) from the workspace's Navigate back/forward.
    ["tab", "shift-tab", "ctrl--", "ctrl-_"]
        .map(|key| KeyBinding::new(key, NoAction, Some(TERMINAL_VIEW_CONTEXT)))
}

/// Replaces Hive's bindings in the keymap, leaving every other binding in its order.
fn install(cx: &mut App) {
    let ours: HashSet<&str> = SHORTCUTS.iter().map(Shortcut::name).collect();
    let others: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| !ours.contains(binding.action().name()))
        .cloned()
        .collect();
    let settings = &AppState::get(cx).store.read(cx).state.settings;
    let bindings: Vec<KeyBinding> = SHORTCUTS
        .iter()
        .filter_map(|shortcut| {
            let context = KeyBindingContextPredicate::parse(shortcut.context)
                .map(Rc::new)
                .inspect_err(|err| tracing::error!(%err, context = shortcut.context, "invalid shortcut context"))
                .ok();
            load(shortcut, settings, context, cx)
        })
        .collect();
    cx.clear_key_bindings();
    // File-editor actions own remappable keys only inside that editor. Restore the widget's
    // defaults in other inputs after removing its original unscoped copies above.
    use gpui_kit::base::input::{AddCursorAbove, AddCursorBelow, ToggleCodeActions};
    let other_input = Some("Input && !(EditorPanel > (Input && mode == editor))");
    let widget = [
        KeyBinding::new("cmd-alt-up", AddCursorAbove, other_input),
        KeyBinding::new("cmd-alt-down", AddCursorBelow, other_input),
        KeyBinding::new("cmd-.", ToggleCodeActions, other_input),
    ];
    cx.bind_keys(others.into_iter().chain(widget).chain(bindings));
    app_menu::install(cx);
}

/// The user's keystrokes for `shortcut`; a string `state.json` can't parse falls back to the default.
fn load(
    shortcut: &Shortcut,
    settings: &Settings,
    context: Option<Rc<KeyBindingContextPredicate>>,
    cx: &App,
) -> Option<KeyBinding> {
    let bind = |keys: &str| {
        KeyBinding::load(keys, shortcut.action(), context.clone(), false, None, cx)
            .inspect_err(|err| tracing::warn!(keys, action = shortcut.name(), %err, "bad shortcut"))
            .ok()
    };
    let keys = shortcut.keystrokes(settings);
    if keys.is_empty() {
        return None;
    }
    bind(keys).or_else(|| (!shortcut.default.is_empty()).then(|| bind(shortcut.default))?)
}

/// Why a recorded keystroke can't become a shortcut.
#[derive(Debug, PartialEq)]
pub(crate) enum Rejection {
    /// A plain key would be stolen from typing in the terminal.
    NeedsModifier,
    /// Another Hive action already uses it.
    TakenBy(&'static str),
    /// macOS refuses a shortcut for every app with only ⌥ or ⇧.
    NeedsCommandOrControl,
    /// The key has no place in the table of keys a shortcut for every app can use.
    NotGlobal,
}

impl Rejection {
    pub fn message(&self) -> SharedString {
        match self {
            Rejection::NeedsModifier => "Use ⌘, ⌃ or ⌥, or a function key.".into(),
            Rejection::TakenBy(label) => format!("Already used by “{label}”.").into(),
            Rejection::NeedsCommandOrControl => "Use ⌘ or ⌃, or a function key.".into(),
            Rejection::NotGlobal => "This key cannot be used outside Hive.".into(),
        }
    }
}

/// What to store for a recorded keystroke.
#[derive(Debug, PartialEq)]
pub(crate) enum Assignment {
    /// It is the action's default: drop the reassignment.
    Default,
    /// Store these keystrokes.
    Custom(String),
}

/// What Settings calls each shortcut of dictation anywhere.
pub(crate) fn dictation_label(key: GlobalKey) -> &'static str {
    match key {
        GlobalKey::Hold => "Hold to dictate",
        GlobalKey::Toggle => "Start or stop dictation",
        GlobalKey::Cancel => "Cancel dictation",
    }
}

/// The dictation shortcuts macOS takes from every app at any time, with their keys.
pub(crate) fn always_global(global: &Global) -> Vec<(&'static str, &str)> {
    [GlobalKey::Hold, GlobalKey::Toggle]
        .into_iter()
        .filter_map(|key| Some((dictation_label(key), global.keys(key)?)))
        .collect()
}

fn is_function_key(keystroke: &Keystroke) -> bool {
    keystroke
        .key
        .strip_prefix('f')
        .is_some_and(|n| n.parse::<u8>().is_ok())
}

/// Checks `keystroke` as the keys of `key`, a shortcut of dictation anywhere. Hold and
/// Toggle are taken from every app at all times, so they need ⌘ or ⌃ and no Hive shortcut may
/// use them in any part of the window; Hold may also be a modifier alone (Control), which
/// starts only when nothing else joins it. Cancel holds its keys only while a dictation is
/// under way, so Esc alone will do. No two dictation shortcuts share keys.
pub(crate) fn assign_global(
    key: GlobalKey,
    keystroke: &Keystroke,
    global: &Global,
    keybindings: &BTreeMap<String, String>,
    os: OperatingSystem,
) -> Result<String, Rejection> {
    let keys = keystroke.unparse(os);
    let lone = crate::state::global_dictation::lone_modifier(&keys).is_some();
    if lone && key != GlobalKey::Hold {
        return Err(Rejection::NotGlobal);
    }
    let modifiers = &keystroke.modifiers;
    let always = key != GlobalKey::Cancel;
    let strong = modifiers.platform || modifiers.control || is_function_key(keystroke);
    if always && !lone && !strong {
        return Err(Rejection::NeedsCommandOrControl);
    }
    if !lone && crate::hotkey::chord(keystroke).is_none() {
        return Err(Rejection::NotGlobal);
    }
    let same = |other: &str| {
        Keystroke::parse_with_os(other, os).is_ok_and(|other| other.unparse(os) == keys)
    };
    let dictation = GlobalKey::ALL
        .into_iter()
        .filter(|other| *other != key)
        .find(|other| global.keys(*other).is_some_and(same));
    if let Some(other) = dictation {
        return Err(Rejection::TakenBy(dictation_label(other)));
    }
    let hive = SHORTCUTS.iter().filter(|_| always).find(|shortcut| {
        same(
            keybindings
                .get(shortcut.name())
                .map_or(shortcut.default, String::as_str),
        )
    });
    match hive {
        Some(shortcut) => Err(Rejection::TakenBy(shortcut.label)),
        None => Ok(keys),
    }
}

/// Checks `keystroke` as the new shortcut for `SHORTCUTS[ix]` against the shortcuts in effect.
pub(crate) fn assign(
    ix: usize,
    keystroke: &Keystroke,
    keybindings: &BTreeMap<String, String>,
    os: OperatingSystem,
) -> Result<Assignment, Rejection> {
    let modifiers = &keystroke.modifiers;
    if !(modifiers.platform || modifiers.control || modifiers.alt || is_function_key(keystroke)) {
        return Err(Rejection::NeedsModifier);
    }
    let keys = keystroke.unparse(os);
    let normalize = |keys: &str| {
        Keystroke::parse_with_os(keys, os)
            .map(|k| k.unparse(os))
            .unwrap_or_default()
    };
    let taken = SHORTCUTS.iter().enumerate().find(|(other, shortcut)| {
        let current = keybindings
            .get(shortcut.name())
            .map_or(shortcut.default, String::as_str);
        let areas = (
            focus_area(shortcut.context),
            focus_area(SHORTCUTS[ix].context),
        );
        let apart = matches!(areas, (Some(theirs), Some(ours)) if theirs != ours);
        *other != ix && !apart && normalize(current) == keys
    });
    if let Some((_, shortcut)) = taken {
        return Err(Rejection::TakenBy(shortcut.label));
    }
    if normalize(SHORTCUTS[ix].default) == keys {
        return Ok(Assignment::Default);
    }
    Ok(Assignment::Custom(keys))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the `gpui_kit::*` glob brings in GPUI's own `test` macro.
    use super::{
        Assignment, BTreeMap, Category, Global, GlobalKey, Rejection, SHORTCUTS, always_global,
        assign, assign_global,
    };
    use gpui_kit::{Keystroke, OperatingSystem};

    const MAC: OperatingSystem = OperatingSystem::Mac;

    #[test]
    fn file_tree_shortcuts_never_match_editor_terminal_or_inputs() {
        use gpui_kit::{KeyBindingContextPredicate, KeyContext};
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|name| KeyContext::parse(name).unwrap())
                .collect::<Vec<_>>()
        };
        let tree_shortcuts = [
            "Rename file",
            "Delete file permanently",
            "Copy files",
            "Paste files",
        ];
        let matched: Vec<_> = SHORTCUTS
            .iter()
            .filter(|s| tree_shortcuts.contains(&s.label))
            .collect();
        assert_eq!(matched.len(), tree_shortcuts.len());
        for shortcut in matched {
            let predicate = KeyBindingContextPredicate::parse(shortcut.context).unwrap();
            assert!(predicate.eval(&contexts(&["Workspace", "FilesPanel", "Tree"])));
            for scope in [
                &["Workspace", "EditorPanel", "Input"][..],
                &["Workspace", "TerminalPanel", "Terminal"][..],
                &["Workspace", "FilesPanel", "FileNameEdit", "Input"][..],
                &["Workspace", "FilesPanel", "Tree", "FileNameEdit", "Input"][..],
                // ⌘V in Find file must paste text, not files.
                &["Workspace", "FilesPanel", "FileSearch", "Input"][..],
            ] {
                assert!(
                    predicate.depth_of(&contexts(scope)).is_none(),
                    "{} in {scope:?}",
                    shortcut.label
                );
            }
        }
    }

    #[test]
    fn close_file_matches_file_tabs_only() {
        use gpui_kit::{KeyBindingContextPredicate, KeyContext};
        let predicate =
            KeyBindingContextPredicate::parse(super::FILE_TAB_CONTEXT).expect("file tab context");
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|n| KeyContext::parse(n).expect("context"))
                .collect::<Vec<_>>()
        };
        assert!(predicate.eval(&contexts(&["Workspace", "EditorPanel"])));
        assert!(predicate.eval(&contexts(&["Workspace", "DiffPanel"])));
        assert!(predicate.eval(&contexts(&["Workspace", "ConflictPanel"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "TerminalPanel", "Terminal"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "FilesPanel", "Tree"])));
    }

    #[test]
    fn commit_binding_matches_only_source_control_and_its_inputs() {
        use gpui_kit::{KeyBindingContextPredicate, KeyContext};
        let predicate =
            KeyBindingContextPredicate::parse(super::COMMIT_CONTEXT).expect("commit context");
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|n| KeyContext::parse(n).expect("context"))
                .collect::<Vec<_>>()
        };
        assert!(predicate.eval(&contexts(&["Workspace", "SourceControl", "Input"])));
        assert!(predicate.eval(&contexts(&["Workspace", "SourceControl"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "TerminalPanel"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "Settings", "Input"])));
    }

    #[test]
    fn search_in_files_wins_over_editor_replace() {
        use gpui_kit::{KeyBinding, KeyContext, Keymap};
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|name| KeyContext::parse(name).expect("context"))
                .collect::<Vec<_>>()
        };
        let mut keymap = Keymap::default();
        keymap.add_bindings([KeyBinding::new(
            "cmd-shift-f",
            gpui_kit::component::input::Replace,
            Some("Input"),
        )]);
        // Hive's shortcuts are bound after the library's, as `install` does.
        keymap.add_bindings([KeyBinding::new(
            "cmd-shift-f",
            super::SearchInFiles,
            Some(super::SEARCH_IN_FILES_CONTEXT),
        )]);
        for path in [
            &["Workspace", "EditorPanel", "Input mode=editor"][..],
            &["Workspace", "SourceControl", "Input"][..],
            &["Workspace", "TerminalPanel", "Terminal"][..],
            &["Workspace"][..],
        ] {
            let (bindings, _) =
                keymap.bindings_for_input(&[keystroke("cmd-shift-f")], &contexts(path));
            assert_eq!(
                bindings.first().map(|binding| binding.action().name()),
                Some("editor::SearchInFiles"),
                "{path:?}"
            );
        }
        let (bindings, _) = keymap.bindings_for_input(
            &[keystroke("cmd-shift-f")],
            &contexts(&["Settings", "Input"]),
        );
        assert_eq!(
            bindings.first().map(|binding| binding.action().name()),
            Some("input::Replace")
        );
    }

    #[test]
    fn suggestions_open_only_in_code_editors() {
        use gpui_kit::{KeyBindingContextPredicate, KeyContext};
        let predicate = KeyBindingContextPredicate::parse(super::CODE_EDITOR_CONTEXT)
            .expect("code editor context");
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|n| KeyContext::parse(n).expect("context"))
                .collect::<Vec<_>>()
        };
        assert!(predicate.eval(&contexts(&[
            "Workspace",
            "EditorPanel",
            "Input mode=editor"
        ])));
        assert!(!predicate.eval(&contexts(&["Workspace", "SourceControl", "Input"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "FileSearch", "Input"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "TerminalPanel", "Terminal"])));
    }

    fn keystroke(source: &'static str) -> Keystroke {
        Keystroke::parse(source).expect("valid keystroke")
    }

    /// The shortcuts that come with keys; a palette-only command has none to check.
    fn bound() -> impl Iterator<Item = &'static super::Shortcut> {
        SHORTCUTS
            .iter()
            .filter(|shortcut| !shortcut.default.is_empty())
    }

    #[test]
    fn every_shortcut_has_a_parsable_context_and_default() {
        use gpui_kit::KeyBindingContextPredicate;
        for shortcut in SHORTCUTS {
            assert!(
                KeyBindingContextPredicate::parse(shortcut.context).is_ok(),
                "context of {}",
                shortcut.label
            );
            assert!(
                shortcut.default.is_empty() || Keystroke::parse(shortcut.default).is_ok(),
                "default of {}",
                shortcut.label
            );
        }
    }

    #[test]
    fn terminal_tabs_reach_the_pty_without_disabling_ui_focus_navigation() {
        use gpui_kit::{KeyBinding, KeyContext, Keymap};

        let tabs = ["tab", "shift-tab"];
        let mut keymap = Keymap::default();
        // The action is immaterial: Root's focus traversal must not consume these keys.
        keymap.add_bindings(tabs.map(|key| KeyBinding::new(key, super::NewTerminal, Some("Root"))));
        keymap.add_bindings(super::terminal_input_bindings());
        keymap.add_bindings([KeyBinding::new(
            "cmd-d",
            super::SplitRight,
            Some(super::TERMINAL_CONTEXT),
        )]);
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|name| KeyContext::parse(name).expect("context"))
                .collect::<Vec<_>>()
        };
        let terminal = contexts(&["Root", "Workspace", "TerminalPanel", "Terminal"]);
        for key in tabs {
            let (bindings, pending) = keymap.bindings_for_input(&[keystroke(key)], &terminal);
            assert!(
                bindings.is_empty() && !pending,
                "{key} must reach on_key_down"
            );
            for path in [
                &["Root", "Workspace", "Input"][..],
                &["Root", "Settings", "Input"][..],
            ] {
                assert_eq!(
                    keymap
                        .bindings_for_input(&[keystroke(key)], &contexts(path))
                        .0
                        .len(),
                    1
                );
            }
        }
        assert_eq!(
            keymap
                .bindings_for_input(&[keystroke("cmd-d")], &terminal)
                .0
                .len(),
            1
        );
    }

    #[test]
    fn no_default_asks_for_shift_with_a_symbol_key() {
        // The platform delivers `ctrl-_`, never `ctrl-shift--`; such a default cannot fire.
        for shortcut in bound() {
            let keystroke = keystroke(shortcut.default);
            // ⌘ shortcuts with a menu item fire through the menu's key equivalent instead.
            if keystroke.modifiers.platform {
                continue;
            }
            let symbol = keystroke.key.chars().count() == 1
                && !keystroke.key.chars().all(char::is_alphanumeric);
            assert!(
                !(keystroke.modifiers.shift && symbol),
                "{} ({}) can never match",
                shortcut.label,
                shortcut.default
            );
        }
    }

    #[test]
    fn default_shortcuts_leave_pty_keys_to_a_focused_terminal() {
        use gpui_kit::{KeyBinding, KeyContext, Keymap};
        use hive_core::terminal::TermMode;

        let mut keymap = Keymap::default();
        keymap.add_bindings(super::terminal_input_bindings());
        // The action is immaterial: a matching binding consumes the key before on_key_down.
        keymap.add_bindings(bound().map(|shortcut| {
            KeyBinding::new(shortcut.default, super::NewTerminal, Some(shortcut.context))
        }));
        let terminal: Vec<_> = ["Root", "Workspace", "TerminalPanel", "Terminal"]
            .iter()
            .map(|name| KeyContext::parse(name).expect("context"))
            .collect();
        for shortcut in bound() {
            let keystroke = keystroke(shortcut.default);
            // Ctrl-Tab switches the active tab even while cycling through terminals.
            if shortcut.label == "Switch recent tab" {
                continue;
            }
            // Option as Meta sends the most keys to the shell, so it is the case to hold.
            let pty_key = crate::terminal::keys::to_bytes(
                &keystroke,
                crate::terminal::keys::EventType::Press,
                TermMode::default(),
                true,
            );
            if pty_key.is_none() {
                continue;
            }
            let (bindings, pending) = keymap.bindings_for_input(&[keystroke], &terminal);
            assert!(
                bindings.is_empty() && !pending,
                "{} ({}) takes a key the shell expects",
                shortcut.label,
                shortcut.default
            );
        }
    }

    #[test]
    fn split_shortcuts_apply_only_inside_a_terminal_tab() {
        use gpui_kit::{KeyBindingContextPredicate, KeyContext};
        let predicate =
            KeyBindingContextPredicate::parse(super::TERMINAL_CONTEXT).expect("terminal context");
        let contexts = |names: &[&str]| {
            names
                .iter()
                .map(|n| KeyContext::parse(n).expect("context"))
                .collect::<Vec<_>>()
        };
        // GPUI matches an identifier against the innermost node of the prefix it is given.
        assert!(predicate.eval(&contexts(&["Workspace", "TerminalPanel"])));
        assert!(!predicate.eval(&contexts(&["Workspace"])));
        assert!(!predicate.eval(&contexts(&["Workspace", "SourceControl"])));
    }

    #[test]
    fn every_category_lists_its_shortcuts_contiguously() {
        // The Shortcuts page renders the registry in order under category headers.
        let order: Vec<Category> = SHORTCUTS.iter().map(|s| s.category).collect();
        let mut seen: Vec<Category> = Vec::new();
        for category in order {
            if seen.last() != Some(&category) {
                assert!(!seen.contains(&category), "{category:?} appears twice");
                seen.push(category);
            }
        }
        assert_eq!(seen, Category::ALL);
    }

    #[test]
    fn no_default_is_taken_by_another_shortcut() {
        for (ix, shortcut) in SHORTCUTS.iter().enumerate() {
            if shortcut.default.is_empty() {
                continue;
            }
            let result = assign(ix, &keystroke(shortcut.default), &BTreeMap::new(), MAC);
            assert!(
                !matches!(result, Err(Rejection::TakenBy(_))),
                "{}: {result:?}",
                shortcut.label
            );
        }
    }

    #[test]
    fn plain_keys_are_rejected() {
        let none = BTreeMap::new();
        assert_eq!(
            assign(0, &keystroke("t"), &none, MAC),
            Err(Rejection::NeedsModifier)
        );
        assert_eq!(
            assign(0, &keystroke("shift-t"), &none, MAC),
            Err(Rejection::NeedsModifier)
        );
        assert!(assign(0, &keystroke("f5"), &none, MAC).is_ok());
    }

    fn shortcut(label: &str) -> usize {
        SHORTCUTS
            .iter()
            .position(|s| s.label == label)
            .expect("registered shortcut")
    }

    #[test]
    fn editor_and_terminal_can_share_close_keys() {
        assert_eq!(
            assign(
                shortcut("Close file"),
                &keystroke("cmd-w"),
                &BTreeMap::new(),
                MAC
            ),
            Ok(Assignment::Default)
        );
        assert!(
            assign(
                shortcut("Close file"),
                &keystroke("cmd-p"),
                &BTreeMap::new(),
                MAC
            )
            .is_err()
        );
    }

    #[test]
    fn files_tree_and_terminal_can_share_arrow_keys_but_panes_cannot_share_them() {
        let none = BTreeMap::new();
        assert_eq!(
            assign(
                shortcut("Focus pane below"),
                &keystroke("cmd-down"),
                &none,
                MAC
            ),
            Ok(Assignment::Default)
        );
        assert_eq!(
            assign(
                shortcut("Open selected file"),
                &keystroke("cmd-down"),
                &none,
                MAC
            ),
            Ok(Assignment::Default)
        );
        assert_eq!(
            assign(
                shortcut("Focus pane above"),
                &keystroke("cmd-down"),
                &none,
                MAC
            ),
            Err(Rejection::TakenBy("Focus pane below"))
        );
        // A window-wide shortcut is in reach from every area.
        assert_eq!(
            assign(
                shortcut("Focus pane above"),
                &keystroke("cmd-t"),
                &none,
                MAC
            ),
            Err(Rejection::TakenBy("New terminal"))
        );
    }

    #[test]
    fn pane_focus_keys_reach_a_terminal_and_leave_other_panels_their_own() {
        use gpui_kit::{KeyBinding, KeyContext, Keymap};
        let context = |label| Some(SHORTCUTS[shortcut(label)].context);
        let mut keymap = Keymap::default();
        keymap.add_bindings([
            KeyBinding::new(
                "cmd-left",
                super::FocusPaneLeft,
                context("Focus pane on the left"),
            ),
            KeyBinding::new(
                "cmd-right",
                super::FocusPaneRight,
                context("Focus pane on the right"),
            ),
            KeyBinding::new("cmd-up", super::FocusPaneUp, context("Focus pane above")),
            KeyBinding::new(
                "cmd-down",
                super::FocusPaneDown,
                context("Focus pane below"),
            ),
        ]);
        let matches = |keys: &'static str, path: &[&str]| {
            let path: Vec<_> = path
                .iter()
                .map(|name| KeyContext::parse(name).expect("context"))
                .collect();
            keymap.bindings_for_input(&[keystroke(keys)], &path).0.len()
        };
        for keys in ["cmd-left", "cmd-right", "cmd-up", "cmd-down"] {
            assert_eq!(
                matches(keys, &["Workspace", "TerminalPanel", "Terminal"]),
                1
            );
            // The commit message, the Files tree and an editor keep ⌘+arrows for themselves.
            for elsewhere in [
                &["Workspace", "SourceControl", "Input"][..],
                &["Workspace", "FilesPanel", "Tree"][..],
                &["Workspace", "EditorPanel", "Input"][..],
            ] {
                assert_eq!(matches(keys, elsewhere), 0, "{keys} in {elsewhere:?}");
            }
        }
    }

    #[test]
    fn keys_of_another_action_are_rejected() {
        let none = BTreeMap::new();
        assert_eq!(
            assign(
                shortcut("New terminal"),
                &keystroke("cmd-shift-\\"),
                &none,
                MAC
            ),
            Err(Rejection::TakenBy("Toggle left sidebar"))
        );
    }

    #[test]
    fn reassigned_keys_free_the_default() {
        let mut keybindings = BTreeMap::new();
        keybindings.insert(
            SHORTCUTS[shortcut("Toggle left sidebar")].name().to_owned(),
            "cmd-b".to_owned(),
        );
        assert_eq!(
            assign(
                shortcut("New terminal"),
                &keystroke("cmd-shift-\\"),
                &keybindings,
                MAC
            ),
            Ok(Assignment::Custom("cmd-shift-\\".to_owned()))
        );
        assert_eq!(
            assign(
                shortcut("New terminal"),
                &keystroke("cmd-b"),
                &keybindings,
                MAC
            ),
            Err(Rejection::TakenBy("Toggle left sidebar"))
        );
    }

    #[test]
    fn default_keys_reset_the_assignment() {
        assert_eq!(
            assign(
                shortcut("New terminal"),
                &keystroke("cmd-t"),
                &BTreeMap::new(),
                MAC
            ),
            Ok(Assignment::Default)
        );
    }

    #[test]
    fn a_global_shortcut_needs_command_or_control_and_a_key_macos_can_register() {
        let (none, global) = (BTreeMap::new(), Global::default());
        let assign = |key, keys| assign_global(key, &keystroke(keys), &global, &none, MAC);
        assert_eq!(
            assign(GlobalKey::Hold, "ctrl-alt-space"),
            Ok("ctrl-alt-space".into())
        );
        assert_eq!(assign(GlobalKey::Toggle, "f5"), Ok("f5".into()));
        for refused in ["alt-space", "shift-alt-d", "space"] {
            assert_eq!(
                assign(GlobalKey::Hold, refused),
                Err(Rejection::NeedsCommandOrControl),
                "{refused}"
            );
        }
        assert_eq!(
            assign(GlobalKey::Hold, "cmd-enter"),
            Err(Rejection::NotGlobal)
        );
    }

    #[test]
    fn cancel_takes_plain_keys_because_it_holds_them_only_while_dictating() {
        let (none, global) = (BTreeMap::new(), Global::default());
        let assign = |keys| assign_global(GlobalKey::Cancel, &keystroke(keys), &global, &none, MAC);
        assert_eq!(assign("escape"), Ok("escape".into()));
        // Taken in the editor, which loses it only while a dictation is under way.
        assert_eq!(assign("ctrl-space"), Ok("ctrl-space".into()));
    }

    #[test]
    fn a_global_shortcut_never_takes_keys_hive_uses_anywhere_in_its_window() {
        let (none, global) = (BTreeMap::new(), Global::default());
        let assign = |keys, bindings: &BTreeMap<String, String>| {
            assign_global(GlobalKey::Hold, &keystroke(keys), &global, bindings, MAC)
        };
        assert_eq!(
            assign("cmd-shift-p", &none),
            Err(Rejection::TakenBy("Command palette"))
        );
        // Taken in the editor only, which would still lose it to every other app.
        assert_eq!(
            assign("ctrl-space", &none),
            Err(Rejection::TakenBy("Show suggestions"))
        );
        // Reassigned away, the default keys are free.
        let palette = SHORTCUTS
            .iter()
            .find(|shortcut| shortcut.label == "Command palette")
            .expect("the palette has a shortcut");
        let moved = BTreeMap::from([(palette.name().to_owned(), "cmd-alt-p".to_owned())]);
        assert_eq!(assign("cmd-shift-p", &moved), Ok("cmd-shift-p".into()));
    }

    #[test]
    fn hold_alone_may_be_a_modifier_and_the_others_may_not() {
        let (none, global) = (BTreeMap::new(), Global::default());
        let control = Keystroke::parse("control").expect("a lone modifier parses");
        assert_eq!(
            assign_global(GlobalKey::Hold, &control, &global, &none, MAC),
            Ok("control".into())
        );
        let toggle = assign_global(GlobalKey::Toggle, &control, &global, &none, MAC);
        assert_eq!(toggle, Err(Rejection::NotGlobal));
        let shift = Keystroke::parse("shift").expect("a lone modifier parses");
        assert_eq!(
            assign_global(GlobalKey::Hold, &shift, &global, &none, MAC),
            Err(Rejection::NeedsCommandOrControl)
        );
    }

    #[test]
    fn two_dictation_shortcuts_never_share_keys() {
        let none = BTreeMap::new();
        let mut global = Global::default();
        global.set_keys(GlobalKey::Hold, Some("ctrl-alt-d".into()));
        assert_eq!(
            assign_global(
                GlobalKey::Toggle,
                &keystroke("ctrl-alt-d"),
                &global,
                &none,
                MAC
            ),
            Err(Rejection::TakenBy("Hold to dictate"))
        );
        assert_eq!(
            assign_global(GlobalKey::Hold, &keystroke("escape"), &global, &none, MAC),
            Err(Rejection::NeedsCommandOrControl)
        );
        // Recording the keys a shortcut already has is no conflict with itself.
        assert_eq!(
            assign_global(
                GlobalKey::Hold,
                &keystroke("ctrl-alt-d"),
                &global,
                &none,
                MAC
            ),
            Ok("ctrl-alt-d".into())
        );
        assert_eq!(
            always_global(&global),
            vec![("Hold to dictate", "ctrl-alt-d")]
        );
    }
}

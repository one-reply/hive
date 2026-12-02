//! Editor page: saving, completion, blame, sticky scopes and breadcrumbs, and the language
//! tools that run code from the worktree. They are fields of the same `FilesSettings` the Files page edits.

use gpui_kit::component::{Disableable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::settings::FilesSettings;

use super::files::{FilesToggle, reset_button, toggle_row, update};
use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, row, switch};
use crate::app::AppState;

/// A switch that has nothing to do until another one is on reads as off.
const UNAVAILABLE_OPACITY: f32 = 0.5;

const EDITING: [FilesToggle; 6] = [
    FilesToggle {
        item: Item::new(
            "Save on focus change",
            "Save edits when the editor loses focus or its tab closes.",
        )
        .keywords(&["autosave"]),
        get: |files| files.save_on_focus_change,
        set: |files, on| files.save_on_focus_change = on,
    },
    FilesToggle {
        item: Item::new(
            "Code completion",
            "Suggest names from the open file and import paths while typing.",
        )
        .keywords(&["autocomplete", "suggestions"]),
        get: |files| files.code_completion,
        set: |files, on| files.code_completion = on,
    },
    FilesToggle {
        item: Item::new(
            "Inline Git blame",
            "Show who last changed the line under the caret.",
        ),
        get: |files| files.inline_blame,
        set: |files, on| files.inline_blame = on,
    },
    FilesToggle {
        item: Item::new(
            "Sticky scopes",
            "Keep enclosing declarations visible while scrolling.",
        )
        .keywords(&["sticky scroll"]),
        get: |files| files.sticky_scroll,
        set: |files, on| files.sticky_scroll = on,
    },
    FilesToggle {
        item: Item::new(
            "Breadcrumbs",
            "Show the file's path and the symbol under the caret above the editor.",
        )
        .keywords(&["path", "location", "header"]),
        get: |files| files.breadcrumbs,
        set: |files, on| files.breadcrumbs = on,
    },
    FilesToggle {
        item: Item::new(
            "Soft wrap",
            "Wrap lines longer than the editor is wide instead of scrolling sideways.",
        )
        .keywords(&["word wrap", "line wrap"]),
        get: |files| files.soft_wrap,
        set: |files, on| files.soft_wrap = on,
    },
];

const LANGUAGE_TOOLS: FilesToggle = FilesToggle {
    item: Item::new(
        "Language tools",
        "Run language servers and formatters. They execute code from the worktree: \
         node_modules binaries, build scripts, proc macros.",
    )
    .keywords(&["lsp", "format", "diagnostics"]),
    get: |files| files.language_tools,
    set: |files, on| files.language_tools = on,
};

const PACKAGE_VERSIONS: Item = Item::new(
    "Package versions",
    "Show newer releases and known advisories after package.json dependencies. Looks them up \
     with the project's package manager; needs language tools.",
);

/// The Editor settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    let page = Page::Editor;
    EDITING
        .iter()
        .map(|toggle| &toggle.item)
        .chain([&LANGUAGE_TOOLS.item, &PACKAGE_VERSIONS])
        .map(|item| Findable::setting(page, item))
        .collect()
}

pub(super) fn render(cx: &mut App) -> impl IntoElement {
    let files = AppState::get(cx)
        .store
        .read(cx)
        .state
        .settings
        .files
        .clone();
    v_flex()
        .gap_6()
        .child(
            Section::titled("Editing")
                .rows(EDITING.iter().map(|toggle| toggle_row(toggle, &files, cx))),
        )
        .child(
            Section::titled("Code intelligence")
                .row(toggle_row(&LANGUAGE_TOOLS, &files, cx))
                .row(package_versions(&files, cx)),
        )
}

/// Version lookups go through the language tools, so without them the switch is inert.
fn package_versions(files: &FilesSettings, cx: &App) -> Div {
    let available = files.language_tools;
    let toggle = switch(&PACKAGE_VERSIONS, files.package_versions, |on, cx| {
        update(cx, |files| files.package_versions = on)
    })
    .disabled(!available);
    row(PACKAGE_VERSIONS.label(cx), toggle).when(!available, |row| row.opacity(UNAVAILABLE_OPACITY))
}

/// The page's reset, offered while an editor preference differs from its default.
pub(super) fn reset_action(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let files = &AppState::get(cx).store.read(cx).state.settings.files;
    (!files.is_editor_default()).then(|| {
        reset_button(
            "reset-editor-settings",
            window,
            cx,
            FilesSettings::reset_editor,
        )
    })
}

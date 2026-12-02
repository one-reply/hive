//! Files page: how the file tree of every local worktree looks, what it shows and what search
//! leaves out. The Editor page edits the rest of the same `FilesSettings`, with the toggle rows
//! defined here.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Sizable as _, button::Button, v_flex};
use gpui_kit::*;
use hive_core::settings::{
    FILES_FONT_SIZE_DEFAULT, FILES_FONT_SIZE_MAX, FILES_FONT_SIZE_MIN, FileDensity, FileIcons,
    FilesSettings,
};

mod exclusions;
pub(super) use exclusions::ExclusionsField;

use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, row, switch};
use super::stepper::stepper;
use crate::app::AppState;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::segmented::segmented;

const FILE_ICONS: Item = Item::new(
    "File icons",
    "Recognize languages, file types and common folders at a glance.",
);
const FONT_SIZE: Item = Item::new(
    "Font size",
    "Scales proportionally with Appearance → UI font size.",
);
const DENSITY: Item = Item::new(
    "Row density",
    "Choose tighter rows or more space between entries.",
);

/// An on/off Files preference: its row, and how to read and change its field.
pub(super) struct FilesToggle {
    pub(super) item: Item,
    pub(super) get: fn(&FilesSettings) -> bool,
    pub(super) set: fn(&mut FilesSettings, bool),
}

const GIT_DECORATIONS: FilesToggle = FilesToggle {
    item: Item::new(
        "Git decorations",
        "Show staged, unstaged and changed-folder indicators.",
    ),
    get: |files| files.git_decorations,
    set: |files, on| files.git_decorations = on,
};

const BEHAVIOR: [FilesToggle; 3] = [
    FilesToggle {
        item: Item::new(
            "Auto-reveal active file",
            "Keep the active editor visible without moving keyboard focus.",
        ),
        get: |files| files.auto_reveal,
        set: |files, on| files.auto_reveal = on,
    },
    FilesToggle {
        item: Item::new(
            "Show hidden files",
            "Include dotfiles and folders. Git internals stay hidden.",
        ),
        get: |files| files.show_hidden,
        set: |files, on| files.show_hidden = on,
    },
    FilesToggle {
        item: Item::new(
            "Show Git-ignored files",
            "Display ignored paths with subdued labels.",
        ),
        get: |files| files.show_ignored,
        set: |files, on| files.show_ignored = on,
    },
];

const SEARCH_IGNORED: FilesToggle = FilesToggle {
    item: Item::new(
        "Search Git-ignored files",
        "Also search build output and other ignored files, except the patterns excluded below. \
         Local worktrees only.",
    )
    .keywords(&["gitignore", "ignored", "build output"]),
    get: |files| files.search_ignored,
    set: |files, on| files.search_ignored = on,
};

/// The Files settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    let page = Page::Files;
    [&FILE_ICONS, &FONT_SIZE, &DENSITY, &GIT_DECORATIONS.item]
        .into_iter()
        .chain(BEHAVIOR.iter().map(|toggle| &toggle.item))
        .chain([&SEARCH_IGNORED.item, &exclusions::EXCLUDE])
        .map(|item| Findable::setting(page, item))
        .collect()
}

pub(super) fn render(
    exclusions: &Entity<ExclusionsField>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let files = AppState::get(cx)
        .store
        .read(cx)
        .state
        .settings
        .files
        .clone();
    let icons = segmented(
        "files-icons",
        [
            (FileIcons::Colored, "Colored"),
            (FileIcons::Monochrome, "Monochrome"),
            (FileIcons::Off, "Off"),
        ],
        files.icons,
        |icons, _, cx| update(cx, |files| files.icons = icons),
        window,
        cx,
    );
    let density = segmented(
        "files-density",
        [
            (FileDensity::Compact, "Compact"),
            (FileDensity::Comfortable, "Comfortable"),
        ],
        files.density,
        |density, _, cx| update(cx, |files| files.density = density),
        window,
        cx,
    );
    let font_size = stepper(
        "files-font-size",
        files.font_size(),
        FILES_FONT_SIZE_MIN..=FILES_FONT_SIZE_MAX,
        FILES_FONT_SIZE_DEFAULT,
        |size, cx| update(cx, |files| files.set_font_size(size)),
        window,
        cx,
    );
    v_flex()
        .gap_6()
        .child(
            Section::titled("Appearance")
                .row(row(FILE_ICONS.label(cx), icons))
                .row(row(FONT_SIZE.label(cx), font_size))
                .row(row(DENSITY.label(cx), density))
                .row(toggle_row(&GIT_DECORATIONS, &files, cx)),
        )
        .child(
            Section::titled("Behavior")
                .rows(BEHAVIOR.iter().map(|toggle| toggle_row(toggle, &files, cx))),
        )
        .child(
            Section::titled("Search")
                .row(toggle_row(&SEARCH_IGNORED, &files, cx))
                .row(exclusions.clone()),
        )
}

/// The page's reset, offered while a file tree preference differs from its default.
pub(super) fn reset_action(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let files = &AppState::get(cx).store.read(cx).state.settings.files;
    (!files.is_tree_default()).then(|| {
        reset_button(
            "reset-files-settings",
            window,
            cx,
            FilesSettings::reset_tree,
        )
    })
}

/// "Reset to defaults" for one group of the Files preferences.
pub(super) fn reset_button(
    id: &'static str,
    window: &mut Window,
    cx: &mut App,
    reset: fn(&mut FilesSettings),
) -> AnyElement {
    let hover = Hover::new(id, window, cx);
    Button::new(id)
        .small()
        .cursor_pointer()
        .icon(Lucide::RotateCcw)
        .label("Reset to defaults")
        .on_click(move |_, _, cx| update(cx, reset))
        .smooth_hover(ButtonLook::Ghost, &hover, cx)
        .into_any_element()
}

/// The row of a Files switch, saving the change through the store.
pub(super) fn toggle_row(toggle: &'static FilesToggle, files: &FilesSettings, cx: &App) -> Div {
    row(
        toggle.item.label(cx),
        switch(&toggle.item, (toggle.get)(files), move |on, cx| {
            update(cx, |files| (toggle.set)(files, on))
        }),
    )
}

/// Changes the stored Files preferences with `edit`.
pub(super) fn update(cx: &mut App, edit: impl FnOnce(&mut FilesSettings)) {
    let store = AppState::get(cx).store.clone();
    let mut files = store.read(cx).state.settings.files.clone();
    edit(&mut files);
    store.update(cx, |store, cx| store.set_files_settings(files, cx));
}

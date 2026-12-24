//! The macOS menu bar. App-wide actions are handled here; the rest dispatch to the focused
//! window's views (workspace, terminal, inputs), which GPUI enables or disables accordingly.

use gpui_kit::component::input;
use gpui_kit::*;

use crate::app::AppState;
use crate::terminal::panel::{ClosePane, SplitDown, SplitRight};
use crate::ui::settings::OpenSettings;
use crate::ui::workspace::{
    NewTerminal, OpenHistory, ShowFilesPanel, ShowGitPanel, ToggleGitPanel, TogglePipelines,
    ToggleSidebar,
};

actions!(
    hive,
    [
        Quit,
        About,
        CheckForUpdates,
        Hide,
        HideOthers,
        ShowAll,
        AddProject,
        CloseWindow,
        Minimize,
        Zoom,
        ToggleFullScreen,
        ShowLogs,
        ShowDataFolder,
    ]
);

/// Registers the handlers and the fixed system shortcuts. Runs before `keymap::init`, which
/// installs the reassignable ones and then the menus themselves.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &AddProject, cx| with_active_window(cx, crate::ui::add_project::open));
    cx.on_action(|_: &ShowLogs, cx| cx.reveal_path(&hive_core::state::hive_dir().join("logs")));
    cx.on_action(|_: &ShowDataFolder, cx| cx.reveal_path(&hive_core::state::hive_dir()));
    cx.on_action(|_: &CloseWindow, cx| {
        with_active_window(cx, crate::ui::workspace::exit_guard::close_window)
    });
    cx.on_action(|_: &Minimize, cx| with_active_window(cx, |window, _| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_active_window(cx, |window, _| window.zoom_window()));
    cx.on_action(|_: &ToggleFullScreen, cx| {
        with_active_window(cx, |window, _| window.toggle_fullscreen())
    });
    cx.on_action(|_: &About, cx| show_about(cx));
    cx.on_action(|_: &CheckForUpdates, cx| {
        // Sparkle's own way back to a downloaded update would ask without the answer that
        // waits for the agents, so Hive asks that question itself.
        if crate::ui::workspace::exit_guard::asks_about_update(cx) {
            with_dialog_window(cx, crate::ui::workspace::exit_guard::install_update);
            return;
        }
        let result = AppState::get(cx)
            .updates
            .read(cx)
            .check()
            .map_err(str::to_owned);
        if let Err(error) = result {
            show_alert("Software Updates", error, cx);
        }
    });
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
}

/// Sets the menu bar. Called whenever the keymap changes: macOS reads each item's shortcut
/// from the keymap only at this moment.
pub(crate) fn install(cx: &mut App) {
    cx.set_menus([
        Menu::new("Hive").items([
            MenuItem::action("About Hive", About),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Hive", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Hive", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Open File…", crate::ui::editor_panel::OpenFileSearch),
            MenuItem::action("Search in Files…", crate::ui::editor_panel::SearchInFiles),
            MenuItem::action("Save File", crate::ui::editor_panel::SaveFile),
            MenuItem::action("Close File", crate::ui::editor_panel::CloseFile),
            MenuItem::action("Add Project…", AddProject),
            MenuItem::action("New Terminal", NewTerminal),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Command Palette…", crate::ui::workspace::ShowCommands),
            MenuItem::separator(),
            MenuItem::action("Toggle Left Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Right Sidebar", ToggleGitPanel),
            MenuItem::action("Show Git", ShowGitPanel),
            MenuItem::action("Show Files", ShowFilesPanel),
            MenuItem::action("Toggle Pipelines", TogglePipelines),
            MenuItem::separator(),
            MenuItem::action("Toggle Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Terminal").items([
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
            MenuItem::separator(),
            MenuItem::action("Conversation History…", OpenHistory),
            MenuItem::separator(),
            MenuItem::action("Close Pane", ClosePane),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Show Logs in Finder", ShowLogs),
            MenuItem::action("Show Data Folder in Finder", ShowDataFolder),
        ]),
    ]);
}

/// Acts on the active window once the current dispatch is over: a global action handler runs
/// inside that window's own update, where updating it again fails with "window not found".
fn with_active_window(cx: &mut App, act: impl FnOnce(&mut Window, &mut App) + 'static) {
    let Some(handle) = cx.active_window() else {
        return;
    };
    cx.defer(move |cx| {
        if let Err(err) = handle.update(cx, |_, window, cx| act(window, cx)) {
            tracing::warn!(%err, "failed to act on the active window");
        }
    });
}

/// GPUI has no native About panel, so the version goes into an alert.
fn show_about(cx: &mut App) {
    let detail = format!("Version {}", env!("CARGO_PKG_VERSION"));
    show_alert("Hive", detail, cx);
}

/// Brings forward the active window, or any open one, opening the main window when none is
/// left, and runs `act` in it. Deferred for the reason `with_active_window` gives.
fn with_dialog_window(cx: &mut App, act: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if crate::dialog_window(cx).is_none() {
            crate::open_main_window(cx);
        }
        let Some(handle) = crate::dialog_window(cx) else {
            return;
        };
        let result = handle.update(cx, |_, window, cx| {
            window.activate_window();
            act(window, cx)
        });
        if let Err(err) = result {
            tracing::warn!(%err, "failed to act on a window");
        }
    });
}

/// Shows an alert on the window [`with_dialog_window`] picks.
fn show_alert(message: &'static str, detail: String, cx: &mut App) {
    with_dialog_window(cx, move |window, cx| {
        let answer = window.prompt(PromptLevel::Info, message, Some(&detail), &["OK"], cx);
        // Awaited so the alert isn't torn down with its dropped receiver.
        cx.foreground_executor().spawn(answer).detach();
    });
}

#[cfg(test)]
mod tests {
    use gpui_kit as gpui;

    #[gpui::test]
    fn update_alert_uses_an_open_window_when_none_is_active(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_kit::init);
        cx.add_empty_window().deactivate_window();
        cx.update(|cx| {
            assert!(cx.active_window().is_none());
            super::show_alert("Software Updates", "Updater unavailable".into(), cx);
        });
        cx.update(|cx| assert!(cx.active_window().is_some()));
        assert_eq!(
            cx.pending_prompt(),
            Some(("Software Updates".into(), "Updater unavailable".into()))
        );
        cx.simulate_prompt_answer("OK");
    }

    /// The menu dispatches through the active window, so the handler runs inside its update.
    #[gpui::test]
    fn about_from_the_menu_shows_the_version_on_the_active_window(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(super::init);
        cx.add_empty_window().dispatch_action(super::About);
        assert_eq!(
            cx.pending_prompt(),
            Some((
                "Hive".into(),
                format!("Version {}", env!("CARGO_PKG_VERSION"))
            ))
        );
        cx.simulate_prompt_answer("OK");
    }
}

use super::*;
use crate::ui::git_panel::ActiveGitFile;
use crate::{
    state::documents::{OpenFile, TabPlacement},
    ui::editor_panel::EditorPanel,
};
use gpui_kit::component::dock::InsertTarget;

impl ProjectCenter {
    /// The tab on screen when it is an editor: the displayed tab of the last focused split.
    pub(in crate::ui::workspace) fn shown_editor(&self, cx: &App) -> Option<Entity<EditorPanel>> {
        let view = self.dock.read(cx).panel(self.shown_tab(cx)?)?.view();
        view.downcast::<EditorPanel>().ok()
    }

    pub(in crate::ui::workspace) fn active_git_file(&self, cx: &App) -> Option<ActiveGitFile> {
        // Keep the displayed tab of the last focused split while focus is in the sidebar.
        let view = self.dock.read(cx).panel(self.shown_tab(cx)?)?.view();
        if let Ok(panel) = view.clone().downcast::<DiffPanel>() {
            let request = &panel.read(cx).review.read(cx).request;
            return Some(ActiveGitFile {
                target: request.target.clone(),
                path: request.path.clone().into(),
                source: Some(request.source.clone()),
            });
        }
        if let Ok(panel) = view.clone().downcast::<ConflictPanel>() {
            let request = &panel.read(cx).conflict.read(cx).request;
            return Some(ActiveGitFile {
                target: request.target.clone(),
                path: request.path.clone().into(),
                source: Some(hive_core::git::diff::DiffSource::WorkingTree),
            });
        }
        let panel = view.downcast::<EditorPanel>().ok()?;
        let document = panel.read(cx).document.read(cx);
        Some(ActiveGitFile {
            target: document.target.clone(),
            path: document.path.clone(),
            source: None,
        })
    }

    pub(in crate::ui::workspace) fn current_file(
        &self,
        window: &Window,
        cx: &App,
    ) -> Option<OpenFile> {
        let panel = self
            .editors
            .iter()
            .find(|panel| Focusable::focus_handle(*panel, cx).contains_focused(window, cx))
            .or_else(|| {
                self.editors
                    .iter()
                    .find(|panel| Some(PanelId::from(panel.entity_id())) == self.focused)
            })?;
        Some(panel.read(cx).document.read(cx).at_cursor(cx))
    }
    pub(in crate::ui::workspace) fn remove_files(
        &mut self,
        target: &hive_core::projects::Target,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.navigation.remove(target, path);
        let panels: Vec<_> = self
            .editors
            .iter()
            .filter(|panel| {
                let document = panel.read(cx).document.read(cx);
                document.target.host == target.host
                    && document.target.path == target.path
                    && document.path.starts_with(path)
            })
            .cloned()
            .collect();
        for panel in panels {
            self.dock
                .update(cx, |dock, cx| dock.remove_panel(panel, window, cx));
        }
        self.prune(cx);
    }
    pub(in crate::ui::workspace) fn show_file(
        &mut self,
        request: OpenFile,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.prune(cx);
        if let Some(panel) = self
            .editors
            .iter()
            .find(|panel| {
                let document = panel.read(cx).document.read(cx);
                document.target == request.target && document.path == request.path
            })
            .cloned()
        {
            panel.read(cx).document.clone().update(cx, |document, cx| {
                if !request.preview {
                    document.pin(cx);
                }
                if let Some(position) = request.position {
                    document.goto(position, window, cx);
                }
            });
            self.select(&panel, window, cx);
            Focusable::focus_handle(&panel, cx).focus(window, cx);
            return;
        }
        let panel =
            cx.new(|cx| EditorPanel::new(request.clone(), self.dock.downgrade(), window, cx));
        self.add(panel_handle(panel.clone()), window, cx);
        if !request.preview {
            Focusable::focus_handle(&panel, cx).focus(window, cx);
        }
        self.editors.push(panel.clone());
        self.place_beside_source(&panel, &request.placement, window, cx);
        // Dock assigns the destination group asynchronously; only replace that group's preview.
        let candidates = self.editors.clone();
        let dock = self.dock.clone();
        window.defer(cx, move |window, cx| {
            let group = panel.read(cx).group.clone();
            for previous in candidates {
                if previous == panel {
                    continue;
                }
                let previous_panel = previous.read(cx);
                let document = previous_panel.document.read(cx);
                if previous_panel.group == group
                    && document.target == request.target
                    && !document.pinned
                    && !document.dirty
                {
                    dock.update(cx, |dock, cx| dock.remove_panel(previous, window, cx));
                }
            }
        });
        self.sync_alone(cx);
    }

    /// Opens `request` as a preview tab while the tab the user was in stays in front of its
    /// group with the keyboard: Follow shows what an agent changes without pulling the user
    /// out of the agent's pane. A file that already has a tab is left alone.
    pub(in crate::ui::workspace) fn show_file_in_background(
        &mut self,
        request: OpenFile,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.prune(cx);
        let open = self.editors.iter().any(|panel| {
            let document = panel.read(cx).document.read(cx);
            document.target == request.target && document.path == request.path
        });
        if open {
            return;
        }
        let holder = self.focused;
        let focus = window.focused(cx);
        self.show_file(request, window, cx);
        let dock = self.dock.clone();
        // After the dock has placed and activated the new tab.
        window.defer(cx, move |window, cx| {
            if let Some(holder) = holder {
                dock.update(cx, |dock, cx| dock.select_panel(holder, window, cx));
            }
            if let Some(focus) = focus {
                focus.focus(window, cx);
            }
        });
    }

    /// Moves a new tab right after the tab it was opened from; `Replacing` then closes that
    /// source tab unless it holds unsaved or in-flight edits.
    fn place_beside_source(
        &mut self,
        panel: &Entity<EditorPanel>,
        placement: &TabPlacement,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (TabPlacement::Beside(source) | TabPlacement::Replacing(source)) = placement else {
            return;
        };
        let Some(source_panel) = self
            .editors
            .iter()
            .find(|candidate| {
                *candidate != panel && candidate.read(cx).document.entity_id() == source.entity_id()
            })
            .cloned()
        else {
            return;
        };
        let Some(group) = source_panel
            .read(cx)
            .group
            .as_ref()
            .and_then(WeakEntity::upgrade)
        else {
            return;
        };
        let source_id = PanelId::from(source_panel.entity_id());
        let (node, source_ix) = {
            let group = group.read(cx);
            let ix = group
                .panels()
                .iter()
                .position(|p| p.panel_id(cx) == source_id);
            (group.node(), ix)
        };
        let Some(source_ix) = source_ix else {
            return;
        };
        let id = PanelId::from(panel.entity_id());
        let target = InsertTarget::Tabs {
            node,
            ix: Some(source_ix + 1),
            activate: true,
        };
        self.dock
            .update(cx, |dock, cx| dock.move_panel(id, target, window, cx));
        let replace = matches!(placement, TabPlacement::Replacing(_)) && {
            let document = source_panel.read(cx).document.read(cx);
            !document.dirty && !document.saving
        };
        if replace {
            self.dock
                .update(cx, |dock, cx| dock.remove_panel(source_panel, window, cx));
            self.prune(cx);
        }
    }
}

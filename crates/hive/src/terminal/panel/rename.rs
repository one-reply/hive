//! The names a user gives a tab or a pane. Both are saved with the layout.

use super::*;
use crate::ui::rename_dialog;

impl TerminalPanel {
    /// The name in the tab bar: the one given to the tab, else the active pane's.
    pub(crate) fn tab_title(&self, cx: &App) -> String {
        match &self.title {
            Some(title) => title.to_string(),
            None => self.active.read(cx).title(cx),
        }
    }

    pub(super) fn rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let automatic = self.active.read(cx).title(cx);
        let current = self.title.clone();
        rename_dialog::open(
            "Rename tab",
            current,
            automatic,
            window,
            cx,
            move |name, cx| {
                // Closed while the dialog was open: nothing left to name.
                let _ = panel.update(cx, |panel, cx| {
                    panel.title = name.map(Into::into);
                    panel.names_changed(cx);
                });
            },
        );
    }

    pub(super) fn rename_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let view = self.active.clone();
        let current = view.read(cx).label.clone();
        let automatic = view.read(cx).automatic_title(cx);
        rename_dialog::open(
            "Rename pane",
            current,
            automatic,
            window,
            cx,
            move |name, cx| {
                view.update(cx, |view, cx| {
                    view.label = name.map(Into::into);
                    cx.notify();
                });
                let _ = panel.update(cx, |panel, cx| panel.names_changed(cx));
            },
        );
    }

    fn names_changed(&self, cx: &mut Context<Self>) {
        self.notify_group(cx);
        self.layout_changed(cx);
    }
}

//! Bringing a center tab to the front, and finding one by its place in the bar.

use super::*;

/// Where to go from the current tab, counting the tab bar from the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::workspace) enum TabJump {
    Next,
    Previous,
    /// Counted from zero.
    Nth(usize),
    Last,
}

/// The index `jump` leads to among `count` tabs, `current` being the one in front. `None`
/// when there is no such tab.
fn target(current: Option<usize>, count: usize, jump: TabJump) -> Option<usize> {
    let last = count.checked_sub(1)?;
    match jump {
        TabJump::Next => Some(current.map_or(0, |ix| (ix + 1) % count)),
        TabJump::Previous => Some(current.and_then(|ix| ix.checked_sub(1)).unwrap_or(last)),
        TabJump::Nth(ix) => (ix < count).then_some(ix),
        TabJump::Last => Some(last),
    }
}

impl ProjectCenter {
    pub(in crate::ui::workspace) fn jump_tab(
        &mut self,
        jump: TabJump,
        window: &mut Window,
        cx: &mut App,
    ) {
        let ids = self.center_tabs(cx);
        let current = self
            .focused_tab(&ids, window, cx)
            .and_then(|id| ids.iter().position(|candidate| *candidate == id));
        if let Some(ix) = target(current, ids.len(), jump) {
            self.show_tab(ids[ix], window, cx);
        }
    }

    /// The center's tabs in the order of the tab bar.
    pub(super) fn center_tabs(&self, cx: &App) -> Vec<PanelId> {
        self.dock
            .read(cx)
            .layout(DockPlacement::Center)
            .map(|layout| layout.panels().collect())
            .unwrap_or_default()
    }

    /// The tab with the keyboard, else the one that last had it.
    pub(super) fn focused_tab(
        &self,
        ids: &[PanelId],
        window: &Window,
        cx: &App,
    ) -> Option<PanelId> {
        let dock = self.dock.read(cx);
        ids.iter()
            .copied()
            .find(|id| {
                dock.panel(*id)
                    .is_some_and(|p| p.focus_handle(cx).contains_focused(window, cx))
            })
            .or(self.focused)
    }

    /// Brings `id` to the front and gives it the keyboard.
    pub(super) fn show_tab(&mut self, id: PanelId, window: &mut Window, cx: &mut App) {
        let focus = self.dock.read(cx).panel(id).map(|p| p.focus_handle(cx));
        self.dock
            .update(cx, |dock, cx| dock.select_panel(id, window, cx));
        if let Some(focus) = focus {
            focus.focus(window, cx);
        }
        self.focused = Some(id);
        self.recent_tabs.activate(id);
    }
}

#[cfg(test)]
mod tests {
    use super::{TabJump, target};

    #[test]
    fn next_and_previous_go_around_the_bar() {
        assert_eq!(target(Some(0), 3, TabJump::Next), Some(1));
        assert_eq!(target(Some(2), 3, TabJump::Next), Some(0));
        assert_eq!(target(Some(1), 3, TabJump::Previous), Some(0));
        assert_eq!(target(Some(0), 3, TabJump::Previous), Some(2));
        assert_eq!(target(None, 3, TabJump::Next), Some(0));
        assert_eq!(target(None, 3, TabJump::Previous), Some(2));
    }

    #[test]
    fn a_numbered_tab_is_found_only_if_it_is_there() {
        assert_eq!(target(Some(0), 3, TabJump::Nth(2)), Some(2));
        assert_eq!(target(Some(0), 3, TabJump::Nth(3)), None);
        assert_eq!(target(None, 12, TabJump::Last), Some(11));
    }

    #[test]
    fn nothing_to_go_to_without_tabs() {
        for jump in [
            TabJump::Next,
            TabJump::Previous,
            TabJump::Nth(0),
            TabJump::Last,
        ] {
            assert_eq!(target(None, 0, jump), None);
        }
    }
}

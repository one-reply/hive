//! Rearranging a tab's panes from the keyboard: zooming the active one over the tab, moving
//! the divider beside it and trading places with a neighbor.

use gpui_kit::component::resizable::ResizableState;

use super::super::pane_tree::growth;
use super::*;

/// How far one resize keystroke moves a divider, in logical pixels.
const RESIZE_STEP: f32 = 40.;

impl TerminalPanel {
    /// The panel's handlers for the actions defined in this module and in `rename`.
    pub(super) fn arrange_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &ToggleZoom, window, cx| this.toggle_zoom(window, cx)))
            .on_action(cx.listener(|this, _: &ResizePaneLeft, window, cx| {
                this.resize(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResizePaneRight, window, cx| {
                this.resize(Direction::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResizePaneUp, window, cx| {
                this.resize(Direction::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResizePaneDown, window, cx| {
                this.resize(Direction::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SwapPaneLeft, window, cx| {
                this.swap(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SwapPaneRight, window, cx| {
                this.swap(Direction::Right, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SwapPaneUp, window, cx| {
                    this.swap(Direction::Up, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SwapPaneDown, window, cx| {
                this.swap(Direction::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RenameTab, window, cx| this.rename_tab(window, cx)))
            .on_action(cx.listener(|this, _: &RenamePane, window, cx| this.rename_pane(window, cx)))
    }

    /// Shows the active pane over the whole tab, or all of them again. Not saved.
    pub(super) fn toggle_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A lone pane already fills the tab.
        if matches!(self.panes, PaneTree::Leaf(_)) {
            return;
        }
        self.zoomed = !self.zoomed;
        self.focus_active(window, cx);
        self.notify_group(cx);
    }

    /// Moves the divider beside the active pane one step toward `direction`, ending a zoom.
    /// Nothing happens without a split along that axis.
    fn resize(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let Some((PaneTree::Split { key, children, .. }, ix)) =
            self.panes.enclosing_split(&self.active, direction.axis())
        else {
            return;
        };
        let count = children.len();
        let id = Self::split_id(*key, count);
        let Some((state, _)) = self.split_states.get(&id) else {
            return;
        };
        let state = state.clone();
        // A split that appeared since the last frame has no sizes to move yet.
        if state.read(cx).sizes().len() != count || state.read(cx).container_size() <= px(0.) {
            return;
        }
        let delta = px(growth(ix, count, direction, RESIZE_STEP));
        state.update(cx, |state, cx| {
            let size = state.sizes()[ix] + delta;
            state.resize_panel(ix, size, window, cx);
        });
        let sizes = state
            .read(cx)
            .sizes()
            .iter()
            .map(|s| f32::from(*s))
            .collect();
        self.split_sizes.insert(id, sizes);
        self.zoomed = false;
        self.notify_group(cx);
        self.layout_changed(cx);
    }

    /// Trades the active pane's place with the neighbor on the `direction` side. The sizes
    /// stay with the places, and the keyboard with the pane.
    fn swap(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let sizes = |split: &PaneTree<Entity<TerminalView>>| self.split_sizes_of(split);
        let Some(neighbor) = self
            .panes
            .neighbor(&self.active, direction, &sizes)
            .cloned()
        else {
            return;
        };
        if self.panes.swap(&self.active, &neighbor) {
            self.zoomed = false;
            self.focus_active(window, cx);
            self.notify_group(cx);
            self.layout_changed(cx);
        }
    }

    /// Keeps one resize state for each split, so keys and drags move the same dividers.
    pub(super) fn sync_split_states(&mut self, cx: &mut Context<Self>) {
        let mut ids = Vec::new();
        self.panes.for_each_split(&mut |split| {
            if let PaneTree::Split { key, children, .. } = split {
                ids.push(Self::split_id(*key, children.len()));
            }
        });
        self.split_states.retain(|id, _| ids.contains(id));
        for id in ids {
            self.split_states.entry(id).or_insert_with(|| {
                let state = cx.new(|_| ResizableState::default());
                // A drag changes the state alone; the cached panel view has to be told.
                let subscription = cx.observe(&state, |_, _, cx| cx.notify());
                (state, subscription)
            });
        }
    }
}

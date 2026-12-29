//! Resizable terminal tiles and their close controls.
use super::*;
use gpui_kit::base::motion::{Transition, transition};
use gpui_kit::component::Icon;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use std::time::Duration;

/// Keep the outline inside the grid padding, clear of the divider and the file-drop border.
const FOCUS_INSET: Pixels = px(2.);
const OUTLINE_OPACITY: f32 = 0.32;
const FOCUS_DURATION: Duration = Duration::from_millis(160);
const MARKER_START_WIDTH: Pixels = px(12.);
const MARKER_WIDTH: Pixels = px(40.);
const MARKER_HEIGHT: Pixels = px(2.);

impl TerminalPanel {
    /// Splits become resizable groups. The group id is the split's own key and its child count,
    /// so its sizes survive drags and swaps and reset to equal shares when a pane comes or goes.
    pub(super) fn render_pane(
        &self,
        pane: &PaneTree<Entity<TerminalView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match pane {
            PaneTree::Leaf(view) => self.render_leaf(view, window, cx),
            PaneTree::Split {
                key,
                axis,
                children,
            } => {
                let id = Self::split_id(*key, children.len());
                let group = match axis {
                    Axis::Horizontal => h_resizable(id.clone()),
                    Axis::Vertical => v_resizable(id.clone()),
                };
                let group = match self.split_states.get(&id) {
                    Some((state, _)) => group.with_state(state),
                    None => group,
                };
                let sizes = self.split_sizes.get(&id);
                let children: Vec<_> = children
                    .iter()
                    .enumerate()
                    .map(|(index, child)| {
                        resizable_panel()
                            .when_some(
                                sizes
                                    .and_then(|s| s.get(index))
                                    .copied()
                                    .filter(|s| *s > 0.),
                                |panel, size| panel.size(px(size)),
                            )
                            .child(self.render_pane(child, window, cx))
                    })
                    .collect();
                let panel = cx.entity().downgrade();
                group
                    .children(children)
                    .on_resize(move |state, _, cx| {
                        let sizes = state
                            .read(cx)
                            .sizes()
                            .iter()
                            .map(|s| f32::from(*s))
                            .collect();
                        if let Some(panel) = panel.upgrade() {
                            panel.update(cx, |panel, cx| {
                                panel.split_sizes.insert(id.clone(), sizes);
                                panel.layout_changed(cx);
                            });
                        }
                    })
                    .into_any_element()
            }
        }
    }

    /// A lone pane uses its tab for the name, status and close button. A zoomed pane
    /// keeps its controls but needs no outline while its neighbours are hidden.
    pub(super) fn render_leaf(
        &self,
        view: &Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_id = SharedString::from(format!("terminal-pane-{}", view.entity_id()));
        let pane = div()
            .id(pane_id.clone())
            .relative()
            .size_full()
            .child(view.clone());
        if matches!(self.panes, PaneTree::Leaf(_)) {
            return pane.into_any_element();
        }
        let hover = Hover::new(pane_id.clone(), window, cx);
        let close_hover = Hover::new((ElementId::from(pane_id.clone()), "close"), window, cx);
        let focused = view.read(cx).focus_handle().contains_focused(window, cx);
        let focus_progress = transition(
            (pane_id.clone(), "focus"),
            if focused { 1. } else { 0. },
            Transition::new(FOCUS_DURATION).ease(ease_in_out),
            window,
            cx,
        );
        // The find bar takes this corner while it is open.
        let (label, searching) = {
            let view = view.read(cx);
            (view.label.clone(), view.is_searching())
        };
        let label = label.filter(|_| !searching);
        // Work under way is on the agent's own screen; the badge is for what waits.
        let status = Self::pane_agent_status(view, cx)
            .filter(|status| status.needs_attention() && !searching)
            .map(|status| {
                let slot = (ElementId::from(pane_id), "agent-status");
                // Never built: the statuses above stand still.
                let spinner = |_: &App| Icon::empty();
                agent_status::icon(slot, status, spinner, window, cx).size(PANE_STATUS_ICON)
            });
        let theme = cx.theme();
        let (background, border) = (theme.secondary, theme.border);
        let muted = theme.muted_foreground;
        let close = Button::new(("close-pane", view.entity_id()))
            .cursor_pointer()
            .xsmall()
            .icon(IconName::Close)
            .tooltip_with_action("Close pane", &ClosePane, Some(keymap::TERMINAL_CONTEXT))
            .on_click(cx.listener({
                let view = view.clone();
                move |this, _, window, cx| {
                    // The pane's own handlers must not see a click that just closed it.
                    cx.stop_propagation();
                    this.request_close_pane(view.clone(), window, cx)
                }
            }))
            .smooth_hover(ButtonLook::Ghost, &close_hover, cx);
        pane.on_hover(hover.listener())
            .when(!self.zoomed && (focused || focus_progress > 0.), |pane| {
                pane.child(focus_outline(focused, focus_progress, cx))
            })
            .child(
                h_flex()
                    .absolute()
                    .top(PANE_CLOSE_INSET)
                    .right(PANE_CLOSE_INSET)
                    .items_center()
                    .gap_1()
                    .children(label.map(|label| {
                        div()
                            .max_w(PANE_LABEL_WIDTH)
                            .truncate()
                            .px_1p5()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .bg(background)
                            .text_xs()
                            .text_color(muted)
                            .child(label)
                    }))
                    // No listeners: a click on the badge goes to the terminal.
                    .children(status.map(|status| {
                        h_flex()
                            .size(PANE_CLOSE_SLOT)
                            .justify_center()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .bg(background)
                            .child(status)
                    }))
                    // The button's place is kept, so the name does not move as it comes and
                    // goes. An invisible button must not catch clicks meant for the terminal.
                    .child(
                        div()
                            .size(PANE_CLOSE_SLOT)
                            .when(hover.progress() > 0., |slot| {
                                slot.child(
                                    div()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(border)
                                        .bg(background)
                                        .opacity(hover.progress())
                                        .child(close),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// Paint above the opaque terminal without moving its cells or intercepting clicks.
fn focus_outline(focused: bool, progress: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let accent = crate::ui::theme::readable(theme.ring, theme.background);
    div()
        .absolute()
        .inset(FOCUS_INSET)
        .flex()
        .justify_center()
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_lg()
                .border_1()
                .border_color(accent.opacity(OUTLINE_OPACITY * progress)),
        )
        // Only the pane receiving input has a marker, even while the old outline fades.
        .when(focused, |outline| {
            outline.child(
                div()
                    .w(MARKER_START_WIDTH + (MARKER_WIDTH - MARKER_START_WIDTH) * progress)
                    .h(MARKER_HEIGHT)
                    .rounded_full()
                    .bg(accent),
            )
        })
}

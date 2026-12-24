//! The shortcuts that move between the shown project's center tabs by their order. Bound in
//! `ui::keymap`, where the user can reassign them.

use super::project_center::TabJump;
use super::*;

actions!(
    workspace,
    [
        NextTab,
        PreviousTab,
        GoToTab1,
        GoToTab2,
        GoToTab3,
        GoToTab4,
        GoToTab5,
        GoToTab6,
        GoToTab7,
        GoToTab8,
        GoToLastTab
    ]
);

impl Workspace {
    pub(super) fn tab_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| {
                    this.jump_tab(TabJump::Next, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.jump_tab(TabJump::Previous, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab1, window, cx| {
                this.jump_tab(TabJump::Nth(0), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab2, window, cx| {
                this.jump_tab(TabJump::Nth(1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab3, window, cx| {
                this.jump_tab(TabJump::Nth(2), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab4, window, cx| {
                this.jump_tab(TabJump::Nth(3), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab5, window, cx| {
                this.jump_tab(TabJump::Nth(4), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab6, window, cx| {
                this.jump_tab(TabJump::Nth(5), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab7, window, cx| {
                this.jump_tab(TabJump::Nth(6), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToTab8, window, cx| {
                this.jump_tab(TabJump::Nth(7), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToLastTab, window, cx| {
                this.jump_tab(TabJump::Last, window, cx)
            }))
    }

    fn jump_tab(&mut self, jump: TabJump, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(center) = self.shown.as_ref().and_then(|p| self.centers.get_mut(p)) {
            center.jump_tab(jump, window, cx);
        }
    }
}

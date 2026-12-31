//! Window-level commands stay in reach when the dock is covered or a sidebar is hidden.
use super::*;
use crate::ui::key_hint;

const FULL_TITLE_WIDTH: Rems = rems(68.);

fn compact_title(width: Pixels, rem: Pixels) -> bool {
    width < FULL_TITLE_WIDTH.to_pixels(rem)
}

impl Workspace {
    pub(super) fn render_title(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let compact = compact_title(window.viewport_size().width, window.rem_size());
        let search = Hover::new("command-search", window, cx);
        let location = Hover::new("workspace-location", window, cx);
        let bell = Hover::new("needs-attention", window, cx);
        let left = Hover::new("toggle-sidebar", window, cx);
        let bottom = Hover::new("title-pipelines", window, cx);
        let right = Hover::new("title-right-sidebar", window, cx);
        let count = AppState::get(cx).attention.read(cx).count();
        let pipelines = self.pipelines_open();
        let theme = cx.theme();
        let project = self.projects.read(cx).selection();
        let leading = h_flex()
            .pl_2()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .when_some(project, |row, (project, worktree)| {
                let name = if pipelines {
                    "Pipelines".to_owned()
                } else {
                    worktree
                        .map(|tree| {
                            tree.branch()
                                .map(str::to_owned)
                                .unwrap_or_else(|| tree.name())
                        })
                        .unwrap_or_else(|| project.name.clone())
                };
                row.child(
                    Button::new("workspace-location")
                        .cursor_pointer()
                        .small()
                        .tooltip_with_action("Switch worktree", &QuickSwitch, Some(keymap::CONTEXT))
                        .child(
                            h_flex()
                                .gap_2()
                                .min_w_0()
                                .when(!compact && (worktree.is_some() || pipelines), |row| {
                                    row.child(Icon::new(Lucide::Folder).small())
                                        .child(div().truncate().child(project.name.clone()))
                                })
                                .child(
                                    Icon::new(if pipelines {
                                        Lucide::Workflow
                                    } else {
                                        Lucide::GitBranch
                                    })
                                    .small(),
                                )
                                .child(div().truncate().child(name))
                                .child(Icon::new(Lucide::ChevronDown).xsmall()),
                        )
                        .on_click(|_, window, cx| switcher::open(false, window, cx))
                        .smooth_hover(ButtonLook::Ghost, &location, cx),
                )
            });
        let commands = Button::new("command-search")
            .cursor_pointer()
            .small()
            .icon(Lucide::Search)
            .tooltip_with_action("Command palette", &ShowCommands, Some(keymap::CONTEXT))
            .when(!compact, |button| {
                button.child(
                    h_flex()
                        .gap_3()
                        .text_color(theme::readable(theme.muted_foreground, theme.title_bar))
                        .child("Search or run a command")
                        .children(key_hint::for_action(
                            &ShowCommands,
                            keymap::CONTEXT,
                            window,
                            cx,
                        )),
                )
            })
            .on_click(|_, window, cx| commands::open(window, cx))
            .smooth_hover(ButtonLook::Ghost, &search, cx);
        let controls = h_flex()
            .flex_1()
            .justify_end()
            .gap_1()
            .pr_3()
            .child(
                Button::new("needs-attention")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::Bell)
                    .tooltip_with_action(
                        format!("Needs attention · {count}"),
                        &ShowAttention,
                        Some(keymap::CONTEXT),
                    )
                    .accessibility_label("Needs attention")
                    .when(count > 0, |button| {
                        button.child(
                            div()
                                .rounded_sm()
                                .px_1()
                                .text_xs()
                                .bg(theme.secondary)
                                .text_color(theme.foreground)
                                .child(count.to_string()),
                        )
                    })
                    .on_click(|_, window, cx| switcher::open(true, window, cx))
                    .smooth_hover(ButtonLook::Ghost, &bell, cx),
            )
            .child(
                Button::new("toggle-sidebar")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::PanelLeft)
                    .tooltip_with_action("Toggle sidebar", &ToggleSidebar, Some(keymap::CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_sidebar(&ToggleSidebar, window, cx)
                    }))
                    .panel_toggle(self.sidebar_open, &left, cx),
            )
            .child(
                Button::new("title-pipelines")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::PanelBottom)
                    .tooltip_with_action(
                        "Toggle Pipelines",
                        &TogglePipelines,
                        Some(keymap::CONTEXT),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_pipelines(&TogglePipelines, window, cx)
                    }))
                    .panel_toggle(pipelines, &bottom, cx),
            )
            .child(
                Button::new("toggle-right-sidebar")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::PanelRight)
                    .tooltip_with_action(
                        "Toggle right sidebar",
                        &ToggleGitPanel,
                        Some(keymap::CONTEXT),
                    )
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleGitPanel), cx))
                    .panel_toggle(self.git_open && !pipelines, &right, cx),
            );
        self.animate_title_inset(
            TitleBar::new()
                .h(TITLE_BAR_HEIGHT)
                .border_b_0()
                .bg(theme.title_bar)
                .child(leading)
                .child(commands)
                .child(controls),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{TITLE_BAR_HEIGHT, compact_title, point, px, traffic_light_position};
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, FocusHandle, TestAppContext, Window, div};

    struct Panels {
        workspace: FocusHandle,
        editor: FocusHandle,
        inspector: FocusHandle,
        search: FocusHandle,
    }

    impl Render for Panels {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .track_focus(&self.workspace)
                .child(div().track_focus(&self.editor))
                .child(
                    div()
                        .track_focus(&self.inspector)
                        .child(div().track_focus(&self.search)),
                )
        }
    }

    #[gpui::test]
    fn closing_files_releases_search_focus_and_leaves_editor_focus_alone(cx: &mut TestAppContext) {
        let (panels, cx) = cx.add_window_view(|_, cx| Panels {
            workspace: cx.focus_handle(),
            editor: cx.focus_handle(),
            inspector: cx.focus_handle(),
            search: cx.focus_handle(),
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            panels.update(cx, |panels, cx| {
                for (focused, expected) in [
                    (&panels.search, &panels.workspace),
                    (&panels.editor, &panels.editor),
                ] {
                    focused.focus(window, cx);
                    super::super::release_panel_focus(
                        &panels.inspector,
                        &panels.workspace,
                        window,
                        cx,
                    );
                    assert!(expected.is_focused(window));
                }
            });
        });
    }

    #[test]
    fn centers_window_buttons_in_both_title_bars() {
        assert_eq!(
            traffic_light_position(TITLE_BAR_HEIGHT),
            point(px(17.), px(11.))
        );
        assert_eq!(traffic_light_position(px(44.)), point(px(17.), px(15.)));
    }

    #[test]
    fn large_text_leaves_space_for_the_panel_controls() {
        assert!(!compact_title(px(1440.), px(16.)));
        assert!(compact_title(px(800.), px(16.)));
        assert!(compact_title(px(1200.), px(20.)));
    }
}

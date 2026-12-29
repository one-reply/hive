use crate::{
    terminal::panel::TerminalPanel,
    ui::{
        agent_status, conflict_panel::ConflictPanel, diff_panel::DiffPanel,
        editor_panel::EditorPanel, files_panel::icons, stepped_spinner::SteppedSpinner,
    },
};
use gpui_kit::{
    AnyElement, AnyView, App, Entity, Hsla, IntoElement, Rems, Styled, Window,
    assets::IconName as Lucide,
    component::{ActiveTheme as _, Icon, theme::ThemeColor},
    rems,
};
use hive_core::agent::AgentStatus;
use hive_core::settings::FileIcons;
use std::any::TypeId;

const FILE_ICON_SIZE: Rems = rems(1.);
const PANEL_ICON_SIZE: Rems = rems(14. / 16.);

/// What the agents of a terminal tab are doing, when that is worth showing: a tab without
/// agents, or with idle ones, looks like any terminal.
pub(super) fn agents_status(view: AnyView, cx: &App) -> Option<AgentStatus> {
    let terminal = view.downcast::<TerminalPanel>().ok()?;
    Some(terminal.read(cx).agent_status(cx)).filter(|status| *status != AgentStatus::Idle)
}

/// The icon before a tab's title: `agents`, the status from [`agents_status`], in place of
/// the panel's own icon. `working` is the tab bar's spinner clock.
pub(super) fn render(
    view: AnyView,
    agents: Option<AgentStatus>,
    working: &Entity<SteppedSpinner>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let Some(status) = agents else {
        return of_panel(view, cx);
    };
    let slot = ("tab-agent-status", view.entity_id());
    let spinner = |cx: &App| working.read(cx).icon(cx);
    let icon = agent_status::icon(slot, status, spinner, window, cx);
    Some(icon.size(PANEL_ICON_SIZE).flex_none().into_any_element())
}

/// The icon of the panel itself: a file's type, the terminal or the Git glyph.
pub(super) fn of_panel(view: AnyView, cx: &App) -> Option<AnyElement> {
    match view.downcast::<EditorPanel>() {
        Ok(editor) => {
            let document = editor.read(cx).document.read(cx);
            let mode = document.file_icons(cx);
            (mode != FileIcons::Off)
                .then(|| icons::render(&document.path, false, false, mode, FILE_ICON_SIZE, cx))
        }
        Err(view) => panel_glyph(view.entity_type(), cx.theme()).map(|(glyph, color)| {
            Icon::new(glyph)
                .size(PANEL_ICON_SIZE)
                .text_color(color)
                .flex_none()
                .into_any_element()
        }),
    }
}

fn panel_glyph(panel: TypeId, theme: &ThemeColor) -> Option<(Lucide, Hsla)> {
    if panel == TypeId::of::<TerminalPanel>() {
        Some((Lucide::Terminal, theme.muted_foreground))
    } else if panel == TypeId::of::<DiffPanel>() || panel == TypeId::of::<ConflictPanel>() {
        Some((Lucide::GitBranch, theme.muted_foreground))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_and_git_tabs_keep_distinct_shapes_in_both_modes() {
        for theme in [ThemeColor::light(), ThemeColor::dark()] {
            assert_eq!(
                panel_glyph(TypeId::of::<TerminalPanel>(), &theme),
                Some((Lucide::Terminal, theme.muted_foreground))
            );
            for panel in [TypeId::of::<DiffPanel>(), TypeId::of::<ConflictPanel>()] {
                assert_eq!(
                    panel_glyph(panel, &theme),
                    Some((Lucide::GitBranch, theme.muted_foreground))
                );
            }
            assert_eq!(panel_glyph(TypeId::of::<EditorPanel>(), &theme), None);
        }
    }
}

use crate::{
    terminal::panel::TerminalPanel,
    ui::{
        conflict_panel::ConflictPanel, diff_panel::DiffPanel, editor_panel::EditorPanel,
        files_panel::icons,
    },
};
use gpui_kit::{
    AnyElement, AnyView, App, Hsla, IntoElement, Rems, Styled,
    assets::IconName as Lucide,
    component::{ActiveTheme as _, Icon, theme::ThemeColor},
    rems,
};
use hive_core::settings::FileIcons;
use std::any::TypeId;

const FILE_ICON_SIZE: Rems = rems(1.);
const PANEL_ICON_SIZE: Rems = rems(14. / 16.);

pub(super) fn render(view: AnyView, cx: &App) -> Option<AnyElement> {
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
        Some((Lucide::SquareSplitHorizontal, theme.green))
    } else if panel == TypeId::of::<DiffPanel>() || panel == TypeId::of::<ConflictPanel>() {
        Some((Lucide::GitBranch, theme.red))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_and_git_panels_use_the_shell_and_git_colors_in_both_themes() {
        for theme in [ThemeColor::light(), ThemeColor::dark()] {
            assert_eq!(
                panel_glyph(TypeId::of::<TerminalPanel>(), &theme),
                Some((Lucide::SquareSplitHorizontal, theme.green))
            );
            for panel in [TypeId::of::<DiffPanel>(), TypeId::of::<ConflictPanel>()] {
                assert_eq!(
                    panel_glyph(panel, &theme),
                    Some((Lucide::GitBranch, theme.red))
                );
            }
            assert_eq!(panel_glyph(TypeId::of::<EditorPanel>(), &theme), None);
        }
    }
}

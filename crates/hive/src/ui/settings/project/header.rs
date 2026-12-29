//! The top of a project's page: its badge, name and path, and what kind of project it is.

use super::*;

const TILE: Pixels = px(52.);
const TILE_BADGE: Pixels = px(28.);
const TILE_RADIUS: Pixels = px(12.);

impl ProjectPage {
    pub(super) fn render_header(&self, snapshot: &Snapshot, cx: &App) -> Div {
        let theme = cx.theme();
        let color = project_badge::color(&snapshot.identity, snapshot.ix);
        let tile = div()
            .size(TILE)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(TILE_RADIUS)
            .bg(theme.group_box)
            .child(project_badge::render(
                &snapshot.identity,
                &snapshot.name,
                color,
                TILE_BADGE,
            ));
        let kind = if snapshot.is_git { "Git" } else { "Folder" };
        h_flex().gap_4().items_center().child(tile).child(
            v_flex()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(snapshot.name.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(self.path.display().to_string()),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(chip(kind, cx))
                        .child(chip(host_label(&self.host), cx)),
                ),
        )
    }
}

/// What a project is and where it lives.
fn chip(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .px_1p5()
        .rounded_md()
        .bg(theme.button)
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(crate::ui::theme::readable(
            theme.muted_foreground,
            theme.background.blend(theme.button),
        ))
        .child(text.into())
}

fn host_label(host: &Host) -> SharedString {
    match host {
        Host::Local => "This Mac".into(),
        Host::Ssh { target } => format!("SSH · {target}").into(),
    }
}

//! The status lines above and below the tree: they unfold as they appear and fold away
//! after they go, instead of shifting the tree in one jump.
use super::{FilesPanel, META_SIZE};
use crate::ui::disclosure::{lingering, openness, reveal};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::Button, h_flex};
use gpui_kit::*;

impl FilesPanel {
    /// The selection count and the index limit, above the inline form.
    pub(super) fn status_notices(
        &self,
        truncated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut notices = Vec::new();
        let selected = (self.selection.count() > 1).then_some(self.selection.count());
        if let Some((count, amount)) = lingering("files-selection", selected, window, cx) {
            let label = format!("{count} files selected");
            let status = div()
                .id("files-selection-status")
                .role(Role::Status)
                .aria_label(label.clone())
                .px_2()
                .pb_1()
                .text_size(rems(META_SIZE / 16.))
                .text_color(cx.theme().muted_foreground)
                .child(label);
            notices.push(reveal("files-selection", amount, status));
        }
        let amount = openness("files-truncated", truncated, window, cx);
        if amount > 0. {
            let note = div()
                .px_2()
                .pb_2()
                .text_size(rems(META_SIZE / 16.))
                .text_color(cx.theme().muted_foreground)
                .child("Index limited to 100,000 files");
            notices.push(reveal("files-truncated", amount, note));
        }
        notices
    }

    /// A running transfer and the last failure, below the inline form.
    pub(super) fn operation_notices(
        &self,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut notices = Vec::new();
        let bytes = self.files.read(cx).transfer_bytes();
        if let Some((bytes, amount)) = lingering("files-transfer", bytes, window, cx) {
            let transfer = h_flex()
                .px_2()
                .justify_between()
                .child(format!("Transferred {} KiB", bytes / 1024))
                .child(
                    Button::new("stop-transfer")
                        .label("Cancel")
                        .small()
                        .cursor_pointer()
                        .on_click(
                            cx.listener(|this, _, _, cx| this.files.read(cx).cancel_transfer()),
                        ),
                );
            notices.push(reveal("files-transfer", amount, transfer));
        }
        let error = self.operation_error.clone().or(error);
        if let Some((error, amount)) = lingering("files-error", error, window, cx) {
            let text = div()
                .px_2()
                .pb_2()
                .text_size(rems(META_SIZE / 16.))
                .text_color(cx.theme().danger)
                .child(error);
            notices.push(reveal("files-error", amount, text));
        }
        notices
    }
}

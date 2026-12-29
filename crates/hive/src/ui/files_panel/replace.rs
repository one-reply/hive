//! Replace All under Content search: the replacement field and the review dialog. Building
//! the preview and applying it belong to `Files` and `Documents`.
use super::*;
use crate::state::documents::ReplacePreview;
use crate::ui::{count::counted, text_field::TextField};
use gpui_kit::component::{
    Icon,
    dialog::DialogButtonProps,
    input::{Input, InputEvent, InputState},
    notification::Notification,
};
use std::sync::Arc;

const DIALOG_WIDTH: Pixels = px(740.);
const LIST_HEIGHT: Pixels = px(340.);
const ROW_HEIGHT: Pixels = px(25.);

pub(super) fn input(
    window: &mut Window,
    cx: &mut Context<FilesPanel>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Replace…"));
    let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
        if let InputEvent::PressEnter { .. } = event {
            this.replace_all(window, cx);
        }
    });
    (input, subscription)
}

impl FilesPanel {
    pub(super) fn replace_field(
        &self,
        available: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = Hover::new("replace-all", window, cx);
        let input = &self.replace_input;
        h_flex()
            .px_2()
            .pb_2()
            .gap_1()
            .child(
                div().flex_1().min_w_0().child(TextField::input(
                    Input::new(input)
                        .aria_label("Replace")
                        .prefix(
                            Icon::new(Lucide::Replace)
                                .small()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .cleanable(true)
                        .disabled(!available),
                    input,
                    cx,
                )),
            )
            .child(
                Button::new("replace-all")
                    .cursor_pointer()
                    .icon(Lucide::ReplaceAll)
                    .accessibility_label("Replace all")
                    .tooltip("Replace All… (review before it changes anything)")
                    .disabled(!available)
                    .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx)))
                    .smooth_hover(ButtonLook::Ghost, &hover, cx),
            )
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replacement = self.replace_input.read(cx).value().to_string();
        let task = match self.files.read(cx).replace_preview(replacement, cx) {
            Ok(task) => task,
            Err(error) => {
                window.push_notification(Notification::info(error), cx);
                return;
            }
        };
        let files = self.files.clone();
        window
            .spawn(cx, async move |cx| {
                let result = match task.await {
                    Ok(preview) => Ok(cx
                        .background_executor()
                        .spawn(async move {
                            let rows = Arc::new(preview.rows());
                            (preview, rows)
                        })
                        .await),
                    Err(error) => Err(error),
                };
                let _ = cx.update(|window, cx| match result {
                    Ok((preview, rows)) => review(files, preview, rows, window, cx),
                    Err(error) => window.push_notification(Notification::error(error), cx),
                });
            })
            .detach();
    }
}

fn review(
    files: Entity<Files>,
    preview: Arc<ReplacePreview>,
    rows: Arc<Vec<String>>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!(
        "Replace {} in {}",
        counted(preview.edit_count(), "match", "matches"),
        counted(preview.file_count(), "file", "files")
    );
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let rows = rows.clone();
        let (files, preview) = (files.clone(), preview.clone());
        dialog
            .title(title.clone())
            .w(DIALOG_WIDTH)
            .max_w(DIALOG_WIDTH)
            .child(
                uniform_list("replace-preview", rows.len(), move |range, _, _| {
                    range
                        .map(|ix| {
                            div()
                                .px_2()
                                .h(ROW_HEIGHT)
                                .overflow_hidden()
                                .child(rows[ix].clone())
                        })
                        .collect::<Vec<_>>()
                })
                .h(LIST_HEIGHT),
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Apply to buffers")
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        apply(files.clone(), &preview, window, cx);
                        true
                    }),
            )
    });
}

/// The files open with the replacements unsaved; a refused preview offers a fresh search.
fn apply(files: Entity<Files>, preview: &ReplacePreview, window: &mut Window, cx: &mut App) {
    let task = preview.apply(window, cx);
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| {
                // Either way the results are out of date: the buffers changed, or the files did.
                files.update(cx, |files, cx| files.rerun_content_search(cx));
                if let Err(error) = result {
                    window.open_alert_dialog(cx, move |dialog, _, _| {
                        dialog
                            .title("Replace could not be applied")
                            .child(error.clone())
                    });
                }
            });
        })
        .detach();
}

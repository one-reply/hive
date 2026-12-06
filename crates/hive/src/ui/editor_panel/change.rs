//! The changed block under the caret (a gutter mark): a card with the committed text it
//! replaced, and Revert, which puts that text back as one undo step.
//!
//! Staging stays in the diff: Git's hunks carry context lines and merge nearby edits, so one
//! gutter block is not one stageable hunk. Show Diff opens the file's diff for that.
use super::*;
use crate::state::documents::Change;
use gpui_kit::component::input::Rope;
use gpui_kit::component::{WindowExt as _, notification::Notification};
use hive_core::git::gutter::Kind;

const WIDTH: Pixels = px(620.);
const MARGIN: Pixels = px(8.);
/// Lines of committed text the card shows before it scrolls.
const VISIBLE_LINES: usize = 12;

pub(super) struct ChangeCard {
    change: Change,
    original: Option<Entity<EditorState>>,
    anchor: Point<Pixels>,
    /// The buffer the change was found in; any edit makes the card stale.
    origin: Rope,
}

impl EditorPanel {
    fn change_at_cursor(&self, cx: &App) -> Option<(Change, Rope)> {
        let change = self.gutter.read(cx).change_at_cursor(cx)?;
        Some((
            change,
            self.document.read(cx).editor.read(cx).text().clone(),
        ))
    }

    pub(super) fn show_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((change, origin)) = self.change_at_cursor(cx) else {
            window.push_notification(Notification::info("No changed lines at the caret."), cx);
            return;
        };
        let anchor = {
            let editor = self.document.read(cx).editor.read(cx);
            editor
                .range_to_bounds(&(editor.cursor()..editor.cursor()))
                .map(|bounds| point(bounds.left(), bounds.bottom() + MARGIN))
                .unwrap_or(editor.input_bounds().origin)
        };
        let original = (!change.original.is_empty()).then(|| {
            let language = hive_core::files::editor_language(&self.document.read(cx).path);
            // The block ends with its newline; shown as is it would add an empty last line.
            let text = change
                .original
                .strip_suffix('\n')
                .unwrap_or(&change.original)
                .to_owned();
            cx.new(|cx| {
                let mut editor = EditorState::new(window, cx).language(language);
                editor.set_value(text, window, cx);
                editor
            })
        });
        self.change_card.open(ChangeCard {
            change,
            original,
            anchor,
            origin,
        });
        cx.notify();
    }

    pub(super) fn revert_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.document.read(cx).editor.read(cx).text().clone();
        let card = self
            .change_card
            .as_open()
            .map(|card| (card.origin == current).then(|| card.change.clone()));
        self.change_card.close();
        let change = match card {
            Some(change) => change,
            None => self.change_at_cursor(cx).map(|(change, _)| change),
        };
        let Some(change) = change else {
            window.push_notification(Notification::info("No changed lines at the caret."), cx);
            return;
        };
        self.document
            .update(cx, |d, cx| d.revert_change(&change, window, cx));
        self.focus_editor(window, cx);
    }

    pub(super) fn close_change_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_card.close();
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.document
            .read(cx)
            .editor
            .focus_handle(cx)
            .focus(window, cx);
    }

    pub(super) fn render_change_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (card, sample) = self.change_card.shown("change-card", window, cx)?;
        if self.document.read(cx).editor.read(cx).text() != &card.origin {
            return None;
        }
        let [revert, diff, close] =
            ["change-revert", "change-diff", "change-close"].map(|id| Hover::new(id, window, cx));
        let line_height = window.line_height();
        let body = match &card.original {
            Some(original) => {
                let lines = card.change.original.lines().count().clamp(1, VISIBLE_LINES);
                div()
                    .h(line_height * lines as f32 + MARGIN * 2.)
                    .child(
                        Editor::new(original)
                            .readonly(true)
                            .bordered(false)
                            .size_full(),
                    )
                    .into_any_element()
            }
            None => div()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("These lines are new; the last commit has nothing here.")
                .into_any_element(),
        };
        let content = v_flex()
            .id("change-card")
            // Keeps a click in the card off the editor underneath, which would move the caret.
            .occlude()
            .w(WIDTH)
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .shadow_md()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_change_card(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                h_flex()
                    .p_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(title(card.change.kind)),
                    )
                    .child(
                        Button::new("change-revert")
                            .small()
                            .cursor_pointer()
                            .icon(Lucide::Undo2)
                            .label("Revert")
                            .tooltip("Put the committed lines back (one undo step)")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.revert_change(window, cx)),
                            )
                            .smooth_hover(ButtonLook::Ghost, &revert, cx),
                    )
                    .child(
                        Button::new("change-diff")
                            .small()
                            .cursor_pointer()
                            .label("Show Diff")
                            .tooltip("Open the file's diff, where hunks can be staged")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.change_card.close();
                                this.show_changes(false, window, cx);
                                cx.notify();
                            }))
                            .smooth_hover(ButtonLook::Ghost, &diff, cx),
                    )
                    .child(
                        Button::new("change-close")
                            .small()
                            .cursor_pointer()
                            .icon(Lucide::X)
                            .tooltip("Close (Esc)")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.close_change_card(window, cx)
                                }),
                            )
                            .smooth_hover(ButtonLook::Ghost, &close, cx),
                    ),
            )
            .child(body);
        Some(
            deferred(
                anchored()
                    .position(card.anchor)
                    .snap_to_window_with_margin(MARGIN)
                    .child(popup_motion(content, sample, window, cx)),
            )
            .into_any_element(),
        )
    }
}

fn title(kind: Kind) -> &'static str {
    match kind {
        Kind::Added => "Added lines",
        Kind::Deleted => "Deleted lines · committed text",
        Kind::Modified => "Changed lines · committed text",
    }
}

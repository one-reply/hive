//! Commit composer and its staged-change controls.
use super::*;

mod actions;
mod generating;
mod menu;
mod resize;

pub(super) use menu::ActionsMenu;
pub(super) use resize::{MessageResize, MessageSize};

/// Keeps the AI button clear of the message's scrollbar, which `TextField` draws in a 16px
/// track at the field's right edge (gpui-kit's default track width).
const AI_BUTTON_RIGHT: Pixels = px(14.);
/// Room the message text keeps free on the right for the AI button.
const MESSAGE_TRAILING_ROOM: Pixels = px(42.);

impl GitPanel {
    pub(super) fn generate_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = {
            let git = self.git.read(cx);
            if git.is_busy()
                || git
                    .status
                    .as_ref()
                    .is_none_or(|s| s.has_conflicts() || staged_count(s) == 0)
            {
                return;
            }
            let Some(target) = git.target.clone() else {
                return;
            };
            target
        };
        let recipe = AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .commit_message
            .clone();
        if !recipe.is_configured() {
            crate::ui::settings::open_git(cx);
            return;
        }
        // Clicking the button leaves focus in the textarea; end any uncommitted IME mark and
        // capture what is shown so regeneration replaces it cleanly (or restores it on Stop).
        self.sync_message_draft(target, window, cx);
        self.git
            .update(cx, |git, cx| git.generate_message(recipe, cx));
    }

    pub(in crate::ui::git_panel) fn sync_message_draft(
        &self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.message.update(cx, |message, cx| {
            gpui_kit::EntityInputHandler::unmark_text(message, window, cx);
            message.value().to_string()
        });
        self.git
            .update(cx, |git, cx| git.set_draft(target, current, cx));
    }

    pub(super) fn footer(
        &self,
        status: Option<&Status>,
        busy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let staged = status.map(staged_count).unwrap_or(0);
        let generating = self.git.read(cx).is_generating();
        // A confirmation is about to take the focus: nothing typed here meanwhile may end
        // up answering it.
        let preparing = self.git.read(cx).is_preparing();
        let conflicts = status.is_some_and(Status::has_conflicts);
        let generate_hover = Hover::new("generate-commit-message", window, cx)
            .enabled(!busy && !conflicts && staged > 0);
        v_flex()
            .relative()
            .p_3()
            .gap_2()
            .child(self.message_resize_handle(cx))
            .child(
                div()
                    .relative()
                    .when(generating, |field| field.child(generating::rim()))
                    .child(
                        TextField::textarea(
                            Textarea::new(&self.message)
                                .pr(MESSAGE_TRAILING_ROOM)
                                .when_some(self.message_size.height(), |area, height| {
                                    area.h(height)
                                })
                                .disabled(generating || preparing),
                            &self.message,
                            cx,
                        )
                        .when(generating, TextField::without_focus_ring),
                    )
                    .child(self.message_size.measure())
                    .child(
                        div().absolute().top_1().right(AI_BUTTON_RIGHT).child(
                            Button::new("generate-commit-message")
                                .cursor_pointer()
                                .small()
                                .icon(Lucide::Sparkles)
                                .loading(generating)
                                .accessibility_label("Generate commit message with AI")
                                .disabled(busy || conflicts || staged == 0)
                                .tooltip(if generating {
                                    "Generating · Stop is next to the commit button"
                                } else if conflicts {
                                    "Resolve conflicts first"
                                } else if staged == 0 {
                                    "Stage changes to enable AI generation"
                                } else {
                                    "Generate a new commit message · configure in Git settings"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.generate_message(window, cx)
                                }))
                                .smooth_hover(ButtonLook::Ghost, &generate_hover, cx),
                        ),
                    ),
            )
            .child(self.commit_actions(status, busy, window, cx))
    }
}

impl GitPanel {
    /// Drag the footer's top edge to make the message taller; double-click restores it.
    fn message_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("commit-message-resize")
            .absolute()
            .top(-resize::HANDLE_HEIGHT / 2.)
            .left_0()
            .right_0()
            .h(resize::HANDLE_HEIGHT)
            .occlude()
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.message_size.begin(event.position.y)
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.message_size.end()),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.message_size.end()),
            )
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 && this.message_size.reset() {
                    cx.notify();
                }
            }))
            .on_drag(MessageResize, |_, _, _, cx| cx.new(|_| MessageResize))
    }
}

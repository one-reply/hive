//! Commit composer and its staged-change controls.
use super::*;

mod actions;
mod generating;
mod menu;
mod resize;

pub(super) use menu::ActionsMenu;
use resize::MessageResize;
pub(super) use resize::MessageSize;

/// Keeps the AI button clear of the message's scrollbar, which `TextField` draws in a 16px
/// track at the field's right edge (gpui-kit's default track width).
const AI_BUTTON_RIGHT: Pixels = px(14.);
/// Room the message text keeps free on the right for the AI button.
const MESSAGE_TRAILING_ROOM: Pixels = px(42.);
// Match gpui-component's hovered pane divider without drawing its full-width border.
const GRIP_WIDTH: Pixels = px(20.);
const GRIP_HEIGHT: Pixels = px(3.);
const GRIP_OPACITY: f32 = 0.35;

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
            .child(
                div()
                    .relative()
                    .debug_selector(|| "commit-message".into())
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
            .child(self.message_resize_handle(window, cx))
            .child(self.commit_actions(status, busy, window, cx))
    }
}

impl GitPanel {
    /// Cover the footer's top padding and the top edge of the field, above the text input.
    fn message_resize_handle(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = Hover::new("commit-message-resize", window, cx);
        let progress = if self.message_size.is_dragging() {
            1.
        } else {
            hover.progress()
        };
        h_flex()
            .id("commit-message-resize")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h_4()
            .pb_1()
            .justify_center()
            .child(
                div()
                    .debug_selector(|| "commit-message-grip".into())
                    .w(GRIP_WIDTH * progress)
                    .h(GRIP_HEIGHT)
                    .rounded_full()
                    .bg(cx.theme().muted_foreground)
                    .opacity(GRIP_OPACITY * progress),
            )
            .occlude()
            .cursor_row_resize()
            .on_hover(hover.listener())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.message_size.begin(event.position.y);
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_message_resize))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_message_resize))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 && this.message_size.reset() {
                    cx.notify();
                }
            }))
            .on_drag(MessageResize, |_, _, _, cx| cx.new(|_| MessageResize))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<MessageResize>, _, cx| {
                    if this.message_size.drag(event.event.position.y) {
                        cx.notify();
                    }
                }),
            )
    }

    fn finish_message_resize(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.message_size.is_dragging() {
            // A fast drag can end before GPUI delivers its first DragMoveEvent.
            self.message_size.drag(event.position.y);
            self.message_size.end();
            cx.notify();
        }
    }
}

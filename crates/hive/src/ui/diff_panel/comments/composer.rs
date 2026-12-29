//! Keep the draft in its worktree's diff tab while the user visits another session.
use super::*;
use gpui_kit::component::notification::Notification;

const NOTE_ROWS: usize = 3;
const NOTE_HEIGHT_LIMIT: f32 = 0.65;

pub(in crate::ui::diff_panel) struct Composer {
    request: DiffRequest,
    range: DiffLineRange,
    input: Entity<TextareaState>,
    picker: Entity<Picker>,
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    fn focus(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }

    fn note(&self, cx: &App) -> Option<Note> {
        let text = self.input.read(cx).value().to_string();
        (!text.trim().is_empty()).then(|| Note {
            path: self.request.path.clone(),
            source: self.request.source.clone(),
            start: line(self.range.side(), self.range.start()),
            end: line(self.range.end_side(), self.range.end()),
            text,
        })
    }
}

impl DiffPanel {
    pub(in crate::ui::diff_panel) fn add_note(
        &mut self,
        range: DiffLineRange,
        agents: Entity<Agents>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.review.read(cx).blocks.get(range.path()) else {
            return;
        };
        let request = block.entry.request.clone();
        if let Some(editor) = &self.composer
            && !editor.input.read(cx).value().is_empty()
        {
            editor.focus(cx).focus(window, cx);
            if editor.range != range || editor.request.source != request.source {
                window.push_notification(
                    Notification::info("Add the current note to your review or discard it first."),
                    cx,
                );
            }
            return;
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(NOTE_ROWS)
                .placeholder("What should the agent change?")
        });
        let picker = cx.new(|cx| Picker::new(&request.target, agents, window, cx));
        let focus = input.focus_handle(cx);
        let subscriptions = vec![
            cx.observe(&picker, |_, _, cx| cx.notify()),
            Self::track_focus(&focus, window, cx),
        ];
        self.composer = Some(Composer {
            request,
            range,
            input,
            picker,
            _subscriptions: subscriptions,
        });
        self.focus = focus;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui::diff_panel) fn save_note(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &self.composer else {
            return false;
        };
        let Some(note) = editor.note(cx) else {
            return false;
        };
        let target = editor.request.target.clone();
        self.git
            .update(cx, |git, cx| git.add_note(target, note, cx));
        true
    }

    fn close_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer = None;
        self.focus = self.display.read(cx).focus_handle(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn queue_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_note(cx) {
            self.close_note(window, cx);
        } else if let Some(editor) = &self.composer {
            editor.focus(cx).focus(window, cx);
        }
    }

    fn paste_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.composer else {
            return;
        };
        let Some(note) = editor.note(cx) else {
            editor.focus(cx).focus(window, cx);
            return;
        };
        let prompt = review_notes::prompt(&[note]);
        let result = editor
            .picker
            .update(cx, |picker, cx| picker.send(prompt, window, cx));
        if let SendOutcome::Sent(session) = result {
            self.close_note(window, cx);
            if let Some(id) = session {
                AppState::get(cx)
                    .agents
                    .clone()
                    .update(cx, |agents, cx| agents.reveal(id, cx));
            }
        }
    }

    pub(in crate::ui::diff_panel) fn note_card(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let editor = self.composer.as_ref()?;
        let [cancel, save, paste] =
            ["cancel-note", "queue-note", "paste-note"].map(|id| Hover::new(id, window, cx));
        let picker = editor.picker.read(cx);
        let (hint, action) = picker.wording(cx);
        let lines = range_label(editor.range.start(), editor.range.end());
        let header = h_flex()
            .gap_2()
            .text_sm()
            .child(Icon::new(Lucide::MessageSquareText).small())
            .child(div().font_weight(FontWeight::MEDIUM).child("Review note"))
            .child(div().text_color(cx.theme().muted_foreground).child(lines))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(editor.request.path.clone()),
            )
            .child(
                Button::new("queue-note")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::Plus)
                    .label("Add to review")
                    .tooltip("Save this note with the other comments in this worktree")
                    .on_click(cx.listener(|this, _, window, cx| this.queue_note(window, cx)))
                    .smooth_hover(ButtonLook::Ghost, &save, cx),
            )
            .child(
                Button::new("cancel-note")
                    .cursor_pointer()
                    .small()
                    .icon(Lucide::X)
                    .accessibility_label("Discard note")
                    .tooltip("Discard note")
                    .on_click(cx.listener(|this, _, window, cx| this.close_note(window, cx)))
                    .smooth_hover(ButtonLook::Ghost, &cancel, cx),
            );
        let footer = h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(picker.field().small().appearance(false)),
            )
            .child(
                Button::new("paste-note")
                    .cursor_pointer()
                    .small()
                    .label(action)
                    .tooltip(hint)
                    .on_click(cx.listener(|this, _, window, cx| this.paste_note(window, cx)))
                    .smooth_hover(ButtonLook::Primary, &paste, cx),
            );
        Some(
            v_flex()
                .mx_4()
                .my_3()
                .p_3()
                .gap_2()
                .rounded_xl()
                .bg(cx.theme().secondary)
                .id("review-composer")
                .overflow_y_scroll()
                .max_h(relative(NOTE_HEIGHT_LIMIT))
                .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                    if enter.secondary {
                        cx.stop_propagation();
                        this.queue_note(window, cx);
                    }
                }))
                .child(header)
                .child(TextField::textarea(
                    Textarea::new(&editor.input),
                    &editor.input,
                    cx,
                ))
                .children(picker.warning(cx))
                .child(footer),
        )
    }
}

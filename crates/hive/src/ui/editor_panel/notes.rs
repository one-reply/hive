//! The notes between the toolbar and the text: they unfold as they appear and fold away
//! after they go, so the text slides instead of jumping on every save.
use super::*;
use crate::ui::disclosure::{lingering, openness, reveal};

/// What the notes show, read from the document before the panel builds its body.
pub(super) struct Notes {
    pub(super) package: Option<String>,
    pub(super) source_error: Option<String>,
    pub(super) dirty: bool,
    pub(super) error: Option<String>,
    pub(super) conflict: bool,
}

impl EditorPanel {
    pub(super) fn render_notes(
        &self,
        notes: Notes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let mut shown = Vec::new();
        if let Some((note, amount)) = lingering("package-note", notes.package, window, cx) {
            let note = div().px_2().text_xs().text_color(muted).child(note);
            shown.push(reveal("package-note", amount, note));
        }
        if let Some((error, amount)) = lingering("svg-error", notes.source_error, window, cx) {
            let error = div().px_2().text_sm().text_color(muted).child(error);
            shown.push(reveal("svg-error", amount, error));
        }
        let amount = openness("unsaved-note", notes.dirty, window, cx);
        if amount > 0. {
            let note = div()
                .px_2()
                .text_xs()
                .text_color(muted)
                .child("Unsaved buffer · Git diff shows the disk version");
            shown.push(reveal("unsaved-note", amount, note));
        }
        if let Some((error, amount)) = lingering("file-error", notes.error, window, cx) {
            let error = div().p_2().text_color(cx.theme().danger).child(error);
            shown.push(reveal("file-error", amount, error));
        }
        let amount = openness("conflict-note", notes.conflict, window, cx);
        if amount > 0. {
            let hover = Hover::new("file-conflict", window, cx);
            let resolve = Button::new("file-conflict")
                .cursor_pointer()
                .label("File changed on disk · Resolve conflict")
                .on_click(cx.listener(|this, _, window, cx| {
                    actions::resolve_conflict(&this.document, window, cx)
                }))
                .smooth_hover(ButtonLook::Outline, &hover, cx);
            shown.push(reveal("conflict-note", amount, resolve));
        }
        shown
    }
}

//! A confirmation dialog for decisions that can include a note.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Details {
    Required(&'static str),
    Optional(&'static str),
}

impl Details {
    fn submission(self, text: &str) -> Option<String> {
        let note = text.trim();
        (matches!(self, Self::Optional(_)) || !note.is_empty()).then(|| note.to_owned())
    }
}

impl RunView {
    /// Asks for the note behind a decision about `subject`, then applies `decide` to the run.
    pub(super) fn ask_reason(
        title: &'static str,
        subject: String,
        details: Details,
        w: &mut Window,
        cx: &mut Context<Self>,
        decide: impl Fn(String) -> Decision + 'static,
    ) {
        let (label, placeholder) = match details {
            Details::Required(hint) => ("Details", hint),
            Details::Optional(hint) => ("Details (optional)", hint),
        };
        let input = area("", placeholder, w, cx);
        let view = cx.weak_entity();
        let decide = Rc::new(decide);
        w.open_alert_dialog(cx, move |d, _, cx| {
            let (input, view, decide) = (input.clone(), view.clone(), decide.clone());
            d.title(title)
                .child(subtle(subject.clone(), cx))
                .child(paragraph(label, &input, cx))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Save")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let Some(note) = details.submission(&input.read(cx).value()) else {
                                return false;
                            };
                            let decide = decide.clone();
                            let _ = view.update(cx, |v, cx| v.decide(decide(note), cx));
                            true
                        }),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Details;

    #[test]
    fn only_optional_details_allow_a_blank_submission() {
        let optional = Details::Optional("Why accept this risk?");
        let required = Details::Required("What did you observe?");
        for blank in ["", "  \n "] {
            assert_eq!(optional.submission(blank).as_deref(), Some(""));
            assert_eq!(required.submission(blank), None);
        }
        assert_eq!(optional.submission("  Later  ").as_deref(), Some("Later"));
    }
}

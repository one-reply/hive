//! Time to reach a review decision and the time the reviewer says they spent on it.
use super::*;
use crate::ui::dialog::initial_focus;
use hive_core::pipeline::ReviewOutcome;

fn outcome_label(outcome: ReviewOutcome) -> &'static str {
    match outcome {
        ReviewOutcome::Accepted => "Accepted",
        ReviewOutcome::ChangesRequested => "Changes requested",
        ReviewOutcome::ReturnedToQa => "Returned to QA",
    }
}

fn review_minutes(value: &str) -> Result<Option<u32>, ()> {
    if value.is_empty() {
        return Ok(None);
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    value.parse().map(Some).map_err(|_| ())
}

impl RunView {
    pub(super) fn review_decisions(
        &self,
        run: &Run,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let decisions = run.review_decisions();
        if decisions.is_empty() {
            return None;
        }
        let mut section = v_flex().gap_1().child(heading("Review decisions"));
        for (index, decision) in decisions.iter().enumerate().rev() {
            let id = decision.id;
            let minutes = decision.attention_minutes;
            let title = format!("Review {} · {}", index + 1, outcome_label(decision.outcome));
            let mut row = h_flex()
                .gap_2()
                .flex_wrap()
                .child(div().text_sm().child(title.clone()));
            if let Some(elapsed) = decision.elapsed_ms {
                row = row.child(subtle(
                    format!("{} from ready to decision", elapsed::duration(elapsed)),
                    cx,
                ));
            }
            if let Some(minutes) = minutes {
                row = row.child(subtle(
                    format!("{minutes} min active review (reported)"),
                    cx,
                ));
            }
            section = section.child(row.child(button(
                ("review-minutes", index),
                if minutes.is_some() {
                    "Edit review time"
                } else {
                    "Log review time"
                },
                ButtonLook::Outline,
                w,
                cx,
                move |view, w, cx| view.edit_review_time(id, &title, minutes, w, cx),
            )));
        }
        Some(section)
    }

    fn edit_review_time(
        &self,
        id: u64,
        title: &str,
        current: Option<u32>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(current.map(|m| m.to_string()).unwrap_or_default())
                .validate(|value, _| review_minutes(value).is_ok())
        });
        let view = cx.weak_entity();
        let title = title.to_owned();
        let focus = initial_focus(input.focus_handle(cx));
        w.open_alert_dialog(cx, move |dialog, w, cx| {
            focus(w, cx);
            let (view, input) = (view.clone(), input.clone());
            dialog
                .title(title.clone())
                .child(field("Minutes spent actively reviewing", &input, cx))
                .child(subtle("Enter whole minutes. Leave blank to clear.", cx))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Save")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let Ok(minutes) = review_minutes(&input.read(cx).value()) else {
                                return false;
                            };
                            let _ = view.update(cx, |v, cx| {
                                v.decide(Decision::SetReviewMinutes(id, minutes), cx);
                            });
                            true
                        }),
                )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::review_minutes;

    #[test]
    fn only_a_blank_field_clears_reported_time() {
        assert_eq!(review_minutes(""), Ok(None));
        assert_eq!(review_minutes("0"), Ok(Some(0)));
        assert_eq!(review_minutes("12"), Ok(Some(12)));
        for value in ["1.5", "-1", "+0", " ", "forty", "4294967296"] {
            assert!(review_minutes(value).is_err(), "{value}");
        }
    }
}

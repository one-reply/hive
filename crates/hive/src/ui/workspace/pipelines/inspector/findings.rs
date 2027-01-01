//! Where a review sends its findings, and when it stops retrying and asks the user.
use super::*;
use hive_core::pipeline::ReviewRole;

impl TemplateEditor {
    /// Sends a review's findings to the lane named `lane`, or to the lanes they affect. The
    /// canvas draws the return arrow from the recipe, and the open form shows the same route.
    pub(in super::super) fn route(&mut self, review: usize, lane: Option<String>) {
        let Some(step) = self.template.reviews.get_mut(review) else {
            return;
        };
        step.return_lane.clone_from(&lane);
        if self.selected == Item::Review(review) {
            self.inspector.route = lane;
        }
    }

    pub(super) fn review_routing(&self, cx: &mut Context<Self>) -> Div {
        let form = &self.inspector;
        let code = matches!(
            self.selected,
            Item::Review(i) if self.template.reviews.get(i).is_some_and(|s| s.review_role == ReviewRole::Code)
        );
        let mut routes = vec![(None, "Affected lanes".into())];
        routes.extend(
            self.template
                .lanes
                .iter()
                .map(|l| (Some(l.name.clone()), l.name.clone())),
        );
        let mut limits = vec![1, 2, 3, 4, 5];
        if !limits.contains(&form.limit) {
            limits.push(form.limit);
        }
        let options = limits
            .into_iter()
            .map(|n| (n, count(usize::from(n), "round", "rounds")))
            .collect();
        let target = form.route.as_deref().unwrap_or("the lanes they affect");
        section(cx)
            .child(section_title(Lucide::CornerUpLeft, "Findings", cx))
            .child(subtle(findings_summary(target, form.limit, code), cx))
            .child(setting(
                Lucide::Route,
                "Send findings to",
                choice(
                    "stage-route",
                    &form.route,
                    routes,
                    cx,
                    |s: &mut Self, r, _, _| {
                        if let Item::Review(i) = s.selected {
                            s.route(i, r);
                        }
                    },
                ),
                cx,
            ))
            .child(setting(
                Lucide::Repeat,
                if code {
                    "Fix and verify"
                } else {
                    "Automatic repairs"
                },
                choice(
                    "stage-limit",
                    &form.limit,
                    options,
                    cx,
                    |s: &mut Self, n, _, _| s.inspector.limit = n,
                ),
                cx,
            ))
    }
}

/// What happens to a review's findings, in the words of the two settings below it.
fn findings_summary(target: &str, rounds: u8, code: bool) -> String {
    let rounds = count(usize::from(rounds), "round", "rounds");
    if code {
        return format!(
            "The reviewer checks the full change once. Each round sends blocking findings to {target} for a fix, then the reviewer checks only those fixes. Hive asks you if any remain after {rounds}. Repairs for other stages don’t restart this review; changes you ask for do."
        );
    }
    format!(
        "Blocker and major findings go back to {target} to be fixed, then the reviewer checks what changed. If they remain after {rounds}, Hive asks you. Minor findings wait for you at acceptance."
    )
}

#[cfg(test)]
mod tests {
    // Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
    use super::findings_summary;

    #[test]
    fn findings_summary_names_the_target_and_the_round_limit() {
        assert_eq!(
            findings_summary("the lanes they affect", 3, false),
            "Blocker and major findings go back to the lanes they affect to be fixed, then the reviewer checks what changed. If they remain after 3 rounds, Hive asks you. Minor findings wait for you at acceptance."
        );
        assert_eq!(
            findings_summary("Web", 1, false),
            "Blocker and major findings go back to Web to be fixed, then the reviewer checks what changed. If they remain after 1 round, Hive asks you. Minor findings wait for you at acceptance."
        );
    }

    #[test]
    fn code_review_explains_what_one_round_covers() {
        let summary = findings_summary("Web", 1, true);
        assert!(summary.contains("full change once"));
        assert!(summary.contains("to Web for a fix"));
        assert!(summary.contains("checks only those fixes"));
        assert!(summary.contains("after 1 round."));
        assert!(summary.contains("changes you ask for do"));
    }
}

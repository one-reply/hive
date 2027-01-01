//! How much of the change a review looks at: everything once, then only what it has not seen.
//! A code review also stays out of later repairs once its own findings are settled, until the
//! user brings changes it has not reviewed.
use super::{CriterionEvidence, Error, Finding, Phase, Report, ReviewRole, Run, Stage, Ticket};
use std::fmt::Write as _;

/// Opens the prompt of a review that already reported in this run.
pub(super) const UPDATE_PREAMBLE: &str = "You reviewed this work earlier in the same run. Keep every worktree read-only. Review only what changed since then and what those changes can affect. Do not start the whole review over. Apply the stage instructions below within that scope: where they ask for the full change, use the diffs listed after the criteria.";

pub(super) enum Scope<'a> {
    /// The whole change: this review has not reported yet.
    Full,
    /// What changed since the trees in `seen`, which this review last reported on.
    Update {
        seen: &'a [String],
        /// Its findings at that time which the user has not dismissed.
        open: Vec<&'a Finding>,
    },
    /// A code review's own blocking findings and nothing else.
    Verify(Vec<&'a Finding>),
    Complete,
}

impl Scope<'_> {
    pub(super) fn check_findings(&self, findings: &[Finding]) -> Result<(), Error> {
        match self {
            Self::Complete => Err(Error::InactiveAttempt),
            Self::Verify(open) if findings.iter().any(|finding| !open.contains(&finding)) => {
                Err(Error::InvalidInput(
                    "This is a fix verification. Copy unresolved findings with their original lane, severity and description. Put other observations in the summary and resubmit.",
                ))
            }
            _ => Ok(()),
        }
    }
}

impl Run {
    // Older builds queued code review again after every repair, even a QA repair.
    pub(super) fn redundant_review(&self) -> Option<Ticket> {
        let Phase::Review(first) = self.phase else {
            return None;
        };
        self.outstanding.iter().copied().find(|t| {
            matches!(
                self.review_scope(t.review.unwrap_or(first)),
                Scope::Complete
            )
        })
    }

    /// Withdraw a redundant ticket from an older checkpoint without inventing a report.
    pub fn retire_review(&mut self, ticket: Ticket) -> Result<(), Error> {
        let Phase::Review(first) = self.phase else {
            return Err(Error::InactiveAttempt);
        };
        if self.redundant_review() != Some(ticket) {
            return Err(Error::InactiveAttempt);
        }
        let name = &self.template.reviews[ticket.review.unwrap_or(first)].name;
        self.history.push(format!(
            "{name} already finished. Removed the queued repeat."
        ));
        self.finish_review_ticket(first, &ticket);
        Ok(())
    }

    pub(super) fn review_scope(&self, review: usize) -> Scope<'_> {
        if self.is_test() {
            return Scope::Full;
        }
        let step = &self.template.reviews[review];
        // Only accepted reports count. A retried ticket or a failed check isn't a review.
        let standing = self.standing_reports(review);
        let Some(&(last, _)) = standing.first() else {
            return Scope::Full;
        };
        let open = standing
            .iter()
            .filter_map(|(_, report)| match report {
                Report::Review { findings, .. } => Some(findings),
                _ => None,
            })
            .flatten()
            .filter(|f| !self.dismissed_at(review, f));
        if step.review_role == ReviewRole::Code && last.attempt > self.reopened_at {
            let open: Vec<_> = open.filter(|f| f.severity.blocks()).collect();
            let fixes_checked = self
                .stage_reports(Stage::Review(review))
                .filter(|(ticket, _)| ticket.attempt > self.reopened_at)
                .count()
                .saturating_sub(1);
            return if open.is_empty() || fixes_checked >= usize::from(step.limit) {
                Scope::Complete
            } else {
                Scope::Verify(open)
            };
        }
        match self.seen_by(review) {
            Some(seen) if !self.review_trees.is_empty() => Scope::Update {
                seen,
                open: open.collect(),
            },
            // Without both ends of the diff a narrower look could miss a change.
            _ => Scope::Full,
        }
    }

    /// The reports that hold what `review` says now, newest first: its last report and, when
    /// that only rechecked one criterion, the ones it builds on.
    fn standing_reports(&self, review: usize) -> Vec<(Ticket, &Report)> {
        let mut standing = Vec::new();
        for (ticket, report) in self.stage_reports(Stage::Review(review)).rev() {
            standing.push((ticket, report));
            if self.recheck_of(ticket).is_none() {
                break;
            }
        }
        standing
    }

    /// The single criterion `ticket` was sent to check again, if that was all it did.
    fn recheck_of(&self, ticket: Ticket) -> Option<(usize, &str)> {
        self.rechecks
            .iter()
            .find(|(attempt, ..)| *attempt == ticket.attempt)
            .map(|(_, lane, line)| (*lane, line.as_str()))
    }

    /// What `review` claims about one criterion, with the attempt that claimed it. A newer
    /// report without a claim withdraws an older one, unless it rechecked another criterion.
    pub(super) fn claims(
        &self,
        review: usize,
        lane: usize,
        line: &str,
    ) -> Option<(Ticket, Vec<&CriterionEvidence>)> {
        let (ticket, report) = self
            .standing_reports(review)
            .into_iter()
            .find(|(ticket, _)| self.recheck_of(*ticket).is_none_or(|c| c == (lane, line)))?;
        let Report::Review { evidence, .. } = report else {
            return None;
        };
        let claims = evidence
            .iter()
            .filter(|claim| claim.lane == lane && claim.confirms(line))
            .collect();
        Some((ticket, claims))
    }

    /// The trees `review` had in front of it when it last reported.
    fn seen_by(&self, review: usize) -> Option<&[String]> {
        self.seen_trees
            .iter()
            .find(|(by, _)| *by == review)
            .map(|(_, trees)| trees.as_slice())
    }

    /// Records what an accepted report of `review` looked at, which bounds its next look.
    pub(super) fn record_review_scope(&mut self, review: usize, ticket: &Ticket) {
        if !self.review_trees.is_empty() {
            self.seen_trees.retain(|(by, _)| *by != review);
            self.seen_trees.push((review, self.review_trees.clone()));
        }
        if let Some((lane, line)) = &self.qa_focus {
            self.rechecks.push((ticket.attempt, *lane, line.clone()));
        }
    }

    pub(super) fn dismissed_at(&self, review: usize, finding: &Finding) -> bool {
        self.dismissed
            .iter()
            .any(|(gate, accepted)| *gate == review && finding.repeats(accepted))
    }

    pub(super) fn verification_prompt(
        &self,
        mut prompt: String,
        review: usize,
        open: &[&Finding],
    ) -> Result<String, Error> {
        // Another stage's repair may have come in between, so this starts at its own trees.
        let seen = self.seen_by(review).unwrap_or(&self.feedback_trees);
        self.write_tree_diff(seen, &mut prompt);
        self.write_check_results(&mut prompt);
        prompt
            .push_str("\nRecheck each original failure against the repair, its callers and tests.");
        let findings = serde_json::to_string(open)
            .map_err(|_| Error::InvalidInput("Could not prepare the findings for verification."))?;
        let _ = writeln!(prompt, "\nFindings to verify:\n{findings}");
        prompt.push_str(r#"
Report {"kind":"review","summary":"result and evidence for each fix","findings":[]}. For each unresolved or unverified fix, copy the original finding object unchanged into findings. Put updated locations and evidence in the summary. Leave findings empty only when all fixes are confirmed. Mention any other concrete regression in the summary for QA."#);
        Ok(prompt)
    }

    /// What a review that already reported needs to look at only the rest: the diff since
    /// then, its findings of that time and the evidence it can carry over.
    pub(super) fn write_review_update(
        &self,
        review: usize,
        seen: &[String],
        open: &[&Finding],
        prompt: &mut String,
    ) {
        prompt.push_str("\nChanged since your last report:\n");
        if seen == self.review_trees {
            prompt.push_str("No files.\n");
        }
        self.write_tree_diff(seen, prompt);
        if !open.is_empty() {
            prompt.push_str("Your findings then. Report again each one that still holds:\n");
            for finding in open {
                let _ = writeln!(
                    prompt,
                    "- lane {} ({}): {}",
                    finding.lane,
                    finding.severity.label(),
                    finding.description
                );
            }
        }
        if self.qa_focus.is_some() {
            prompt.push_str("Your evidence for the other criteria stands. Leave it out.\n");
            return;
        }
        let evidence: Vec<_> = self
            .criteria()
            .filter_map(|(lane, line)| Some(self.claims(review, lane, line)?.1))
            .flatten()
            .collect();
        if let Ok(evidence) = serde_json::to_string(&evidence)
            && evidence != "[]"
        {
            let _ = writeln!(
                prompt,
                "Your evidence then:\n{evidence}\nCheck again every criterion these changes can affect. Copy the other entries into your report unchanged: a criterion missing from it counts as unconfirmed."
            );
        }
    }
}

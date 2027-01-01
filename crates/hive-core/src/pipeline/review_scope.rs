//! A code reviewer inspects the whole change once. Later rounds can only narrow its list.
use super::{Error, Finding, Phase, Report, ReviewRole, Run, Stage, Ticket};
use std::fmt::Write as _;

pub(super) enum Scope<'a> {
    Full,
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
        let step = &self.template.reviews[review];
        if self.is_test() || step.review_role != ReviewRole::Code {
            return Scope::Full;
        }
        // Only accepted reports count. A retried ticket or a failed check isn't a review.
        let mut reports = self.stage_reports(Stage::Review(review));
        let Some((_, Report::Review { findings, .. })) = reports.next_back() else {
            return Scope::Full;
        };
        if reports.count() >= usize::from(step.limit) {
            return Scope::Complete;
        }
        let open: Vec<_> = findings
            .iter()
            .filter(|f| f.severity.blocks() && !self.dismissed_at(review, f))
            .collect();
        if open.is_empty() {
            Scope::Complete
        } else {
            Scope::Verify(open)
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
        open: &[&Finding],
    ) -> Result<String, Error> {
        self.write_repair_diff(&mut prompt);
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
}

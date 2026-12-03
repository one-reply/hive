//! The repair decision: what the user does with each open issue once a review is out of
//! repair rounds. One answer covers every issue, so the run never stops half decided.
use super::*;

/// What the user decides about one open finding at a repair decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    /// Send it back to be fixed. The note, which may be empty, tells the developer what to
    /// take into account.
    Fix(String),
    /// Accept it as it is, for the stated reason; the review that raised it is asked not to
    /// raise it again.
    Dismiss(String),
}

/// The user's answer to a repair decision.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// One verdict per open finding, in the run's order.
    pub findings: Vec<Verdict>,
    /// One note per failed required check, in the run's order; an empty note adds nothing.
    /// A failed check cannot be accepted as it is: it is always repaired.
    pub checks: Vec<String>,
}

/// What the user added to the issues a repair sends back, by position among the findings
/// still open and among the failed checks. An empty note adds nothing.
#[derive(Default)]
pub(super) struct RepairNotes {
    pub(super) findings: Vec<String>,
    pub(super) checks: Vec<String>,
}

impl RepairNotes {
    pub(super) fn finding(&self, ix: usize) -> Option<&str> {
        non_empty(self.findings.get(ix))
    }

    pub(super) fn check(&self, ix: usize) -> Option<&str> {
        non_empty(self.checks.get(ix))
    }
}

fn non_empty(note: Option<&String>) -> Option<&str> {
    note.map(|note| note.trim()).filter(|note| !note.is_empty())
}

impl Run {
    /// Applies the user's answer to the repair decision. Dismissed findings are remembered
    /// for the review that raised them. Anything left to fix goes back for one more repair,
    /// which no review is charged for; with nothing left the run moves past the review.
    pub fn resolve(&mut self, resolution: Resolution) -> Result<(), Error> {
        let Phase::Decision(ix) = self.phase else {
            return Err(Error::WrongStage("No review is awaiting a decision"));
        };
        let failed = self.commands.iter().filter(|c| !c.success).count();
        if resolution.findings.len() != self.findings.len() || resolution.checks.len() != failed
        {
            return Err(Error::InvalidInput(
                "The open issues changed. Reopen the decision",
            ));
        }
        let unexplained = resolution
            .findings
            .iter()
            .any(|verdict| matches!(verdict, Verdict::Dismiss(reason) if reason.trim().is_empty()));
        if unexplained {
            return Err(Error::InvalidInput(
                "Give a reason for every dismissed finding",
            ));
        }
        let mut notes = RepairNotes {
            findings: Vec::new(),
            checks: resolution.checks,
        };
        let open = std::mem::take(&mut self.findings);
        for (finding, verdict) in open.into_iter().zip(resolution.findings) {
            match verdict {
                Verdict::Fix(note) => {
                    self.findings.push(finding);
                    notes.findings.push(note);
                }
                Verdict::Dismiss(reason) => self.dismiss(ix, finding, reason.trim()),
            }
        }
        if self.findings.is_empty() && failed == 0 {
            self.finish_review(ix);
            return Ok(());
        }
        self.history.push("User authorized another repair".into());
        self.repair(ix, &notes);
        Ok(())
    }

    fn dismiss(&mut self, gate: usize, finding: Finding, reason: &str) {
        self.history.push(format!(
            "User dismissed “{}”: {reason}",
            finding.description
        ));
        // Remembered for the review that reported it, so that review does not raise it again.
        let review = self.reviewer(&finding).unwrap_or(gate);
        self.dismissed.push((review, finding));
    }
}

//! Criterion provenance at the reviewed revision, shared by the gate, the UI and delivery.
use super::{Assignment, Error, Phase, Report, Run};
use serde::{Deserialize, Serialize};
use std::fmt;

pub(super) const PLAN_GUIDANCE: &str = "Choose the 5–7 most important acceptance criteria across all lanes combined. \
    Use fewer for a small change. List observable outcomes in priority order, one per line \
    with one owning lane. Keep detailed test cases, commands and implementation steps in \
    the assignment's task. Each assigned lane needs at least one criterion. The limit is \
    7 total unless more than 7 lanes need work, in which case give each exactly one.";

fn criterion_lines(criteria: &str) -> impl Iterator<Item = &str> {
    criteria
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

pub(super) fn check_plan_size(assignments: &[Assignment]) -> Result<(), Error> {
    // Every assigned lane needs a criterion, even when the plan spans more than seven lanes.
    let limit = 7.max(assignments.len());
    let count = assignments
        .iter()
        .flat_map(|a| criterion_lines(&a.criteria))
        .count();
    if count > limit {
        return Err(Error::InvalidInput(
            "Too many acceptance criteria. Resubmit at most 7 across all lanes, or one per lane \
             if more than 7 lanes need work. Move supporting checks into each assignment's task.",
        ));
    }
    Ok(())
}

/// An explicit user decision for one criterion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CriterionDecision {
    /// The user exercised the scenario and recorded the observation.
    Manual(String),
    /// The user accepted the outstanding risk for this revision, optionally giving a reason.
    Exception(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RecordedDecision {
    lane: usize,
    criterion: String,
    revision: String,
    decision: CriterionDecision,
}

/// The strongest current source for a criterion. A reviewer assessment alone leaves it open.
pub enum EvidenceSource<'a> {
    /// Named test observed in Hive's own execution.
    Test(&'a str),
    /// Explicit decision on this reviewed revision.
    User(&'a CriterionDecision),
    /// Evidence claimed by a named reviewer.
    Reviewer(&'a str, &'a str),
    /// No observation available.
    Missing,
}

impl EvidenceSource<'_> {
    /// Whether this evidence satisfies the human acceptance gate.
    pub fn closes(&self) -> bool {
        matches!(self, Self::Test(_) | Self::User(_))
    }
}

impl fmt::Display for EvidenceSource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Test(test) => write!(f, "Hive test · {test}"),
            Self::User(CriterionDecision::Manual(note)) => write!(f, "Manually verified · {note}"),
            Self::User(CriterionDecision::Exception(note)) if note.trim().is_empty() => {
                f.write_str("Accepted exception")
            }
            Self::User(CriterionDecision::Exception(note)) => {
                write!(f, "Accepted exception · {note}")
            }
            Self::Reviewer(role, note) => write!(f, "Reviewer assessment · {role} · {note}"),
            Self::Missing => f.write_str("Unverified"),
        }
    }
}

impl Run {
    /// Nonempty criteria in plan order with their owning lane.
    pub fn criteria(&self) -> impl Iterator<Item = (usize, &str)> {
        self.lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.is_assigned())
            .flat_map(|(i, l)| criterion_lines(&l.criteria).map(move |s| (i, s)))
    }

    /// Resolve current evidence. Old decisions stay in the run history after a repair.
    pub fn criterion_source<'a>(&'a self, lane: usize, line: &str) -> EvidenceSource<'a> {
        if let Some(decision) = self.decisions.iter().rev().find(|d| {
            d.lane == lane
                && d.criterion == line
                && Some(d.revision.as_str()) == self.review_revision()
        }) {
            return EvidenceSource::User(&decision.decision);
        }
        if let Some(r) = self.regression()
            && r.criterion == line
            && lane == 0
            && r.candidate_revision.is_some()
            && r.candidate_revision == self.review_revision
            && let Some(test) = &r.test
        {
            return EvidenceSource::Test(&test.name);
        }
        let mut assessment = EvidenceSource::Missing;
        for (ticket, phase, report) in self.reports.iter().rev() {
            let (Phase::Review(ix), Report::Review { evidence, .. }) = (phase, report) else {
                continue;
            };
            if self.is_earlier_review(*ticket) {
                continue;
            }
            for claim in evidence
                .iter()
                .filter(|e| e.lane == lane && e.confirms(line))
            {
                if let Some(test) = &claim.test
                    && self.check_revision.is_some()
                    && self.check_revision == self.review_revision
                    && self
                        .commands
                        .iter()
                        .find(|c| c.lane == lane)
                        .is_some_and(|c| c.passed_test(test))
                {
                    return EvidenceSource::Test(test);
                }
                if matches!(assessment, EvidenceSource::Missing)
                    && let Some(step) = self.template.reviews.get(*ix)
                {
                    assessment = EvidenceSource::Reviewer(&step.name, &claim.evidence);
                }
            }
        }
        assessment
    }

    /// Whether a criterion is settled: by a test Hive ran or by the user. In a test run what
    /// a tester saw settles it too: no test of Hive's can run there, and the observation is
    /// what the run is for.
    pub fn criterion_resolved(&self, lane: usize, line: &str) -> bool {
        match self.criterion_source(lane, line) {
            EvidenceSource::Reviewer(..) => self.is_test(),
            source => source.closes(),
        }
    }

    fn check_criterion(&self, lane: usize, line: &str, revision: &str) -> Result<(), Error> {
        if self.phase != Phase::Acceptance
            || self.review_revision() != Some(revision)
            || !self.criteria().any(|c| c == (lane, line))
        {
            return Err(Error::InvalidInput(
                "The criterion or its reviewed revision has changed.",
            ));
        }
        Ok(())
    }

    /// Record the user's observation or explicit exception for the entire reviewed revision.
    pub fn decide_criterion(
        &mut self,
        lane: usize,
        line: &str,
        revision: &str,
        decision: CriterionDecision,
    ) -> Result<(), Error> {
        self.check_criterion(lane, line, revision)?;
        if let CriterionDecision::Manual(note) = &decision
            && note.trim().is_empty()
        {
            return Err(Error::InvalidInput("Enter an observation."));
        }
        self.history
            .push(format!("{line} — {}", EvidenceSource::User(&decision)));
        self.decisions.push(RecordedDecision {
            lane,
            criterion: line.into(),
            revision: revision.into(),
            decision,
        });
        Ok(())
    }

    /// Ask QA to check a criterion again without scheduling a developer.
    pub fn verify_criterion(
        &mut self,
        lane: usize,
        line: &str,
        revision: &str,
    ) -> Result<(), Error> {
        self.check_criterion(lane, line, revision)?;
        self.history
            .push(format!("Requested QA verification · {line}"));
        self.record_review_decision(super::ReviewOutcome::ReturnedToQa);
        self.qa_focus = Some((lane, line.into()));
        // QA alone, also when it otherwise runs together with other reviews.
        let qa = self.template.qa_index();
        self.phase = Phase::Review(qa);
        self.schedule_review(qa);
        Ok(())
    }

    /// Drops uncited passing-test catalogs once a run has ended. Active runs keep up to 256 KiB
    /// of passing names per lane so a later review can cite any of them; a finished run only ever
    /// verifies the names its review reports or regression test actually cited.
    pub(crate) fn compact_finished(&mut self) {
        if !matches!(self.phase, Phase::Accepted | Phase::Cancelled) {
            return;
        }
        let mut cited: std::collections::HashSet<(usize, &str)> = self
            .reports
            .iter()
            .filter_map(|(_, _, report)| match report {
                Report::Review { evidence, .. } => Some(evidence.as_slice()),
                _ => None,
            })
            .flatten()
            .filter_map(|claim| Some((claim.lane, claim.test.as_deref()?)))
            .collect();
        if let Some(test) = self.regression.as_ref().and_then(|r| r.test.as_ref()) {
            cited.insert((0, test.name.as_str()));
        }
        for command in &mut self.commands {
            command
                .passed
                .retain(|name| cited.contains(&(command.lane, name.as_str())));
            command.passed.shrink_to_fit();
        }
    }
}

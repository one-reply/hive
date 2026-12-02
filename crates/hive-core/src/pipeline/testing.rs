//! Runs that test a running app instead of changing code: what they test, where the tester
//! works, and the transitions that differ from a code change.
//!
//! A test run holds exactly one lane, the target. Its folder is the run's own working folder,
//! so criteria, evidence, findings and the user's decisions address it like any lane, and
//! nothing that reads a run needs a second shape for it.
use super::{Error, Lane, Phase, Profile, RecipeKind, Report, ReviewRole, Run, Template, Ticket};
use crate::state::hive_dir;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Folder inside the data folder that holds every test run's working folder.
const FOLDER: &str = "pipeline-runs";
/// Longest target entry Hive keeps: a URL, a bundle id or a path.
const ENTRY_LIMIT: usize = 2048;

/// What a run does: change code in repositories, or test a running app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunKind {
    /// Plan, develop in worktrees, review the changes and deliver them.
    #[default]
    Change,
    /// Plan scenarios and exercise them against a running target. No catch-all variant: a
    /// run of a kind this build does not know is dropped alone on loading, like an unknown
    /// gate, instead of being driven as something it is not.
    Test {
        /// What the testers exercise.
        target: TestTarget,
        /// Repositories the testers may read for context, at their current checkout.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            with = "crate::path_encoding::many"
        )]
        context: Vec<PathBuf>,
    },
}

impl RunKind {
    pub(super) fn is_change(&self) -> bool {
        *self == Self::Change
    }
}

/// The running app a test run exercises. The default is an empty web target, what a new
/// launch form starts from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestTarget {
    /// Where the app runs.
    pub surface: Surface,
    /// URL, bundle id or path of the app, passed to the testers word for word.
    pub entry: String,
}

impl TestTarget {
    /// Rejects an empty entry and one that cannot be a single line of a prompt.
    pub fn validate(&self) -> Result<(), Error> {
        let entry = self.entry.trim();
        if entry.is_empty() || entry.len() > ENTRY_LIMIT || entry.chars().any(char::is_control) {
            return Err(Error::InvalidInput(
                "Enter what to test: a URL or an app, on one line.",
            ));
        }
        Ok(())
    }
}

/// Where a tested app runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// A web page or web app, opened by URL.
    #[default]
    Web,
    /// An iOS app in the Simulator.
    Ios,
    /// An Android app on an emulator.
    Android,
    /// A desktop app on this Mac.
    Desktop,
    /// Described by the entry alone. Also what a surface from a newer Hive reads as, which
    /// only changes the label: the entry still tells the tester what to open.
    #[serde(other)]
    Other,
}

impl Surface {
    /// Every surface, in menu order.
    pub const ALL: [Self; 5] = [
        Self::Web,
        Self::Ios,
        Self::Android,
        Self::Desktop,
        Self::Other,
    ];

    /// Name shown in the launch form and given to the target's lane.
    pub fn label(self) -> &'static str {
        match self {
            Self::Web => "Web",
            Self::Ios => "iOS",
            Self::Android => "Android",
            Self::Desktop => "Desktop",
            Self::Other => "Other",
        }
    }

    /// What the entry names on this surface, shown under the field.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Web => "A URL, such as https://staging.example.com/checkout.",
            Self::Ios => "A bundle id or the path to a built .app for the Simulator.",
            Self::Android => "A package name or the path to an .apk for the emulator.",
            Self::Desktop => "The app's name or its path on this Mac.",
            Self::Other => "What to open and how, in one line.",
        }
    }
}

/// The working folder of the test run `id`: the testers' current directory, where they keep
/// screenshots and recordings. Removed together with the run.
pub fn run_folder(id: u64) -> PathBuf {
    hive_dir().join(FOLDER).join(id.to_string())
}

impl Run {
    /// Create a test run of `template` against `target`. `context` lists repositories the
    /// testers may read; none of them is changed.
    pub fn new_test(
        id: u64,
        owner: PathBuf,
        task: String,
        template: Template,
        target: TestTarget,
        context: Vec<PathBuf>,
    ) -> Result<Self, Error> {
        if template.kind != RecipeKind::Test {
            return Err(Error::InvalidInput("Choose a test recipe for a test run."));
        }
        target.validate()?;
        if context.iter().any(|path| !path.is_absolute()) {
            return Err(Error::InvalidInput(
                "Choose context repositories on this Mac.",
            ));
        }
        let folder = run_folder(id);
        let lane = Lane {
            name: target.surface.label().into(),
            project: folder.clone(),
            worktree: folder,
            profile: Profile::default(),
            ..Lane::default()
        };
        Self::assemble(
            id,
            owner,
            task,
            template,
            vec![lane],
            RunKind::Test { target, context },
        )
    }

    /// What this run does.
    pub fn kind(&self) -> &RunKind {
        &self.kind
    }

    /// Whether this run tests a running app instead of changing code.
    pub fn is_test(&self) -> bool {
        matches!(self.kind, RunKind::Test { .. })
    }

    /// The tested app, for a test run.
    pub fn test_target(&self) -> Option<&TestTarget> {
        match &self.kind {
            RunKind::Test { target, .. } => Some(target),
            RunKind::Change => None,
        }
    }

    /// Repositories a test run's testers may read; empty for a code change.
    pub fn context(&self) -> &[PathBuf] {
        match &self.kind {
            RunKind::Test { context, .. } => context,
            RunKind::Change => &[],
        }
    }

    /// The registered projects the run works in: its owner, then the repositories of its
    /// lanes or, for a test run, the repositories its testers read. A test run's lane is its
    /// own folder, which is no project of the user's.
    pub fn projects(&self) -> impl Iterator<Item = &Path> {
        let lanes =
            (!self.is_test()).then_some(self.lanes.iter().map(|lane| lane.project.as_path()));
        std::iter::once(self.owner.as_path())
            .chain(lanes.into_iter().flatten())
            .chain(self.context().iter().map(PathBuf::as_path))
    }

    /// The working folder of a test run, where its testers keep their evidence.
    pub fn test_folder(&self) -> Option<&Path> {
        self.is_test()
            .then(|| self.lanes.first().map(|lane| lane.worktree.as_path()))
            .flatten()
    }

    /// Starts another round of every tester with the approved scenarios, for example after a
    /// new deploy. The earlier rounds stay in the history and the reports.
    pub fn test_again(&mut self) -> Result<(), Error> {
        if !self.is_test() || self.phase != Phase::Acceptance {
            return Err(Error::WrongStage("The test results are not open"));
        }
        self.history.push("User asked to test again".into());
        self.begin_qa();
        Ok(())
    }

    /// The task of a code run that fixes what this test run found: the tested task, the
    /// testers' findings and the scenarios nobody confirmed. Screenshots stay named as the
    /// testers named them, without the run folder: the task ends up in a pull request, which
    /// must not carry a path into the user's home. `None` for a code change.
    pub fn fix_task(&self) -> Option<String> {
        use std::fmt::Write;
        let target = self.test_target()?;
        let mut task = format!(
            "Fix what testing found.\n\nTested task: {}\nTarget ({}): {}\n",
            self.task.trim(),
            target.surface.label(),
            target.entry.trim()
        );
        if !self.notes.is_empty() {
            task.push_str("\nFindings:\n");
            for (_, finding) in &self.notes {
                let _ = writeln!(
                    task,
                    "- ({}) {}",
                    finding.severity.label(),
                    finding.description.trim()
                );
            }
        }
        let open: Vec<_> = self
            .criteria()
            .filter(|(lane, line)| {
                matches!(
                    self.criterion_source(*lane, line),
                    super::EvidenceSource::Missing
                )
            })
            .map(|(_, line)| line)
            .collect();
        if !open.is_empty() {
            task.push_str("\nScenarios not confirmed:\n");
            for line in open {
                let _ = writeln!(task, "- {line}");
            }
        }
        Some(task)
    }

    /// How many scenarios a tester or the user saw pass, out of all of them. An accepted
    /// exception is a scenario nobody confirmed.
    pub fn confirmed_scenarios(&self) -> (usize, usize) {
        use super::{CriterionDecision, EvidenceSource};
        let mut confirmed = 0;
        let mut total = 0;
        for (lane, line) in self.criteria() {
            total += 1;
            if matches!(
                self.criterion_source(lane, line),
                EvidenceSource::Reviewer(..) | EvidenceSource::User(CriterionDecision::Manual(_))
            ) {
                confirmed += 1;
            }
        }
        (confirmed, total)
    }

    /// Whether the kind of the run agrees with its recipe and lanes.
    pub(super) fn kind_is_consistent(&self) -> bool {
        match &self.kind {
            RunKind::Change => self.template.kind == RecipeKind::Change,
            RunKind::Test { target, context } => {
                self.template.kind == RecipeKind::Test
                    && self.lanes.len() == 1
                    && self.regression.is_none()
                    && target.validate().is_ok()
                    && context.iter().all(|path| path.is_absolute())
            }
        }
    }

    /// The target, working folder and context repositories as the testers read them.
    pub(super) fn write_test_target(&self, prompt: &mut String) {
        use std::fmt::Write;
        let (Some(target), Some(lane)) = (self.test_target(), self.lanes.first()) else {
            return;
        };
        let _ = writeln!(
            prompt,
            "\nTarget ({}): {}\nWorking folder for screenshots and recordings: {}",
            target.surface.label(),
            target.entry.trim(),
            lane.worktree.display()
        );
        if lane.is_assigned() {
            let _ = writeln!(
                prompt,
                "Test plan: {}\nScenarios:\n{}",
                lane.assignment, lane.criteria
            );
        }
        if !self.context().is_empty() {
            prompt.push_str(
                "Repositories you may read for context, at their current checkout. Do not change them:\n",
            );
            for path in self.context() {
                let _ = writeln!(prompt, "- {}", path.display());
            }
        }
    }

    /// The report contract of the test stage `ticket` runs.
    pub(super) fn test_contract(&self, ticket: &Ticket) -> Result<&'static str, Error> {
        match self.ticket_phase(ticket) {
            Phase::Planning => Ok(TEST_PLAN_CONTRACT),
            Phase::Review(review) if self.is_report(review) => Ok(REPORT_CONTRACT),
            Phase::Review(_) => Ok(TESTING_CONTRACT),
            _ => Err(Error::WrongStage("This gate has no agent")),
        }
    }

    fn is_report(&self, review: usize) -> bool {
        self.template
            .reviews
            .get(review)
            .is_some_and(|step| step.review_role == ReviewRole::Report)
    }

    /// The reports of this round so far, by stage: a later tester skips what is already
    /// known, and the bug report is written from them.
    pub(super) fn write_round_so_far(&self, prompt: &mut String) {
        use std::fmt::Write;
        let round = self
            .reports
            .iter()
            .filter(|(ticket, ..)| ticket.attempt >= self.first_review_attempt);
        let mut wrote = false;
        for (_, phase, report) in round {
            let (
                Phase::Review(review),
                Report::Review {
                    summary,
                    evidence,
                    findings,
                },
            ) = (phase, report)
            else {
                continue;
            };
            let name = self
                .template
                .reviews
                .get(*review)
                .map_or("", |s| s.name.as_str());
            if !wrote {
                prompt.push_str("\nReports of this round so far:\n");
                wrote = true;
            }
            let _ = writeln!(prompt, "\n{name}: {}", summary.trim());
            for item in evidence {
                let _ = writeln!(prompt, "- Passed · {}: {}", item.criterion, item.evidence);
            }
            for finding in findings {
                let _ = writeln!(
                    prompt,
                    "- Finding ({}): {}",
                    finding.severity.label(),
                    finding.description
                );
            }
        }
    }

    /// The bug report of this round: the summary of the report stage, where it says what it
    /// wrote and where. `None` before that stage reports, and in a code change.
    pub fn bug_report(&self) -> Option<&str> {
        self.reports
            .iter()
            .rev()
            .filter(|(ticket, ..)| ticket.attempt >= self.first_review_attempt)
            .find_map(|(_, phase, report)| match (phase, report) {
                (Phase::Review(review), Report::Review { summary, .. })
                    if self.is_test() && self.is_report(*review) =>
                {
                    Some(summary.as_str())
                }
                _ => None,
            })
    }
}

const REPORT_CONTRACT: &str = r#"Do not test the target again and do not repeat the findings above: they are already recorded. Report {"kind":"review","summary":"defects by severity, the paths of bug-report.csv and bug-report.md, and the link to the sheet or tracker when you exported","evidence":[],"findings":[]}."#;

const TEST_PLAN_CONTRACT: &str = r#"Plan the testing only; do not open or change the target yet. Ask the user if necessary. Report {"kind":"plan","assignments":[{"lane":0,"task":"how to test: environment, test data and the order of the scenarios","criteria":"one scenario per line"}]}. Write each scenario as one observable check with its expected result."#;

const TESTING_CONTRACT: &str = r#"Exercise the scenarios against the target and change nothing in any repository. Keep screenshots and recordings in the working folder and name them in your evidence. Report {"kind":"review","summary":"environment, what you exercised and anything you could not verify","evidence":[{"lane":0,"criterion":"exact scenario line","evidence":"steps and the observed result"}],"findings":[{"lane":0,"severity":"major","description":"defect, steps to reproduce, expected and actual result, screenshot file"}]}. Severity is "blocker" (the scenario cannot be completed or data is lost), "major" (a visible defect) or "minor" (polish). Give evidence only for scenarios you exercised and saw pass. A failing scenario gets a finding. A scenario you could not exercise, for example because no suitable tool is available or the target is unreachable, gets neither, and the summary says why."#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_needs_a_single_line_entry() {
        let target = |entry: &str| TestTarget {
            surface: Surface::Web,
            entry: entry.into(),
        };
        assert!(target("https://staging.example.com").validate().is_ok());
        assert!(target("  ").validate().is_err());
        assert!(target("https://a\nb").validate().is_err());
        assert!(target(&"x".repeat(ENTRY_LIMIT + 1)).validate().is_err());
    }

    #[test]
    fn an_unknown_surface_reads_as_other() {
        let surface: Surface = serde_json::from_str(r#""watch""#).unwrap();
        assert_eq!(surface, Surface::Other);
    }

    #[test]
    fn a_code_change_kind_is_not_written() {
        assert!(RunKind::Change.is_change());
        let test = RunKind::Test {
            target: TestTarget {
                surface: Surface::Ios,
                entry: "dev.example.app".into(),
            },
            context: vec![],
        };
        let json = serde_json::to_value(&test).unwrap();
        assert_eq!(json["kind"], "test");
        assert_eq!(json["target"]["surface"], "ios");
        assert!(json.get("context").is_none());
        assert_eq!(serde_json::from_value::<RunKind>(json).unwrap(), test);
    }
}

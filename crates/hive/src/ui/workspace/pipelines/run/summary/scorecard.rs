//! Pure verification scorecard and diff totals computed from a completed run.
use super::*;
use hive_core::pipeline::{
    CheckTally, CriterionDecision, EvidenceSource,
    workspace::{ReviewFile, ReviewRepo},
};

/// Changed file and line counts across one or more repositories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::workspace::pipelines::run) struct DiffSummary {
    pub(in crate::ui::workspace::pipelines::run) files: usize,
    pub(in crate::ui::workspace::pipelines::run) lines: Option<(usize, usize)>,
}

impl DiffSummary {
    pub(in crate::ui::workspace::pipelines::run) fn of_files(files: &[ReviewFile]) -> Option<Self> {
        if files.is_empty() {
            return None;
        }
        let mut added = 0_usize;
        let mut removed = 0_usize;
        let mut any_lines = false;
        for file in files {
            if let Some((a, d)) = file.added.zip(file.removed) {
                added = added.saturating_add(a);
                removed = removed.saturating_add(d);
                any_lines = true;
            }
        }
        Some(Self {
            files: files.len(),
            lines: any_lines.then_some((added, removed)),
        })
    }

    pub(super) fn of_repos(repos: &[ReviewRepo]) -> Option<Self> {
        let mut total_files = 0_usize;
        let mut added = 0_usize;
        let mut removed = 0_usize;
        let mut any_lines = false;
        for repo in repos {
            if let Some(sub) = Self::of_files(&repo.files) {
                total_files = total_files.saturating_add(sub.files);
                if let Some((a, d)) = sub.lines {
                    added = added.saturating_add(a);
                    removed = removed.saturating_add(d);
                    any_lines = true;
                }
            }
        }
        (total_files > 0).then_some(Self {
            files: total_files,
            lines: any_lines.then_some((added, removed)),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChipTone {
    Success,
    Info,
    Warning,
    Muted,
}

impl ChipTone {
    pub(super) fn color(self, cx: &App) -> Hsla {
        match self {
            Self::Success => cx.theme().success,
            Self::Info => cx.theme().info,
            Self::Warning => cx.theme().warning,
            Self::Muted => cx.theme().muted_foreground,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChipTarget {
    Checks,
    Reports,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ScoreChip {
    pub(super) icon: Lucide,
    pub(super) label: String,
    pub(super) tone: ChipTone,
    pub(super) target: Option<ChipTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scorecard {
    pub(super) title: &'static str,
    pub(super) subtitle: String,
    pub(super) chips: Vec<ScoreChip>,
    pub(super) diff: Option<(DiffSummary, bool)>,
}

impl Scorecard {
    pub(super) fn of(run: &Run, repos: Option<&[ReviewRepo]>, since_feedback: bool) -> Self {
        if run.is_test() {
            return Self::for_test(run);
        }
        let repairs = run.repair_rounds();
        let subtitle = if repairs == 0 {
            "Accepted on the first pass".into()
        } else {
            format!(
                "Accepted after {}",
                count(repairs, "automatic repair round", "automatic repair rounds")
            )
        };
        let mut chips = Vec::new();

        let criteria: Vec<_> = run.criteria().collect();
        if !criteria.is_empty() {
            let total = criteria.len();
            let mut verified = 0_usize;
            let mut assessed = 0_usize;
            let mut excepted = 0_usize;
            for &(lane, line) in &criteria {
                match run.criterion_source(lane, line) {
                    EvidenceSource::Test(_)
                    | EvidenceSource::User(CriterionDecision::Manual(_)) => verified += 1,
                    EvidenceSource::Reviewer(..) => assessed += 1,
                    EvidenceSource::User(CriterionDecision::Exception(_)) => excepted += 1,
                    EvidenceSource::Missing => {}
                }
            }
            let resolved = verified + assessed + excepted;
            let (icon, label, tone) = if verified == total {
                (
                    Lucide::ListChecks,
                    format!("{verified}/{total} criteria verified"),
                    ChipTone::Success,
                )
            } else if resolved == total {
                let mut label = format!("{resolved}/{total} criteria");
                if assessed > 0 {
                    label.push_str(&format!(" · {assessed} on review"));
                }
                if excepted > 0 {
                    label.push_str(&format!(
                        " · {}",
                        count(excepted, "exception", "exceptions")
                    ));
                }
                let icon = if excepted > 0 {
                    Lucide::ShieldAlert
                } else {
                    Lucide::ScanEye
                };
                (icon, label, ChipTone::Info)
            } else {
                (
                    Lucide::ListChecks,
                    format!("{resolved}/{total} criteria resolved"),
                    ChipTone::Warning,
                )
            };
            chips.push(ScoreChip {
                icon,
                label,
                tone,
                target: Some(ChipTarget::Reports),
            });
        }

        let tally = run.check_tally();
        if tally.required > 0 {
            chips.push(ScoreChip {
                icon: Lucide::Terminal,
                label: check_outcome(tally),
                tone: if tally.passed == tally.required {
                    ChipTone::Success
                } else {
                    ChipTone::Warning
                },
                target: Some(ChipTarget::Checks),
            });
        }

        let total_reviews = run.template().reviews.len();
        if total_reviews > 0 {
            let skipped = run.skipped_reviews().len().min(total_reviews);
            let active = total_reviews - skipped;
            let (label, tone) = if skipped == 0 {
                (
                    format!(
                        "{active}/{total_reviews} {} passed",
                        if total_reviews == 1 {
                            "review"
                        } else {
                            "reviews"
                        }
                    ),
                    ChipTone::Success,
                )
            } else if active > 0 {
                (
                    format!(
                        "{} passed · {skipped} skipped",
                        count(active, "review", "reviews")
                    ),
                    ChipTone::Success,
                )
            } else {
                (format!("{skipped} reviews skipped"), ChipTone::Muted)
            };
            chips.push(ScoreChip {
                icon: Lucide::ShieldCheck,
                label,
                tone,
                target: Some(ChipTarget::Reports),
            });
        }

        chips.push(if repairs == 0 {
            ScoreChip {
                icon: Lucide::Sparkles,
                label: "First-pass clean".into(),
                tone: ChipTone::Success,
                target: None,
            }
        } else {
            ScoreChip {
                icon: Lucide::Wrench,
                label: count(repairs, "repair round", "repair rounds"),
                tone: ChipTone::Muted,
                target: None,
            }
        });

        let notes = run.notes().len();
        if notes > 0 {
            chips.push(ScoreChip {
                icon: Lucide::MessageSquareText,
                label: count(notes, "reviewer note", "reviewer notes"),
                tone: ChipTone::Info,
                target: Some(ChipTarget::Reports),
            });
        }

        Self {
            title: "Run complete",
            subtitle,
            chips,
            diff: repos
                .and_then(DiffSummary::of_repos)
                .map(|stats| (stats, since_feedback)),
        }
    }

    fn for_test(run: &Run) -> Self {
        let (confirmed, total) = run.confirmed_scenarios();
        let findings = run.notes().len();
        let subtitle = if findings == 0 && total > 0 && confirmed == total {
            "All scenarios confirmed without defects".into()
        } else {
            test_outcome(run)
        };
        let mut chips = Vec::new();
        if total > 0 {
            chips.push(ScoreChip {
                icon: Lucide::ListChecks,
                label: format!("{confirmed}/{total} scenarios confirmed"),
                tone: if confirmed == total {
                    ChipTone::Success
                } else {
                    ChipTone::Warning
                },
                target: Some(ChipTarget::Reports),
            });
        }
        chips.push(if findings == 0 {
            ScoreChip {
                icon: Lucide::ShieldCheck,
                label: "No defects found".into(),
                tone: ChipTone::Success,
                target: None,
            }
        } else {
            ScoreChip {
                icon: Lucide::CircleAlert,
                label: count(findings, "defect found", "defects found"),
                tone: ChipTone::Warning,
                target: Some(ChipTarget::Reports),
            }
        });
        Self {
            title: "Testing complete",
            subtitle,
            chips,
            diff: None,
        }
    }
}

pub(super) fn check_outcome(tally: CheckTally) -> String {
    match tally.required {
        0 => "No required commands".into(),
        1 => format!("{}/1 required check passed", tally.passed),
        n => format!("{}/{n} required checks passed", tally.passed),
    }
}

/// Scenarios confirmed and findings left, the outcome of a test run.
fn test_outcome(run: &Run) -> String {
    let (confirmed, total) = run.confirmed_scenarios();
    let findings = run.notes().len();
    format!(
        "{confirmed}/{total} scenarios confirmed   ·   {}",
        count(findings, "finding", "findings")
    )
}

#[cfg(test)]
mod tests;

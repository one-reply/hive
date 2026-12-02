//! Unsubmitted, project-local launch choices. Restoring these values never starts work.
use super::{LanePreset, Template, TestTarget};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Options retained in a pristine desktop run until the SSH host acknowledges its creation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingLaunch {
    /// Start with the user's criteria instead of a planner when present.
    pub direct_criteria: Option<String>,
    /// Require an independently authored regression test.
    pub regression: bool,
}

/// Editable launch saved across navigation and app restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchDraft {
    /// Host of the owning project and all its repository bindings.
    #[serde(default, skip_serializing_if = "crate::host::Host::is_local")]
    pub host: crate::host::Host,
    /// Project owning the composer.
    #[serde(with = "crate::path_encoding::persisted")]
    pub owner: PathBuf,
    /// Recipe as displayed in the form.
    pub template: Template,
    /// Earlier run's recipe, when switching versions on a repeat.
    #[serde(default)]
    pub original: Option<Template>,
    /// Retain the original instructions at launch.
    #[serde(default)]
    pub frozen: bool,
    /// Task entered by the user.
    pub task: String,
    /// Request an independently authored regression test for a single lane.
    #[serde(default)]
    pub regression: bool,
    /// Bypass planning with explicit criteria.
    #[serde(default)]
    pub direct: bool,
    /// Criteria for the short route.
    #[serde(default)]
    pub criteria: String,
    /// Ordered repository fields, including temporarily unbound lanes.
    pub lanes: Vec<DraftLane>,
    /// What a test recipe's run exercises; kept while a code recipe is chosen, so switching
    /// back brings it again. Absent until the user names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TestTarget>,
    /// Repositories a test run's testers may read.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "crate::path_encoding::many"
    )]
    pub context: Vec<PathBuf>,
}

/// Repository choices in an unsubmitted launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftLane {
    /// Role and agent choices.
    pub preset: LanePreset,
    /// Selected project, if any.
    #[serde(default, with = "crate::path_encoding::persisted::optional")]
    pub project: Option<PathBuf>,
    /// Fully qualified base ref, tag, or commit to preview again.
    pub reference: String,
    /// Work branch selection.
    pub branch: WorkBranch,
    /// Required check selection.
    pub check: DraftCheck,
    /// Text entered for a custom check.
    pub custom_command: String,
    /// Command for preparing the checkout.
    pub setup: String,
}

/// Source of a required command before the base preview is available.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DraftCheck {
    /// Discover the default at the selected base.
    Suggested,
    /// Explicit choice, including an empty command.
    Command(String),
    /// Use the text from the custom command field.
    Custom,
}

/// Local branch the user has chosen for a task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkBranch {
    /// Branch has yet to be selected.
    Unchosen,
    /// Use an available local branch.
    Existing(String),
    /// Create a new branch from the selected base.
    New(String),
}
impl WorkBranch {
    /// Chosen short name, used when checking or starting this lane.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Unchosen => None,
            Self::Existing(s) | Self::New(s) => Some(s),
        }
    }
}

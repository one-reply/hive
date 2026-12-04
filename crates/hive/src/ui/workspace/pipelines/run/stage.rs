//! Stage icons and colors follow the recipe roles drawn on the template map.
use super::super::map::RoleKind;
use super::*;
pub(super) use hive_core::pipeline::{Stage, StageStatus};

pub(super) trait StageIcon {
    fn role(self, run: &Run) -> Option<RoleKind>;
    fn icon(self, run: &Run) -> Lucide;
    /// The role's color, so a run reads like its recipe; a stage without a role stays muted.
    fn color(self, run: &Run, cx: &App) -> Hsla;
}

impl StageIcon for Stage {
    fn role(self, run: &Run) -> Option<RoleKind> {
        match self {
            Self::Planner => Some(RoleKind::Plan),
            Self::Approval | Self::Decision(_) | Self::Accept => Some(RoleKind::Human),
            Self::Develop(_) => Some(RoleKind::Build),
            Self::Review(i) => run
                .template()
                .reviews
                .get(i)
                .map(|_| RoleKind::review(run.template(), i)),
            Self::Regression => Some(RoleKind::Qa),
            Self::Commands(_) => None,
        }
    }

    fn icon(self, run: &Run) -> Lucide {
        match self {
            Self::Regression => Lucide::ListChecks,
            Self::Commands(_) => Lucide::Terminal,
            Self::Accept => Lucide::ClipboardCheck,
            _ => self.role(run).map_or(Lucide::ListChecks, RoleKind::icon),
        }
    }

    fn color(self, run: &Run, cx: &App) -> Hsla {
        self.role(run)
            .map_or(cx.theme().muted_foreground, |role| role.color(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{RoleKind, Stage, StageIcon as _};
    use hive_core::pipeline::{Lane, Run, Template};

    #[test]
    fn stages_take_the_role_of_their_recipe_step() {
        let lane = Lane {
            name: "Web".into(),
            project: "/unused-pipeline-test-project".into(),
            base: "HEAD".into(),
            ..Lane::default()
        };
        let owner = lane.project.clone();
        let run = Run::new(7, owner, "Task".into(), Template::default(), vec![lane]).unwrap();
        let roles = [
            (Stage::Planner, Some(RoleKind::Plan)),
            (Stage::Approval, Some(RoleKind::Human)),
            (Stage::Develop(0), Some(RoleKind::Build)),
            (Stage::Review(0), Some(RoleKind::CodeReview)),
            (Stage::Review(1), Some(RoleKind::Qa)),
            (Stage::Review(2), Some(RoleKind::Security)),
            (Stage::Review(9), None),
            (Stage::Regression, Some(RoleKind::Qa)),
            (Stage::Commands(0), None),
            (Stage::Accept, Some(RoleKind::Human)),
        ];
        for (stage, role) in roles {
            assert_eq!(stage.role(&run), role, "{stage:?}");
        }
    }
}

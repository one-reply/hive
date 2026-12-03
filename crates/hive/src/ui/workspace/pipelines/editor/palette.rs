//! The palette of new stages: a click adds one at its usual place, a drag puts it where it
//! is dropped.
use super::drag::{Ghost, Load};
use super::nodes::{Detail, Face};
use super::*;
use hive_core::pipeline::{RecipeKind, ReviewKind};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum StageChoice {
    Lane,
    Review(ReviewKind),
}
impl StageChoice {
    /// Every stage the palette offers a recipe of `kind`, lanes first. A test recipe has no
    /// development, so it adds testers only.
    fn all(kind: RecipeKind) -> impl Iterator<Item = Self> {
        let lane = (kind == RecipeKind::Change).then_some(Self::Lane);
        lane.into_iter()
            .chain(ReviewKind::offered(kind).iter().copied().map(Self::Review))
    }

    /// Palette label, which is also the name the new stage starts with.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Lane => "Development lane",
            Self::Review(kind) => kind.stage_name(),
        }
    }

    fn role(self) -> RoleKind {
        match self {
            Self::Lane => RoleKind::Build,
            Self::Review(ReviewKind::Code) => RoleKind::CodeReview,
            Self::Review(ReviewKind::Security) => RoleKind::Security,
            Self::Review(ReviewKind::Performance) => RoleKind::Performance,
            Self::Review(
                ReviewKind::Acceptance
                | ReviewKind::Testing
                | ReviewKind::EdgeCases
                | ReviewKind::Accessibility
                | ReviewKind::Layout
                | ReviewKind::MobileApp,
            ) => RoleKind::Review,
            Self::Review(ReviewKind::BugReport) => RoleKind::Report,
        }
    }
}

impl TemplateEditor {
    /// New stages: a click adds one at its usual place, a drag puts it where it is dropped.
    pub(super) fn palette(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let editor = cx.entity_id();
        let mut palette = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(subtle("Add stage", cx));
        for stage in StageChoice::all(self.template.kind) {
            let role = stage.role();
            let dragged = Dragged {
                editor,
                load: Load::Add(stage),
                ghost: Ghost::Stage(
                    Face {
                        role,
                        glyph: role.icon(),
                        title: stage.label().into(),
                        detail: Detail::Note("New stage".into()),
                    },
                    None,
                ),
            };
            palette = palette.child(
                button_with_icon(
                    SharedString::from(format!("add-stage-{}", stage.label())),
                    stage.label(),
                    role.icon(),
                    ButtonLook::Outline,
                    w,
                    cx,
                    move |s, w, cx| s.add(stage, None, w, cx),
                )
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())),
            );
        }
        palette.child(subtle("Click, or drag onto the canvas", cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{RecipeKind, ReviewKind, RoleKind, StageChoice, Template};
    use hive_core::pipeline::Library;

    #[test]
    fn palette_roles_match_the_stages_on_the_canvas() {
        assert_eq!(StageChoice::Lane.role(), RoleKind::Build);
        let library = Library::default();
        let mut template = Template::default();
        for kind in ReviewKind::ALL {
            let i = template.add_review(library.review_step(kind));
            assert_eq!(
                StageChoice::Review(kind).role(),
                RoleKind::review(&template, i)
            );
        }
        assert_eq!(
            StageChoice::all(RecipeKind::Change).count(),
            1 + ReviewKind::ALL.len()
        );
        let testers: Vec<_> = StageChoice::all(RecipeKind::Test).collect();
        let offered = ReviewKind::offered(RecipeKind::Test);
        assert_eq!(testers.len(), offered.len());
        assert!(!testers.contains(&StageChoice::Lane));
    }
}

//! The recipe drawn as the stages a run will go through.
use super::*;
use crate::ui::stage_role::{RoleKind, TINT_OPACITY};
use hive_core::pipeline::RecipeKind;

/// The route is a summary under the picker, so it reads a step smaller than the form's text.
const STAGE_TEXT: Rems = rems(0.6875);

/// What performs a stage of the route: an agent or the user in a role, a command Hive runs,
/// or the recipe itself where it lets the run through a gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Performer {
    Role(RoleKind),
    Command,
    Recipe,
}

/// The stages of `template` in the order a run reaches them. `planning` is off for a quick
/// start, `regression` brackets development with the independent test, and `checks` names
/// the commands that must pass before the first review.
fn stops(
    template: &Template,
    planning: bool,
    regression: bool,
    checks: &str,
) -> Vec<(Performer, String)> {
    let role = |kind, name: &str| (Performer::Role(kind), name.to_owned());
    let command = |name: &str| (Performer::Command, name.to_owned());
    let mut stops = Vec::new();
    if planning {
        stops.push(role(RoleKind::Plan, &template.planner.name));
        stops.push(if template.auto_approves_plan() {
            (Performer::Recipe, "Automatic approval".to_owned())
        } else {
            role(RoleKind::Human, "Your approval")
        });
    }
    // A test run goes from its plan straight to the testers.
    let test = template.kind == RecipeKind::Test;
    if !test {
        if regression {
            stops.push(command("Reproduce on base"));
        }
        stops.push(role(RoleKind::Build, &template.development.name));
        if regression {
            stops.push(command("Verify fix"));
        }
        if !checks.is_empty() {
            stops.push(command(&format!("Required checks · {checks}")));
        }
    }
    for (index, review) in template.reviews.iter().enumerate() {
        let mut name = review.name.clone();
        // A review that runs together with others names the one that starts their group.
        let group = template.review_group(index);
        if index > group.start {
            name = format!("{name} · with {}", template.reviews[group.start].name);
        }
        // A review limited to some paths may not run at all; the route says so up front.
        if template.review_condition(index).is_some() {
            name.push_str(" · if paths match");
        }
        stops.push(role(RoleKind::review(template, index), &name));
    }
    stops.push(role(
        RoleKind::Human,
        if test { "Results" } else { "Acceptance" },
    ));
    stops
}

impl LaunchForm {
    /// The stages this recipe runs, in order, so the user sees where their approval comes.
    pub(super) fn route(&self, cx: &App) -> Div {
        let checks = self
            .bindings
            .iter()
            .filter_map(|b| Some(b.command(b.ready(cx)?, cx)))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let regression = self.regression && self.can_start_direct();
        let mut route = h_flex()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_x_1p5()
            .gap_y_1();
        let stops = stops(&self.template, !self.is_direct(), regression, &checks);
        for (i, (performer, name)) in stops.into_iter().enumerate() {
            // The arrow travels with the stage it leads to, so a wrapped row never ends in one.
            let arrow = (i > 0).then(|| {
                Icon::new(Lucide::ChevronRight)
                    .size_2p5()
                    .flex_none()
                    .text_color(cx.theme().muted_foreground)
            });
            route = route.child(
                h_flex()
                    .flex_none()
                    .max_w_full()
                    .min_w_0()
                    .gap_1p5()
                    .children(arrow)
                    .child(stage_chip(performer, name, cx)),
            );
        }
        route
    }
}

/// Only user decisions have a tint so the places where the run waits stand out.
fn stage_chip(performer: Performer, name: String, cx: &App) -> Div {
    let (icon, color) = match performer {
        Performer::Role(role) => (role.icon(), role.color(cx)),
        Performer::Command => (Lucide::Terminal, cx.theme().muted_foreground),
        Performer::Recipe => (Lucide::FastForward, cx.theme().muted_foreground),
    };
    let human = performer == Performer::Role(RoleKind::Human);
    h_flex()
        .min_w_0()
        .max_w_full()
        .gap_1()
        .text_size(STAGE_TEXT)
        .map(|chip| {
            if human {
                chip.px_1p5()
                    .py_px()
                    .rounded_full()
                    .bg(color.opacity(TINT_OPACITY))
                    .font_weight(FontWeight::MEDIUM)
            } else {
                chip.text_color(cx.theme().foreground)
            }
        })
        .child(Icon::new(icon).size_3().flex_none().text_color(color))
        .child(
            div()
                .debug_selector(|| "route-stage-name".into())
                .min_w_0()
                .child(name),
        )
}

#[cfg(test)]
mod tests {
    use super::{Performer, RoleKind, Template, stage_chip, stops};
    use gpui_kit as gpui;
    use gpui_kit::prelude::*;
    use gpui_kit::{Context, TestAppContext, Window, div, px};

    #[gpui::test]
    fn long_check_commands_wrap_within_the_launch_form(cx: &mut TestAppContext) {
        struct NarrowRoute;
        impl Render for NarrowRoute {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().w(px(200.)).child(stage_chip(
                    Performer::Command,
                    "Required checks · cargo test --workspace --all-targets".into(),
                    cx,
                ))
            }
        }
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| NarrowRoute);
        cx.run_until_parked();
        let label = cx.debug_bounds("route-stage-name").expect("command label");
        assert!(label.right() <= px(200.), "{label:?}");
        assert!(label.size.height > cx.update(|window, _| window.line_height()));
    }

    fn names(stops: &[(Performer, String)]) -> Vec<&str> {
        stops.iter().map(|(_, name)| name.as_str()).collect()
    }

    #[test]
    fn a_planned_run_shows_both_decisions_of_the_user() {
        let template = Template::default();
        let stops = stops(&template, true, false, "");
        let human: Vec<_> = stops
            .iter()
            .filter(|(performer, _)| *performer == Performer::Role(RoleKind::Human))
            .map(|(_, name)| name.as_str())
            .collect();
        assert_eq!(human, ["Your approval", "Acceptance"]);
        assert_eq!(
            stops.first(),
            Some(&(
                Performer::Role(RoleKind::Plan),
                template.planner.name.clone()
            ))
        );
        assert_eq!(stops.len(), 4 + template.reviews.len());
    }

    #[test]
    fn an_auto_approving_recipe_leaves_acceptance_as_the_users_only_decision() {
        let mut template = Template::default();
        template.toggle_plan_approval();
        let stops = stops(&template, true, false, "");
        assert_eq!(stops[1], (Performer::Recipe, "Automatic approval".into()));
        let human = |stops: &[(Performer, String)]| {
            let decisions = stops
                .iter()
                .filter(|(performer, _)| *performer == Performer::Role(RoleKind::Human));
            decisions.map(|(_, name)| name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(human(&stops), ["Acceptance"]);
        // A shared contract is read by the user whatever the recipe says.
        template.plan_approval = hive_core::pipeline::PlanApproval::Auto;
        template.shared_contract = true;
        let stops = super::stops(&template, true, false, "");
        assert_eq!(human(&stops), ["Your approval", "Acceptance"]);
    }

    #[test]
    fn a_review_limited_to_some_paths_is_marked_and_qa_never_is() {
        // Code review, QA, Security & performance.
        let mut template = Template::default();
        for review in &mut template.reviews {
            review.only_paths = vec!["crates/auth/".into()];
        }
        let stops = stops(&template, false, false, "");
        assert_eq!(
            names(&stops)[1..],
            [
                "Code review · if paths match",
                "QA",
                "Security & performance · if paths match",
                "Acceptance",
            ]
        );
    }

    #[test]
    fn reviews_that_run_together_name_the_one_that_starts_their_group() {
        let mut template = Template::default();
        template.reviews[2].only_paths = vec!["crates/auth/".into()];
        template.join_review(1, 0, true).unwrap();
        template.join_review(2, 1, true).unwrap();
        let stops = stops(&template, false, false, "");
        assert_eq!(
            names(&stops)[1..4],
            [
                "Code review",
                "QA · with Code review",
                "Security & performance · with Code review · if paths match",
            ]
        );
    }

    #[test]
    fn a_quick_start_begins_with_development() {
        let template = Template::default();
        let stops = stops(&template, false, false, "");
        assert_eq!(
            stops.first(),
            Some(&(
                Performer::Role(RoleKind::Build),
                template.development.name.clone()
            ))
        );
        assert!(!names(&stops).contains(&"Your approval"));
        assert_eq!(names(&stops).last(), Some(&"Acceptance"));
    }

    #[test]
    fn the_regression_test_and_required_checks_surround_development() {
        let template = Template::default();
        let stops = stops(&template, false, true, "cargo test");
        assert_eq!(
            names(&stops)[..4],
            [
                "Reproduce on base",
                template.development.name.as_str(),
                "Verify fix",
                "Required checks · cargo test",
            ]
        );
        assert_eq!(stops[0].0, Performer::Command);
    }

    #[test]
    fn a_test_route_goes_from_the_plan_to_the_testers_and_ends_at_the_results() {
        let template = Template::exploratory_test();
        // Regression and checks are a code change's; a test route ignores them.
        let planned = stops(&template, true, true, "npm test");
        assert_eq!(
            names(&planned),
            [
                "Test plan",
                "Your approval",
                "Testing",
                "Bug report",
                "Results"
            ]
        );
        let quick = stops(&template, false, false, "");
        assert_eq!(names(&quick), ["Testing", "Bug report", "Results"]);
    }
}

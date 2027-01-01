use super::{PanelSlot, PipelinePanel, Screen, TogglePipelines};
use crate::ui::keymap::SHORTCUTS;
use gpui_kit as gpui;
use gpui_kit::prelude::*;
use gpui_kit::{Context, FocusHandle, KeyBinding, TestAppContext, Window, div};
use hive_core::pipeline::{Assignment, Lane, Report, Run, Template};

#[gpui::test]
fn idle_inspector_fields_share_a_fill_height_and_radius(cx: &mut TestAppContext) {
    use gpui_kit::component::{
        ActiveTheme as _, IndexPath,
        input::InputState,
        searchable_list::SearchableVec,
        select::{Select, SelectState},
        theme::Theme,
        v_flex,
    };
    use gpui_kit::{Entity, px};

    struct Fields {
        name: Entity<InputState>,
        model: Entity<SelectState<SearchableVec<String>>>,
    }

    impl Render for Fields {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .w(px(288.))
                .child(super::field("Name", &self.name, cx))
                .child(super::choice_trigger("agent", "Codex").w_full())
                .child(Select::new(&self.model).w_full())
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        let (_, carbon) = crate::ui::theme::catalog::resolved()
            .find(|(name, _)| name == "Carbon")
            .unwrap();
        Theme::update(cx, |theme| *theme = carbon);
    });
    let (_, cx) = cx.add_window_view(|window, cx| Fields {
        name: super::input("QA", "", window, cx),
        model: cx.new(|cx| {
            let models = SearchableVec::new(vec!["CLI default".to_owned()]);
            SelectState::new(models, Some(IndexPath::new(0)), window, cx).searchable(true)
        }),
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let fields: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == cx.theme().button.into())
            .collect();
        assert_eq!(fields.len(), 3);
        for field in &fields {
            assert_eq!(field.bounds.size, fields[0].bounds.size);
            assert_eq!(field.corner_radii, fields[0].corner_radii);
            assert!(field.border_color.a == 0. || field.border_widths == Default::default());
        }
    });
}

#[gpui::test]
fn save_workflow_is_bound_only_in_the_recipe_editor(cx: &mut TestAppContext) {
    cx.update(|cx| cx.bind_keys(super::task_key_bindings()));
    cx.add_empty_window().update(|window, _| {
        let label =
            |context| crate::ui::key_hint::tooltip("Save", &super::SaveWorkflow, context, window);
        assert_eq!(label(super::WORKFLOW_CONTEXT), "Save (⌘S)");
        for context in ["Workspace", "Terminal", "TaskEditor"] {
            assert_eq!(label(context), "Save");
        }
    });
}

/// The starter recipe with each review on a row of its own, for tests that arrange the rows.
pub(super) fn reviews_in_turn() -> Template {
    let mut recipe = Template::default();
    for review in &mut recipe.reviews {
        review.with_previous = false;
    }
    recipe
}

#[test]
fn the_phase_names_every_review_still_at_work() {
    // Code review, QA and Security & performance, all three together.
    let recipe = Template::default();
    let lane = Lane {
        name: "Web".into(),
        project: "/unused-pipeline-test-project".into(),
        base: "HEAD".into(),
        ..Lane::default()
    };
    let owner = lane.project.clone();
    let mut run = Run::new(7, owner, "Task".into(), recipe, vec![lane]).unwrap();
    let report = |run: &mut Run, pending: usize, report: Report| {
        let ticket = run.pending()[pending];
        run.report(&ticket, report).unwrap();
    };
    let assignments = vec![Assignment {
        lane: 0,
        task: "Implement".into(),
        criteria: "Tests pass".into(),
    }];
    let plan = Report::Plan {
        assignments,
        contract: String::new(),
    };
    report(&mut run, 0, plan);
    run.approve().unwrap();
    let developed = Report::Developed {
        summary: "Done".into(),
    };
    report(&mut run, 0, developed);
    assert_eq!(
        super::reviews_at_work(&run, 0),
        "Code review, QA, Security & performance"
    );
    let clean = Report::Review {
        summary: "Checked".into(),
        findings: vec![],
        evidence: vec![],
    };
    report(&mut run, 1, clean);
    assert_eq!(
        super::reviews_at_work(&run, 0),
        "Code review, Security & performance"
    );
}

/// Uses the production drawer focus path without starting agents, shells, or disk writers.
struct Harness {
    slots: [PanelSlot; 2],
    documents: [FocusHandle; 2],
    project: usize,
    checkout: std::path::PathBuf,
    terminal_switches: usize,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = &self.slots[self.project];
        let visible = if slot.open {
            slot.view.read(cx).focus.clone()
        } else {
            self.documents[self.project].clone()
        };
        div()
            .size_full()
            .key_context("Workspace")
            .on_action(cx.listener(|this, _: &TogglePipelines, window, cx| {
                if this.slots[this.project].toggle(
                    &this.checkout,
                    &this.documents[this.project],
                    window,
                    cx,
                ) {
                    this.terminal_switches += 1;
                }
                cx.notify();
            }))
            .child(
                div()
                    .size_full()
                    .key_context(if slot.open { "Pipelines" } else { "Terminal" })
                    .track_focus(&visible),
            )
    }
}
#[gpui::test]
fn shortcut_and_project_switch_preserve_independent_drawer_and_document_focus(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        let shortcut = SHORTCUTS
            .iter()
            .find(|s| s.label == "Toggle pipelines")
            .unwrap();
        cx.bind_keys([KeyBinding::new(
            shortcut.default,
            TogglePipelines,
            Some(shortcut.context),
        )]);
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let slots = ["/api", "/web"].map(|p| {
            PanelSlot::new(
                cx.new(|cx| PipelinePanel {
                    host: Default::default(),
                    project: p.into(),
                    focus: cx.focus_handle(),
                    screen: Screen::Library,
                    draft: None,
                    selected_template: None,
                    history: PipelinePanel::history_list(),
                    entries: std::rc::Rc::from([]),
                    age_tick: None,
                    _subscriptions: vec![],
                }),
                cx,
            )
        });
        let documents = [cx.focus_handle(), cx.focus_handle()];
        documents[0].focus(w, cx);
        Harness {
            slots,
            documents,
            project: 0,
            checkout: "/a".into(),
            terminal_switches: 0,
        }
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.simulate_keystrokes("ctrl-`");
    cx.update(|w, cx| {
        assert!(view.read(cx).slots[0].open);
        assert!(view.read(cx).slots[0].view.read(cx).focus.is_focused(w));
        view.update(cx, |this, cx| {
            this.project = 1;
            this.documents[1].focus(w, cx);
            cx.notify();
        });
        w.draw(cx).clear(cx);
        assert!(!view.read(cx).slots[1].open);
    });
    cx.simulate_keystrokes("ctrl-`");
    cx.update(|w, cx| {
        assert!(view.read(cx).slots[1].open);
        view.update(cx, |this, cx| {
            this.project = 0;
            this.slots[0].view.read(cx).focus.clone().focus(w, cx);
            cx.notify();
        });
        w.draw(cx).clear(cx);
    });
    cx.simulate_keystrokes("ctrl-`");
    cx.update(|w, cx| {
        assert!(!view.read(cx).slots[0].open);
        assert!(view.read(cx).slots[1].open);
        assert!(view.read(cx).documents[0].is_focused(w));
    });
    cx.simulate_keystrokes("ctrl-`");
    view.update(cx, |this, _| this.checkout = "/b".into());
    cx.simulate_keystrokes("ctrl-`");
    view.read_with(cx, |v, _| assert_eq!(v.terminal_switches, 1));
}

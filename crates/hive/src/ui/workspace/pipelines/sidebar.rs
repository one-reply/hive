//! Navigation for the open project's pipeline panel. The library remains reachable with
//! the project sidebar hidden.
use super::*;
use crate::ui::hover::SmoothHoverBg as _;
use hive_core::pipeline::RecipeKind;

const RECENT_RUNS: usize = 5;

pub(super) struct PipelineSidebar {
    panel: Entity<PipelinePanel>,
    _subscription: Subscription,
}

impl PipelineSidebar {
    pub(super) fn new(panel: Entity<PipelinePanel>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: cx.observe(&panel, |_, _, cx| cx.notify()),
            panel,
        }
    }
}

impl Render for PipelineSidebar {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.panel.update(cx, |panel, cx| panel.sidebar(w, cx))
    }
}

impl PipelinePanel {
    fn sidebar(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let app = AppState::get(cx);
        let library = &app.store.read(cx).state.pipelines;
        let workflows: Vec<_> = library
            .templates
            .iter()
            .map(|t| (t.name.clone(), t.kind))
            .collect();
        let runs: Vec<_> = library
            .runs
            .iter()
            .rev()
            .filter(|run| run.host() == &self.host && run.owner() == self.project)
            .take(RECENT_RUNS)
            .map(|run| {
                (
                    run.id(),
                    run::task_title(run.task()),
                    app.pipelines.read(cx).status(run, cx),
                )
            })
            .collect();
        let has_draft = self.saved_draft(cx).is_some();
        let can_launch = has_draft || !workflows.is_empty();
        let mut rows = v_flex().gap_0p5().child(
            h_flex()
                .py_2()
                .px_2()
                .child(subtle("Workflows", cx).flex_1())
                .child(icon_action(
                    "add-workflow",
                    "New workflow",
                    Lucide::Plus,
                    w,
                    cx,
                    |panel, w, cx| panel.navigate(Destination::Workflow(None), w, cx),
                )),
        );
        for (ix, (name, kind)) in workflows.into_iter().enumerate() {
            let selected = match &self.screen {
                Screen::Editor(editor) => editor.read(cx).opened.name == name,
                Screen::Library => self
                    .selected_template
                    .as_ref()
                    .map_or(ix == 0, |n| *n == name),
                _ => false,
            };
            let icon = match kind {
                RecipeKind::Change => Lucide::Workflow,
                RecipeKind::Test => Lucide::FlaskConical,
            };
            let content = h_flex()
                .gap_2()
                .child(
                    Icon::new(icon)
                        .size_4()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(div().truncate().child(name.clone()));
            rows = rows.child(link(
                ("edit-workflow", ix).into(),
                &name,
                selected,
                content,
                Destination::Workflow(Some(name.clone().into())),
                w,
                cx,
            ));
        }
        if !runs.is_empty() {
            rows = rows.child(subtle("Recent runs", cx).mt_4().px_2().py_2());
        }
        for (id, title, status) in runs {
            let selected = matches!(&self.screen, Screen::Run(view) if view.read(cx).id() == id);
            let label = format!("{title}, {}", status.label());
            let mut background = cx.theme().title_bar;
            if selected {
                background = background.blend(cx.theme().list_active);
            }
            let icon = if status == RunStatus::Running {
                run::working_icon(("working-recent-run", id), w, cx)
            } else {
                Icon::new(status_icon(status)).size_3p5().into_any_element()
            };
            let content = v_flex().gap_1().child(div().truncate().child(title)).child(
                h_flex()
                    .gap_1p5()
                    .text_xs()
                    .text_color(status_color(status, background, cx))
                    .child(icon)
                    .child(status.label()),
            );
            rows = rows.child(link(
                ("pipeline-run", id).into(),
                &label,
                selected,
                content,
                Destination::Run { id, attempt: None },
                w,
                cx,
            ));
        }

        let mut top = v_flex().gap_2().child(
            h_flex()
                .gap_1()
                .justify_between()
                .child(button_with_icon(
                    "pipelines-library",
                    "Pipelines",
                    Lucide::Workflow,
                    ButtonLook::Ghost,
                    w,
                    cx,
                    |p, w, cx| p.navigate(Destination::Library, w, cx),
                ))
                .child(icon_action(
                    "close-pipelines",
                    "Close Pipelines",
                    Lucide::X,
                    w,
                    cx,
                    |_, w, cx| w.dispatch_action(Box::new(TogglePipelines), cx),
                )),
        );
        if can_launch {
            let launch = Hover::new("pipeline-new-run", w, cx);
            let label = if has_draft { "Resume draft" } else { "New run" };
            top = top.child(
                Button::new("pipeline-new-run")
                    .cursor_pointer()
                    .w_full()
                    .icon(Lucide::Plus)
                    .accessibility_label(label)
                    .child(div().flex_1().text_sm().child(label))
                    .on_click(cx.listener(|p, _, w, cx| p.navigate(Destination::Launch, w, cx)))
                    .smooth_hover(ButtonLook::Ghost, &launch, cx)
                    .rounded_lg()
                    .bg(cx.theme().secondary),
            );
        }
        v_flex()
            .size_full()
            .p_3()
            .gap_3()
            .bg(cx.theme().title_bar)
            .child(top)
            .child(
                div()
                    .id("pipeline-sidebar")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(rows),
            )
            .child(button_with_icon(
                "manage-prompts",
                "Manage prompts",
                Lucide::MessageSquareText,
                ButtonLook::Ghost,
                w,
                cx,
                |_, _, cx| crate::ui::settings::open_pipelines(cx),
            ))
    }
}

fn link(
    id: ElementId,
    label: &str,
    selected: bool,
    content: Div,
    destination: Destination,
    w: &mut Window,
    cx: &mut Context<PipelinePanel>,
) -> Stateful<Div> {
    let hover = Hover::new(id.clone(), w, cx);
    let focus = cx.theme().ring;
    let row = div()
        .id(id)
        .role(Role::Button)
        .tab_index(0)
        .aria_label(label.to_owned())
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .cursor_pointer()
        .rounded_lg()
        .px_2()
        .py_1p5()
        .border_1()
        .border_color(transparent_black())
        .focus_visible(move |row| row.border_color(focus))
        .text_sm()
        .text_color(if selected {
            cx.theme().foreground
        } else {
            cx.theme().secondary_foreground
        })
        .child(content);
    on_activate(row, cx, move |p, w, cx| {
        p.navigate(destination.clone(), w, cx)
    })
    .hover_bg(
        &hover,
        if selected {
            cx.theme().list_active
        } else {
            cx.theme().title_bar
        },
        if selected {
            cx.theme().list_active
        } else {
            cx.theme().list_hover
        },
    )
}

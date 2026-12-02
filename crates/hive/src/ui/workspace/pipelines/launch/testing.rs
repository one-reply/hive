//! What a test recipe asks for instead of repositories: the repositories the testers may
//! read. The task names what they open. Nothing here is read from Git, so a test run starts
//! as soon as the form is complete.
use super::*;
use crate::state::pipelines::TestLaunch;
use crate::ui::segmented::icon_segmented;
use hive_core::pipeline::RecipeKind;

impl LaunchForm {
    pub(super) fn is_test(&self) -> bool {
        self.template.kind == RecipeKind::Test
    }

    /// Code or test: offered only while the library has a recipe of each kind. Switching
    /// takes the first recipe of the other kind.
    pub(super) fn kind_switch(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let templates = &AppState::get(cx).store.read(cx).state.pipelines.templates;
        let has = |kind| templates.iter().any(|t| t.kind == kind);
        if !has(RecipeKind::Test) || !has(RecipeKind::Change) {
            return None;
        }
        let form = cx.weak_entity();
        Some(icon_segmented(
            "launch-kind",
            [
                (RecipeKind::Change, Lucide::Code, "Change code"),
                (RecipeKind::Test, Lucide::FlaskConical, "Test only"),
            ],
            self.template.kind,
            move |kind, window, cx| {
                let _ = form.update(cx, |form, cx| form.switch_kind(kind, window, cx));
            },
            window,
            cx,
        ))
    }

    fn switch_kind(&mut self, kind: RecipeKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.template.kind == kind {
            return;
        }
        let first = AppState::get(cx)
            .store
            .read(cx)
            .state
            .pipelines
            .templates
            .iter()
            .find(|t| t.kind == kind)
            .cloned();
        if let Some(template) = first {
            self.frozen = false;
            self.previous_recipe = None;
            self.apply_template(template, window, cx);
        }
    }

    /// Repositories the testers may read, each with its remove button, and the menu that
    /// adds another registered one.
    pub(super) fn context_section(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let projects = repositories(&self.host, cx);
        let unchosen: Vec<_> = projects
            .iter()
            .filter(|(path, _)| !self.context.contains(path))
            .map(|(path, name)| (name.clone(), false, path.clone()))
            .collect();
        let mut list = v_flex().gap_2().child(section(
            heading("Context repositories"),
            "Optional. The testers may read their code as it is checked out now; nothing in \
             them changes.",
            cx,
        ));
        for (index, path) in self.context.iter().enumerate() {
            let name = projects
                .iter()
                .find(|(project, _)| project == path)
                .map_or_else(|| path_name(path), |(_, name)| name.clone());
            list = list.child(
                card(cx)
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .child(Icon::new(Lucide::Folder).size_4())
                            .child(div().truncate().child(name)),
                    )
                    .child(icon_action(
                        ("remove-context", index),
                        "Remove repository",
                        Lucide::X,
                        window,
                        cx,
                        move |form: &mut Self, _, cx| {
                            if index < form.context.len() {
                                form.context.remove(index);
                                cx.notify();
                            }
                        },
                    )),
            );
        }
        if unchosen.is_empty() {
            return list;
        }
        let add = options_menu(
            Button::new("add-context-repo")
                .small()
                .ghost()
                .cursor_pointer()
                .icon(Lucide::Plus)
                .label("Add repository"),
            unchosen,
            cx,
            |form: &mut Self, path, _, cx| {
                if !form.context.contains(&path) {
                    form.context.push(path);
                    cx.notify();
                }
            },
        );
        list.child(h_flex().child(add))
    }

    /// Starts the test run the form describes.
    pub(super) fn submit_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.task.read(cx).value().trim().to_owned();
        let launch = TestLaunch {
            host: self.host.clone(),
            context: self.context.clone(),
            frozen: self.frozen,
            direct_criteria: self
                .is_direct()
                .then(|| self.criteria.read(cx).value().to_string()),
        };
        let owner = self.project.clone();
        let template = self.template.clone();
        let result = AppState::get(cx)
            .pipelines
            .clone()
            .update(cx, |p, cx| p.start_test(owner, task, template, launch, cx));
        self.finish_submit(result, window, cx);
    }
}

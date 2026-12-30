use super::inspector::Inspector;
use super::map::{Layout, RoleKind};
use super::*;
use crate::ui::disclosure::{lingering, reveal};
use hive_core::pipeline::{RecipeKind, ReviewRole, unique_name};
mod drag;
mod nodes;
mod palette;
mod resize;
mod stage_menu;
use drag::{Dragged, Dragging};
use palette::StageChoice;
use resize::{INSPECTOR_MAX_SHARE, InspectorResize, dragged_inspector_width};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Planner,
    Development,
    Lane(usize),
    Review(usize),
}

pub(super) struct TemplateEditor {
    pub(super) host: Host,
    original: Option<Template>,
    /// The draft as the editor first showed it: what leaving without saving goes back to.
    pub(super) opened: Template,
    parent: WeakEntity<PipelinePanel>,
    pub(super) template: Template,
    name: Entity<InputState>,
    pub(super) selected: Item,
    pub(super) inspector: Inspector,
    error: Option<String>,
    renaming: bool,
    compact: bool,
    show_inspector: bool,
    show_palette: bool,
    /// Inspector width beside the canvas, in rems; follows the pointer while it is dragged.
    inspector_width: f32,
    resizing_inspector: bool,
    /// The drag over the canvas as of the last pointer move.
    dragging: Option<Dragging>,
    _subscriptions: [Subscription; 2],
}

impl TemplateEditor {
    pub(super) fn new(
        host: Host,
        original: Option<Template>,
        parent: WeakEntity<PipelinePanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = &AppState::get(cx).store.read(cx).state;
        let inspector_width = state.settings.pipeline_inspector_width();
        let library = &state.pipelines;
        let mut template = original.clone().unwrap_or_else(|| library.new_template());
        if original.is_none() {
            template.name = unique_name(
                "Custom workflow",
                library.templates.iter().map(|t| t.name.as_str()),
            );
        }
        // A prompt edited or deleted since the recipe was saved must not show stale text.
        template.sync_prompts(library.prompts());
        let name = input(&template.name, "Template name", window, cx);
        let inspector = Inspector::new(&host, Item::Planner, &template, window, cx);
        let models = cx.observe_in(
            &AppState::get(cx).pipelines.clone(),
            window,
            |s, _, w, cx| {
                s.sync_models(w, cx);
                cx.notify()
            },
        );
        let prompts = cx.observe_in(&AppState::get(cx).store.clone(), window, |s, _, w, cx| {
            s.sync_prompts(w, cx);
            cx.notify()
        });
        let mut editor = Self {
            host,
            original,
            opened: template.clone(),
            parent,
            template,
            name,
            selected: Item::Planner,
            inspector,
            error: None,
            renaming: false,
            compact: false,
            show_inspector: false,
            show_palette: false,
            inspector_width,
            resizing_inspector: false,
            dragging: None,
            _subscriptions: [models, prompts],
        };
        // Read back through the same fields as every later comparison, so a field that
        // tidies its text does not count as an edit.
        if let Ok(opened) = editor.draft(cx) {
            editor.opened = opened;
        }
        editor
    }
    /// The recipe as it would be saved now, with the fields still in the inspector.
    fn draft(&self, cx: &App) -> Result<Template, String> {
        let mut draft = self.template.clone();
        self.inspector.apply(self.selected, &mut draft, cx)?;
        draft.name = self.name.read(cx).value().trim().to_owned();
        Ok(draft)
    }
    /// Whether leaving the editor would drop something the user changed.
    pub(super) fn is_modified(&self, cx: &App) -> bool {
        differs_from(&self.opened, self.draft(cx))
    }
    fn apply(&mut self, cx: &App) -> bool {
        match self.inspector.apply(self.selected, &mut self.template, cx) {
            Ok(()) => {
                self.error = None;
                true
            }
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }
    pub(super) fn select(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        self.show_inspector = true;
        if item != self.selected && self.apply(cx) {
            self.load(item, w, cx);
        }
        cx.notify();
    }
    fn load(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        self.inspector = Inspector::new(&self.host, item, &self.template, w, cx);
        self.selected = item;
    }
    /// Moves a lane or a review into the gap before position `before` among its own kind,
    /// and selects it there.
    fn move_to(&mut self, item: Item, before: usize, w: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !self.apply(cx) {
            return;
        }
        let moved = match item {
            Item::Lane(i) => self.template.move_lane(i, before).map(Item::Lane),
            Item::Review(i) => self.template.move_review(i, before).map(Item::Review),
            Item::Planner | Item::Development => None,
        };
        if let Some(moved) = moved {
            self.load(moved, w, cx);
        }
    }
    /// Adds a stage into the gap before position `before`, or at its usual place.
    fn add(
        &mut self,
        kind: StageChoice,
        before: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if !self.apply(cx) {
            return;
        }
        let item = match kind {
            StageChoice::Lane => {
                let before = before.unwrap_or(self.template.lanes.len());
                Item::Lane(self.template.insert_lane(before, kind.label()))
            }
            StageChoice::Review(review) => {
                let library = &AppState::get(cx).store.read(cx).state.pipelines;
                let step = library.review_step(review);
                Item::Review(match before {
                    Some(before) => self.template.insert_review(before, step),
                    None => self.template.add_review(step),
                })
            }
        };
        self.load(item, w, cx);
        self.show_inspector = true;
    }
    /// Puts the review at `from` beside the one at `beside` so that the two run together,
    /// and selects it there.
    fn join(
        &mut self,
        from: usize,
        beside: usize,
        after: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if !self.apply(cx) {
            return;
        }
        if let Some(moved) = self.template.join_review(from, beside, after) {
            self.load(Item::Review(moved), w, cx);
        }
    }
    /// Adds a review of `kind` beside the one at `beside`, to run together with it.
    fn add_beside(
        &mut self,
        kind: hive_core::pipeline::ReviewKind,
        beside: usize,
        after: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if !self.apply(cx) {
            return;
        }
        let library = &AppState::get(cx).store.read(cx).state.pipelines;
        let step = library.review_step(kind);
        // Added after the last row first, so `beside` still names the same review.
        let added = self.template.insert_review(usize::MAX, step);
        let joined = self.template.join_review(added, beside, after);
        self.load(Item::Review(joined.unwrap_or(added)), w, cx);
        self.show_inspector = true;
    }
    fn layout(&self) -> Layout {
        Layout::of(&self.template)
    }
    pub(super) fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.apply(cx) {
            cx.notify();
            return;
        }
        self.template.name = self.name.read(cx).value().trim().to_owned();
        let result = AppState::get(cx)
            .pipelines
            .clone()
            .update(cx, |pipelines, cx| {
                pipelines.save_template(self.original.as_ref(), self.template.clone(), cx)
            });
        match result {
            Ok(()) => {
                let _ = self.parent.update(cx, |p, cx| {
                    p.selected_template = Some(self.template.name.clone());
                    p.home(w, cx)
                });
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
    /// Code or test: what runs of this recipe do.
    fn kind_switch(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let editor = cx.weak_entity();
        crate::ui::segmented::icon_segmented(
            "recipe-kind",
            [
                (RecipeKind::Change, Lucide::Code, "Change code"),
                (RecipeKind::Test, Lucide::FlaskConical, "Test"),
            ],
            self.template.kind,
            move |kind, window, cx| {
                let _ = editor.update(cx, |editor, cx| editor.set_kind(kind, window, cx));
            },
            window,
            cx,
        )
    }

    fn set_kind(&mut self, kind: RecipeKind, w: &mut Window, cx: &mut Context<Self>) {
        if kind == self.template.kind || !self.apply(cx) {
            cx.notify();
            return;
        }
        let item = switch_kind(&mut self.template, kind, self.selected);
        self.load(item, w, cx);
        cx.notify();
    }

    pub(super) fn role(&self, item: Item) -> RoleKind {
        match item {
            Item::Planner => RoleKind::Plan,
            Item::Development | Item::Lane(_) => RoleKind::Build,
            Item::Review(i) => RoleKind::review(&self.template, i),
        }
    }
}

/// Test recipes hide development. Switching back removes bug reports, which can also
/// shift the index of a tester after a report the user moved.
fn switch_kind(template: &mut Template, kind: RecipeKind, mut selected: Item) -> Item {
    match kind {
        RecipeKind::Test if matches!(selected, Item::Development | Item::Lane(_)) => {
            selected = Item::Planner;
        }
        RecipeKind::Change => {
            for (index, step) in template.reviews.iter().enumerate().rev() {
                if step.review_role == ReviewRole::Report {
                    selected =
                        stage_menu::selected_after_removal(selected, Item::Review(index), kind);
                }
            }
        }
        RecipeKind::Test => {}
    }
    template.set_kind(kind);
    selected
}

/// A draft the inspector cannot apply still holds what the user typed, so it is an edit too.
fn differs_from(opened: &Template, draft: Result<Template, String>) -> bool {
    draft.map_or(true, |draft| draft != *opened)
}

impl Render for TemplateEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settle_drag(cx);
        let error =
            lingering("template-error", self.error.clone(), window, cx).map(|(error, amount)| {
                let line = div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error);
                reveal("template-error", amount, line)
            });
        let title = if self.renaming {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().flex_1().child(TextField::input(
                    Input::new(&self.name),
                    &self.name,
                    cx,
                )))
                .child(button(
                    "finish-template-name",
                    "Done",
                    ButtonLook::Ghost,
                    window,
                    cx,
                    |s, _, cx| {
                        s.renaming = false;
                        cx.notify()
                    },
                ))
        } else {
            let name = self.name.read(cx).value();
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_base()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(icon_action(
                    "rename-template",
                    "Rename template",
                    Lucide::Pencil,
                    window,
                    cx,
                    |s: &mut Self, w, cx| {
                        s.renaming = true;
                        s.name.read(cx).focus_handle(cx).focus(w, cx);
                        cx.notify()
                    },
                ))
        };
        let panel = self.parent.clone();
        let back = Hover::new("workflows-back", window, cx);
        let mut bar = h_flex()
            .w_full()
            .flex_wrap()
            .flex_none()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                Button::new("workflows-back")
                    .small()
                    .cursor_pointer()
                    .icon(Lucide::ChevronLeft)
                    .accessibility_label("Back to workflows")
                    .tooltip("Back to workflows")
                    .on_click(move |_, w, cx| {
                        let _ = panel.update(cx, |p, cx| p.navigate(Destination::Library, w, cx));
                    })
                    .smooth_hover(ButtonLook::Ghost, &back, cx),
            )
            .child(title);
        if self.compact {
            bar = bar.child(icon_action(
                "toggle-stage-inspector",
                if self.show_inspector {
                    "Show canvas"
                } else {
                    "Show stage details"
                },
                if self.show_inspector {
                    Lucide::Workflow
                } else {
                    Lucide::SlidersHorizontal
                },
                window,
                cx,
                |s: &mut Self, _, cx| {
                    s.show_inspector = !s.show_inspector;
                    cx.notify()
                },
            ));
        }
        bar = bar.child(self.kind_switch(window, cx));
        // A test recipe has one target and no contract between repositories.
        if self.template.kind == RecipeKind::Change {
            bar = bar.child(button(
                "shared-contract",
                if self.template.shared_contract {
                    "Shared contract: on"
                } else {
                    "Shared contract: off"
                },
                ButtonLook::Ghost,
                window,
                cx,
                |v, _, cx| {
                    let on = !v.template.shared_contract;
                    v.template.set_shared_contract(on);
                    cx.notify();
                },
            ));
        }
        bar = bar.child(button_with_icon(
            "toggle-stages",
            "Add stage",
            if self.show_palette {
                Lucide::ChevronUp
            } else {
                Lucide::Plus
            },
            ButtonLook::Ghost,
            window,
            cx,
            |s, _, cx| {
                s.show_palette = !s.show_palette;
                if s.show_palette {
                    s.show_inspector = false;
                }
                cx.notify();
            },
        ));
        let save = Hover::new("save-template", window, cx);
        bar = bar.child(
            Button::new("save-template")
                .cursor_pointer()
                .label(if self.compact {
                    "Save"
                } else {
                    "Save workflow"
                })
                .when(!self.compact, |button| {
                    button.children(crate::ui::key_hint::for_action(
                        &SaveWorkflow,
                        WORKFLOW_CONTEXT,
                        window,
                        cx,
                    ))
                })
                .on_click(cx.listener(|s, _, w, cx| s.save(w, cx)))
                .smooth_hover(ButtonLook::Primary, &save, cx),
        );
        let mut body = h_flex().flex_1().min_h_0().items_stretch();
        if !self.compact || !self.show_inspector {
            body = body.child(self.canvas(window, cx));
        }
        if !self.compact || self.show_inspector {
            let fields = self.inspector_fields(window, cx);
            let inspector = div()
                .size_full()
                .rounded(frame::PANEL_RADIUS)
                .border(frame::FRAME_BORDER)
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .child(scroll("pipeline-inspector", fields));
            body = body.mr(WORKSPACE_MARGIN).child(
                div()
                    .min_w_0()
                    .mb(WORKSPACE_MARGIN)
                    .child(inspector)
                    .when(self.compact, |el| el.flex_1().ml(WORKSPACE_MARGIN))
                    .when(!self.compact, |el| {
                        el.relative()
                            .w(rems(self.inspector_width))
                            .max_w(relative(INSPECTOR_MAX_SHARE))
                            .flex_none()
                            .child(self.inspector_resize_handle(cx))
                    }),
            );
        }
        if !self.compact {
            body = body.on_drag_move(cx.listener(
                |s, event: &DragMoveEvent<InspectorResize>, window, cx| {
                    let width = dragged_inspector_width(
                        event.bounds,
                        event.event.position.x,
                        window.rem_size(),
                    );
                    if width != s.inspector_width {
                        s.inspector_width = width;
                        cx.notify();
                    }
                },
            ));
        }
        let compact = self.compact;
        let split_width = map::units(600.).to_pixels(window.rem_size());
        let view = cx.weak_entity();
        v_flex()
            .size_full()
            .min_h_0()
            .child(bar)
            .on_children_prepainted(move |bounds, _, cx| {
                if let Some(first) = bounds.first() {
                    let narrow = first.size.width < split_width;
                    if narrow != compact {
                        let view = view.clone();
                        cx.defer(move |cx| {
                            let _ = view.update(cx, |s, cx| {
                                if s.compact != narrow {
                                    s.compact = narrow;
                                    cx.notify();
                                }
                            });
                        });
                    }
                }
            })
            .children(error)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, RecipeKind, Template, differs_from, switch_kind, unique_name};

    #[test]
    fn kind_switch_keeps_the_inspector_on_a_visible_stage() {
        let mut recipe = Template::release_qa();
        assert_eq!(
            switch_kind(&mut recipe, RecipeKind::Change, Item::Review(4)),
            Item::Development
        );
        assert_eq!(
            switch_kind(&mut recipe, RecipeKind::Test, Item::Lane(0)),
            Item::Planner
        );

        let mut recipe = Template::release_qa();
        recipe.move_review(4, 0).unwrap();
        assert_eq!(
            switch_kind(&mut recipe, RecipeKind::Change, Item::Review(4)),
            Item::Review(3)
        );
        assert_eq!(recipe.reviews[3].name, "Layout & visual");
    }

    #[test]
    fn only_a_changed_or_unreadable_draft_counts_as_unsaved() {
        let opened = Template::default();
        assert!(!differs_from(&opened, Ok(opened.clone())));
        let mut renamed = opened.clone();
        renamed.name.push_str(" 2");
        assert!(differs_from(&opened, Ok(renamed)));
        assert!(differs_from(
            &opened,
            Err("Enter a name for this step or lane.".into())
        ));
    }

    #[test]
    fn new_drafts_get_a_free_numbered_name() {
        assert_eq!(
            unique_name(
                "Custom workflow",
                ["custom workflow", "Custom workflow 3"].into_iter()
            ),
            "Custom workflow 2"
        );
    }
}

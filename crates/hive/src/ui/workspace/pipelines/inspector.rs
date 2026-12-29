use super::editor::{Item, TemplateEditor};
use super::*;
use crate::ui::hover::SmoothHoverBg as _;
use hive_core::agent::{
    AgentKind,
    launch::{AGENTS, PipelineRole, pipeline_efforts, pipeline_modes},
};
use hive_core::pipeline::{PermissionMode, Profile};

mod agents;
mod condition;
mod findings;
mod instructions;
mod models;
mod modes;
use instructions::PromptPicker;
use models::ModelPicker;
pub(super) struct Inspector {
    picker: ModelPicker,
    pub(super) name: Entity<InputState>,
    instruction: Entity<TextareaState>,
    pub(super) model: Entity<InputState>,
    limit: u8,
    edit_prompt: bool,
    custom_model: bool,
    pub(super) agent: AgentKind,
    effort: String,
    route: Option<String>,
    /// Library prompt the stage follows; `instruction` then shows that prompt's text.
    prompt: Option<u64>,
    /// Absent for a lane, which has a QA command instead of instructions.
    prompt_picker: Option<PromptPicker>,
    /// `None` follows the role's own mode, as a stage saved before modes existed does.
    mode: Option<PermissionMode>,
    /// For a review: the paths it is limited to, one pattern per line.
    pub(super) paths: Entity<TextareaState>,
}
impl Inspector {
    pub(super) fn new(
        host: &Host,
        item: Item,
        t: &Template,
        w: &mut Window,
        cx: &mut Context<TemplateEditor>,
    ) -> Self {
        type Fields<'a> = (
            &'a str,
            &'a str,
            &'a Profile,
            u8,
            Option<String>,
            Option<u64>,
        );
        fn stage(step: &hive_core::pipeline::Step) -> Fields<'_> {
            (
                &step.name,
                &step.instruction,
                &step.profile,
                step.limit,
                step.return_lane.clone(),
                step.prompt,
            )
        }
        let (name, body, profile, limit, route, prompt) = match item {
            Item::Planner => stage(&t.planner),
            Item::Development => stage(&t.development),
            Item::Review(i) => stage(&t.reviews[i]),
            Item::Lane(i) => {
                let l = &t.lanes[i];
                (
                    l.name.as_str(),
                    l.command.as_str(),
                    &l.profile,
                    3,
                    None,
                    None,
                )
            }
        };
        let is_stage = !matches!(item, Item::Lane(_));
        // QA always runs: a condition a hand-edited file gave it is dropped with the next edit.
        let paths = match item {
            Item::Review(i) => t.review_condition(i).unwrap_or_default().join("\n"),
            Item::Planner | Item::Development | Item::Lane(_) => String::new(),
        };
        ensure_models(host, profile.agent, cx);
        Self {
            paths: area(&paths, "crates/auth/\n*.sql", w, cx),
            picker: ModelPicker::new(host, profile.agent, &profile.model, t, w, cx),
            name: input(name, "Name", w, cx),
            instruction: area(body, "", w, cx),
            model: input(&profile.model, "CLI default or exact model ID", w, cx),
            limit,
            edit_prompt: false,
            custom_model: false,
            agent: profile.agent,
            effort: profile.effort.clone(),
            route,
            prompt,
            prompt_picker: is_stage.then(|| PromptPicker::new(prompt, w, cx)),
            mode: profile.mode,
        }
    }
    pub(super) fn apply(&self, item: Item, t: &mut Template, cx: &App) -> Result<(), String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Enter a name for this step or lane.".into());
        }
        let body = self.instruction.read(cx).value().to_string();
        let profile = Profile {
            agent: self.agent,
            model: self.model.read(cx).value().trim().to_owned(),
            effort: self.effort.clone(),
            mode: self.mode,
        };
        hive_core::agent::launch::validate_pipeline_profile(&profile).map_err(|e| e.to_string())?;
        let only_paths = hive_core::pipeline::path_patterns(self.paths.read(cx).value().as_ref())
            .map_err(|e| e.to_string())?;
        if item == Item::Development {
            t.set_development_profile(profile.clone());
        }
        let step = match item {
            Item::Planner => &mut t.planner,
            Item::Development => &mut t.development,
            Item::Review(i) => t
                .reviews
                .get_mut(i)
                .ok_or("This review no longer exists.")?,
            Item::Lane(i) => {
                t.rename_lane(i, name)?;
                let lane = &mut t.lanes[i];
                lane.command = body;
                lane.profile = profile;
                return Ok(());
            }
        };
        if matches!(item, Item::Review(_)) {
            step.limit = self.limit;
            step.return_lane = self.route.clone();
            step.only_paths = only_paths;
        }
        step.name = name;
        step.instruction = body;
        step.prompt = self.prompt;
        step.profile = profile;
        Ok(())
    }
}
/// The mode a stage launches in when its recipe chose none: only developers may edit.
fn role_mode(item: Item) -> PermissionMode {
    let role = match item {
        Item::Planner => PipelineRole::Plan,
        Item::Review(_) => PipelineRole::Review,
        Item::Development | Item::Lane(_) => PipelineRole::Develop,
    };
    role.default_mode()
}
fn ensure_models(host: &Host, agent: AgentKind, cx: &mut App) {
    let pipelines = AppState::get(cx).pipelines.clone();
    if !pipelines
        .read(cx)
        .models
        .options
        .contains_key(&(host.clone(), agent))
    {
        pipelines.update(cx, |p, cx| p.load_models(host.clone(), agent, cx));
    }
}
impl TemplateEditor {
    pub(super) fn sync_models(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.inspector.model.read(cx).value();
        self.inspector.picker.sync(
            &self.host,
            self.inspector.agent,
            id.as_ref(),
            &self.template,
            w,
            cx,
        );
    }
    pub(super) fn inspector_fields(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut fields = v_flex().gap_4().child(
            section_title(Lucide::SlidersHorizontal, "Stage settings", cx).child(self.ordering(cx)),
        );
        if self.template.lanes.len() == 1
            && matches!(self.selected, Item::Development | Item::Lane(0))
        {
            let editor = cx.weak_entity();
            fields = fields.child(crate::ui::segmented::segmented(
                "development-profile",
                [(Item::Development, "Stage"), (Item::Lane(0), "Lane")],
                self.selected,
                move |item, window, cx| {
                    let _ = editor.update(cx, |editor, cx| editor.select(item, window, cx));
                },
                w,
                cx,
            ));
        }
        fields = fields
            .child(field("Name", &self.inspector.name, cx))
            .child(self.agent_settings(w, cx))
            .child(self.instructions(w, cx));
        if let Item::Review(i) = self.selected
            && self.template.reviews.len() > 1
        {
            fields = fields.child(setting(
                Lucide::GitFork,
                "Run alongside",
                self.parallel_picker(i, cx),
                cx,
            ));
        }
        // A tester sends findings nowhere and sees no diff to match paths against.
        if self.template.kind == hive_core::pipeline::RecipeKind::Test {
            return fields;
        }
        if matches!(self.selected, Item::Review(_)) {
            fields = fields
                .children(self.review_condition(cx))
                .child(self.review_routing(cx));
        }
        fields
    }
}
/// One block of the inspector, divided from the block above it.
fn section(cx: &App) -> Div {
    v_flex()
        .gap_3()
        .pt_4()
        .border_t_1()
        .border_color(cx.theme().border)
}

/// A section's icon and name. Trailing actions added by the caller sit at the far end.
fn section_title(icon: Lucide, title: &'static str, cx: &App) -> Div {
    h_flex()
        .gap_2()
        .child(
            Icon::new(icon)
                .size_3p5()
                .text_color(cx.theme().muted_foreground),
        )
        .child(heading(title).flex_1())
}

/// A label above its control: the panel is too narrow for both on one line. The icon
/// tells the fields apart at a glance, before their labels are read.
fn setting(icon: Lucide, label: &'static str, value: AnyElement, cx: &App) -> Div {
    let label = h_flex()
        .gap_1p5()
        .child(
            Icon::new(icon)
                .size_3()
                .text_color(cx.theme().muted_foreground),
        )
        .child(subtle(label, cx));
    v_flex()
        .gap_1p5()
        .child(label)
        .child(div().w_full().min_w_0().child(value))
}

//! What the worktree's first agent starts as: which CLI, and its model and permissions.
use super::*;
use crate::ui::agent_logo;
use gpui_kit::component::{Icon, searchable_list::SearchableListItem};
use hive_core::agent::{AgentKind, launch::Launch};
use hive_core::pipeline::{PermissionMode, Profile};

/// The first entry of the model and permission lists, for which Hive passes no flag.
pub(super) const CLI_DEFAULT: &str = "CLI default";
const BYPASS_WARNING: &str =
    "Every command, edit and network call runs without asking and outside the sandbox.";

/// A "Start with" choice: a plain terminal (`None`) or an agent.
#[derive(Clone, IntoElement)]
pub(super) struct StartItem(Option<AgentKind>);

impl StartItem {
    /// The terminal first, as the default, then every agent Hive can launch.
    pub(super) fn all() -> Vec<Self> {
        std::iter::once(Self(None))
            .chain(launch::AGENTS.map(|kind| Self(Some(kind))))
            .collect()
    }

    fn name(&self) -> &'static str {
        self.0.map_or("Terminal", AgentKind::name)
    }
}

impl SearchableListItem for StartItem {
    type Value = Option<AgentKind>;
    fn title(&self) -> SharedString {
        self.name().into()
    }
    fn display_title(&self) -> Option<AnyElement> {
        Some(self.clone().into_any_element())
    }
    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.clone()
    }
    fn value(&self) -> &Option<AgentKind> {
        &self.0
    }
}

impl RenderOnce for StartItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = match self.0 {
            Some(kind) => agent_logo::icon(kind, cx),
            None => Icon::new(Lucide::SquareTerminal),
        };
        h_flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(icon.size_4().flex_none())
            .child(div().min_w_0().truncate().child(self.name()))
    }
}

/// The text chosen in `list`.
pub(super) fn selected(
    list: &Entity<SelectState<SearchableVec<String>>>,
    cx: &App,
) -> Option<String> {
    list.read(cx).selected_value().cloned()
}

/// [`Launch::New`] unless the user gave `agent` a task, or changed a default it lets them change.
pub(super) fn launch_for(
    agent: AgentKind,
    model: Option<String>,
    mode: Option<String>,
    task: String,
) -> Launch {
    // Lists left from another agent say nothing about one that takes neither.
    let takes_options = !launch::session_modes(agent).is_empty();
    let model = model
        .filter(|model| takes_options && model != CLI_DEFAULT)
        .unwrap_or_default();
    let mode = mode
        .filter(|_| takes_options)
        .and_then(|label| {
            PermissionMode::ALL
                .into_iter()
                .find(|mode| mode.label() == label)
        })
        .filter(|&mode| mode != PermissionMode::CliDefault);
    if model.is_empty() && mode.is_none() && task.is_empty() {
        return Launch::New(agent);
    }
    Launch::Configured {
        profile: Profile {
            agent,
            model,
            effort: String::new(),
            mode,
        },
        task,
        session: None,
    }
}

impl CreateWorktree {
    pub(super) fn chosen_agent(&self, cx: &App) -> Option<AgentKind> {
        self.agent.read(cx).selected_value().copied().flatten()
    }

    /// The chosen agent, when a new one of its kind takes a model and a permission mode.
    fn configurable_agent(&self, cx: &App) -> Option<AgentKind> {
        self.chosen_agent(cx)
            .filter(|&agent| !launch::session_modes(agent).is_empty())
    }

    /// Another agent has its own models and modes: both return to the CLI's defaults.
    pub(super) fn agent_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.configurable_agent(cx);
        let modes: Vec<String> = agent
            .map(launch::session_modes)
            .unwrap_or_default()
            .into_iter()
            .map(|mode| mode.label().to_owned())
            .collect();
        self.mode.update(cx, |list, cx| {
            list.set_items(SearchableVec::new(modes), window, cx);
            list.set_selected_index(Some(IndexPath::default()), window, cx);
        });
        self.model.update(cx, |list, cx| {
            list.set_selected_index(Some(IndexPath::default()), window, cx)
        });
        // The catalog is asked of the CLI that will run, on its host.
        if let (Some(agent), Some(pipelines)) = (agent, &self.pipelines) {
            let key = (self.host.clone(), agent);
            pipelines.update(cx, |pipelines, cx| {
                if !matches!(pipelines.models.options.get(&key), Some(Ok(_))) {
                    pipelines.load_models(key.0, agent, cx);
                }
            });
        }
        self.refresh_models(window, cx);
    }

    fn listed_models<'a>(&self, cx: &'a App) -> Option<&'a Result<Vec<String>, String>> {
        let key = (self.host.clone(), self.configurable_agent(cx)?);
        self.pipelines.as_ref()?.read(cx).models.options.get(&key)
    }

    /// Shows the chosen agent's catalog, leaving an open list alone when nothing changed.
    pub(super) fn refresh_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = match self.listed_models(cx) {
            Some(Ok(models)) => models.clone(),
            _ => Vec::new(),
        };
        if catalog != self.catalog {
            let items: Vec<String> = std::iter::once(CLI_DEFAULT.to_owned())
                .chain(catalog.iter().cloned())
                .collect();
            self.model.update(cx, |list, cx| {
                list.set_items(SearchableVec::new(items), window, cx)
            });
            self.catalog = catalog;
        }
        cx.notify();
    }

    pub(super) fn render_agent_options(&self, cx: &App) -> Option<Div> {
        self.configurable_agent(cx)?;
        let failure = match self.listed_models(cx) {
            Some(Err(error)) => Some(format!("Could not list models: {error}")),
            _ => None,
        };
        let bypass =
            selected(&self.mode, cx).is_some_and(|mode| mode == PermissionMode::Bypass.label());
        let list = |label, state| {
            field(label, Select::new(state).disabled(self.busy).w_full(), cx)
                .flex_1()
                .min_w_0()
        };
        Some(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .child(list("Model", &self.model))
                        .child(list("Permissions", &self.mode)),
                )
                .children(failure.map(|failure| note(failure, cx)))
                .children(bypass.then(|| {
                    note(BYPASS_WARNING, cx)
                        .text_color(readable(cx.theme().warning, cx.theme().background))
                })),
        )
    }
}

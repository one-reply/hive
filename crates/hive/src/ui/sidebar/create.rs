//! Create a worktree and optionally start its first agent, on a task typed here or read from
//! an issue or pull request.
use super::*;
use crate::state::{pipelines::Pipelines, projects::Origin};
use crate::ui::{
    dialog::{field, initial_focus},
    disclosure::inline_error,
};
use gpui_kit::component::{
    Disableable as _, IndexPath,
    input::{InputEvent, Textarea, TextareaState},
    searchable_list::SearchableVec,
    select::{Select, SelectEvent, SelectState},
};
use hive_core::agent::launch;
use hive_core::git::pull_request::task::Source;

mod launch_options;
mod link_field;
use launch_options::{CLI_DEFAULT, StartItem, launch_for, selected};

const WIDTH: Pixels = px(480.);
const DEFAULT_BASE: &str = "Default branch";
/// The Task field grows with its text between these many rows.
const TASK_ROWS: (usize, usize) = (3, 8);
const LINK_FIRST: &str = "Load the link first, or clear it.";

/// A muted line under a field.
fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

struct CreateWorktree {
    projects: Entity<Projects>,
    /// Holds the model catalogs. Absent only where the app's state is not set up.
    pipelines: Option<Entity<Pipelines>>,
    project: PathBuf,
    host: Host,
    name: Entity<InputState>,
    primary: FocusHandle,
    cancel: FocusHandle,
    base: Entity<SelectState<SearchableVec<String>>>,
    agent: Entity<SelectState<SearchableVec<StartItem>>>,
    model: Entity<SelectState<SearchableVec<String>>>,
    mode: Entity<SelectState<SearchableVec<String>>>,
    /// The chosen agent's models as the model list shows them.
    catalog: Vec<String>,
    task: Entity<TextareaState>,
    link: Entity<InputState>,
    /// What the link in its field names, once read.
    source: Option<Source>,
    /// The task and name Hive filled in last, which a newer link may replace.
    inserted_task: String,
    suggested_name: String,
    /// The link being read.
    reading: Option<Task<()>>,
    error: Option<String>,
    busy: bool,
    _load: Task<()>,
    _create: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl CreateWorktree {
    fn new(
        projects: Entity<Projects>,
        project: PathBuf,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder("Task name, or leave empty"));
        let link = cx.new(|cx| {
            InputState::new(window, cx).placeholder("GitHub or GitLab issue, PR or MR address")
        });
        let task = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(TASK_ROWS.0, TASK_ROWS.1)
                .placeholder("What the agent should do, or leave empty")
        });
        let mut list = |items: Vec<String>, searchable: bool| {
            cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(items),
                    Some(IndexPath::default()),
                    window,
                    cx,
                )
                .searchable(searchable)
            })
        };
        let base = list(vec![DEFAULT_BASE.to_owned()], true);
        let model = list(vec![CLI_DEFAULT.to_owned()], true);
        let mode = list(vec![CLI_DEFAULT.to_owned()], false);
        let agent = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(StartItem::all()),
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let pipelines = cx.try_global::<AppState>().map(|app| app.pipelines.clone());
        let mut subscriptions = vec![
            cx.subscribe_in(
                &agent,
                window,
                |this, _, _: &SelectEvent<SearchableVec<StartItem>>, window, cx| {
                    this.agent_changed(window, cx)
                },
            ),
            cx.subscribe_in(
                &link,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.link_edited(cx),
                    InputEvent::PressEnter { .. } => this.read_link(window, cx),
                    _ => {}
                },
            ),
            // The permission warning follows the choice.
            cx.subscribe(&mode, |_, _, _: &SelectEvent<SearchableVec<String>>, cx| {
                cx.notify()
            }),
        ];
        if let Some(pipelines) = &pipelines {
            subscriptions.push(cx.observe_in(pipelines, window, |this, _, window, cx| {
                this.refresh_models(window, cx)
            }));
        }
        let bases = projects.read(cx).bases(&host, &project, cx);
        let load = cx.spawn_in(window, async move |this, cx| {
            let result = bases.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(mut branches) => {
                        branches.insert(0, DEFAULT_BASE.to_owned());
                        this.base.update(cx, |base, cx| {
                            base.set_items(SearchableVec::new(branches), window, cx)
                        });
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        });
        Self {
            projects,
            pipelines,
            project,
            host,
            name,
            primary: cx.focus_handle(),
            cancel: cx.focus_handle(),
            base,
            agent,
            model,
            mode,
            catalog: Vec::new(),
            task,
            link,
            source: None,
            inserted_task: String::new(),
            suggested_name: String::new(),
            reading: None,
            error: None,
            busy: false,
            _load: load,
            _create: None,
            _subscriptions: subscriptions,
        }
    }

    /// Where the worktree starts: the loaded request's branch, else the chosen base.
    fn origin(&self, cx: &App) -> Origin {
        if let Some(head) = self.source.as_ref().and_then(Source::head) {
            return Origin::Request(head.clone());
        }
        Origin::Base(
            selected(&self.base, cx)
                .filter(|base| base != DEFAULT_BASE)
                .unwrap_or_default(),
        )
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.reading.is_some() {
            return;
        }
        if self.source.is_none() && !self.link.read(cx).value().trim().is_empty() {
            self.error = Some(LINK_FIRST.into());
            cx.notify();
            return;
        }
        let name = self.name.read(cx).value().to_string();
        let origin = self.origin(cx);
        let agent = self.chosen_agent(cx);
        // The task field is disabled for a plain terminal, so nothing in it is sent there.
        let launch = agent.map(|agent| {
            launch_for(
                agent,
                selected(&self.model, cx),
                selected(&self.mode, cx),
                self.task.read(cx).value().trim().to_owned(),
            )
        });
        self.busy = true;
        self.error = None;
        let created = self.projects.update(cx, |projects, cx| {
            projects.create_worktree(&self.host, &self.project, name, origin, launch.clone(), cx)
        });
        self._create = Some(cx.spawn_in(window, async move |this, cx| {
            let result = created.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(path) => {
                        window.close_dialog(cx);
                        let host = this.host.clone();
                        window.defer(cx, move |_, cx| {
                            AppState::get(cx)
                                .agents
                                .clone()
                                .update(cx, |agents, cx| agents.start(host, path, launch, cx));
                        });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not create and start worktree");
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return false;
        }
        if self.cancel.is_focused(window) {
            return true;
        }
        if self.name.focus_handle(cx).is_focused(window) || self.primary.is_focused(window) {
            self.submit(window, cx);
        }
        false
    }
}

impl Render for CreateWorktree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let create_hover = Hover::new("create-start", window, cx);
        let cancel_hover = Hover::new("cancel-create", window, cx);
        let terminal = self.chosen_agent(cx).is_none();
        v_flex()
            .gap_3()
            .child(self.render_link(window, cx))
            .child(field(
                "Task name",
                TextField::input(Input::new(&self.name).disabled(self.busy), &self.name, cx),
                cx,
            ))
            .child(match self.source.as_ref().and_then(Source::head) {
                Some(head) => field(
                    "Branch",
                    div().text_sm().child(format!(
                        "{}{}",
                        head.local_branch(),
                        if head.is_fork() { ", from a fork" } else { "" }
                    )),
                    cx,
                ),
                None => field(
                    "Base branch",
                    Select::new(&self.base).disabled(self.busy).w_full(),
                    cx,
                ),
            })
            .child(field(
                "Start with",
                Select::new(&self.agent).disabled(self.busy).w_full(),
                cx,
            ))
            .children(self.render_agent_options(cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(field(
                        "Task",
                        TextField::textarea(
                            Textarea::new(&self.task).disabled(self.busy || terminal),
                            &self.task,
                            cx,
                        ),
                        cx,
                    ))
                    .children(
                        terminal.then(|| {
                            note("Choose an agent under Start with to send it a task.", cx)
                        }),
                    ),
            )
            .children(inline_error(
                "create-worktree-error",
                self.error.clone().map(Into::into),
                rems(0.75),
                window,
                cx,
            ))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    // Git may sit in a checkout hook or a download for minutes, and the
                    // dialog cannot be dismissed meanwhile: Stop ends Git instead.
                    .child(if self.busy {
                        Button::new("stop-create")
                            .cursor_pointer()
                            .icon(Lucide::Square)
                            .label("Stop")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.projects
                                    .read(cx)
                                    .stop_creating(&this.host, &this.project)
                            }))
                            .smooth_hover(ButtonLook::Ghost, &cancel_hover, cx)
                    } else {
                        Button::new("cancel-create")
                            .cursor_pointer()
                            .track_focus(&self.cancel)
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx))
                            .smooth_hover(ButtonLook::Ghost, &cancel_hover, cx)
                    })
                    .child(
                        Button::new("create-start")
                            .cursor_pointer()
                            .track_focus(&self.primary)
                            .icon(Lucide::Play)
                            .label("Create & Start")
                            .loading(self.busy)
                            .disabled(self.busy || self.reading.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                            .smooth_hover(ButtonLook::Primary, &create_hover, cx),
                    ),
            )
    }
}

pub(super) fn open(
    projects: Entity<Projects>,
    project: &Project,
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!("New worktree in {}", project.name);
    let form = cx.new(|cx| {
        CreateWorktree::new(
            projects,
            project.path.clone(),
            project.host.clone(),
            window,
            cx,
        )
    });
    show_form(title, form, window, cx);
}

fn show_form(title: String, form: Entity<CreateWorktree>, window: &mut Window, cx: &mut App) {
    let focus_name = initial_focus(form.read(cx).name.focus_handle(cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        focus_name(window, cx);
        // Closing drops the form and cancels its task, so dismissal waits until Git finishes.
        let dismissable = !form.read(cx).busy;
        dialog
            .title(title.clone())
            .w(WIDTH)
            .close_button(false)
            .overlay_closable(dismissable)
            .keyboard(dismissable)
            .child(form.clone())
            .on_ok({
                let form = form.clone();
                move |_, window, cx| form.update(cx, |form, cx| form.confirm(window, cx))
            })
    });
}

#[cfg(test)]
mod tests;

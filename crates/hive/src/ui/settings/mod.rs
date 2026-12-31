//! Settings window (Zed-style): sections of pages on the left, the selected page on the right.
//! Settings dispatch to `Store` or `AiProviders`; views do not perform IO.

mod agents;
mod ai;
mod appearance;
mod dictation;
mod editor;
mod files;
mod git;
mod nav;
mod page;
mod pipelines;
mod project;
mod search;
mod section;
mod shortcuts;
mod stepper;
mod terminal;
mod updates;

use hive_core::host::Host;
use std::path::{Path, PathBuf};

use gpui_kit::base::Root;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, TitleBar, h_flex, v_flex};
use gpui_kit::*;

use crate::app::AppState;
use crate::state::skill_stub::SkillStub;
use crate::ui::entrance::entering;
use crate::ui::workspace::{WORKSPACE_MARGIN, traffic_light_position, workspace_frame};
use ai::AiPage;
use appearance::AppearancePage;
use page::Page;
use project::ProjectPage;
use shortcuts::ShortcutsPage;

actions!(hive, [OpenSettings]);

const TITLE_BAR_HEIGHT: Pixels = px(48.);
const TITLE_CONTENT_HEIGHT: Pixels = px(44.);
const WINDOW_WIDTH: Pixels = px(1000.);
const WINDOW_HEIGHT: Pixels = px(700.);
const WINDOW_MIN_WIDTH: Pixels = px(640.);
const WINDOW_MIN_HEIGHT: Pixels = px(420.);
/// The page is a column of text, so its width follows the UI font size (rem); the
/// navigation keeps a fixed width like the main window's panels.
const PAGE_MAX_WIDTH: Rems = rems(48.);

/// `cmd-,` (bound in `ui::keymap`) opens the settings from any window.
pub fn init(cx: &mut App) {
    // A menu action runs inside the active window's update, and a window being updated is
    // missing from `cx.windows()`: from an active Settings window, `open` would not find it
    // and open a second one. Deferred, it runs once the window is back. See
    // wiki/gotchas/gpui-entity-leases.md.
    cx.on_action(|_: &OpenSettings, cx| cx.defer(open));
}

/// Brings the settings window to the front, opening it if it isn't open yet.
pub fn open(cx: &mut App) {
    open_at(Target::Current, cx);
}

/// Opens the settings window on the page of the project at `path`.
pub fn open_project(host: &Host, path: &Path, cx: &mut App) {
    open_at(Target::Project(host.clone(), path.to_path_buf()), cx);
}

pub(crate) fn open_git(cx: &mut App) {
    open_at(Target::Page(Page::Git), cx);
}

pub(crate) fn open_files(cx: &mut App) {
    open_at(Target::Page(Page::Files), cx);
}

/// Opens the Terminal page, where terminals running without a pane are listed.
pub(crate) fn open_terminal(cx: &mut App) {
    open_at(Target::Page(Page::Terminal), cx);
}

/// Opens the Pipelines page: the prompt library of the pipeline stages.
pub(crate) fn open_pipelines(cx: &mut App) {
    open_at(Target::Page(Page::Pipelines), cx);
}

/// Opens the AI page, where the provider keys are.
pub(crate) fn open_ai(cx: &mut App) {
    open_at(Target::Page(Page::Ai), cx);
}

/// Opens the Dictation page.
pub(crate) fn open_dictation(cx: &mut App) {
    open_at(Target::Page(Page::Dictation), cx);
}

/// Opens the Pipelines page with the library prompt `id` ready to edit.
pub(crate) fn open_prompt(id: u64, cx: &mut App) {
    open_at(Target::Prompt(id), cx);
}

/// Where the settings window lands when it opens or comes to the front.
enum Target {
    /// What it already shows; the first page when it opens.
    Current,
    Project(Host, PathBuf),
    Page(Page),
    Prompt(u64),
}

fn open_at(target: Target, cx: &mut App) {
    if let Some(root) = settings_window(cx) {
        let shown = root.update(cx, |root, window, cx| {
            window.activate_window();
            if let Ok(settings) = root.view().clone().downcast::<SettingsWindow>() {
                settings.update(cx, |settings, cx| settings.show(target, window, cx));
            }
        });
        if let Err(err) = shown {
            tracing::warn!(%err, "failed to activate the settings window");
        }
        return;
    }
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Settings".into()),
            traffic_light_position: Some(traffic_light_position(TITLE_CONTENT_HEIGHT)),
            ..TitleBar::title_bar_options()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(WINDOW_WIDTH, WINDOW_HEIGHT),
            cx,
        ))),
        window_min_size: Some(size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)),
        ..TitleBar::window_options()
    };
    // Opened to look around rather than to a given place, the window takes typing as a search.
    let search_first = matches!(target, Target::Current);
    if let Err(err) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let mut settings = SettingsWindow::new(window, cx);
            settings.show(target, window, cx);
            if search_first {
                settings
                    .search
                    .update(cx, |search, cx| search.focus(window, cx));
            }
            settings
        })
    }) {
        tracing::error!(%err, "failed to open the settings window");
    }
}

/// Looks again for the terminals that run without a pane.
fn refresh_terminals(cx: &mut App) {
    if let Some(hosts) = AppState::get(cx).local_hosts.clone() {
        hosts.update(cx, |hosts, cx| hosts.refresh(cx));
    }
}

/// The open settings window, found among the app's windows by its root view.
fn settings_window(cx: &App) -> Option<WindowHandle<Root>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Root>())
        .find(|root| {
            root.read(cx)
                .is_ok_and(|root| root.view().clone().downcast::<SettingsWindow>().is_ok())
        })
}

/// What the right side shows: a fixed page or one project's page.
enum View {
    Page(Page),
    Project(Entity<ProjectPage>),
}

pub struct SettingsWindow {
    view: View,
    /// The settings search; while it holds a query, its results stand in for the page.
    search: Entity<InputState>,
    appearance: Entity<AppearancePage>,
    shortcuts: Entity<ShortcutsPage>,
    ai: Entity<AiPage>,
    git: Entity<git::GitPage>,
    search_exclusions: Entity<files::ExclusionsField>,
    pipelines: Entity<pipelines::PipelinesPage>,
    dictation: Entity<dictation::TranscriptionCard>,
    dictate_anywhere: Entity<dictation::AnywhereCard>,
    updates: Entity<updates::UpdatesPage>,
    skill_stub: Entity<SkillStub>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (store, projects) = (state.store.clone(), state.projects.clone());
        let notifications = state.notifications.clone();
        let local_hosts = state.local_hosts.clone();
        notifications.update(cx, |notifications, cx| notifications.refresh(cx));
        let skill_stub = cx.new(SkillStub::new);
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search settings")
                .clean_on_escape()
        });
        let shortcuts = cx.new(|cx| ShortcutsPage::new(window, cx));
        let dictate_anywhere = cx.new(|cx| dictation::AnywhereCard::new(window, cx));
        let search_events = cx.subscribe_in(&search, window, {
            let shortcuts = shortcuts.clone();
            let dictate_anywhere = dictate_anywhere.clone();
            move |this, _, event: &InputEvent, window, cx| {
                // The shortcut recorders take every key of the window, so text that reaches
                // the search anyway (a paste from the Edit menu) or focus moving there ends them.
                let stop_recording = |cx: &mut Context<Self>| {
                    shortcuts.update(cx, |shortcuts, cx| shortcuts.cancel(cx));
                    dictate_anywhere.update(cx, |card, cx| card.cancel(cx));
                };
                match event {
                    InputEvent::Change => {
                        stop_recording(cx);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.open_first_hit(window, cx),
                    InputEvent::Focus => stop_recording(cx),
                    InputEvent::Blur => {}
                }
            }
        });
        let mut this = Self {
            view: View::Page(Page::Appearance),
            search,
            appearance: cx.new(|cx| AppearancePage::new(window, cx)),
            shortcuts,
            ai: cx.new(|cx| AiPage::new(window, cx)),
            git: cx.new(|cx| git::GitPage::new(window, cx)),
            search_exclusions: cx.new(|cx| files::ExclusionsField::new(window, cx)),
            pipelines: cx.new(|cx| pipelines::PipelinesPage::new(window, cx)),
            dictation: cx.new(|cx| dictation::TranscriptionCard::new(window, cx)),
            dictate_anywhere,
            updates: cx.new(updates::UpdatesPage::new),
            skill_stub: skill_stub.clone(),
            _subscriptions: vec![
                search_events,
                cx.observe(&store, |this, _, cx| {
                    this.leave_removed_project(cx);
                    cx.notify();
                }),
                cx.observe(&projects, |_, _, cx| cx.notify()),
                cx.observe(&notifications, |_, _, cx| cx.notify()),
                cx.observe(&skill_stub, |_, _, cx| cx.notify()),
                // The user allows notifications in System Settings and comes back here.
                cx.observe_window_activation(window, move |_, window, cx| {
                    if window.is_window_active() {
                        notifications.update(cx, |notifications, cx| notifications.refresh(cx));
                        skill_stub.update(cx, |skill_stub, cx| skill_stub.refresh(cx));
                        refresh_terminals(cx);
                    }
                }),
            ],
        };
        if let Some(hosts) = local_hosts {
            this._subscriptions
                .push(cx.observe(&hosts, |_, _, cx| cx.notify()));
        }
        this
    }

    fn show(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::Current => {}
            Target::Project(host, path) => self.show_project((host, path), window, cx),
            Target::Page(page) => self.show_page(page, window, cx),
            Target::Prompt(id) => {
                self.show_page(Page::Pipelines, window, cx);
                self.pipelines
                    .update(cx, |page, cx| page.edit(id, window, cx));
            }
        }
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        // Going anywhere ends a search, even to the page already shown under its results.
        self.clear_search(window, cx);
        if matches!(self.view, View::Page(shown) if shown == page) {
            return;
        }
        self.shortcuts
            .update(cx, |shortcuts, cx| shortcuts.reset(window, cx));
        self.dictate_anywhere.update(cx, |card, cx| card.cancel(cx));
        self.git.update(cx, |git, cx| {
            git.save(cx);
            if page == Page::Git {
                git.refresh(cx);
            }
        });
        self.ai.update(cx, |ai, cx| {
            ai.clear(window, cx);
            if page == Page::Ai {
                ai.refresh(cx);
            }
        });
        if page == Page::Terminal {
            refresh_terminals(cx);
        }
        if page == Page::Dictation {
            self.dictation.update(cx, |card, cx| card.refresh(cx));
        }
        self.view = View::Page(page);
        cx.notify();
    }

    fn show_project(&mut self, path: (Host, PathBuf), window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(window, cx);
        if self.shown_project(cx).is_some_and(|shown| shown == path) {
            return;
        }
        self.shortcuts
            .update(cx, |shortcuts, cx| shortcuts.reset(window, cx));
        self.dictate_anywhere.update(cx, |card, cx| card.cancel(cx));
        self.git.update(cx, |git, cx| git.save(cx));
        self.ai.update(cx, |ai, cx| ai.clear(window, cx));
        self.view = View::Project(cx.new(|cx| ProjectPage::new(path.0, path.1, window, cx)));
        cx.notify();
    }

    fn shown_project(&self, cx: &App) -> Option<(Host, PathBuf)> {
        match &self.view {
            View::Project(page) => Some((
                page.read(cx).host.clone(),
                page.read(cx).path().to_path_buf(),
            )),
            View::Page(_) => None,
        }
    }

    /// A project removed (here or from the sidebar) takes its page with it.
    fn leave_removed_project(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.shown_project(cx) else {
            return;
        };
        let store = AppState::get(cx).store.read(cx);
        if !store
            .state
            .projects
            .iter()
            .any(|project| project.host == path.0 && project.path == path.1)
        {
            self.view = View::Page(Page::Appearance);
        }
    }

    fn render_page(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let query = self.query(cx);
        let shown = match &self.view {
            View::Page(page) => (query.is_some(), Some(*page), None),
            View::Project(project) => (query.is_some(), None, Some(project.entity_id())),
        };
        let entered = entering("settings-page", shown, window, cx);
        if let Some(query) = query {
            let results = self.render_results(&query, window, cx);
            return page_column(results, entered);
        }
        // A project's page draws its own header, with its badge and kind.
        let header = match &self.view {
            View::Page(Page::Appearance) => Some(
                div()
                    .text_xl()
                    .font_weight(FontWeight::MEDIUM)
                    .child(Page::Appearance.label()),
            ),
            View::Page(page) => {
                let actions = match page {
                    Page::Editor => editor::reset_action(window, cx),
                    Page::Files => files::reset_action(window, cx),
                    _ => None,
                };
                Some(section::page_header(
                    page.label(),
                    page.description(),
                    actions,
                    cx,
                ))
            }
            View::Project(_) => None,
        };
        let body = match &self.view {
            View::Page(page) => match page {
                Page::Appearance => self.appearance.clone().into_any_element(),
                Page::Shortcuts => self.shortcuts.clone().into_any_element(),
                Page::Updates => self.updates.clone().into_any_element(),
                Page::Agents => agents::render(&self.skill_stub, window, cx).into_any_element(),
                Page::Terminal => terminal::render(window, cx).into_any_element(),
                Page::Editor => editor::render(cx).into_any_element(),
                Page::Files => {
                    files::render(&self.search_exclusions, window, cx).into_any_element()
                }
                Page::Git => self.git.clone().into_any_element(),
                Page::Pipelines => self.pipelines.clone().into_any_element(),
                Page::Dictation => v_flex()
                    .gap_6()
                    .child(self.dictation.clone())
                    .child(self.dictate_anywhere.clone())
                    .into_any_element(),
                Page::Ai => self.ai.clone().into_any_element(),
            },
            View::Project(project) => project.clone().into_any_element(),
        };
        page_column(v_flex().gap_4().children(header).child(body), entered)
    }
}

/// The scrolling, centered column a page or the search results sit in.
/// `entered`: how far the page has faded in since the view or the search switched it.
fn page_column(content: impl IntoElement, entered: f32) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .self_stretch()
        .my(WORKSPACE_MARGIN)
        .mr(WORKSPACE_MARGIN)
        // Under the draggable title bar: nothing to click there.
        .pt(TITLE_BAR_HEIGHT - WORKSPACE_MARGIN)
        .child(
            div()
                .id("settings-page")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .max_w(PAGE_MAX_WIDTH)
                        .mx_auto()
                        .px_8()
                        .pt_0()
                        .pb_10()
                        .opacity(entered)
                        .child(content),
                ),
        )
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = self.render_nav(window, cx);
        let page = workspace_frame(self.render_page(window, cx), window, cx);
        let theme = cx.theme();
        div()
            .relative()
            .size_full()
            .bg(theme.title_bar)
            .text_color(theme.foreground)
            .child(h_flex().size_full().child(nav).child(page))
            // Last, so it lies over both columns' top strips: it moves and zooms the window
            // and makes room for the traffic lights, as in the main window.
            .child(
                div().absolute().top_0().left_0().right_0().occlude().child(
                    TitleBar::new()
                        .h(TITLE_BAR_HEIGHT)
                        .pb(TITLE_BAR_HEIGHT - TITLE_CONTENT_HEIGHT)
                        .bg(theme.transparent)
                        .border_color(theme.transparent)
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .ml_3()
                                .child("Settings"),
                        ),
                ),
            )
    }
}

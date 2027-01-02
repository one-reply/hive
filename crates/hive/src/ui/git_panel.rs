//! Git section of the right sidebar. Renders snapshots and dispatches worktree-scoped intents.
use super::{git_controls, merge_dialog};
use crate::ui::entrance::entering;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _, SmoothHoverBg as _};
use crate::ui::loading::{self, Arrival, risen};
use crate::ui::text_field::TextField;
use crate::{
    app::AppState,
    state::git::{Git, Section},
    state::projects::{Projects, WorktreeRemoved},
    state::pull_requests::{PullRequestEvent, PullRequests},
    state::store::Store,
    state::worktree_memory::WorktreeMemory,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::git::{
    branches,
    changes::{Action, Discard, ForcePushPreview},
    diff::DiffSource,
    status::{Change, FileChange, Status},
};
use hive_core::projects::Target;
use std::collections::HashSet;

mod availability;
mod commands;
mod commit;
mod dispatch;
mod error;
mod file_row;
pub(super) use file_row::ActiveGitFile;
pub(super) use file_row::{line_counts, path_label};
mod files;
mod header;
mod keyboard;
mod operation;
mod pull_request;
mod review;
#[cfg(test)]
mod tests;

use availability::{Blocker, Entry, Facts, PushTarget, Request, staged_count};

actions!(source_control, [CommitChanges]);
pub(crate) use commands::{
    Command, CreatePullRequest, Fetch, PopStash, Pull, Push, StageAll, StashChanges, SwitchBranch,
    WriteCommitMessage, bind as bind_commands,
};
pub(crate) use keyboard::bindings as changes_bindings;

const TITLE_TEXT: Pixels = px(13.);
const META_TEXT: Pixels = px(12.);
const ROW_HEIGHT: Pixels = px(32.);
const GROUP_HEIGHT: Pixels = px(30.);
pub(super) const FILE_ICON_SIZE: Rems = rems(0.875);
const BADGE_SIZE: Pixels = px(16.);
const EMPTY_ICON: Pixels = px(28.);

/// How one worktree's file lists are narrowed: the filter text and the folded groups.
#[derive(Default, PartialEq)]
struct ListView {
    filter: String,
    collapsed: HashSet<&'static str>,
}

pub(crate) struct GitPanel {
    git: Entity<Git>,
    active_file: Option<ActiveGitFile>,
    /// What the hosting service says about each worktree's request, and where one is opened.
    pull_requests: Entity<PullRequests>,
    icons: hive_core::settings::FileIcons,
    /// The agent the error card offers.
    default_agent: hive_core::agent::AgentKind,
    filter: Entity<InputState>,
    /// Narrows the loaded History commits; the files of an open commit use `filter`.
    commit_filter: Entity<InputState>,
    message: Entity<TextareaState>,
    draft_target: Option<Target>,
    /// File groups the user folded; everything else is expanded.
    collapsed: HashSet<&'static str>,
    /// Filter and folded groups of the worktrees that are not shown.
    list_views: WorktreeMemory<ListView>,
    changes_list: ListState,
    /// The rows `changes_list` holds: a group, and for a file row its position in
    /// `change_status`.
    change_rows: Vec<(usize, Option<usize>)>,
    /// The status files `change_rows` was built from.
    change_status: Option<std::sync::Arc<Status>>,
    /// Holds the keyboard for the Changes list.
    changes_focus: FocusHandle,
    /// The file the arrow keys stand on, drawn while the list has the focus.
    selected_change: Option<keyboard::Selection>,
    /// Session-only height of the commit message box.
    message_size: commit::MessageSize,
    /// The footer's menu of Git actions.
    actions_menu: commit::ActionsMenu,
    /// The user pressed Refresh and that read has not ended; only such a read spins the
    /// button, as in the Files panel.
    manual_refresh: bool,
    _subscriptions: Vec<Subscription>,
}

impl GitPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app = AppState::get(cx);
        Self::over(
            app.git.clone(),
            app.projects.clone(),
            app.store.clone(),
            app.pull_requests.clone(),
            window,
            cx,
        )
    }

    /// The panel of `git`, taking the one setting it draws from `store` and opening requests
    /// through `pull_requests`.
    fn over(
        git: Entity<Git>,
        projects: Entity<Projects>,
        store: Entity<Store>,
        pull_requests: Entity<PullRequests>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
        let commit_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter commits…"));
        let (draft_target, initial_draft) = {
            let state = git.read(cx);
            let target = state.target.clone();
            let draft = target
                .as_ref()
                .map(|t| state.draft(t).to_string())
                .unwrap_or_default();
            (target, draft)
        };
        let message = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .rows(3)
                .placeholder("Commit message");
            if !initial_draft.is_empty() {
                state.set_value(initial_draft, window, cx);
            }
            state
        });
        let changes_focus = cx.focus_handle();
        let subscriptions = vec![
            // The workspace caches this view, so the selection shows and hides with the focus
            // only if the panel redraws for it.
            cx.on_focus_in(&changes_focus, window, |_, _, cx| cx.notify()),
            cx.on_focus_out(&changes_focus, window, |_, _, _, cx| cx.notify()),
            // Ignore unrelated layout and cursor saves.
            cx.observe(&store, |this, store, cx| {
                let settings = &store.read(cx).state.settings;
                let agent = settings.default_cli_agent();
                if this.default_agent != agent || this.icons != settings.files.icons {
                    this.default_agent = agent;
                    this.icons = settings.files.icons;
                    cx.notify();
                }
            }),
            cx.subscribe(&projects, |this, _, WorktreeRemoved { target, .. }, _| {
                this.list_views.forget(target);
            }),
            cx.observe_in(&git, window, |this, _, window, cx| {
                let state = this.git.read(cx);
                if !state.loading {
                    this.manual_refresh = false;
                }
                if state.status.as_ref().is_none_or(|s| s.files.is_empty()) {
                    this.clear_changes();
                }
                let target = state.target.clone();
                let busy = state.is_busy();
                let draft = target
                    .as_ref()
                    .map(|t| state.draft(t).to_string())
                    .unwrap_or_default();
                // A folding filter stays mounted while its section is already gone.
                let active = this.active_filter(state);
                for field in [&this.filter, &this.commit_filter] {
                    if active != Some(field) && field.focus_handle(cx).is_focused(window) {
                        window.blur(cx);
                    }
                }
                // The menu lists what this worktree allowed while it was idle.
                if this.draft_target != target || busy {
                    this.close_actions_menu(window, cx);
                }
                if this.draft_target != target {
                    this.follow_list_view(target.as_ref(), window, cx);
                    this.commit_filter
                        .update(cx, |filter, cx| filter.set_value("", window, cx));
                }
                this.draft_target = target;
                if this.message.read(cx).value().as_ref() != draft {
                    this.message
                        .update(cx, |m, cx| m.set_value(draft, window, cx));
                }
                cx.notify();
            }),
            cx.observe(&filter, |_, _, cx| cx.notify()),
            cx.observe(&commit_filter, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &pull_requests,
                window,
                |this, _, event: &PullRequestEvent, window, cx| {
                    pull_request::announce(event, &this.git, window, cx)
                },
            ),
            cx.subscribe(&message, |this, input, event, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(target) = this.draft_target.clone()
                {
                    let message = input.read(cx).value().to_string();
                    this.git
                        .update(cx, |g, cx| g.set_draft(target, message, cx));
                }
            }),
        ];
        Self {
            git,
            active_file: None,
            pull_requests,
            icons: store.read(cx).state.settings.files.icons,
            default_agent: store.read(cx).state.settings.default_cli_agent(),
            filter,
            commit_filter,
            message,
            draft_target,
            collapsed: HashSet::new(),
            list_views: WorktreeMemory::default(),
            changes_list: ListState::new(0, ListAlignment::Top, ROW_HEIGHT),
            change_rows: Vec::new(),
            change_status: None,
            changes_focus,
            selected_change: None,
            message_size: commit::MessageSize::default(),
            actions_menu: commit::ActionsMenu::default(),
            manual_refresh: false,
            _subscriptions: subscriptions,
        }
    }

    /// Parks the filter and folded groups of the worktree shown so far (`draft_target`) and
    /// shows the ones `target` had.
    fn follow_list_view(
        &mut self,
        target: Option<&Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = ListView {
            filter: self.filter.read(cx).value().to_string(),
            collapsed: std::mem::take(&mut self.collapsed),
        };
        let view = self
            .list_views
            .switch(self.draft_target.as_ref(), target, shown);
        // Another worktree's list starts at its top, even where it names the same files.
        self.clear_changes();
        self.collapsed = view.collapsed;
        if self.filter.read(cx).value().as_ref() != view.filter {
            self.filter
                .update(cx, |filter, cx| filter.set_value(view.filter, window, cx));
        }
    }

    fn clear_changes(&mut self) {
        if self.change_status.take().is_some() {
            self.change_rows = Vec::new();
            self.selected_change = None;
            self.changes_list.reset(0);
        }
    }

    fn change_files(&self) -> &[FileChange] {
        self.change_status
            .as_ref()
            .map_or(&[], |status| &status.files)
    }

    fn active_filter(&self, git: &Git) -> Option<&Entity<InputState>> {
        if git.target.is_none() || git.has_no_repository() {
            return None;
        }
        match git.section {
            Section::Changes => git
                .status
                .as_ref()
                .is_some_and(|s| !s.files.is_empty())
                .then_some(&self.filter),
            Section::History if git.selected_commit.is_none() => {
                (!git.commits.is_empty()).then_some(&self.commit_filter)
            }
            Section::Compare | Section::History => (!git.files.is_empty()).then_some(&self.filter),
        }
    }

    fn toggle_group(&mut self, group: &'static str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(group) {
            self.collapsed.insert(group);
        }
        cx.notify();
    }

    fn tabs(
        &self,
        section: Section,
        changes: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::ui::segmented::{Segment, custom_segmented};
        let git = self.git.clone();
        let changes_tab = if changes > 0 {
            Segment::new(Section::Changes, "Changes")
                .compact()
                .badge(count_tag(changes))
        } else {
            Segment::new(Section::Changes, "Changes").compact()
        };
        custom_segmented(
            "git-section-tabs",
            [
                changes_tab,
                Segment::new(Section::Compare, "Compare").compact(),
                Segment::new(Section::History, "History").compact(),
            ],
            section,
            move |choice, _, cx| git.update(cx, |g, cx| g.set_section(choice, cx)),
            window,
            cx,
        )
    }
}

impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A commit opened from History replaces the list, so it fades in like a section, and
        // so do the changes of a worktree when its status first arrives.
        let shown = {
            let git = self.git.read(cx);
            let changes_arrived = git.section == Section::Changes && git.status.is_some();
            (git.section, git.selected_commit.is_some(), changes_arrived)
        };
        let entered = entering("git-section", shown, window, cx);
        let state = self.git.read(cx);
        let has_target = state.target.is_some();
        let status = state.status.clone();
        let busy = state.is_busy();
        let section = state.section;
        let error: Option<SharedString> = state.error.clone().map(Into::into);
        let active = self.active_filter(state);
        let has_files = active == Some(&self.filter);
        let has_commits = active == Some(&self.commit_filter);
        let changes = status.as_ref().map(|s| s.files.len()).unwrap_or(0);
        let banner =
            operation::Banner::new(state.operation_context(), state.conflicted_paths().len());
        let panel = v_flex()
            .size_full()
            .min_w_0()
            .key_context("SourceControl")
            .bg(cx.theme().sidebar)
            .on_action(cx.listener(|this, _: &CommitChanges, window, cx| {
                this.perform(Entry::Commit, window, cx)
            }));
        if state.has_no_repository() {
            return panel.child(empty_state(
                Lucide::GitBranch,
                "Not a Git repository",
                "Select another project and return after initializing Git.",
                cx,
            ));
        }
        if !has_target {
            return panel.child(empty_state(
                Lucide::GitBranch,
                "No worktree selected",
                "Pick a worktree in the sidebar to see its changes.",
                cx,
            ));
        }
        let files_filter_open =
            crate::ui::disclosure::openness("git-files-filter-open", has_files, window, cx);
        let commits_filter_open =
            crate::ui::disclosure::openness("git-commits-filter-open", has_commits, window, cx);
        panel
            .child(self.header(window, cx))
            .children(self.notices(error, banner, window, cx))
            .child(
                h_flex()
                    .justify_center()
                    .px_3()
                    .child(self.tabs(section, changes, window, cx)),
            )
            .when(files_filter_open > 0., |p| {
                p.child(crate::ui::disclosure::reveal(
                    "git-files-filter-reveal",
                    files_filter_open,
                    div().px_3().py_2().child(TextField::input(
                        Input::new(&self.filter)
                            .readonly(!has_files)
                            .prefix(Icon::new(Lucide::Search).size_3p5())
                            .cleanable(true),
                        &self.filter,
                        cx,
                    )),
                ))
            })
            .when(commits_filter_open > 0., |p| {
                p.child(crate::ui::disclosure::reveal(
                    "git-commits-filter-reveal",
                    commits_filter_open,
                    div().px_3().py_2().child(TextField::input(
                        Input::new(&self.commit_filter)
                            .readonly(!has_commits)
                            .prefix(Icon::new(Lucide::Search).size_3p5())
                            .cleanable(true),
                        &self.commit_filter,
                        cx,
                    )),
                ))
            })
            .child(
                v_flex()
                    .id("git-files")
                    .flex_1()
                    .min_h_0()
                    .when(section != Section::Changes, |el| el.overflow_y_scroll())
                    .px_2()
                    .pb_2()
                    .opacity(entered)
                    .child(match section {
                        Section::Changes => self.changes(window, cx),
                        Section::Compare => self.compare(window, cx),
                        Section::History => self.history(window, cx),
                    }),
            )
            .when(section == Section::Changes, |p| {
                p.child(self.footer(status.as_deref(), busy, window, cx))
            })
    }
}

/// Generation holds the worktree lock, but only the message field should show progress.
fn running_git_action(git: &Git) -> bool {
    git.is_running() && !git.is_generating()
}

fn count_tag(count: usize) -> impl IntoElement {
    Tag::secondary()
        .xsmall()
        .rounded_sm()
        .child(count.to_string())
}

/// Centered placeholder for a panel or list without content.
fn empty_state(
    icon: Lucide,
    title: &'static str,
    description: &'static str,
    cx: &App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_1p5()
        .p_6()
        .text_center()
        .child(
            Icon::new(icon)
                .size(EMPTY_ICON)
                .text_color(muted.opacity(0.6)),
        )
        .child(
            div()
                .text_size(TITLE_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .text_size(META_TEXT)
                .text_color(muted)
                .child(description),
        )
}

/// A quick load shows nothing; a slow one fades the row in, and only then mounts the spinner,
/// which asks for a frame on every display refresh.
fn loading_row(label: &'static str, window: &mut Window, cx: &mut App) -> AnyElement {
    let opacity = loading::placeholder(label, window, cx);
    if opacity == 0. {
        return div().into_any_element();
    }
    h_flex()
        .p_3()
        .opacity(opacity)
        .gap_2()
        .items_center()
        .text_size(META_TEXT)
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().icon(Lucide::LoaderCircle).xsmall())
        .child(label)
        .into_any_element()
}

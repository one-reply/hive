//! Branch selection and confirmations with their original worktree captured at opening.
use crate::state::git::Git;
use crate::ui::destructive;
use crate::ui::dialog::{field, initial_focus};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _, SmoothHoverBg as _};
use crate::ui::text_field::TextField;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::git::branches::{self, Branch};
use hive_core::git::changes::Action;
use hive_core::projects::Target;
use std::sync::Arc;

mod deletion;

const DIALOG_WIDTH: Pixels = px(460.);
/// Why a confirming button is disabled while the worktree runs another operation.
const BUSY: &str = "Wait for the current Git operation to finish";
const BRANCH_LIST_HEIGHT: Pixels = px(320.);
const BRANCH_ROW_HEIGHT: Pixels = px(28.);

pub(super) fn branches(git: Entity<Git>, compare: bool, window: &mut Window, cx: &mut App) {
    git.update(cx, |g, cx| g.refresh(true, cx));
    let Some(target) = git.read(cx).target.clone() else {
        return;
    };
    let picker = cx.new(|cx| BranchPicker::new(git.clone(), target, compare, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(if compare {
                "Compare against…"
            } else {
                "Switch branch"
            })
            .w(DIALOG_WIDTH)
            .child(picker.clone())
    });
}

struct BranchPicker {
    git: Entity<Git>,
    target: Target,
    compare: bool,
    filter: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}
impl BranchPicker {
    fn new(
        git: Entity<Git>,
        target: Target,
        compare: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx
            .new(|cx| InputState::new(window, cx).placeholder("Search local and remote branches"));
        let subscriptions = vec![
            cx.observe(&filter, |_, _, cx| cx.notify()),
            cx.observe(&git, |_, _, cx| cx.notify()),
        ];
        Self {
            git,
            target,
            compare,
            filter,
            _subscriptions: subscriptions,
        }
    }

    fn choose(&self, branch: &Branch, window: &mut Window, cx: &mut Context<Self>) {
        if !self.compare && self.git.read(cx).is_busy_at(&self.target) {
            return;
        }
        window.close_dialog(cx);
        if self.compare {
            if self.git.read(cx).target.as_ref() == Some(&self.target) {
                self.git
                    .update(cx, |g, cx| g.set_base(branch.reference.clone(), cx));
            }
        } else if let Some(path) = &branch.worktree {
            let target = Target {
                path: path.clone(),
                ..self.target.clone()
            };
            self.git.update(cx, |g, cx| g.terminal_at(target, cx));
        } else if branch.remote {
            create_branch(
                self.git.clone(),
                self.target.clone(),
                Start::Track(branch.clone()),
                window,
                cx,
            );
        } else if let Some(name) = branch.local_name() {
            let action = Action::Switch(name.to_owned());
            self.git
                .update(cx, |g, cx| g.perform_at(self.target.clone(), action, cx));
        }
    }
}
impl Render for BranchPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.read(cx).value().to_lowercase();
        let branches = if self.git.read(cx).target.as_ref() == Some(&self.target) {
            self.git.read(cx).branches.clone()
        } else {
            vec![]
        };
        let matching: Vec<Branch> = branches
            .into_iter()
            .filter(|b| b.name.to_lowercase().contains(&filter))
            .collect();
        let (remote, local): (Vec<_>, Vec<_>) = matching.into_iter().partition(|b| b.remote);
        let current = self
            .git
            .read(cx)
            .status
            .as_ref()
            .and_then(|s| s.branch.clone());
        let mut list = v_flex()
            .id("branches")
            .max_h(BRANCH_LIST_HEIGHT)
            .overflow_y_scroll()
            .gap_0p5();
        for (title, group) in [("Local", local), ("Remote", remote)] {
            if group.is_empty() {
                continue;
            }
            let rows: Vec<AnyElement> = group
                .into_iter()
                .enumerate()
                .map(|(i, b)| {
                    let current = b.local_name().is_some() && b.local_name() == current.as_deref();
                    self.branch_row(title, i, b, current, window, cx)
                })
                .collect();
            list = list.child(section_title(title, cx)).children(rows);
        }
        let new_branch_hover = Hover::new("new-branch", window, cx);
        let busy = self.git.read(cx).is_busy_at(&self.target);
        let error: Option<SharedString> = self.git.read(cx).error.clone().map(Into::into);
        v_flex()
            .gap_2()
            .when_some(error, |col, error| {
                let git = self.git.clone();
                col.child(
                    Alert::error("branch-error", error)
                        .small()
                        .on_close(move |_, _, cx| git.update(cx, |g, cx| g.clear_error(cx))),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(TextField::input(
                        Input::new(&self.filter),
                        &self.filter,
                        cx,
                    )))
                    .child(
                        Button::new("new-branch")
                            .cursor_pointer()
                            .icon(Lucide::Plus)
                            .label("Create branch…")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.close_dialog(cx);
                                create_branch(
                                    this.git.clone(),
                                    this.target.clone(),
                                    Start::Default,
                                    window,
                                    cx,
                                );
                            }))
                            .smooth_hover(ButtonLook::Outline, &new_branch_hover, cx),
                    ),
            )
            .child(list)
    }
}

impl BranchPicker {
    fn branch_row(
        &self,
        group: &'static str,
        ix: usize,
        branch: Branch,
        current: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let busy = self.git.read(cx).is_busy_at(&self.target);
        let deletable = if branch.remote {
            !self.compare
        } else {
            !current && branch.worktree.is_none() && branch.local_name().is_some()
        };
        let row_id: SharedString = format!("branch-{group}-{ix}").into();
        let delete_id: SharedString = format!("delete-{group}-{ix}").into();
        let row_hover = Hover::new(row_id.clone(), window, cx);
        let delete_hover = Hover::new(delete_id.clone(), window, cx);
        let detail: Option<&'static str> = if current {
            Some("current")
        } else if branch.worktree.is_some() {
            Some("open worktree")
        } else {
            None
        };
        let idle_bg = if current {
            fg.opacity(0.08)
        } else {
            fg.opacity(0.)
        };
        h_flex()
            .id(row_id)
            .h(BRANCH_ROW_HEIGHT)
            .flex_none()
            .px_2()
            .gap_2()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover_bg(&row_hover, idle_bg, fg.opacity(0.05))
            .child(
                Icon::new(if branch.remote {
                    Lucide::Cloud
                } else {
                    Lucide::GitBranch
                })
                .size_3p5()
                .text_color(muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(branch.name.clone()),
            )
            .when_some(detail, |row, detail| {
                row.child(div().text_xs().text_color(muted).child(detail))
            })
            .when(deletable, |row| {
                let branch = branch.clone();
                // Hidden until the row is hovered; the button stops the row's own click.
                row.child(
                    div()
                        .debug_selector(|| delete_id.to_string())
                        .opacity(row_hover.progress())
                        .child(
                            Button::new(delete_id)
                                .cursor_pointer()
                                .xsmall()
                                .icon(Lucide::Trash)
                                .tooltip(if branch.remote {
                                    "Delete remote branch"
                                } else {
                                    "Delete branch"
                                })
                                // Preparing the confirmation can take a while on a slow host.
                                .loading(self.git.read(cx).is_preparing_at(&self.target))
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // The row behind would otherwise switch or start tracking the branch.
                                    cx.stop_propagation();
                                    this.confirm_delete(&branch, window, cx);
                                }))
                                .smooth_hover(ButtonLook::Ghost, &delete_hover, cx),
                        ),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.choose(&branch, window, cx)))
            .into_any_element()
    }
}

fn section_title(title: &'static str, cx: &App) -> impl IntoElement {
    div()
        .px_2()
        .pt_2()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

/// The start point that is always offered: the commit checked out now.
const HEAD: &str = "HEAD";

/// Where the branch the dialog creates starts out.
pub(super) enum Start {
    /// `branches::default_start`, or whatever branch the user picks instead.
    Default,
    /// The remote branch the new one tracks.
    Track(Branch),
    /// A commit picked in History, offered first; `label` names it in the list.
    Commit { oid: String, label: String },
}

pub(super) fn create_branch(
    git: Entity<Git>,
    target: Target,
    start: Start,
    window: &mut Window,
    cx: &mut App,
) {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("feature/name"));
    if let Start::Track(remote) = &start {
        let suggested = remote
            .name
            .split_once('/')
            .map(|(_, name)| name)
            .unwrap_or(&remote.name);
        name.update(cx, |input, cx| {
            input.set_value(suggested.to_owned(), window, cx);
            input.select_all(window, cx);
        });
    }
    let base = start_points(&git, &target, &start, window, cx);
    let focus_name = initial_focus(name.focus_handle(cx));
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        focus_name(window, cx);
        let (git, target, name) = (git.clone(), target.clone(), name.clone());
        let (base, references) = base.clone();
        let busy = git.read(cx).is_busy_at(&target);
        let track = matches!(start, Start::Track(_));
        dialog
            .icon(Icon::new(Lucide::GitBranch))
            .title(if track {
                "Track remote branch"
            } else {
                "Create and switch branch"
            })
            .w(DIALOG_WIDTH)
            .when(busy, |dialog| dialog.footer(busy_footer("Create branch")))
            .child(
                v_flex()
                    .gap_3()
                    .child(field(
                        "Branch name",
                        TextField::input(Input::new(&name), &name, cx),
                        cx,
                    ))
                    .child(field("Start from", Select::new(&base).w_full(), cx)),
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Create branch")
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        if git.read(cx).is_busy_at(&target) {
                            return false;
                        }
                        let value = name.read(cx).value();
                        let name_text = value.trim();
                        if name_text.is_empty() {
                            name.focus_handle(cx).focus(window, cx);
                            return false;
                        }
                        let start = base
                            .read(cx)
                            .selected_index(cx)
                            .and_then(|ix| references.get(ix.row))
                            .map_or(HEAD, String::as_str);
                        let action = Action::CreateBranch {
                            name: name_text.into(),
                            base: start.into(),
                            track,
                        };
                        git.update(cx, |g, cx| g.perform_at(target.clone(), action, cx));
                        true
                    }),
            )
    });
}

/// A searchable list of the start points `start_list` gives; the parallel references are
/// what Git resolves.
fn start_points(
    git: &Entity<Git>,
    target: &Target,
    start: &Start,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<SelectState<SearchableVec<String>>>, Arc<[String]>) {
    let git = git.read(cx);
    let branches: &[Branch] = if git.target.as_ref() == Some(target) {
        &git.branches
    } else {
        &[]
    };
    let (points, selected) = start_list(branches, start, git.base.as_deref());
    let (names, references): (Vec<String>, Vec<String>) = points.into_iter().unzip();
    let references: Arc<[String]> = references.into();
    let select = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(names),
            Some(IndexPath::default().row(selected)),
            window,
            cx,
        )
        .searchable(true)
    });
    (select, references)
}

/// The start points as (shown name, reference Git resolves): HEAD, then a commit picked in
/// History, then every branch. The selected one is that commit, else the tracked remote
/// branch, else `branches::default_start`, else HEAD.
fn start_list(
    branches: &[Branch],
    start: &Start,
    base: Option<&str>,
) -> (Vec<(String, String)>, usize) {
    let mut points = vec![(HEAD.to_owned(), HEAD.to_owned())];
    let preferred = match start {
        Start::Commit { oid, label } => {
            points.push((label.clone(), oid.clone()));
            None
        }
        Start::Track(remote) => Some(remote),
        Start::Default => branches::default_start(branches, base),
    };
    let first_branch = points.len();
    let selected = match (start, preferred) {
        (Start::Commit { .. }, _) => 1,
        (_, Some(preferred)) => branches
            .iter()
            .position(|b| b.reference == preferred.reference)
            .map_or(0, |ix| ix + first_branch),
        (_, None) => 0,
    };
    points.extend(
        branches
            .iter()
            .map(|b| (b.name.clone(), b.reference.clone())),
    );
    (points, selected)
}

/// What a confirmation modal says: the title, what will happen, and the button that does it.
pub(super) struct Confirmation {
    pub title: &'static str,
    pub description: String,
    pub ok_text: &'static str,
    pub risk: Risk,
}

/// How a confirmation guards its action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Risk {
    /// The ordinary OK button, which Enter presses.
    Reversible,
    /// A red button that Enter presses (`ui::destructive::confirmation`).
    Destructive,
    /// A red button that Enter does not press: the question opens after a read, when the
    /// user may be typing again (`ui::destructive::confirmation_without_enter`).
    DestructiveAfterRead,
}

/// Modal confirmation of a worktree mutation: what will happen, where, then Cancel or act.
pub(super) fn confirm(
    git: Entity<Git>,
    action: Action,
    confirmation: Confirmation,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(target) = git.read(cx).target.clone() else {
        tracing::warn!(operation = ?action, "confirmation skipped: no active worktree");
        return;
    };
    confirm_at(git, target, action, confirmation, window, cx);
}

pub(super) fn confirm_at(
    git: Entity<Git>,
    target: Target,
    action: Action,
    confirmation: Confirmation,
    window: &mut Window,
    cx: &mut App,
) {
    let run = move |git: &Entity<Git>, target: &Target, cx: &mut App| {
        git.update(cx, |g, cx| g.perform_at(target.clone(), action.clone(), cx));
    };
    confirm_then(git, target, confirmation, run, window, cx);
}

/// Asks with `confirmation`, then calls `run` on the press unless `target` became busy while
/// the dialog was open.
pub(super) fn confirm_then(
    git: Entity<Git>,
    target: Target,
    confirmation: Confirmation,
    run: impl Fn(&Entity<Git>, &Target, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Confirmation {
        title,
        description,
        ok_text,
        risk,
    } = confirmation;
    let description: SharedString =
        format!("{description}\n\nWorktree: {}", target.path.display()).into();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (git, target, run) = (git.clone(), target.clone(), run.clone());
        let busy = git.read(cx).is_busy_at(&target);
        let alert = alert
            .confirm()
            .title(title)
            .description(description.clone());
        // The dialog is drawn from a snapshot, so the worktree is asked again on the press.
        let perform = move |cx: &mut App| {
            if git.read(cx).is_busy_at(&target) {
                return false;
            }
            run(&git, &target, cx);
            true
        };
        match (risk, busy) {
            (Risk::Destructive | Risk::DestructiveAfterRead, true) => {
                destructive::unavailable(alert, ok_text, BUSY)
            }
            (Risk::Destructive, false) => {
                destructive::confirmation(alert, ok_text, move |_, cx| perform(cx))
            }
            (Risk::DestructiveAfterRead, false) => {
                destructive::confirmation_without_enter(alert, ok_text, move |_, cx| perform(cx))
            }
            (Risk::Reversible, _) => alert
                .ok_text(ok_text)
                .when(busy, |alert| alert.footer(busy_footer(ok_text)))
                .on_ok(move |_, _, cx| perform(cx)),
        }
    });
}

fn busy_footer(label: &'static str) -> impl IntoElement {
    h_flex()
        .justify_end()
        .gap_2()
        .child(
            Button::new("busy-git-cancel")
                .cursor_pointer()
                .label("Cancel")
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
            Button::new("busy-git-confirm")
                .cursor_pointer()
                .label(label)
                .disabled(true)
                .tooltip(BUSY),
        )
}

#[cfg(test)]
mod tests {
    use super::{Branch, Git, Start, Target, create_branch, start_list};
    use crate::state::{projects::Projects, store::Store};
    use crate::ui::destructive::testing::{is_open, press, settle, window};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext};
    use hive_core::host::Host;

    fn branch(name: &str, reference: &str) -> Branch {
        Branch {
            name: name.into(),
            reference: reference.into(),
            remote: reference.starts_with("refs/remotes/"),
            worktree: None,
        }
    }

    #[test]
    fn a_commit_from_history_is_offered_first_and_selected() {
        let branches = [
            branch("main", "refs/heads/main"),
            branch("develop", "refs/heads/develop"),
            branch("origin/topic", "refs/remotes/origin/topic"),
        ];
        let names = |points: &[(String, String)]| -> Vec<String> {
            points.iter().map(|(name, _)| name.clone()).collect()
        };

        let (points, selected) = start_list(&branches, &Start::Default, None);
        assert_eq!(names(&points), ["HEAD", "main", "develop", "origin/topic"]);
        // `develop` is where a branch starts unless the user picks otherwise.
        assert_eq!(selected, 2);

        let (_, selected) = start_list(&branches, &Start::Track(branches[2].clone()), None);
        assert_eq!(selected, 3);

        let commit = Start::Commit {
            oid: "0123456789abcdef0123456789abcdef01234567".into(),
            label: "0123456 Fix the parser".into(),
        };
        let (points, selected) = start_list(&branches, &commit, None);
        assert_eq!(selected, 1);
        assert_eq!(
            points[1],
            (
                "0123456 Fix the parser".into(),
                "0123456789abcdef0123456789abcdef01234567".into()
            )
        );
        assert_eq!(points.len(), 5);

        let (points, selected) = start_list(&[], &Start::Default, None);
        assert_eq!((names(&points), selected), (vec!["HEAD".to_owned()], 0));
    }

    #[gpui::test]
    fn an_empty_branch_name_stays_open_for_editing(cx: &mut TestAppContext) {
        let cx = window(cx);
        let (git, target) = cx.update(|_, cx| {
            let store = cx.new(Store::with_held_recovery);
            let projects = cx.new(|cx| Projects::new(&store, cx));
            let git = cx.new(|cx| Git::new(projects, cx));
            let target = Target {
                host: Host::Local,
                project: "/unused".into(),
                path: "/unused".into(),
            };
            (git, target)
        });
        let remote = Branch {
            name: "origin/topic".into(),
            reference: "refs/remotes/origin/topic".into(),
            remote: true,
            worktree: None,
        };
        for start in [Start::Default, Start::Track(remote)] {
            cx.update(|window, cx| create_branch(git.clone(), target.clone(), start, window, cx));
            settle(cx);
            // Typing replaces the selected suggestion when tracking a remote branch.
            cx.simulate_input("  ");
            press("enter", cx);
            assert!(is_open(cx));
            press("escape", cx);
            assert!(!is_open(cx));
        }
    }
}

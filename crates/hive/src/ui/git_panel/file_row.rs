//! File rows with a stable, animated trailing action slot.
use super::*;
use crate::ui::conflict_panel::sides;
use crate::ui::{
    files_panel::icons,
    theme::{SELECTED_BACKGROUND_OPACITY, readable},
};
use gpui_kit::base::motion::{Transition, transition};
use hive_core::git::conflicts::Side;
use std::time::Duration;

const ACTION_TRANSITION_DURATION: Duration = Duration::from_millis(160);
const ACTION_WIDTH: Pixels = px(28.);
const ACTION_BACKGROUND_OPACITY: f32 = 0.08;

/// A file displayed in the center. A diff identifies exactly one Git source;
/// an editor shows the working copy, including files with only staged changes.
#[derive(PartialEq, Eq)]
pub(in crate::ui) struct ActiveGitFile {
    pub(in crate::ui) target: Target,
    pub(in crate::ui) path: std::path::PathBuf,
    pub(in crate::ui) source: Option<DiffSource>,
}

impl ActiveGitFile {
    pub(super) fn matches(
        &self,
        target: Option<&Target>,
        file: &FileChange,
        source: &DiffSource,
    ) -> bool {
        if target != Some(&self.target) || self.path != std::path::Path::new(&file.path) {
            return false;
        }
        match &self.source {
            Some(review) => review == source,
            None => match source {
                DiffSource::WorkingTree | DiffSource::Untracked => true,
                DiffSource::Staged => file.unstaged.is_none(),
                DiffSource::Compare(_) | DiffSource::Commit(_) => false,
            },
        }
    }
}

/// Letter and color of a change, as Git's own short status.
fn status_badge(change: Option<Change>, background: Hsla, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (code, color) = match change {
        Some(Change::Added | Change::Untracked) => ("A", theme.success),
        Some(Change::Deleted) => ("D", theme.danger),
        Some(Change::Renamed) => ("R", theme.blue),
        Some(Change::Copied) => ("C", theme.blue),
        Some(Change::TypeChanged) => ("T", theme.muted_foreground),
        Some(Change::Conflicted) => ("!", theme.danger),
        _ => ("M", theme.muted_foreground),
    };
    div()
        .size(BADGE_SIZE)
        .flex_none()
        .text_color(readable(color, background))
        .text_size(META_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .font_family(theme.mono_font_family.clone())
        .flex()
        .items_center()
        .justify_center()
        .child(code)
}

/// One icon action of a row's trailing slot.
fn action_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    tooltip: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .cursor_pointer()
        .xsmall()
        .w(ACTION_WIDTH)
        .h(ROW_HEIGHT)
        .rounded_none()
        .icon(icon)
        .tooltip(tooltip)
}

pub(in crate::ui) fn line_counts(added: usize, removed: usize, background: Hsla, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .gap_1()
        .text_size(META_TEXT)
        .font_family(cx.theme().mono_font_family.clone())
        .when(added > 0 || removed == 0, |row| {
            row.child(
                div()
                    .text_color(readable(cx.theme().success, background))
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0 || added == 0, |row| {
            row.child(
                div()
                    .text_color(readable(cx.theme().danger, background))
                    .child(format!("−{removed}")),
            )
        })
}

/// Directory in muted text, file name in full color.
pub(in crate::ui) fn path_label(path: &str, cx: &App) -> impl IntoElement {
    let (dir, name) = match path.rsplit_once('/') {
        Some((dir, name)) => (Some(format!("{dir}/")), name.to_string()),
        None => (None, path.to_string()),
    };
    h_flex()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .text_size(TITLE_TEXT)
        .when_some(dir, |row, dir| {
            row.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(dir),
            )
        })
        .child(div().flex_none().max_w_full().truncate().child(name))
}

impl GitPanel {
    pub(in crate::ui) fn set_active_file(
        &mut self,
        file: Option<ActiveGitFile>,
        cx: &mut Context<Self>,
    ) {
        if self.active_file != file {
            self.active_file = file;
            cx.notify();
        }
    }

    pub(super) fn file_row(
        &self,
        file: &FileChange,
        source: DiffSource,
        index: usize,
        keyboard_selected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let staged = source == DiffSource::Staged;
        let mutable = matches!(
            source,
            DiffSource::WorkingTree | DiffSource::Staged | DiffSource::Untracked
        );
        let change = if staged || !mutable {
            file.staged
        } else {
            file.unstaged
        };
        let stats = if staged || !mutable {
            file.staged_stats
        } else {
            file.unstaged_stats
        };
        let conflicted = change == Some(Change::Conflicted);
        let busy = self.git.read(cx).is_busy();
        let fg = cx.theme().foreground;
        let stage_action = keyboard::stage_toggle(file, &source);
        let can_act = stage_action.is_some();
        let untracked = source == DiffSource::Untracked;
        let discard = match source {
            DiffSource::WorkingTree | DiffSource::Untracked => Discard::for_file(file),
            _ => None,
        };
        let row_id: SharedString = format!(
            "file-row:{:?}:{source:?}:{}",
            self.git.read(cx).target,
            file.path
        )
        .into();
        let row_key = ElementId::from(row_id.clone());
        let row_hover = Hover::new(row_key.clone(), window, cx);
        let discard_hover = Hover::new((row_key.clone(), "discard"), window, cx).enabled(!busy);
        let stage_hover = Hover::new((row_key.clone(), "stage"), window, cx).enabled(!busy);
        let side_hovers = ["file-use-current", "file-use-incoming"]
            .map(|id| Hover::new((row_key.clone(), id), window, cx).enabled(!busy));
        let focus = window
            .use_keyed_state((row_key, "focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let show_actions = row_hover.is_hovered(cx) || focus.contains_focused(window, cx);
        let progress = transition(
            (row_id.clone(), "actions"),
            if show_actions { 1.0_f32 } else { 0. },
            Transition::new(ACTION_TRANSITION_DURATION).ease(ease_in_out),
            window,
            cx,
        );
        let tooltip: SharedString = file
            .old_path
            .as_ref()
            .map(|old| format!("{old} → {}", file.path))
            .unwrap_or_else(|| file.path.clone())
            .into();

        let mut actions = h_flex().justify_end().items_center();
        let open_hover = Hover::new(("file-open", index), window, cx);
        let open =
            self.git.read(cx).target.as_ref().map(|target| {
                crate::state::git::DiffRequest::for_file(target, file, source.clone())
            });
        actions = actions.child(
            action_button(("file-open", index), Lucide::FileCode, "Open file")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let Some(open) = open.clone() {
                        AppState::get(cx)
                            .documents
                            .clone()
                            .update(cx, |documents, cx| documents.open_at_first_change(open, cx));
                    }
                })
                .smooth_hover(ButtonLook::Ghost, &open_hover, cx),
        );
        if let Some(kind) = discard
            && let Some(target) = self.git.read(cx).target.clone()
        {
            let path = file.path.clone();
            actions = actions.child(
                action_button(
                    ("file-discard", index),
                    if untracked { Lucide::Trash } else { Lucide::Undo2 },
                    if untracked { "Delete file" } else { "Discard unstaged changes" },
                )
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !show_actions {
                            return;
                        }
                        cx.stop_propagation();
                        this.confirm_discard(
                            target.clone(),
                            kind,
                            vec![path.clone()],
                            if untracked {
                                git_controls::Confirmation {
                                    title: "Delete File",
                                    description: format!(
                                        "{path} is not tracked by Git and will be deleted. It cannot be recovered."
                                    ),
                                    ok_text: "Delete",
                                    risk: git_controls::Risk::DestructiveAfterRead,
                                }
                            } else {
                                git_controls::Confirmation {
                                    title: "Discard Changes",
                                    description: format!(
                                        "{path} will be restored from its staged version. Unstaged edits are lost and cannot be recovered."
                                    ),
                                    ok_text: "Discard",
                                    risk: git_controls::Risk::DestructiveAfterRead,
                                }
                            },
                            window,
                            cx,
                        )
                    }))
                    .smooth_hover(ButtonLook::Ghost, &discard_hover, cx),
            );
        }
        if let Some(action) = stage_action {
            actions = actions.child(
                action_button(
                    ("file-stage", index),
                    if staged { Lucide::Minus } else { Lucide::Plus },
                    if staged { "Unstage file" } else { "Stage file" },
                )
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !show_actions {
                        return;
                    }
                    // The row behind would otherwise open the diff too.
                    cx.stop_propagation();
                    this.git.update(cx, |g, cx| g.perform(action.clone(), cx))
                }))
                .smooth_hover(ButtonLook::Ghost, &stage_hover, cx),
            );
        }
        let sides = if conflicted {
            sides::choices(file.conflict)
        } else {
            &[]
        };
        for &side in sides {
            let (kind, path) = (file.conflict, file.path.clone());
            let (id, icon, hover) = match side {
                Side::Ours => ("file-use-current", Lucide::ArrowLeftToLine, &side_hovers[0]),
                Side::Theirs => (
                    "file-use-incoming",
                    Lucide::ArrowRightToLine,
                    &side_hovers[1],
                ),
            };
            let icon = if kind.is_some_and(|kind| !kind.has(side)) {
                Lucide::Trash
            } else {
                icon
            };
            let branch = self
                .git
                .read(cx)
                .operation_context()
                .map(|ctx| ctx.side(side).label.as_str());
            actions = actions.child(
                action_button(
                    (id, index),
                    icon,
                    sides::tooltip_with_branch(kind, side, branch),
                )
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !show_actions {
                        return;
                    }
                    // The row behind would otherwise open the resolver too.
                    cx.stop_propagation();
                    let git = this.git.clone();
                    if let Some(target) = git.read(cx).target.clone() {
                        sides::take(git, target, &path, kind, side, window, cx);
                    }
                }))
                .smooth_hover(ButtonLook::Ghost, hover, cx),
            );
        }
        let action_count = 1 + usize::from(discard.is_some()) + usize::from(can_act) + sides.len();
        let active = self
            .active_file
            .as_ref()
            .is_some_and(|active| active.matches(self.git.read(cx).target.as_ref(), file, &source));
        let (idle, hovered) = if active {
            let selected = fg.opacity(SELECTED_BACKGROUND_OPACITY);
            (selected, selected)
        } else if keyboard_selected {
            (fg.opacity(0.05), fg.opacity(0.05))
        } else {
            (fg.opacity(0.), fg.opacity(0.05))
        };
        let background = cx.theme().sidebar.blend(idle);
        let (selected, open_source) = (file.clone(), source);
        h_flex()
            .id(row_id)
            .role(Role::ListBoxOption)
            .aria_selected(active)
            .aria_label(file.path.clone())
            .w_full()
            .h(ROW_HEIGHT)
            .flex_none()
            .gap_2()
            .items_center()
            .pl_2()
            .pr_1()
            .rounded_md()
            .border_1()
            .border_color(if keyboard_selected {
                cx.theme().ring
            } else {
                fg.opacity(0.)
            })
            .when(active, |row| row.font_weight(FontWeight::MEDIUM))
            .cursor_pointer()
            .hover_bg(&row_hover, idle, hovered)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(icons::render(
                std::path::Path::new(&file.path),
                false,
                false,
                self.icons,
                FILE_ICON_SIZE,
                cx,
            ))
            .child(path_label(&file.path, cx))
            .child(
                h_flex()
                    .relative()
                    .h_full()
                    .flex_none()
                    .track_focus(&focus)
                    .tab_index(0)
                    .tab_stop(false)
                    .min_w(ACTION_WIDTH * action_count as f32)
                    .child(
                        h_flex()
                            .h_full()
                            .flex_1()
                            .justify_end()
                            .gap_2()
                            .opacity(1. - progress)
                            .when_some(stats, |row, stats| {
                                row.child(line_counts(stats.added, stats.removed, background, cx))
                            })
                            .child(status_badge(change, background, cx)),
                    )
                    .child(
                        actions
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .rounded_md()
                            .bg(fg.opacity(ACTION_BACKGROUND_OPACITY))
                            .opacity(progress),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.git
                    .update(cx, |g, cx| g.open_diff(&selected, open_source.clone(), cx))
            }))
            .into_any_element()
    }
}

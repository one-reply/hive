//! The project's runs as the library lists them, and what can be done with one from there.
use super::*;

/// Between the facts of a row's second line.
pub(in crate::ui::workspace::pipelines) const DETAIL_SEPARATOR: &str = "  ·  ";

/// What a list of runs shows of one run, read out of the store before rendering.
pub(in crate::ui::workspace::pipelines) struct RunRow {
    pub(in crate::ui::workspace::pipelines) id: u64,
    pub(in crate::ui::workspace::pipelines) task: String,
    pub(in crate::ui::workspace::pipelines) detail: String,
    pub(in crate::ui::workspace::pipelines) status: RunStatus,
    pub(in crate::ui::workspace::pipelines) finished: bool,
    removal: Removal,
}

impl RunRow {
    /// What a list says about `run` at `now` (Unix milliseconds).
    pub(in crate::ui::workspace::pipelines) fn of(run: &Run, status: RunStatus, now: u64) -> Self {
        let finished = matches!(status, RunStatus::Completed | RunStatus::Cancelled);
        // A finished run's phase repeats its status, and a live one's length is still
        // growing, so each row shows only the one that says something.
        let detail = run_detail(
            &run.template().name,
            (!finished).then(|| phase_label(run)).as_deref(),
            run.age(now).as_deref(),
            finished.then(|| run::length(run, now)).flatten().as_deref(),
        );
        Self {
            id: run.id(),
            task: run.task().to_owned(),
            detail,
            status,
            finished,
            removal: Removal::for_run(run),
        }
    }
}

/// The second line of a run row: its recipe, the stage a live run is in, when it started and
/// how long a finished one took. Parts that are unknown are left out.
fn run_detail(
    template: &str,
    phase: Option<&str>,
    age: Option<&str>,
    length: Option<&str>,
) -> String {
    [Some(template), phase, age, length]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(DETAIL_SEPARATOR)
}

/// What a library row shows: the icon and its color, two lines of text and a status pill.
pub(super) struct RowFace {
    pub(super) icon: Lucide,
    pub(super) color: Hsla,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) pill: &'static str,
}

/// The focusable row a run or the draft is listed as; the caller adds the click.
pub(super) fn row_frame(
    id: ElementId,
    face: RowFace,
    more: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let focus = cx.theme().ring;
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("{}, {}", face.title, face.pill))
        .tab_index(0)
        .gap_3()
        .px_3()
        .py_2p5()
        .rounded_lg()
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(focus))
        .child(
            h_flex()
                .size_5()
                .flex_none()
                .justify_center()
                .child(Icon::new(face.icon).size_4().text_color(face.color)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(face.title),
                )
                .child(subtle(face.detail, cx).truncate()),
        )
        .child(status_pill(face.pill, face.color))
        .children(more)
        .child(
            Icon::new(Lucide::ChevronRight)
                .size_4()
                .text_color(cx.theme().muted_foreground),
        )
}

pub(super) fn run_row(
    row: RunRow,
    window: &mut Window,
    cx: &mut Context<PipelinePanel>,
) -> AnyElement {
    // Keyed by the run, not by its place: the list draws only the rows in view.
    let hover = Hover::with_duration(("recent-run", row.id), WIDE_HOVER_DURATION, window, cx);
    let color = status_color(row.status, cx.theme().background, cx);
    let id = row.id;
    let panel = cx.entity();
    let (finished, removal) = (row.finished, row.removal);
    let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
        run_menu(menu, &panel, id, finished, removal)
    };
    let more = Button::new(("recent-run-menu", id))
        .cursor_pointer()
        .ghost()
        .xsmall()
        .icon(Lucide::Ellipsis)
        .accessibility_label(format!("Actions for {}", row.task))
        .tooltip("Run actions")
        .dropdown_menu(menu.clone());
    let face = RowFace {
        icon: status_icon(row.status),
        color,
        title: row.task,
        detail: row.detail,
        pill: row.status.label(),
    };
    let row_element = row_frame(
        ("recent-run", id).into(),
        face,
        Some(more.into_any_element()),
        cx,
    );
    on_activate(row_element, cx, move |p, w, cx| p.show_run(id, None, w, cx))
        .hover_bg(&hover, cx.theme().background, cx.theme().list_hover)
        .context_menu(menu)
        .into_any_element()
}

fn run_menu(
    menu: PopupMenu,
    panel: &Entity<PipelinePanel>,
    id: u64,
    finished: bool,
    removal: Removal,
) -> PopupMenu {
    let panel = panel.clone();
    let menu = menu.item(
        PopupMenuItem::new("Run again")
            .icon(Lucide::RotateCcw)
            .on_click(move |_, window, cx| {
                panel.update(cx, |p, cx| p.launch_again(id, window, cx));
            }),
    );
    // A live run is stopped from its own screen first; deleting it here would orphan its agents.
    if !finished {
        return menu;
    }
    let item = move |action: Removal| {
        PopupMenuItem::new(action.label())
            .icon(Lucide::Trash)
            .on_click(move |_, window, cx| confirm_delete_run(id, action, window, cx))
    };
    let menu = menu.separator().item(item(removal));
    if removal == Removal::Forget {
        menu.item(item(Removal::Host))
    } else {
        menu
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Removal {
    Record,
    Evidence,
    Forget,
    Host,
}

impl Removal {
    fn for_run(run: &Run) -> Self {
        if !run.host().is_local() {
            Self::Forget
        } else if run.is_test() {
            Self::Evidence
        } else {
            Self::Record
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Record | Self::Evidence => "Delete run…",
            Self::Forget => "Remove from this Mac…",
            Self::Host => "Delete on Mac and SSH host…",
        }
    }

    fn description(self, host: &Host) -> String {
        match self {
            Self::Record => "This removes the run and its reports from Hive. Its worktrees, branches and changes stay on disk.".into(),
            Self::Evidence => "This permanently deletes the run, its reports and its evidence folder, including screenshots and recordings.".into(),
            Self::Forget => format!("This removes the local record only. The run, attachments and review snapshots stay on {host}."),
            Self::Host => format!("This permanently deletes the run, attachments and review snapshots on {host} and removes the local record. Branches, worktrees and changes stay on disk."),
        }
    }
}

fn confirm_delete_run(id: u64, removal: Removal, window: &mut Window, cx: &mut App) {
    let pipelines = AppState::get(cx).pipelines.clone();
    let Ok(run) = pipelines.read(cx).run_snapshot(id, cx) else {
        return;
    };
    let expected = run.clone();
    let verb = if removal == Removal::Forget {
        "Remove"
    } else {
        "Delete"
    };
    let title = format!("{verb} “{}”?", run::task_title(run.task()));
    let detail = removal.description(run.host());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let alert = alert
            .confirm()
            .title(title.clone())
            .description(detail.clone());
        let pipelines = pipelines.clone();
        let expected = expected.clone();
        crate::ui::destructive::confirmation(alert, verb, move |window, cx| {
            let result = pipelines.update(cx, |p, cx| {
                if p.run_snapshot(id, cx)? != &expected {
                    return Err("The run changed. Review it before deleting.".into());
                }
                if removal == Removal::Host {
                    p.delete_on_host(id, cx)
                } else {
                    p.delete_run(id, cx)
                }
            });
            if let Err(error) = result {
                window.push_notification(Notification::error(error), cx);
            }
            true
        })
    });
}

#[cfg(test)]
mod tests {
    // Not a glob import: the parent's `gpui_kit::*` brings in GPUI's `test` attribute.
    use super::{Host, Removal, run_detail};

    #[test]
    fn removal_explains_which_evidence_will_be_deleted() {
        let host = Host::Ssh {
            target: "builder".into(),
        };
        assert!(
            Removal::Evidence
                .description(&Host::Local)
                .contains("screenshots and recordings")
        );
        assert!(
            Removal::Forget
                .description(&host)
                .contains("stay on builder")
        );
        assert!(
            Removal::Host
                .description(&host)
                .contains("deletes the run, attachments and review snapshots on builder")
        );
        assert_ne!(Removal::Forget.label(), Removal::Host.label());
    }

    #[test]
    fn a_run_row_lists_only_what_is_known_about_the_run() {
        assert_eq!(
            run_detail("Quick fix", Some("QA"), Some("5m ago"), None),
            "Quick fix  ·  QA  ·  5m ago"
        );
        assert_eq!(
            run_detail("Quick fix", None, Some("2d ago"), Some("12m 4s")),
            "Quick fix  ·  2d ago  ·  12m 4s"
        );
        // A run saved before stage timings existed has neither a start nor a length.
        assert_eq!(run_detail("Quick fix", None, None, None), "Quick fix");
    }
}

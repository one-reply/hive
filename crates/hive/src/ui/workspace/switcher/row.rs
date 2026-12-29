//! How switcher rows and section headers look: an icon that says what the row is, its title,
//! short tags, and on the right what the row is doing now.
use super::destinations::{Header, Look, Row};
use crate::ui::{agent_logo, project_badge};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, list::ListItem, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::agent::AgentStatus;

const PROJECT_BADGE: Pixels = px(14.);
/// Agents sit under their checkout, starting where its title starts.
const AGENT_INDENT: Pixels = px(24.);
const TAG_BORDER_OPACITY: f32 = 0.3;
const TAG_BACKGROUND_OPACITY: f32 = 0.08;

/// The icon and color of an agent status, shared with the attention list.
pub(super) fn status_icon(status: AgentStatus, cx: &App) -> (Lucide, Hsla) {
    let theme = cx.theme();
    match status {
        AgentStatus::WaitingInput | AgentStatus::WaitingApproval => {
            (Lucide::CircleAlert, theme.warning)
        }
        AgentStatus::Done => (Lucide::CircleCheck, theme.success),
        AgentStatus::Failed => (Lucide::CircleX, theme.danger),
        AgentStatus::Working | AgentStatus::Idle => (Lucide::Circle, theme.muted_foreground),
    }
}

pub(super) fn header(header: &Header, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let line = h_flex()
        .w_full()
        .min_w_0()
        .px_3()
        .pt_3()
        .pb_1()
        .gap_2()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground);
    match header {
        Header::Project {
            name,
            identity,
            position,
            host,
        } => line
            .child(project_badge::render(
                identity,
                name,
                project_badge::color(identity, *position),
                PROJECT_BADGE,
            ))
            .child(div().min_w_0().truncate().child(name.clone()))
            .when_some(host.clone(), |line, host| {
                line.child(tag(host, theme.muted_foreground))
            }),
        Header::Pipelines => line
            .child(
                Icon::new(Lucide::Workflow)
                    .size(PROJECT_BADGE)
                    .text_color(theme.muted_foreground),
            )
            .child("Pipelines"),
    }
    .into_any_element()
}

pub(super) fn render(row: &Row, id: SharedString, cx: &App) -> ListItem {
    let label = row.label.clone();
    let item = ListItem::new(id)
        .cursor_pointer()
        .accessibility_label(label.clone());
    let tooltip = move |item: ListItem| {
        item.tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
    };
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    match &row.look {
        Look::Attention(attention) => tooltip(item.py_0().child(attention.render(cx))),
        Look::Worktree {
            title,
            detached,
            primary,
            current,
        } => {
            let icon = match detached {
                true => Lucide::GitCommitHorizontal,
                false => Lucide::GitBranch,
            };
            item.child(
                line(Icon::new(icon).size_4().text_color(muted), title.clone())
                    .when(*primary, |line| line.child(tag("primary", muted)))
                    .when(*detached, |line| line.child(tag("detached", theme.warning)))
                    .child(spacer())
                    .when(*current, |line| line.child(current_mark(cx))),
            )
        }
        Look::Folder { path, current } => item.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .child(Icon::new(Lucide::Folder).size_4().text_color(muted)),
                )
                // The end of a path is what tells folders apart.
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis_start()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(path.clone()),
                )
                .when(*current, |line| line.child(current_mark(cx))),
        ),
        Look::Agent {
            kind,
            title,
            status,
            status_text,
        } => tooltip(
            item.child(
                line(agent_logo::icon(*kind, cx).size_4(), title.clone())
                    .pl(AGENT_INDENT)
                    .child(spacer())
                    .child(status_line(*status, status_text.clone(), cx)),
            ),
        ),
        Look::PipelineAgent {
            kind,
            task,
            project,
            status,
            reason,
        } => tooltip(
            item.child(
                line(agent_logo::icon(*kind, cx).size_4(), task.clone())
                    .child(spacer())
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(project.clone()),
                    )
                    .child(status_line(Some(*status), (*reason).into(), cx)),
            ),
        ),
        Look::PipelineGate { project, status } => item.child(
            line(
                Icon::new(Lucide::Workflow).size_4().text_color(muted),
                project.clone(),
            )
            .child(spacer())
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(status.clone()),
            ),
        ),
    }
}

/// The row's icon and its title, which gives way to the tags and status on the right.
fn line(icon: impl IntoElement, title: SharedString) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .text_sm()
        .child(div().flex_none().child(icon))
        .child(div().min_w_0().truncate().child(title))
}

fn spacer() -> Div {
    div().flex_1()
}

fn status_line(status: Option<AgentStatus>, text: SharedString, cx: &App) -> Div {
    let (icon, color) = match status {
        Some(status) => status_icon(status, cx),
        None => (Lucide::CircleQuestionMark, cx.theme().muted_foreground),
    };
    h_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .text_color(color)
        .child(Icon::new(icon).size_3p5())
        .child(text)
}

fn current_mark(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(Icon::new(Lucide::Check).size_3p5())
        .child("Current")
}

fn tag(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(color.opacity(TAG_BORDER_OPACITY))
        .bg(color.opacity(TAG_BACKGROUND_OPACITY))
        .text_xs()
        .font_weight(FontWeight::NORMAL)
        .text_color(color)
        .child(text.into())
}

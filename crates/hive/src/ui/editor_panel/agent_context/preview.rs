//! What the agent draft dialog sends besides the task: the selected code with its file and
//! line numbers, or the problems on the picked lines.
use super::*;
use crate::ui::count::counted;
use crate::ui::files_panel::icons;
use hive_core::agent::draft::{Problems, Selection};
use std::{ops::RangeInclusive, path::Path};

/// The code preview scrolls past this height.
const PREVIEW_HEIGHT: Pixels = px(200.);
/// Lines the preview draws; the agent still gets the whole selection.
const PREVIEW_LINES: usize = 200;
const TAB: &str = "    ";
const FILE_ICON_SIZE: f32 = 0.875;

/// What the draft carries, as the agent gets it.
pub(super) fn preview(path: &Path, draft: &Draft, cx: &App) -> Div {
    match draft {
        Draft::Selection(selection) => selection_preview(path, selection, cx),
        Draft::Problems(problems) => problems_preview(path, problems, cx),
    }
}

/// The selected code: file, lines and numbered source.
fn selection_preview(path: &Path, selection: &Selection, cx: &App) -> Div {
    let theme = cx.theme();
    let lines = selection.lines();
    let header = header(path, selection.is_unsaved(), line_range(&lines), cx);
    let width = lines.end().to_string().len();
    let rows = numbered(selection.source(), *lines.start()).map(|(number, text)| {
        h_flex()
            .gap_3()
            .px_3()
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(format!("{number:>width$}")),
            )
            .child(div().min_w_0().truncate().child(text))
    });
    let hidden = selection
        .source()
        .lines()
        .count()
        .saturating_sub(PREVIEW_LINES);
    let source = scroller("agent-draft-source")
        .font_family(theme.mono_font_family.clone())
        .children(rows)
        .when(hidden > 0, |source| {
            source.child(
                div()
                    .px_3()
                    .pt_1()
                    .italic()
                    .text_color(theme.muted_foreground)
                    .child(format!("{hidden} more lines go to the agent")),
            )
        });
    frame(header, source, cx)
}

/// Each problem: where it is, how severe, and the server's message.
fn problems_preview(path: &Path, problems: &Problems, cx: &App) -> Div {
    let theme = cx.theme();
    let list = problems.problems();
    let header = header(
        path,
        problems.is_unsaved(),
        counted(list.len(), "problem", "problems"),
        cx,
    );
    let rows = list.iter().map(|problem| {
        let color = match problem.severity {
            "error" => theme.danger,
            "warning" => theme.warning,
            _ => theme.muted_foreground,
        };
        h_flex()
            .gap_3()
            .px_3()
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .font_family(theme.mono_font_family.clone())
                    .child(format!("{}:{}", problem.line, problem.column)),
            )
            .child(div().flex_none().text_color(color).child(problem.severity))
            .child(div().min_w_0().truncate().child(problem.message.clone()))
    });
    frame(header, scroller("agent-draft-problems").children(rows), cx)
}

/// The file, its unsaved state and what part of it the draft covers.
fn header(path: &Path, unsaved: bool, extent: String, cx: &App) -> Div {
    let icon_mode = AppState::get(cx).store.read(cx).state.settings.files.icons;
    let theme = cx.theme();
    h_flex()
        .gap_2()
        .px_3()
        .py_1p5()
        .bg(theme.muted)
        .border_b_1()
        .border_color(theme.border)
        .text_sm()
        .child(icons::render(
            path,
            false,
            false,
            icon_mode,
            rems(FILE_ICON_SIZE),
            cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis_start()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(path.display().to_string()),
        )
        .when(unsaved, |header| {
            header.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.warning)
                    .child("Unsaved"),
            )
        })
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(extent),
        )
}

fn scroller(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .max_h(PREVIEW_HEIGHT)
        .overflow_y_scroll()
        .py_1p5()
        .text_xs()
}

fn frame(header: Div, body: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .overflow_hidden()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .child(header)
        .child(body)
}

/// The first `PREVIEW_LINES` lines with their numbers. Tabs become spaces and a blank line a
/// space, so every row keeps its height.
fn numbered(source: &str, first: usize) -> impl Iterator<Item = (usize, String)> + '_ {
    source
        .lines()
        .take(PREVIEW_LINES)
        .enumerate()
        .map(move |(ix, line)| {
            let text = match line.replace('\t', TAB) {
                text if text.is_empty() => " ".to_owned(),
                text => text,
            };
            (first + ix, text)
        })
}

fn line_range(lines: &RangeInclusive<usize>) -> String {
    match (lines.start(), lines.end()) {
        (start, end) if start == end => format!("Line {start}"),
        (start, end) => format!("Lines {start}–{end}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{PREVIEW_LINES, TAB, line_range, numbered};

    #[test]
    fn the_preview_numbers_lines_from_the_selection_and_keeps_blank_rows() {
        let rows: Vec<_> = numbered("fn a() {\n\n\tb();\n", 41).collect();
        assert_eq!(
            rows,
            [
                (41, "fn a() {".to_owned()),
                (42, " ".to_owned()),
                (43, format!("{TAB}b();")),
            ]
        );
        assert_eq!(numbered(&"x\n".repeat(500), 1).count(), PREVIEW_LINES);
        assert_eq!(line_range(&(3..=3)), "Line 3");
        assert_eq!(line_range(&(3..=8)), "Lines 3–8");
    }
}

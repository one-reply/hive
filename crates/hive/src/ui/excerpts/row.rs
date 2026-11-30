//! The list's rows, drawn like a small editor: a file heading, then numbered source lines
//! with the result lines marked, and what to show when there are no rows yet.
use super::{
    Kind, ROW_HEIGHT,
    header::{Tone, tone_color, tone_icon},
};
use crate::{
    app::AppState,
    state::excerpts::{FileEntry, LineEntry, LineText},
    ui::{files_panel::icons, hover::Hover, theme::match_highlight},
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, h_flex, spinner::Spinner, tooltip::Tooltip, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use hive_core::files::excerpts::Note;
use lsp_types::DiagnosticSeverity;

/// Wide enough for six-digit line numbers.
const GUTTER_WIDTH: Pixels = px(64.);
/// The bar at the left edge that marks result and selected lines.
const MARKER_WIDTH: Pixels = px(3.);
/// Context lines recede so the result lines carry the eye.
const CONTEXT_OPACITY: f32 = 0.6;
/// Tint over a result line, in the marker's color.
const HIT_TINT_OPACITY: f32 = 0.07;
const SELECTED_TINT_OPACITY: f32 = 0.16;
const HEADER_TINT_OPACITY: f32 = 0.6;
const PILL_TINT_OPACITY: f32 = 0.16;
/// How much a row darkens or lightens under the pointer.
const HOVER_OPACITY: f32 = 0.05;
const ICON_SIZE: f32 = 16.;
/// A long diagnostic still leaves most of its line visible.
const NOTE_MAX_WIDTH: Pixels = px(440.);

/// How a row is placed in the list.
pub(super) struct Place {
    pub index: usize,
    pub selected: bool,
    /// The row resumes its file after lines that are not shown.
    pub starts_window: bool,
}

pub(super) fn file(
    entry: FileEntry,
    kind: Kind,
    place: Place,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let mode = AppState::get(cx).store.read(cx).state.settings.files.icons;
    let theme = cx.theme();
    let idle = if place.selected {
        theme.primary.opacity(SELECTED_TINT_OPACITY)
    } else {
        theme.muted.opacity(HEADER_TINT_OPACITY)
    };
    let tone = entry
        .severity
        .map_or(kind.tone(cx), |severity| severity_color(severity, cx));
    let name = entry
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| entry.path.display().to_string());
    let parent = entry
        .path
        .parent()
        .map(|parent| parent.display().to_string())
        .unwrap_or_default();
    let label = format!("{} {} results", entry.path.display(), entry.hits);
    shell(place.index, idle, window, cx)
        .aria_label(label)
        .px_3()
        .gap_2()
        .when(place.index > 0, |row| {
            row.border_t_1().border_color(cx.theme().border)
        })
        .child(icons::render(
            &entry.path,
            false,
            false,
            mode,
            rems(ICON_SIZE / 16.),
            cx,
        ))
        .child(
            div()
                .flex_none()
                .max_w(relative(0.5))
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis_start()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(parent),
        )
        .children(entry.error.map(|error| {
            h_flex()
                .min_w_0()
                .gap_1()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(Icon::new(Lucide::CircleX).xsmall().flex_none())
                .child(div().truncate().child(error))
        }))
        .child(
            div()
                .flex_none()
                .px_2()
                .rounded_full()
                .bg(tone.opacity(PILL_TINT_OPACITY))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone)
                .child(entry.hits.to_string()),
        )
}

pub(super) fn line(
    entry: LineEntry,
    place: Place,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let marker = entry.is_hit.then(|| match entry.notes.first() {
        Some(note) => severity_color(note.severity, cx),
        None => theme.yellow,
    });
    let idle = match (place.selected, marker) {
        (true, _) => theme.primary.opacity(SELECTED_TINT_OPACITY),
        (false, Some(marker)) => marker.opacity(HIT_TINT_OPACITY),
        (false, None) => theme.transparent,
    };
    let number = (u64::from(entry.number) + 1).to_string();
    let mono = theme.mono_font_family.clone();
    let label = line_label(&number, &entry.text, &entry.notes);
    shell(place.index, idle, window, cx)
        .aria_label(label)
        .when(place.starts_window, |row| {
            row.border_t_1()
                .border_dashed()
                .border_color(cx.theme().border)
        })
        .child(div().flex_none().w(MARKER_WIDTH).h_full().when_some(
            if place.selected {
                Some(cx.theme().primary)
            } else {
                marker
            },
            |bar, color| bar.bg(color),
        ))
        .child(
            div()
                .flex_none()
                .w(GUTTER_WIDTH)
                .pr_3()
                .text_right()
                .font_family(mono.clone())
                .text_xs()
                .map(|gutter| match entry.is_hit {
                    true => gutter
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground),
                    false => gutter.text_color(cx.theme().muted_foreground),
                })
                .child(number),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl_2()
                .pr_3()
                .truncate()
                .font_family(mono)
                .text_sm()
                .when(!entry.is_hit, |code| code.opacity(CONTEXT_OPACITY))
                .child(code(entry.text, cx)),
        )
        .children((!entry.notes.is_empty()).then(|| notes(place.index, &entry.notes, cx)))
}

/// What the list area shows before there are rows, or when there will be none.
pub(super) fn empty(kind: Kind, loading: bool, error: Option<&str>, cx: &App) -> Div {
    let theme = cx.theme();
    let (icon, color, title, detail): (AnyElement, _, _, _) = match (loading, error) {
        (true, _) => (
            Spinner::new().large().into_any_element(),
            theme.muted_foreground,
            kind.loading(),
            "",
        ),
        (false, Some(error)) => (
            Icon::new(Lucide::CircleX).large().into_any_element(),
            theme.danger,
            "Couldn’t collect the results",
            error,
        ),
        (false, None) => {
            let (icon, color) = match kind {
                Kind::Problems => (Lucide::CircleCheck, theme.success),
                Kind::Search => (Lucide::SearchX, theme.muted_foreground),
                Kind::References => (Lucide::Link2, theme.muted_foreground),
            };
            let (title, detail) = kind.nothing_found();
            (
                Icon::new(icon).large().into_any_element(),
                color,
                title,
                detail,
            )
        }
    };
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(div().text_color(color).child(icon))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(title),
        )
        .when(!detail.is_empty(), |empty| {
            empty.child(
                div()
                    .max_w(px(480.))
                    .text_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(detail.to_owned()),
            )
        })
}

/// A row of the list's height that tints under the pointer.
fn shell(index: usize, idle: Hsla, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    use crate::ui::hover::SmoothHoverBg as _;
    let hover = Hover::new(("excerpt", index), window, cx);
    let hovered = idle.blend(cx.theme().foreground.opacity(HOVER_OPACITY));
    h_flex()
        .id(("excerpt", index))
        .role(Role::ListItem)
        .h(ROW_HEIGHT)
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .text_sm()
        .cursor_pointer()
        .hover_bg(&hover, idle, hovered)
}

fn code(text: LineText, cx: &App) -> AnyElement {
    let placeholder = |text: &'static str| {
        div()
            .italic()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    };
    match text {
        LineText::Loading => placeholder("Loading…"),
        LineText::Unavailable => placeholder("Source unavailable"),
        LineText::Source {
            text,
            syntax,
            matches,
        } => {
            let found = match_highlight(cx);
            let highlights = gpui_kit::combine_highlights(
                syntax,
                matches.into_iter().map(|range| (range, found)),
            )
            .collect::<Vec<_>>();
            StyledText::new(text)
                .with_highlights(highlights)
                .into_any_element()
        }
    }
}

/// The most serious diagnostic on the line and how many more there are; the tooltip reads
/// them all in full.
fn notes(index: usize, notes: &[Note], cx: &App) -> impl IntoElement {
    let (first, count) = (&notes[0], notes.len());
    let tone = severity_tone(first.severity);
    let color = tone_color(tone, cx);
    let message = first.message.lines().next().unwrap_or_default().to_owned();
    let full: SharedString = notes_text(notes).into();
    h_flex()
        .id(("excerpt-notes", index))
        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
        .min_w_0()
        .max_w(NOTE_MAX_WIDTH)
        .mr_2()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded(cx.theme().radius)
        .bg(color.opacity(PILL_TINT_OPACITY))
        .text_xs()
        .text_color(color)
        .child(Icon::new(tone_icon(tone)).xsmall().flex_none())
        .child(div().min_w_0().truncate().child(message))
        .when(count > 1, |chip| {
            chip.child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("+{}", count - 1)),
            )
        })
}

/// What a screen reader announces for a source line: its number, text and diagnostics.
fn line_label(number: &str, text: &LineText, notes: &[Note]) -> String {
    let mut label = format!("Line {number}");
    if let LineText::Source { text, .. } = text {
        label.push_str(": ");
        label.push_str(text.trim());
    }
    if !notes.is_empty() {
        label.push_str(". ");
        label.push_str(&notes_text(notes).replace('\n', ". "));
    }
    label
}

/// Every diagnostic on a line, one per line, each led by its severity.
fn notes_text(notes: &[Note]) -> String {
    notes
        .iter()
        .map(|note| {
            let word = match severity_tone(note.severity) {
                Tone::Error => "Error",
                Tone::Warning => "Warning",
                Tone::Notice | Tone::Plain => "Notice",
            };
            format!("{word}: {}", note.message.trim())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn severity_tone(severity: DiagnosticSeverity) -> Tone {
    match severity {
        DiagnosticSeverity::ERROR => Tone::Error,
        DiagnosticSeverity::WARNING => Tone::Warning,
        _ => Tone::Notice,
    }
}

fn severity_color(severity: DiagnosticSeverity, cx: &App) -> Hsla {
    tone_color(severity_tone(severity), cx)
}

#[cfg(test)]
mod tests {
    // Named imports: a glob of `super` would bring in GPUI's `test` attribute.
    use super::{DiagnosticSeverity, LineText, Note, Tone, line_label, severity_tone};

    #[test]
    fn hints_and_information_read_as_notices() {
        assert_eq!(severity_tone(DiagnosticSeverity::ERROR), Tone::Error);
        assert_eq!(severity_tone(DiagnosticSeverity::WARNING), Tone::Warning);
        assert_eq!(severity_tone(DiagnosticSeverity::INFORMATION), Tone::Notice);
        assert_eq!(severity_tone(DiagnosticSeverity::HINT), Tone::Notice);
    }

    #[test]
    fn a_line_is_announced_with_its_text_and_every_diagnostic() {
        let source = LineText::Source {
            text: "    let x = 1;".into(),
            syntax: Vec::new(),
            matches: Vec::new(),
        };
        let notes = [
            Note {
                severity: DiagnosticSeverity::ERROR,
                message: "mismatched types\nexpected u32".into(),
            },
            Note {
                severity: DiagnosticSeverity::HINT,
                message: "unused".into(),
            },
        ];
        assert_eq!(
            line_label("4", &source, &notes),
            "Line 4: let x = 1;. Error: mismatched types. expected u32. Notice: unused"
        );
        assert_eq!(line_label("9", &LineText::Loading, &[]), "Line 9");
    }
}

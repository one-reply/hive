//! The dialog's title and the summary bar above the list: what was asked, how much came
//! back, and whether the snapshot still matches the files.
use super::{Kind, Results};
use crate::{
    state::excerpts::{Query, Tally},
    ui::{
        count::counted,
        hover::{ButtonLook, Hover, SmoothButton as _},
    },
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, button::Button, h_flex, tooltip::Tooltip,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

/// The tinted square behind the title icon.
const BADGE_SIZE: Pixels = px(28.);
/// Strength of the tint behind badges and status chips.
const TINT_OPACITY: f32 = 0.15;
/// Long queries keep the counts on the same line.
const QUERY_MAX_WIDTH: Pixels = px(320.);

/// The dialog title: the kind's icon on its tint, then its name.
pub(super) fn title(kind: Kind, cx: &App) -> impl IntoElement {
    let tone = kind.tone(cx);
    h_flex()
        .gap_2p5()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(BADGE_SIZE)
                .rounded(cx.theme().radius)
                .bg(tone.opacity(TINT_OPACITY))
                .child(Icon::new(kind.icon()).small().text_color(tone)),
        )
        .child(kind.title())
}

/// What the summary bar reads from the snapshot, copied out so the bar can be built with
/// a mutable context.
pub(super) struct Summary {
    pub kind: Kind,
    pub query: Option<QueryChip>,
    pub tally: Tally,
    pub status: Status,
    pub truncated: bool,
}

pub(super) struct QueryChip {
    text: SharedString,
    options: Vec<(Lucide, &'static str)>,
    folder: Option<SharedString>,
}

impl QueryChip {
    pub(super) fn of(query: &Query) -> Option<Self> {
        let Query::Content(query, folder) = query else {
            return None;
        };
        let options = [
            (query.case_sensitive, Lucide::CaseSensitive, "Match case"),
            (query.whole_word, Lucide::WholeWord, "Whole word"),
            (query.regex, Lucide::Regex, "Regular expression"),
        ];
        Some(Self {
            text: query.text.clone().into(),
            options: options
                .into_iter()
                .filter_map(|(on, icon, label)| on.then_some((icon, label)))
                .collect(),
            folder: folder
                .as_ref()
                .map(|folder| folder.display().to_string().into()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Loading,
    Failed(String),
    Stale,
    Current,
}

/// A count in the summary and the color it is read in.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Count {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Plain,
    Error,
    Warning,
    Notice,
}

/// The counts the bar shows: results by severity for problems, otherwise results, then files.
pub(super) fn counts(kind: Kind, tally: Tally) -> Vec<Count> {
    let count = |text, tone| Count { text, tone };
    let mut counts = match kind {
        Kind::Problems => [
            (tally.errors, "error", "errors", Tone::Error),
            (tally.warnings, "warning", "warnings", Tone::Warning),
            (tally.notices, "notice", "notices", Tone::Notice),
        ]
        .into_iter()
        .filter(|(number, ..)| *number > 0)
        .map(|(number, one, many, tone)| count(counted(number, one, many), tone))
        .collect(),
        Kind::Search => vec![count(counted(tally.hits, "match", "matches"), Tone::Plain)],
        Kind::References => vec![count(
            counted(tally.hits, "reference", "references"),
            Tone::Plain,
        )],
    };
    if tally.files > 0 {
        counts.push(count(counted(tally.files, "file", "files"), Tone::Plain));
    }
    counts
}

impl Results {
    pub(super) fn render_summary(
        &self,
        summary: Summary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let refresh = Hover::new("excerpts-refresh", window, cx);
        let counts = self.render_counts(&summary, cx);
        let loading = summary.status == Status::Loading;
        let stale = summary.status == Status::Stale;
        h_flex()
            .gap_3()
            .min_w_0()
            .text_sm()
            .children(summary.query.map(|query| query_chip(query, cx)))
            .child(counts)
            .child(div().flex_1())
            .when(summary.truncated, |bar| {
                bar.child(chip(
                    Lucide::Funnel,
                    "Results limited — narrow the query",
                    cx.theme().warning,
                    cx,
                ))
            })
            .child(status_chip(&summary.status, cx))
            .child(
                Button::new("excerpts-refresh")
                    .small()
                    .cursor_pointer()
                    .icon(Lucide::RefreshCw)
                    .label("Refresh")
                    .loading(loading)
                    .tooltip("Read the files again; references use the source editor's cursor")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                    .smooth_hover(
                        if stale {
                            ButtonLook::Primary
                        } else {
                            ButtonLook::Outline
                        },
                        &refresh,
                        cx,
                    ),
            )
    }

    fn render_counts(&self, summary: &Summary, cx: &App) -> AnyElement {
        if summary.status == Status::Loading {
            return div()
                .text_color(cx.theme().muted_foreground)
                .child(summary.kind.loading())
                .into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        h_flex()
            .gap_1p5()
            .flex_none()
            .text_color(muted)
            .children(
                counts(summary.kind, summary.tally)
                    .into_iter()
                    .enumerate()
                    .map(|(index, count)| {
                        let color = match count.tone {
                            Tone::Plain => muted,
                            tone => tone_color(tone, cx),
                        };
                        h_flex()
                            .gap_1p5()
                            .when(index > 0, |count_row| count_row.child("·"))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_color(color)
                                    .when(count.tone != Tone::Plain, |count_row| {
                                        count_row.child(Icon::new(tone_icon(count.tone)).xsmall())
                                    })
                                    .child(count.text),
                            )
                    }),
            )
            .into_any_element()
    }
}

/// The searched text in code type, with the options that narrowed it.
fn query_chip(query: QueryChip, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .min_w_0()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .child(
            Icon::new(Lucide::Search)
                .xsmall()
                .text_color(theme.muted_foreground),
        )
        .child(
            div()
                .min_w_0()
                .max_w(QUERY_MAX_WIDTH)
                .truncate()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.foreground)
                .child(query.text),
        )
        .children(query.options.into_iter().map(|(icon, label)| {
            div()
                .id(label)
                .flex_none()
                .child(Icon::new(icon).xsmall().text_color(theme.primary))
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        }))
        .children(query.folder.map(|folder| {
            h_flex()
                .flex_none()
                .gap_1()
                .pl_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(Icon::new(Lucide::Folder).xsmall())
                .child(folder)
        }))
}

fn status_chip(status: &Status, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match status {
        Status::Loading => div().into_any_element(),
        Status::Failed(error) => {
            chip(Lucide::CircleX, error.clone(), theme.danger, cx).into_any_element()
        }
        Status::Stale => chip(
            Lucide::TriangleAlert,
            "Files changed — refresh",
            theme.warning,
            cx,
        )
        .into_any_element(),
        Status::Current => chip(
            Lucide::Camera,
            "Read-only snapshot",
            theme.muted_foreground,
            cx,
        )
        .into_any_element(),
    }
}

fn chip(icon: Lucide, text: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded(cx.theme().radius)
        .bg(color.opacity(TINT_OPACITY))
        .text_xs()
        .text_color(color)
        .child(Icon::new(icon).xsmall().flex_none())
        .child(div().min_w_0().truncate().child(text.into()))
}

pub(super) fn tone_color(tone: Tone, cx: &App) -> Hsla {
    match tone {
        Tone::Plain => cx.theme().foreground,
        Tone::Error => cx.theme().danger,
        Tone::Warning => cx.theme().warning,
        Tone::Notice => cx.theme().info,
    }
}

pub(super) fn tone_icon(tone: Tone) -> Lucide {
    match tone {
        Tone::Plain => Lucide::Circle,
        Tone::Error => Lucide::CircleX,
        Tone::Warning => Lucide::TriangleAlert,
        Tone::Notice => Lucide::Info,
    }
}

#[cfg(test)]
mod tests {
    // Named imports: a glob of `super` would bring in GPUI's `test` attribute and shadow the
    // standard one.
    use super::{Kind, Tally, Tone, counts};

    fn texts(kind: Kind, tally: Tally) -> Vec<(String, Tone)> {
        counts(kind, tally)
            .into_iter()
            .map(|count| (count.text, count.tone))
            .collect()
    }

    #[test]
    fn search_and_reference_counts_name_results_then_files() {
        let tally = Tally {
            files: 1,
            hits: 2,
            ..Tally::default()
        };
        assert_eq!(
            texts(Kind::Search, tally),
            [
                ("2 matches".into(), Tone::Plain),
                ("1 file".into(), Tone::Plain)
            ]
        );
        assert_eq!(texts(Kind::References, tally)[0].0, "2 references");
        assert_eq!(
            texts(Kind::Search, Tally::default()),
            [("0 matches".into(), Tone::Plain)]
        );
    }

    #[test]
    fn problem_counts_list_only_the_severities_present() {
        let tally = Tally {
            files: 3,
            hits: 4,
            errors: 1,
            warnings: 0,
            notices: 3,
        };
        assert_eq!(
            texts(Kind::Problems, tally),
            [
                ("1 error".into(), Tone::Error),
                ("3 notices".into(), Tone::Notice),
                ("3 files".into(), Tone::Plain)
            ]
        );
        assert!(texts(Kind::Problems, Tally::default()).is_empty());
    }
}

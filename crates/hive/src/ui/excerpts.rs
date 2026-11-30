//! The read-only excerpts dialog: text search results, references and problems, each with a
//! few lines of context, colored like the editor and opened in it on demand.
use crate::{
    state::excerpts::{Entry, Excerpts, Query},
    ui::key_hint,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use hive_core::{files::excerpts::CONTEXT_LINES, projects::Target};

mod header;
mod row;

const HEIGHT: Pixels = px(600.);
const WIDTH: Pixels = px(1040.);
const ROW_HEIGHT: Pixels = px(28.);

/// What the dialog lists; it decides the title, icon, color and wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Search,
    References,
    Problems,
}

impl Kind {
    fn of(query: &Query) -> Self {
        match query {
            Query::Content(..) => Self::Search,
            Query::References(_) => Self::References,
            Query::Problems => Self::Problems,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Search => "Search results",
            Self::References => "References",
            Self::Problems => "Problems",
        }
    }

    fn icon(self) -> Lucide {
        match self {
            Self::Search => Lucide::TextSearch,
            Self::References => Lucide::Link2,
            Self::Problems => Lucide::CircleAlert,
        }
    }

    fn tone(self, cx: &App) -> Hsla {
        match self {
            Self::Search => cx.theme().blue,
            Self::References => cx.theme().magenta,
            Self::Problems => cx.theme().danger,
        }
    }

    fn loading(self) -> &'static str {
        match self {
            Self::Search => "Searching…",
            Self::References => "Finding references…",
            Self::Problems => "Collecting problems…",
        }
    }

    /// The empty list's title and explanation.
    fn nothing_found(self) -> (&'static str, &'static str) {
        match self {
            Self::Search => (
                "No matches",
                "Nothing in this worktree matches the query. Try fewer words or turn off an option.",
            ),
            Self::References => (
                "No references",
                "The language server found no other uses of this symbol.",
            ),
            Self::Problems => (
                "No problems",
                "The language servers report no errors or warnings for this worktree.",
            ),
        }
    }
}

pub(crate) fn open(query: Query, target: Target, window: &mut Window, cx: &mut App) {
    let kind = Kind::of(&query);
    let state = cx.new(|cx| Excerpts::new(query, target, cx));
    let view = cx.new(|cx| {
        let observer = cx.observe(&state, |this: &mut Results, state, cx| {
            // The keyboard starts on the first result, so Enter opens it right away.
            if this.selected.is_none() {
                this.selected = state.read(cx).first_hit();
            }
            cx.notify();
        });
        Results {
            state,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _observer: observer,
        }
    });
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(header::title(kind, cx))
            .w(WIDTH)
            .max_w(WIDTH)
            .child(div().h(HEIGHT).child(view.clone()))
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

struct Results {
    state: Entity<Excerpts>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _observer: Subscription,
}

impl Results {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.state.update(cx, |state, cx| state.refresh(cx));
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self
            .selected
            .and_then(|i| self.state.read(cx).rows.get(i))
            .copied()
        else {
            return;
        };
        if !self.state.read(cx).can_open(row, cx) {
            self.refresh(cx);
            return;
        }
        window.close_dialog(cx);
        self.state.update(cx, |state, cx| state.open(row, cx));
    }

    fn move_selection(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let count = self.state.read(cx).rows.len();
        if count == 0 {
            return false;
        }
        self.selected = Some(match key {
            "up" => self.selected.unwrap_or(0).saturating_sub(1),
            "down" => self.selected.map_or(0, |i| (i + 1).min(count - 1)),
            "home" => 0,
            "end" => count - 1,
            _ => return false,
        });
        self.scroll
            .scroll_to_item(self.selected.unwrap_or(0), ScrollStrategy::Nearest);
        cx.notify();
        true
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let state = self.state.clone();
        let visible = range.clone();
        cx.defer(move |cx| state.update(cx, |state, cx| state.load_visible(visible, cx)));
        let kind = Kind::of(self.state.read(cx).query());
        range
            .filter_map(|index| {
                let state = self.state.read(cx);
                let row = *state.rows.get(index)?;
                let place = row::Place {
                    index,
                    selected: self.selected == Some(index),
                    starts_window: state.starts_window(index),
                };
                let element = match state.entry(row) {
                    Entry::File(entry) => row::file(entry, kind, place, window, cx),
                    Entry::Line(entry) => row::line(entry, place, window, cx),
                };
                Some(
                    element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.selected = Some(index);
                        this.focus.focus(window, cx);
                        if event.click_count() >= 2 {
                            this.open_selected(window, cx);
                        }
                        cx.notify();
                    })),
                )
            })
            .collect()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.state.read(cx).rows.len();
        div()
            .id("excerpts-list")
            .role(Role::List)
            .aria_label("Read-only source excerpts")
            .track_focus(&self.focus)
            .size_full()
            // The dialog binds Enter to Confirm, and bindings run before on_key_down: take
            // the action here, below the dialog, or Enter only closes the list.
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Confirm, window, cx| {
                    if this.selected.is_some() {
                        this.open_selected(window, cx)
                    } else {
                        cx.propagate()
                    }
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.move_selection(event.keystroke.key.as_str(), cx) {
                    cx.stop_propagation();
                }
            }))
            .child(
                uniform_list("excerpts", count, cx.processor(Self::render_rows))
                    .track_scroll(&self.scroll)
                    .size_full(),
            )
            .vertical_scrollbar(&self.scroll)
    }
}

impl Render for Results {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let kind = Kind::of(state.query());
        let summary = header::Summary {
            kind,
            query: header::QueryChip::of(state.query()),
            tally: state.tally(),
            status: if state.loading {
                header::Status::Loading
            } else if let Some(error) = &state.error {
                header::Status::Failed(error.clone())
            } else if state.stale {
                header::Status::Stale
            } else {
                header::Status::Current
            },
            truncated: state.truncated,
        };
        let has_rows = !state.rows.is_empty();
        let empty =
            (!has_rows).then(|| row::empty(kind, state.loading, state.error.as_deref(), cx));
        let theme = cx.theme();
        let frame = v_flex()
            .flex_1()
            .min_h_0()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .overflow_hidden();
        v_flex()
            .size_full()
            .min_h_0()
            .gap_3()
            .child(self.render_summary(summary, window, cx))
            .child(match empty {
                Some(empty) => frame.child(empty),
                None => frame.child(self.render_list(cx)),
            })
            .child(footer(has_rows, cx))
    }
}

/// Key hints while there is something to move through and open.
fn footer(has_rows: bool, cx: &App) -> impl IntoElement {
    let hint = |keys: &'static [&'static str], label: &'static str| {
        h_flex()
            .gap_1()
            .children(
                keys.iter()
                    .filter_map(|key| Keystroke::parse(key).ok())
                    .map(|key| key_hint::render(&key, cx)),
            )
            .child(label)
    };
    h_flex()
        .justify_between()
        .gap_3()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(
            h_flex()
                .gap_4()
                .when(has_rows, |hints| {
                    hints
                        .child(hint(&["up", "down"], "Move"))
                        .child(hint(&["enter"], "Open"))
                })
                .child(hint(&["escape"], "Close"))
                .when(has_rows, |hints| {
                    hints.child("Double-click a line to open it")
                }),
        )
        .child(format!(
            "{CONTEXT_LINES} lines of context around each result"
        ))
}

#[cfg(test)]
mod tests {
    // Named imports: a glob of `super` would bring in GPUI's `test` attribute.
    use super::{Kind, Query};

    #[test]
    fn each_query_has_its_own_title() {
        assert_eq!(Kind::of(&Query::Problems), Kind::Problems);
        let search = Query::Content(Default::default(), None);
        assert_eq!(Kind::of(&search).title(), "Search results");
        assert_eq!(Kind::References.title(), "References");
    }
}

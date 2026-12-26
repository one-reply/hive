//! The pane's find bar. Typing searches the screen and scrollback, Return walks to older
//! matches, ⇧Return to newer, and Escape closes it and gives the terminal the keyboard back.
//! The bar stands at the top of the pane and moves to the bottom when the current match is on
//! a row it would hide there: at the start of the history nothing can scroll that row lower.
//!
//! The bar lives inside the terminal's focus tree, so the pane stays the focused and active
//! one while the user types here.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::terminal::{SearchQuery, SearchStep, Terminal};
use std::ops::RangeInclusive;

use super::TerminalView;
use crate::terminal::element::GRID_PADDING;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::text_field::TextField;

/// Gap between the bar and the edge of the pane it stands at.
const BAR_INSET: Pixels = px(4.);
/// Set rather than left to the content, so that the rows under the bar can be counted.
const BAR_HEIGHT: Rems = rems(1.875);
/// Leaves the corner to the pane's hover close button, which the panel draws over the tile.
const BAR_RIGHT: Pixels = px(36.);
const FIELD_WIDTH: Pixels = px(180.);

pub(super) struct Search {
    input: Entity<InputState>,
    /// `None` while the field is empty.
    query: Option<SearchQuery>,
    /// The last search found nothing.
    missed: bool,
    _subscription: Subscription,
}

/// Return goes up through older output, where the search starts from; ⇧Return comes back.
fn step_for_return(shift: bool) -> SearchStep {
    if shift {
        SearchStep::Newer
    } else {
        SearchStep::Older
    }
}

/// Rows of text that start above `bottom`, counted from the top of the first one.
fn rows_above(bottom: Pixels, line_height: Pixels) -> usize {
    (bottom / line_height).ceil() as usize
}

/// Whether the current match, on `rows` of the view, would be hidden by the bar at the top.
fn hidden_at_top(rows: Option<RangeInclusive<i32>>, covered: usize) -> bool {
    rows.is_some_and(|rows| *rows.start() < covered as i32 && *rows.end() >= 0)
}

impl TerminalView {
    /// Rows at the top of the pane that the bar reaches into, by the last painted grid.
    fn covered_rows(&self, window: &Window) -> usize {
        self.grid.map_or(0, |grid| {
            let bottom = BAR_INSET + BAR_HEIGHT.to_pixels(window.rem_size());
            rows_above(bottom - GRID_PADDING, grid.cell.height)
        })
    }

    /// Shows the bar, or returns to it, with what it holds selected for retyping.
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.search.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
            let subscription =
                cx.subscribe_in(
                    &input,
                    window,
                    |this, input, event, window, cx| match event {
                        InputEvent::Change => {
                            let text = input.read(cx).value();
                            this.search_for(&text, window, cx);
                        }
                        InputEvent::PressEnter { shift, .. } => {
                            this.step_search(step_for_return(*shift), window, cx)
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    },
                );
            Search {
                input,
                query: None,
                missed: false,
                _subscription: subscription,
            }
        });
        search.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    fn search_for(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.query = SearchQuery::new(text);
            search.missed = false;
        }
        self.step_search(SearchStep::Here, window, cx);
        cx.notify();
    }

    fn step_search(&mut self, step: SearchStep, window: &Window, cx: &mut Context<Self>) {
        let covered = self.covered_rows(window);
        let session = self.session.clone();
        let Some(search) = &mut self.search else {
            return;
        };
        let Some(query) = &search.query else {
            return;
        };
        search.missed = !session.update(cx, |session, cx| session.search(query, step, covered, cx));
        cx.notify();
    }

    /// What the find bar is looking for, whose matches the element highlights.
    pub(in crate::terminal) fn search_query(&self) -> Option<&SearchQuery> {
        self.search.as_ref()?.query.as_ref()
    }

    pub(in crate::terminal) fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    pub(super) fn render_search(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let search = self.search.as_ref()?;
        let older = Hover::new("terminal-search-older", window, cx);
        let newer = Hover::new("terminal-search-newer", window, cx);
        let close = Hover::new("terminal-search-close", window, cx);
        // Read on every frame: output, the wheel and resizing move the match too.
        let rows = self
            .session
            .read(cx)
            .terminal()
            .and_then(Terminal::selection_rows);
        let at_bottom = hidden_at_top(rows, self.covered_rows(window));
        let theme = cx.theme();
        let (background, border, muted) = (theme.popover, theme.border, theme.muted_foreground);
        let button = |id: &'static str, tooltip: &'static str| {
            Button::new(id).cursor_pointer().xsmall().tooltip(tooltip)
        };
        Some(
            h_flex()
                .id("terminal-search")
                .debug_selector(|| "terminal-search".into())
                .absolute()
                .map(|bar| match at_bottom {
                    true => bar.bottom(BAR_INSET),
                    false => bar.top(BAR_INSET),
                })
                .right(BAR_RIGHT)
                .h(BAR_HEIGHT)
                .items_center()
                .max_w_full()
                // Clicks and the wheel stay here instead of selecting or scrolling below.
                .occlude()
                .cursor_default()
                .gap_1()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(background)
                .shadow_md()
                .on_action(
                    cx.listener(|this, _: &Escape, window, cx| this.close_search(window, cx)),
                )
                .child(div().w(FIELD_WIDTH).min_w_0().child(TextField::input(
                    Input::new(&search.input).xsmall(),
                    &search.input,
                    cx,
                )))
                .when(search.missed, |bar| {
                    bar.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child("No matches"),
                    )
                })
                .child(
                    button("terminal-search-older", "Older match (Return)")
                        .icon(Lucide::ChevronUp)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.step_search(SearchStep::Older, window, cx)
                        }))
                        .smooth_hover(ButtonLook::Ghost, &older, cx),
                )
                .child(
                    button("terminal-search-newer", "Newer match (⇧Return)")
                        .icon(Lucide::ChevronDown)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.step_search(SearchStep::Newer, window, cx)
                        }))
                        .smooth_hover(ButtonLook::Ghost, &newer, cx),
                )
                .child(
                    button("terminal-search-close", "Close (Escape)")
                        .icon(IconName::Close)
                        .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx)))
                        .smooth_hover(ButtonLook::Ghost, &close, cx),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;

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
use gpui_kit::component::popover::popup_motion;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, ThemeStyled as _, h_flex};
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
const BAR_HEIGHT: Rems = rems(2.);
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
        if !self.search.is_open() {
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
            self.search.open(Search {
                input,
                query: None,
                missed: false,
                _subscription: subscription,
            });
        }
        if let Some(search) = self.search.as_open() {
            let input = search.input.clone();
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_open() {
            self.search.close();
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    fn search_for(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        if let Some(crate::ui::floating_card::Card::Open(search)) = Some(&mut self.search) {
            search.query = SearchQuery::new(text);
            search.missed = false;
        }
        self.step_search(SearchStep::Here, window, cx);
        cx.notify();
    }

    fn step_search(&mut self, step: SearchStep, window: &Window, cx: &mut Context<Self>) {
        let covered = self.covered_rows(window);
        let session = self.session.clone();
        let crate::ui::floating_card::Card::Open(search) = &mut self.search else {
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
        self.search.as_open()?.query.as_ref()
    }

    pub(in crate::terminal) fn is_searching(&self) -> bool {
        self.search.is_open()
    }

    pub(super) fn render_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let covered = self.covered_rows(window);
        let rows = self
            .session
            .read(cx)
            .terminal()
            .and_then(Terminal::selection_rows);
        let (search, sample) = self.search.shown("terminal-search-card", window, cx)?;
        let (input, missed) = (search.input.clone(), search.missed);
        let older = Hover::new("terminal-search-older", window, cx);
        let newer = Hover::new("terminal-search-newer", window, cx);
        let close = Hover::new("terminal-search-close", window, cx);
        // Read on every frame: output, the wheel and resizing move the match too.
        let at_bottom = hidden_at_top(rows, covered);
        let muted = cx.theme().muted_foreground;
        let button = |id: &'static str, tooltip: &'static str| {
            Button::new(id).cursor_pointer().small().tooltip(tooltip)
        };
        let bar = h_flex()
            .id("terminal-search")
            .debug_selector(|| "terminal-search".into())
            .h(BAR_HEIGHT)
            .items_center()
            .max_w_full()
            // Clicks and the wheel stay here instead of selecting or scrolling below.
            .occlude()
            .cursor_default()
            .gap_1()
            .p_1()
            .popover_style(cx)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_search(window, cx)))
            .child(div().w(FIELD_WIDTH).min_w_0().child(TextField::input(
                Input::new(&input).small(),
                &input,
                cx,
            )))
            .when(missed, |bar| {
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
            );
        // Constrain the field to the space left by the close button, even in a split.
        Some(
            h_flex()
                .absolute()
                .map(|overlay| match at_bottom {
                    true => overlay.bottom(BAR_INSET),
                    false => overlay.top(BAR_INSET),
                })
                .left(BAR_INSET)
                .right(BAR_RIGHT)
                .justify_end()
                .child(popup_motion(bar, sample, window, cx).max_w_full().min_w_0())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;

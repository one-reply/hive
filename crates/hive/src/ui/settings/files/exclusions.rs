//! The Search card's exclusion list: one glob per line, saved when the field loses focus, so a
//! half-typed pattern never restarts every open search.

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use hive_core::files::exclusions::{Exclusions, parse_lines};

use super::super::section::{Item, stacked};
use super::update;
use crate::app::AppState;
use crate::ui::text_field::TextField;

pub(in crate::ui::settings) const EXCLUDE: Item = Item::new(
    "Exclude from search",
    "One pattern per line, kept out of file and content search. A name such as node_modules \
     or *.min.js matches at any depth; a path such as vendor/** starts at the worktree root.",
)
.keywords(&["ignore", "glob", "node_modules", "find"]);

/// Tall enough for a handful of patterns without scrolling.
const ROWS: usize = 4;

pub(in crate::ui::settings) struct ExclusionsField {
    input: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

impl ExclusionsField {
    pub(in crate::ui::settings) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppState::get(cx).store.clone();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(ROWS)
                .placeholder("node_modules")
        });
        let subscriptions = vec![
            cx.subscribe(&input, |this, _, event, cx| {
                if matches!(event, InputEvent::Blur) {
                    this.save(cx);
                }
            }),
            // Reset to defaults changes the list under the field.
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.on_release(|this, cx| this.save(cx)),
        ];
        let mut this = Self {
            input,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn save(&self, cx: &mut App) {
        let patterns = parse_lines(&self.input.read(cx).value());
        if patterns != stored(cx) {
            update(cx, |files| files.search_exclude = patterns);
        }
    }

    /// Show the stored list, unless the person is typing or the text already says the same.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        if input.focus_handle(cx).is_focused(window) || parse_lines(&input.value()) == stored(cx) {
            return;
        }
        let text = stored(cx).join("\n");
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }
}

impl Render for ExclusionsField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, invalid) = Exclusions::new(stored(cx));
        let field = TextField::textarea(
            Textarea::new(&self.input).aria_label(EXCLUDE.title),
            &self.input,
            cx,
        )
        .invalid(!invalid.is_empty());
        let skipped = invalid.into_iter().map(|pattern| {
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(format!("Skipped {pattern}"))
        });
        stacked(
            EXCLUDE.label(cx),
            v_flex().gap_1p5().child(field).children(skipped),
        )
    }
}

fn stored(cx: &App) -> &[String] {
    &AppState::get(cx)
        .store
        .read(cx)
        .state
        .settings
        .files
        .search_exclude
}

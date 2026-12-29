//! The panel's search field and its mode switch: file names filter the tree, file contents
//! replace it with results. The field displays the selected mode's query.
use super::*;
use crate::state::files::{ContentStatus, SearchMode, SearchOption};
use crate::ui::text_field::TextField;
use gpui_kit::component::{
    Icon,
    input::{Input, InputEvent, InputState},
    spinner::Spinner,
    tab::{Tab, TabBar},
};

#[cfg(test)]
mod tests;

/// Room between a mode's icon and its name.
const MODE_ICON_GAP: Pixels = px(6.);

pub(super) fn input(
    mode: SearchMode,
    window: &mut Window,
    cx: &mut Context<FilesPanel>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder(mode))
            .clean_on_escape()
    });
    let subscription = cx.subscribe_in(
        &input,
        window,
        move |this, input, event, _, cx| match event {
            InputEvent::Change => {
                let text = input.read(cx).value().to_string();
                this.files
                    .update(cx, |files, cx| files.set_search_text(mode, text, cx));
            }
            InputEvent::PressEnter { .. } => this.confirm_search(cx),
            _ => {}
        },
    );
    (input, subscription)
}

fn placeholder(mode: SearchMode) -> &'static str {
    match mode {
        SearchMode::Names => "Find file…",
        SearchMode::Content => "Search in files…",
    }
}

impl FilesPanel {
    /// The displayed input and the one hidden by the mode switch.
    fn search_inputs(&self, cx: &App) -> (&Entity<InputState>, &Entity<InputState>) {
        match self.files.read(cx).search_mode() {
            SearchMode::Names => (&self.name_input, &self.content_input),
            SearchMode::Content => (&self.content_input, &self.name_input),
        }
    }

    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if self.files.read(cx).target().is_none() {
            return;
        }
        self.sync_search_input(window, cx);
        let (active, _) = self.search_inputs(cx);
        active.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_selected_range(0..input.value().len(), cx);
        });
    }

    /// Open a worktree-wide search from its keyboard shortcut.
    pub(crate) fn open_search(
        &mut self,
        mode: SearchMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files.update(cx, |files, cx| {
            if mode == SearchMode::Content {
                files.search_folder(None, cx)
            } else {
                files.set_search_mode(mode, cx)
            }
        });
        self.focus_search(window, cx);
    }

    /// Enter opens the first matching file, or searches the contents again at once.
    fn confirm_search(&mut self, cx: &mut Context<Self>) {
        if self.files.read(cx).search_mode() == SearchMode::Content {
            self.files
                .update(cx, |files, cx| files.rerun_content_search(cx));
            return;
        }
        if let Some(path) = self.files.read(cx).first_search_result() {
            self.files
                .update(cx, |files, cx| files.open(path, false, cx));
        }
    }

    pub(super) fn sync_search_input(&self, window: &mut Window, cx: &mut App) {
        let (active, hidden) = self.search_inputs(cx);
        let text = self.files.read(cx).search_text();
        if active.read(cx).value().as_str() != text {
            let text = text.to_owned();
            active.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if hidden.focus_handle(cx).is_focused(window) {
            active.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    pub(super) fn focus_search_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.read(cx).search_mode() == SearchMode::Content {
            self.focus_first_result(window, cx);
            return;
        }
        let Some(path) = self.files.read(cx).first_search_result() else {
            return;
        };
        self.files.update(cx, |files, cx| files.reveal(path, cx));
        self.sync_tree(cx);
        self.focus_tree(window, cx);
    }

    /// `Files | Content`: what the field searches.
    pub(super) fn mode_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.files.read(cx).search_mode();
        let theme = cx.theme();
        let (accent, idle) = (theme.foreground, theme.muted_foreground);
        // The chosen mode reads at a glance: its icon takes the accent, the other mode recedes.
        let tab = |icon: Lucide, label: &'static str, shown: SearchMode| {
            let selected = mode == shown;
            Tab::new()
                .aria_label(label)
                .flex_1()
                .cursor_pointer()
                .child(
                    h_flex()
                        .gap(MODE_ICON_GAP)
                        .when(!selected, |content| content.text_color(idle))
                        .when(selected, |content| content.font_weight(FontWeight::MEDIUM))
                        .child(
                            Icon::new(icon)
                                .small()
                                .when(selected, |icon| icon.text_color(accent)),
                        )
                        .child(label),
                )
        };
        div().px_2().pb_2().child(
            TabBar::new("files-search-mode")
                .segmented()
                .w_full()
                .selected_index(match mode {
                    SearchMode::Names => 0,
                    SearchMode::Content => 1,
                })
                .child(tab(Lucide::Files, "Files", SearchMode::Names))
                .child(tab(Lucide::TextSearch, "Content", SearchMode::Content))
                .on_click(cx.listener(|this, ix: &usize, window, cx| {
                    let mode = if *ix == 0 {
                        SearchMode::Names
                    } else {
                        SearchMode::Content
                    };
                    this.files
                        .update(cx, |files, cx| files.set_search_mode(mode, cx));
                    this.focus_search(window, cx);
                })),
        )
    }

    pub(super) fn search_field(
        &self,
        available: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let files = self.files.read(cx);
        let mode = files.search_mode();
        let loading = match mode {
            SearchMode::Names => files.search_loading(),
            SearchMode::Content => files.content_status() == ContentStatus::Searching,
        };
        let query = files.content_query().clone();
        let show_shortcut =
            mode == SearchMode::Names && !loading && files.search_query().is_empty();
        let options = (mode == SearchMode::Content).then(|| {
            h_flex()
                .gap_0p5()
                .child(self.option(SearchOption::MatchCase, query.case_sensitive, window, cx))
                .child(self.option(SearchOption::WholeWord, query.whole_word, window, cx))
                .child(self.option(SearchOption::Regex, query.regex, window, cx))
        });
        let suffix = h_flex()
            .gap_1()
            .when(loading, |suffix| suffix.child(Spinner::new().small()))
            .when(show_shortcut, |row| {
                row.children(crate::ui::key_hint::for_action(
                    &crate::ui::editor_panel::OpenFileSearch,
                    crate::ui::keymap::CONTEXT,
                    window,
                    cx,
                ))
            })
            .children(options);
        let (input, _) = self.search_inputs(cx);
        div()
            .key_context("FileSearch")
            .px_2()
            .pb_2()
            .on_action(cx.listener(|this, _: &FocusFileResults, window, cx| {
                this.focus_search_results(window, cx)
            }))
            .child(TextField::input(
                Input::new(input)
                    .aria_label(placeholder(mode))
                    .prefix(
                        Icon::new(Lucide::Search)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .cleanable(true)
                    .disabled(!available)
                    .suffix(suffix),
                input,
                cx,
            ))
    }

    fn option(
        &self,
        option: SearchOption,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (id, icon, tooltip) = match option {
            SearchOption::MatchCase => ("search-match-case", Lucide::CaseSensitive, "Match Case"),
            SearchOption::WholeWord => ("search-whole-word", Lucide::WholeWord, "Match Whole Word"),
            SearchOption::Regex => ("search-regex", Lucide::Regex, "Use Regular Expression"),
        };
        let hover = Hover::new(id, window, cx);
        Button::new(id)
            .xsmall()
            .compact()
            .cursor_pointer()
            .icon(icon)
            .selected(on)
            .tooltip(tooltip)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.files
                    .update(cx, |files, cx| files.toggle_search_option(option, cx));
                this.focus_search(window, cx);
            }))
            .smooth_hover(ButtonLook::Ghost, &hover, cx)
    }
}

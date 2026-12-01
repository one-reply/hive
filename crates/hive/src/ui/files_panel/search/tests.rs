use super::{FilesPanel, SearchMode};
use crate::state::files::Files;
use gpui_kit as gpui;
use gpui_kit::base::Root;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, TestAppContext, VisualTestContext, Window};

/// Enable the real search field without a worktree or filesystem access.
struct SearchField(Entity<FilesPanel>);

impl Render for SearchField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |panel, cx| {
            panel.search_field(true, window, cx).into_any_element()
        })
    }
}

#[gpui::test]
fn undo_restores_only_the_current_search_modes_query(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let files = cx.new(|cx| Files::listed_for_test(Default::default(), Default::default(), cx));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| FilesPanel::new(files.clone(), window, cx));
        panel.read(cx).name_input.clone().update(cx, |input, cx| {
            input.focus(window, cx);
        });
        let field = cx.new(|_| SearchField(panel));
        Root::new(field, window, cx)
    });

    let switch = |mode, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            files.update(cx, |files, cx| files.set_search_mode(mode, cx));
            window.refresh();
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let searches = [
        (SearchMode::Names, "main.rs"),
        (SearchMode::Content, "needle"),
    ];
    for (mode, term) in searches {
        switch(mode, cx);
        cx.simulate_input(term);
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| files.read(cx).search_text().to_owned()), term);
        cx.simulate_keystrokes("cmd-a backspace");
        cx.run_until_parked();
        assert!(cx.read(|cx| files.read(cx).search_text().is_empty()));
    }

    for (mode, term) in searches {
        switch(mode, cx);
        cx.simulate_keystrokes("cmd-z");
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| files.read(cx).search_text().to_owned()), term);
    }
}

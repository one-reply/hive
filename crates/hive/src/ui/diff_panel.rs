//! Dockable readonly diff with explicit index actions for complete text hunks.
use crate::ui::entrance::entering;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::loading;
use crate::{
    app::AppState,
    state::{
        git::{DiffRequest, Git},
        git_diff::GitDiff,
        store::Store,
    },
    ui::{
        code_reference::{self, CopyCodeReference},
        editor_panel::CloseFile,
        tab_message,
        workspace::right_sidebar_toggle,
    },
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::diff::{Diff, DiffMode, DiffSide, DiffState};
use gpui_kit::component::dock::{BasePanel, DockArea, DockEvent, Panel, PanelEvent, TabGroup};
use gpui_kit::component::input::Position;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::agent::reference::{self, CodeReference};
use hive_core::git::diff::DiffSource;
use hive_core::git::review_notes::Line;
use hive_core::settings::FileIcons;

mod blocks;
mod comments;
mod image_diff;
mod toolbar;
mod viewport;
use viewport::Reveal;

pub(crate) struct DiffPanel {
    pub review: Entity<GitDiff>,
    /// The shared widget owns row layout, code selection, and scrolling.
    display: Entity<DiffState>,
    composer: Option<comments::Composer>,
    focus: FocusHandle,
    summary: toolbar::Summary,
    synced_generation: Option<u64>,
    git: Entity<Git>,
    store: Entity<Store>,
    /// `(diff_split, git_panel_open, file_icons)` as last drawn.
    drawn_settings: (bool, bool, FileIcons),
    area: WeakEntity<DockArea>,
    group: Option<WeakEntity<TabGroup>>,
    alone: bool,
    reveal: Option<Reveal>,
    visible: Vec<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl DiffPanel {
    pub fn new(
        request: DiffRequest,
        area: WeakEntity<DockArea>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppState::get(cx);
        Self::over(
            request,
            area,
            app.git.clone(),
            app.store.clone(),
            window,
            cx,
        )
    }

    fn over(
        request: DiffRequest,
        area: WeakEntity<DockArea>,
        git: Entity<Git>,
        store: Entity<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reveal = Some(Reveal::new(request.block_key()));
        let review = cx.new(|cx| GitDiff::new(request, git.clone(), cx));
        let display = cx.new(|cx| DiffState::new([], cx).with_mode(diff_mode(&store, cx)));
        let focus = display.read(cx).focus_handle(cx);
        let mut reviewed = store.read(cx).state.reviewed.clone();
        let subscriptions = vec![
            Self::track_focus(&focus, window, cx),
            cx.observe(&review, |this, _, cx| {
                this.sync_display(cx);
                cx.notify()
            }),
            cx.observe(&git, |_, _, cx| cx.notify()),
            // The store saves on every layout and cursor change; only redraw for settings the panel displays.
            cx.observe(&store, move |this, store, cx| {
                let marks = &store.read(cx).state.reviewed;
                if *marks != reviewed {
                    reviewed.clone_from(marks);
                    cx.notify();
                }
                let drawn = drawn_settings(&store, cx);
                if this.drawn_settings == drawn {
                    return;
                }
                this.drawn_settings = drawn;
                let mode = diff_mode(&store, cx);
                this.display.update(cx, |d, cx| d.set_mode(mode, cx));
                cx.notify()
            }),
        ];
        let mut this = Self {
            drawn_settings: drawn_settings(&store, cx),
            review,
            display,
            synced_generation: None,
            composer: None,
            focus,
            summary: toolbar::Summary::default(),
            git,
            store,
            area,
            group: None,
            alone: false,
            reveal,
            visible: vec![],
            _subscriptions: subscriptions,
        };
        this.sync_display(cx);
        this
    }

    fn track_focus(
        handle: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let focused = handle.clone();
        cx.on_focus(handle, window, move |this, _, cx| {
            this.focus = focused.clone();
            if let Some(area) = this.area.upgrade() {
                cx.defer(move |cx| area.update(cx, |_, cx| cx.emit(DockEvent::LayoutChanged)));
            }
        })
    }

    pub fn set_alone(&mut self, alone: bool, cx: &mut Context<Self>) {
        if self.alone != alone {
            self.alone = alone;
            if let Some(group) = self.group.as_ref().and_then(|g| g.upgrade()) {
                group.update(cx, |_, cx| cx.notify());
            }
            cx.notify();
        }
    }

    pub(crate) fn label(&self, _: &App) -> SharedString {
        "Files changed".into()
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(area) = self.area.upgrade() else {
            return;
        };
        let panel = cx.entity();
        window.defer(cx, move |window, cx| {
            area.update(cx, |area, cx| area.remove_panel(panel, window, cx))
        });
    }

    /// The selected lines as a reference: selected line numbers, or selected text that
    /// appears once in the diff.
    fn code_reference(&self, cx: &App) -> Option<CodeReference> {
        let review = self.review.read(cx);
        let display = self.display.read(cx);
        let selected = display.selected_lines();
        let key = selected
            .as_ref()
            .map(|range| range.path())
            .or_else(|| display.selected_text_file(cx).map(|file| file.path()))?;
        let block = review.blocks.get(key)?;
        let (request, patch) = (&block.entry.request, block.patch.as_ref()?);
        let (version, lines) = match selected {
            Some(range) => reference::diff_lines(
                patch,
                &request.source,
                line(range.side(), range.start()),
                line(range.end_side(), range.end()),
            )?,
            None => reference::find_in_diff(patch, &request.source, &display.selected_text(cx))?,
        };
        CodeReference::new(
            request.target.host.clone(),
            &request.target.path,
            std::path::Path::new(&request.path),
            lines,
            version,
        )
        .inspect_err(|error| tracing::warn!(%error, "no code reference for this diff"))
        .ok()
    }

    fn navigate(&mut self, next: bool, cx: &mut Context<Self>) {
        self.reveal = None;
        self.display.update(cx, |display, cx| {
            if next {
                display.next_change(cx)
            } else {
                display.previous_change(cx)
            }
        });
    }
}

/// A selection endpoint of the widget as `hive-core` names it.
fn line(side: DiffSide, number: usize) -> Line {
    match side {
        DiffSide::Original => Line::Original(number),
        DiffSide::Modified => Line::Modified(number),
    }
}

fn drawn_settings(store: &Entity<Store>, cx: &App) -> (bool, bool, FileIcons) {
    let settings = &store.read(cx).state.settings;
    (
        settings.diff_split,
        settings.git_panel_open,
        settings.files.icons,
    )
}

fn diff_mode(store: &Entity<Store>, cx: &App) -> DiffMode {
    if store.read(cx).state.settings.diff_split {
        DiffMode::Split
    } else {
        DiffMode::Unified
    }
}

impl EventEmitter<PanelEvent> for DiffPanel {}
impl Focusable for DiffPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for DiffPanel {
    fn panel_name(&self) -> &'static str {
        "GitDiffPanel"
    }
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.review.read(cx).request.target.clone();
        self.review.update(cx, |r, cx| r.set_active(active, cx));
        let git = self.git.clone();
        let id = cx.entity_id();
        cx.defer(move |cx| {
            git.update(cx, |g, cx| {
                g.set_diff_visible(id, active.then(|| target.clone()));
                if active {
                    g.activate(target, cx);
                }
            })
        });
        if active {
            self.focus_handle(cx).focus(window, cx);
        }
    }
    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, _: &mut Context<Self>) {
        self.group = Some(group);
    }
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.save_note(cx);
        self.composer = None;
        let id = cx.entity_id();
        self.git.update(cx, |g, _| g.set_diff_visible(id, None));
        self.review.update(cx, |r, cx| r.close(cx));
    }
}
impl Panel for DiffPanel {
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        (!self.alone).then(|| self.label(cx))
    }
    fn title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close_hover = Hover::new("diff-close", window, cx);
        h_flex().gap_2().child(self.label(cx)).child(
            Button::new("diff-close")
                .cursor_pointer()
                .small()
                .label("×")
                .tooltip("Close diff")
                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                .smooth_hover(ButtonLook::Ghost, &close_hover, cx),
        )
    }
    /// The right-sidebar toggle keeps the window's top-right corner while that sidebar is closed.
    fn toolbar_buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Vec<Button>> {
        (!AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .git_panel_open)
            .then(|| vec![right_sidebar_toggle()])
    }
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}
impl Render for DiffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let review = self.review.read(cx);
        let listed = review.listed;
        let empty = review.order.is_empty();
        let error = review.error.clone();
        let display = self.display.clone();
        let body_shown = entering("diff-body", empty, window, cx);
        let pan = super::diff_view::pan_handle(&display, window, cx);
        let diff = self.blocks(pan, cx);
        let mut content = v_flex()
            .key_context("DiffPanel")
            .bg(cx.theme().background)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                if matches!(
                    event.keystroke.key.as_str(),
                    "up" | "down" | "pageup" | "pagedown" | "home" | "end"
                ) {
                    this.reveal = None;
                }
            }))
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_action(cx.listener(|this, _: &CloseFile, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &CopyCodeReference, window, cx| {
                code_reference::copy(
                    this.code_reference(cx),
                    "Select line numbers, or text that appears once in this diff.",
                    window,
                    cx,
                )
            }))
            .child(self.toolbar(window, cx));
        let focus = display.read(cx).focus_handle(cx);
        if let Some(error) = error {
            content =
                content.child(tab_message::render(error, &focus).text_color(cx.theme().danger));
        } else if empty && listed {
            content = content.child(tab_message::render("No changes in this view.", &focus));
        } else if empty {
            // Drawn even while unseen: it holds the focus that routes the tab's shortcuts.
            content = content.child(
                tab_message::render("Loading changes…", &focus).opacity(loading::placeholder(
                    "diff-loading",
                    window,
                    cx,
                )),
            );
        } else {
            content = content.child(
                v_flex()
                    .opacity(body_shown)
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(self.track_viewport(cx))
                    .child(super::diff_view::render(&display, diff, window, cx)),
            );
        }
        content.children(self.note_card(window, cx))
    }
}

#[cfg(test)]
mod tests;

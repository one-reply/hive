use super::*;
use crate::ui::files_panel::icons;
use gpui_kit::component::{
    IndexPath, WindowExt as _,
    list::{List, ListDelegate, ListItem, ListState},
};
use hive_core::{settings::FileIcons, symbols::Symbol};
use std::{cell::Cell, path::Path, sync::Arc};

const WIDTH: Pixels = px(580.);
const HEIGHT: Pixels = px(360.);
const CRUMB_ICON_SIZE: Rems = rems(13. / 16.);
const FILE_ICON_SIZE: Rems = rems(14. / 16.);
const SEPARATOR_SIZE: Rems = rems(14. / 16.);
const SEPARATOR_OPACITY: f32 = 0.85;
// Center painted glyphs on the lowercase letters, slightly below the middle of the line box.
const TEXT_CENTER_OFFSET: Rems = rems(1. / 16.);
// The file glyph's inset adds whitespace between it and the preceding chevron.
const FILE_ICON_INSET: Rems = rems(1. / 16.);
const SYMBOL_MAX_WIDTH: Pixels = px(220.);
const BREADCRUMB_BASIS: Rems = rems(12.);

fn separator(cx: &App) -> Icon {
    Icon::new(Lucide::ChevronRight)
        .size(SEPARATOR_SIZE)
        .flex_none()
        .relative()
        .top(TEXT_CENTER_OFFSET)
        .text_color(cx.theme().muted_foreground.opacity(SEPARATOR_OPACITY))
}

pub(super) fn breadcrumbs(document: &Document, cx: &App) -> impl IntoElement + use<> {
    let editor = document.editor.read(cx);
    let symbol = document
        .symbols_text
        .as_ref()
        .filter(|text| !document.content.is_raster() && *text == editor.text())
        .and_then(|_| hive_core::symbols::containing(&document.symbols, editor.cursor()))
        .map(|symbol| symbol.name.as_str());
    breadcrumb_trail(
        &document.target.path,
        &document.path,
        document.file_icons(cx),
        symbol,
        cx,
    )
}

fn breadcrumb_trail(
    root: &Path,
    path: &Path,
    icons: FileIcons,
    symbol: Option<&str>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let root_name = root.file_name().unwrap_or(root.as_os_str());
    let displayed_path = Path::new(root_name).join(path);
    let location = match symbol {
        Some(symbol) => format!(
            "File location, {}, symbol {symbol}",
            displayed_path.display()
        ),
        None => format!("File location, {}", displayed_path.display()),
    };
    let mut row = h_flex()
        .id("file-breadcrumbs")
        .role(Role::Group)
        .aria_label(location)
        .flex_1()
        .flex_basis(BREADCRUMB_BASIS)
        .min_w_0()
        .overflow_x_scroll()
        .whitespace_nowrap()
        .gap_px()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(
            h_flex()
                .flex_none()
                .gap_0p5()
                .child(Icon::new(Lucide::Folder).size(CRUMB_ICON_SIZE))
                .child(root_name.to_string_lossy().into_owned()),
        );

    let mut components = path.components().peekable();
    while let Some(part) = components.next() {
        let name = part.as_os_str().to_string_lossy().into_owned();
        let is_file = components.peek().is_none();
        let has_icon = is_file && icons != FileIcons::Off;
        row = row.child(separator(cx).when(has_icon, |icon| icon.left(FILE_ICON_INSET)));
        if !is_file {
            row = row.child(div().flex_none().child(name));
        } else {
            row = row.child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .text_color(theme.foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .when(has_icon, |file| {
                        file.child(
                            h_flex()
                                .size(FILE_ICON_SIZE)
                                .flex_none()
                                .relative()
                                .top(TEXT_CENTER_OFFSET)
                                .right(FILE_ICON_INSET)
                                .child(icons::render(
                                    path,
                                    false,
                                    false,
                                    icons,
                                    FILE_ICON_SIZE,
                                    cx,
                                )),
                        )
                    })
                    .child(name),
            );
        }
    }

    row.when_some(symbol, |row, symbol| {
        row.child(separator(cx)).child(
            h_flex()
                .flex_none()
                .gap_0p5()
                .child(Icon::new(Lucide::Braces).size(CRUMB_ICON_SIZE))
                .child(
                    div()
                        .max_w(SYMBOL_MAX_WIDTH)
                        .truncate()
                        .child(symbol.to_owned()),
                ),
        )
    })
}

struct Symbols {
    document: Entity<Document>,
    symbols: Arc<Vec<Symbol>>,
    text: gpui_kit::component::input::Rope,
    rows: Vec<usize>,
    selected: Option<IndexPath>,
    query: String,
}

impl Symbols {
    fn refresh(&mut self, cx: &App) {
        let d = self.document.read(cx);
        self.text = d.editor.read(cx).text().clone();
        self.symbols = if d.symbols_text.as_ref() == Some(&self.text) {
            d.symbols.clone()
        } else {
            Arc::default()
        };
        self.rows = self
            .symbols
            .iter()
            .enumerate()
            .filter_map(|(index, symbol)| {
                symbol
                    .name
                    .to_lowercase()
                    .contains(&self.query)
                    .then_some(index)
            })
            .collect();
    }
}

impl ListDelegate for Symbols {
    type Item = ListItem;
    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let symbol = self.symbols.get(*self.rows.get(ix.row)?)?;
        Some(
            ListItem::new(ix.row).child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().truncate().child(format!(
                        "{}{}",
                        "  ".repeat(symbol.depth.min(8)),
                        symbol.name
                    )))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(symbol.kind.clone()),
                    ),
            ),
        )
    }
    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }
    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_lowercase();
        self.refresh(cx);
        Task::ready(())
    }
    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(symbol) = self
            .selected
            .and_then(|ix| self.rows.get(ix.row))
            .and_then(|ix| self.symbols.get(*ix))
        else {
            return;
        };
        let d = self.document.read(cx);
        if d.editor.read(cx).text() != &self.text {
            window.close_dialog(cx);
            return;
        }
        let request = OpenFile {
            target: d.target.clone(),
            path: d.path.clone(),
            position: Some(self.text.offset_to_position(symbol.offset).into()),
            preview: false,
            placement: Default::default(),
        };
        window.close_dialog(cx);
        window.defer(cx, move |_, cx| {
            AppState::get(cx)
                .documents
                .clone()
                .update(cx, |documents, cx| documents.request(request, cx))
        });
    }
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        window.close_dialog(cx);
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div().p_4().child("No matching symbols")
    }
}

/// The unfiltered picker opens at the innermost declaration, or its first row outside one.
fn initial_symbol(symbols: &[Symbol], cursor: usize) -> Option<IndexPath> {
    let first = symbols.first()?;
    let current = hive_core::symbols::containing(symbols, cursor).unwrap_or(first);
    symbols
        .iter()
        .position(|symbol| std::ptr::eq(symbol, current))
        .map(IndexPath::new)
}

pub(super) fn open(document: &Entity<Document>, window: &mut Window, cx: &mut App) {
    let d = document.read(cx);
    let cursor = d.editor.read(cx).cursor();
    let mut delegate = Symbols {
        document: document.clone(),
        symbols: d.symbols.clone(),
        text: d.editor.read(cx).text().clone(),
        rows: (0..d.symbols.len()).collect(),
        selected: None,
        query: String::new(),
    };
    delegate.refresh(cx);
    let initial = initial_symbol(&delegate.symbols, cursor);
    let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(true));
    list.update(cx, |list, cx| {
        list.set_selected_index(initial, window, cx);
        list.scroll_to_selected_item(window, cx);
    });
    let focus = Cell::new(true);
    let weak = list.downgrade();
    let subscription = window.observe(document, cx, move |document, window, cx| {
        let _ = weak.update(cx, |list, cx| {
            let empty = list.delegate().rows.is_empty();
            list.delegate_mut().refresh(cx);
            // The outline can arrive after the dialog opens while the buffer is being parsed.
            if empty && !list.delegate().rows.is_empty() {
                let initial = if list.delegate().query.is_empty() {
                    let cursor = document.read(cx).editor.read(cx).cursor();
                    initial_symbol(&list.delegate().symbols, cursor)
                } else {
                    Some(IndexPath::default())
                };
                list.set_selected_index(initial, window, cx);
                list.scroll_to_selected_item(window, cx);
            }
            cx.notify();
        });
    });
    window.open_dialog(cx, move |dialog, window, cx| {
        let _keep_alive = &subscription;
        if focus.replace(false) {
            let list = list.clone();
            window.defer(cx, move |window, cx| {
                list.update(cx, |list, cx| list.focus(window, cx))
            });
        }
        dialog.title("Go to symbol").w(WIDTH).max_w(WIDTH).child(
            List::new(&list)
                .h(HEIGHT)
                .search_placeholder("Find a function, class, type…"),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{FileIcons, IndexPath, Symbol, breadcrumb_trail, initial_symbol};
    use gpui_kit as gpui;
    use gpui_kit::{Context, FocusHandle, TestAppContext, Window, div, prelude::*};
    use std::path::Path;

    struct TrailBetweenControls {
        before: FocusHandle,
        after: FocusHandle,
    }

    impl Render for TrailBetweenControls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .tab_group()
                .child(div().track_focus(&self.before))
                .child(breadcrumb_trail(
                    Path::new("/"),
                    Path::new("src/file.rs"),
                    FileIcons::Colored,
                    Some("main"),
                    cx,
                ))
                .child(div().track_focus(&self.after))
        }
    }

    #[gpui::test]
    fn tab_skips_the_entire_file_and_symbol_trail(cx: &mut TestAppContext) {
        cx.update(gpui::init);
        let (host, cx) = cx.add_window_view(|_, cx| TrailBetweenControls {
            before: cx.focus_handle().tab_stop(true),
            after: cx.focus_handle().tab_stop(true),
        });
        cx.update(|window, cx| {
            window.activate_window();
            window.draw(cx).clear(cx);
            host.read(cx).before.clone().focus(window, cx);
            window.focus_next(cx);
            assert!(host.read(cx).after.is_focused(window));
        });
    }

    #[test]
    fn picker_selects_the_innermost_symbol_or_the_first_available_row() {
        let symbols = [0..40, 4..20, 50..60].map(|range| Symbol {
            name: "same".into(),
            kind: "function".into(),
            offset: range.start,
            range,
            depth: 0,
        });
        assert_eq!(initial_symbol(&symbols, 15), Some(IndexPath::new(1)));
        assert_eq!(initial_symbol(&symbols, 55), Some(IndexPath::new(2)));
        assert_eq!(initial_symbol(&symbols, 100), Some(IndexPath::new(0)));
        assert_eq!(initial_symbol(&[], 15), None);
    }
}

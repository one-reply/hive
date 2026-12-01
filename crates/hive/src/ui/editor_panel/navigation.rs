use super::*;
use crate::state::documents::DocumentEvent;
use crate::ui::files_panel::icons;
use gpui_kit::component::{
    IndexPath, WindowExt as _,
    list::{List, ListDelegate, ListItem, ListState},
};
use hive_core::{settings::FileIcons, symbols::Symbol};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::Arc,
};

const WIDTH: Pixels = px(580.);
const HEIGHT: Pixels = px(360.);
const CRUMB_ICON_SIZE: Rems = rems(13. / 16.);
const FILE_ICON_SIZE: Rems = rems(14. / 16.);
const SEPARATOR_SIZE: Rems = rems(12. / 16.);
const SEPARATOR_OPACITY: f32 = 0.45;
const SYMBOL_MAX_WIDTH: Pixels = px(220.);
const BREADCRUMB_BASIS: Rems = rems(12.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CrumbKind {
    Root,
    Folder,
    File,
}

#[derive(Debug, PartialEq, Eq)]
struct Crumb {
    label: String,
    path: PathBuf,
    kind: CrumbKind,
}

/// Splits the worktree root and file-relative path into typed breadcrumb segments.
fn path_crumbs(target_root: &Path, path: &Path) -> Vec<Crumb> {
    let root = target_root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| target_root.display().to_string());
    let mut crumbs = vec![Crumb {
        label: root,
        path: PathBuf::new(),
        kind: CrumbKind::Root,
    }];
    let mut components = path.components().peekable();
    let mut relative = PathBuf::new();
    while let Some(component) = components.next() {
        relative.push(component);
        crumbs.push(Crumb {
            label: component.as_os_str().to_string_lossy().into_owned(),
            path: relative.clone(),
            kind: if components.peek().is_none() {
                CrumbKind::File
            } else {
                CrumbKind::Folder
            },
        });
    }
    crumbs
}

fn separator(cx: &App) -> impl IntoElement {
    Icon::new(Lucide::ChevronRight)
        .size(SEPARATOR_SIZE)
        .flex_none()
        .text_color(cx.theme().muted_foreground.opacity(SEPARATOR_OPACITY))
}

pub(super) fn breadcrumbs(
    document: &Entity<Document>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let d = document.read(cx);
    let target = d.target.clone();
    let path = d.path.clone();
    let raster = d.content.is_raster();
    let icons_mode = d.file_icons(cx);
    let editor = d.editor.read(cx);
    let current = d
        .symbols_text
        .as_ref()
        .filter(|text| *text == editor.text())
        .and_then(|_| hive_core::symbols::containing(&d.symbols, editor.cursor()))
        .map(|symbol| SharedString::from(symbol.name.clone()));
    let muted = cx.theme().muted_foreground;
    let foreground = cx.theme().foreground;

    let mut row = h_flex()
        .id("file-breadcrumbs")
        .flex_1()
        .flex_basis(BREADCRUMB_BASIS)
        .min_w_0()
        .overflow_x_scroll()
        .items_center()
        .gap_0p5();

    for (index, crumb) in path_crumbs(&target.path, &path).into_iter().enumerate() {
        let target = target.clone();
        let hover = Hover::new(("breadcrumb", index), window, cx);
        if index > 0 {
            row = row.child(separator(cx));
        }
        let text_color = match crumb.kind {
            CrumbKind::File => foreground,
            CrumbKind::Root | CrumbKind::Folder => hover.mix(muted, foreground),
        };
        let tooltip = if crumb.kind == CrumbKind::Root {
            "Reveal worktree root in Files"
        } else {
            "Reveal in Files"
        };
        let icon = match crumb.kind {
            CrumbKind::Root => Some(
                Icon::new(Lucide::Folder)
                    .size(CRUMB_ICON_SIZE)
                    .flex_none()
                    .text_color(text_color)
                    .into_any_element(),
            ),
            CrumbKind::File if icons_mode != FileIcons::Off => Some(icons::render(
                &crumb.path,
                false,
                false,
                icons_mode,
                FILE_ICON_SIZE,
                cx,
            )),
            _ => None,
        };
        let name: SharedString = crumb.label.into();
        row = row.child(
            Button::new(("breadcrumb", index))
                .small()
                .compact()
                .cursor_pointer()
                .accessibility_label(name.clone())
                .tooltip(tooltip)
                .children(icon)
                .child(
                    div()
                        .text_color(text_color)
                        .when(crumb.kind == CrumbKind::File, |label| {
                            label.font_weight(FontWeight::MEDIUM)
                        })
                        .child(name),
                )
                .on_click(move |_, _, cx| {
                    AppState::get(cx).documents.clone().update(cx, |_, cx| {
                        cx.emit(DocumentEvent::Reveal(target.clone(), crumb.path.clone()))
                    });
                })
                .smooth_hover(ButtonLook::Ghost, &hover, cx)
                .flex_shrink_0(),
        );
    }

    if raster {
        return row;
    }

    let document = document.clone();
    let hover = Hover::new("symbol-picker", window, cx);
    let (label, icon_color, look) = match current {
        Some(name) => (name, cx.theme().primary, ButtonLook::Outline),
        None => (
            "Symbols".into(),
            hover.mix(muted, foreground),
            ButtonLook::Ghost,
        ),
    };
    row.child(separator(cx)).child(
        Button::new("symbol-picker")
            .small()
            .compact()
            .cursor_pointer()
            .max_w(SYMBOL_MAX_WIDTH)
            .icon(Icon::new(Lucide::Braces).text_color(icon_color))
            .label(label)
            .tooltip(crate::ui::key_hint::tooltip(
                "Go to symbol",
                &super::GoToSymbol,
                super::EDITOR_PANEL_CONTEXT,
                window,
            ))
            .on_click(move |_, window, cx| open(&document, window, cx))
            .smooth_hover(look, &hover, cx)
            .flex_shrink_0(),
    )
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
    use super::{Crumb, CrumbKind, IndexPath, Symbol, breadcrumbs, initial_symbol, path_crumbs};
    use crate::state::{
        documents::{Document, Documents, OpenFile},
        store::Store,
    };
    use crate::ui::destructive::testing::{is_open, press};
    use gpui_kit as gpui;
    use gpui_kit::{Context, Entity, TestAppContext, Window, base::Root, div, prelude::*};
    use hive_core::{files::Snapshot, host::Host, projects::Target};
    use std::path::Path;

    struct Breadcrumbs(Entity<Document>);

    impl Render for Breadcrumbs {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().tab_group().child(breadcrumbs(&self.0, window, cx))
        }
    }

    #[gpui::test]
    fn tab_reaches_each_breadcrumb_and_enter_opens_the_symbol_picker(cx: &mut TestAppContext) {
        cx.update(gpui::init);
        let store = cx.new(Store::with_held_recovery);
        let documents = cx.new(|cx| Documents::new(store, Default::default(), cx));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let path = Path::new("src/file.rs");
            let text = "fn main() {}";
            let request = OpenFile {
                target: Target {
                    host: Host::Local,
                    project: "/unused".into(),
                    path: "/unused".into(),
                },
                path: path.into(),
                position: None,
                preview: true,
                placement: Default::default(),
            };
            let document = documents.update(cx, |documents, cx| {
                let base = Snapshot::parse(path, text.as_bytes()).unwrap();
                documents.open_edited_for_test(request, base, text, window, cx)
            });
            let view = cx.new(|_| Breadcrumbs(document));
            Root::new(view, window, cx)
        });
        cx.update(|window, cx| {
            window.blur(cx);
            window.draw(cx).clear(cx);
            let mut visited = Vec::new();
            // Root, directory, file, then symbol picker.
            for _ in 0..4 {
                window.focus_next(cx);
                window.draw(cx).clear(cx);
                let focused = window.focused(cx).expect("a focusable breadcrumb");
                assert!(!visited.contains(&focused));
                visited.push(focused);
            }
        });
        press("enter", cx);
        assert!(is_open(cx));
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

    #[test]
    fn path_crumbs_keep_the_reveal_path_of_each_root_folder_and_file() {
        use CrumbKind::{File, Folder, Root};
        let crumb = |kind, label: &str, path: &str| Crumb {
            kind,
            label: label.into(),
            path: path.into(),
        };
        assert_eq!(
            path_crumbs(
                Path::new("/worktrees/example"),
                Path::new("src/helpers/index.js")
            ),
            [
                crumb(Root, "example", ""),
                crumb(Folder, "src", "src"),
                crumb(Folder, "helpers", "src/helpers"),
                crumb(File, "index.js", "src/helpers/index.js"),
            ]
        );
        assert_eq!(
            path_crumbs(Path::new("/"), Path::new("README.md")),
            [crumb(Root, "/", ""), crumb(File, "README.md", "README.md")]
        );
    }
}

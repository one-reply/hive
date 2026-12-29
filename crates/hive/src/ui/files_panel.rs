use crate::{
    app::AppState,
    state::files::{FileOperation, Files, FilesEvent, SearchMode},
    ui::hover::{ButtonLook, Hover, SmoothButton as _},
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::Button,
    h_flex,
    input::InputState,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    tree::{Tree, TreeEvent, TreeState},
    v_flex,
};
use gpui_kit::component::{Disableable, tooltip::Tooltip};
use gpui_kit::*;
use gpui_kit::{assets::IconName as Lucide, prelude::FluentBuilder};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod actions;
mod content;
mod deletion;
mod editing;
pub(crate) mod icons;
mod motion;
mod moving;
mod notices;
mod pasting;
mod replace;
mod row;
#[cfg(test)]
mod rows_tests;
mod search;
mod selection;
mod tree;
use editing::Edit;
pub(crate) use moving::DraggedFiles;

actions!(
    files_panel,
    [
        OpenSelectedFile,
        ExtendFileSelectionUp,
        ExtendFileSelectionDown,
        CopyFiles,
        RenameSelectedFile,
        DeleteSelectedFile,
        PasteFiles,
        CancelFileEdit,
        FocusFileResults
    ]
);
const LABEL_SIZE: f32 = 13.;
const META_SIZE: f32 = 11.;
const ICON_SIZE: f32 = 16.;
const INDENT: f32 = 16.;

pub(crate) struct FilesPanel {
    pub files: Entity<Files>,
    /// The widget's rows, selection and scroll; rebuilt from `Files::nodes` when they change.
    tree: Entity<TreeState>,
    synced_generation: Option<u64>,
    selection: selection::Selection,
    /// The tree's cursor row when the selection was last brought in line with it.
    synced_cursor: Option<SharedString>,
    name_input: Entity<InputState>,
    content_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    content: content::Results,
    filtered_tree: bool,
    edit: Option<Edit>,
    rename_pasted_duplicate: bool,
    pending_rename: Option<PathBuf>,
    manual_refresh: bool,
    operation_error: Option<String>,
    drag_hover: Option<(PathBuf, Instant)>,
    drag_scroll: Option<bool>,
    _drag_scroll: Option<Task<()>>,
    _drag_expand: Option<Task<()>>,
    motion: motion::TreeMotion,
    /// How often every row was read to rebuild the selection, for tests of when that happens.
    #[cfg(test)]
    row_scans: usize,
    _subscriptions: Vec<Subscription>,
}
impl FilesPanel {
    pub fn new(files: Entity<Files>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name_input, name_subscription) = search::input(SearchMode::Names, window, cx);
        let (content_input, content_subscription) = search::input(SearchMode::Content, window, cx);
        let (replace_input, replace_subscription) = replace::input(window, cx);
        // A panel created while Hive is in the background must not poll until it returns.
        let window_active = window.is_window_active();
        files.update(cx, |files, cx| files.set_window_active(window_active, cx));
        let tree = cx.new(|cx| TreeState::new(cx));
        let mut motion = motion::TreeMotion::default();
        motion.observe(tree.read(cx), true);
        let subscriptions = vec![
            name_subscription,
            content_subscription,
            replace_subscription,
            cx.observe(&tree, |this, _, cx| this.tree_notified(cx)),
            cx.subscribe(&tree, |this, _, event, cx| {
                let (path, expanded) = match event {
                    TreeEvent::Expanded(path) => (tree::path(path.as_ref()), true),
                    TreeEvent::Collapsed(path) => (tree::path(path.as_ref()), false),
                };
                this.files
                    .update(cx, |files, cx| files.set_expanded(path, expanded, cx));
                // The tree has already rebuilt its rows around the folder.
                this.rows_changed(!cx.reduce_motion(), cx);
            }),
            cx.observe_in(&files, window, |this, files, window, cx| {
                this.sync_search_input(window, cx);
                this.sync_tree(cx);
                this.begin_pending_rename(window, cx);
                this.sync_content(cx);
                let state = files.read(cx);
                if !state.loading && !state.search_loading() {
                    this.pending_rename = None;
                }
                if !state.loading {
                    this.manual_refresh = false;
                }
                cx.notify();
            }),
            cx.subscribe_in(&files, window, |this, _, event: &FilesEvent, window, cx| {
                let rename_duplicate = std::mem::take(&mut this.rename_pasted_duplicate);
                if this.edit.is_some() {
                    match &event.result {
                        Ok(_) => {
                            // The rename field held focus; hand it back to its row. A new
                            // file opens in the editor instead, which takes focus itself.
                            // A panel hidden since then has no row on screen to focus.
                            let renamed = this.edit.take().is_some_and(|e| e.renaming().is_some());
                            if renamed && this.files.read(cx).is_visible() {
                                this.focus_tree(window, cx);
                            }
                        }
                        Err(error) => {
                            if let Some(edit) = &mut this.edit {
                                edit.error = Some(error.clone());
                            }
                        }
                    }
                }
                if rename_duplicate
                    && let FileOperation::Paste { sources, .. } = &event.operation
                    && let Ok(created) = &event.result
                    && let Some(pasted) = pasting::duplicate_to_rename(sources, created)
                {
                    this.pending_rename = Some(pasted);
                    this.begin_pending_rename(window, cx);
                }
                // A failure the open edit already shows next to its field is not repeated.
                let shown_by_edit = this.edit.as_ref().is_some_and(|edit| edit.error.is_some());
                this.operation_error = event
                    .result
                    .as_ref()
                    .err()
                    .filter(|_| !shown_by_edit)
                    .cloned()
                    .or_else(|| event.warning.clone());
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                this.files
                    .update(cx, |files, cx| files.set_window_active(active, cx));
            }),
        ];
        let mut this = Self {
            files,
            tree,
            synced_generation: None,
            selection: selection::Selection::default(),
            synced_cursor: None,
            name_input,
            content_input,
            replace_input,
            content: content::Results::new(cx),
            filtered_tree: false,
            edit: None,
            rename_pasted_duplicate: false,
            pending_rename: None,
            manual_refresh: false,
            operation_error: None,
            drag_hover: None,
            drag_scroll: None,
            _drag_scroll: None,
            _drag_expand: None,
            motion,
            #[cfg(test)]
            row_scans: 0,
            _subscriptions: subscriptions,
        };
        this.sync_tree(cx);
        this
    }

    /// Rebuilds the rows from the model when it changed, keeping the selection and serving
    /// a pending reveal once its row exists.
    fn sync_tree(&mut self, cx: &mut Context<Self>) {
        let files = self.files.read(cx);
        if files.search_mode() == SearchMode::Content
            || self.synced_generation == Some(files.tree_generation())
        {
            return;
        }
        self.synced_generation = Some(files.tree_generation());
        let items = if files.destination_for().is_some() {
            tree::destination_items(files.nodes())
        } else {
            tree::items(files.nodes())
        };
        let searching = !files.search_query().is_empty();
        let suppress_motion = searching || self.filtered_tree;
        self.filtered_tree = searching;
        let reveal = files.reveal_request().map(Path::to_path_buf);
        let selected = self
            .tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        let revealed = self.tree.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(id) = selected {
                tree.set_selected_index(tree.index_of(&id), cx);
            }
            let Some(path) = reveal else {
                return false;
            };
            tree::reveal(tree, &path, cx)
        });
        self.rows_changed(!suppress_motion && !cx.reduce_motion(), cx);
        if revealed {
            self.files.update(cx, |files, _| files.revealed());
        }
    }

    /// The tree shows other rows than before: a listing arrived, or a folder opened or
    /// closed. Starts the accordion motion when `animate` and drops selected files that are
    /// no longer shown. Reads every row, so it runs only where rows change.
    fn rows_changed(&mut self, animate: bool, cx: &mut Context<Self>) {
        let tree = self.tree.clone();
        let tree = tree.read(cx);
        self.motion.observe(tree, !animate);
        if self.sync_selection(tree, cx) {
            cx.notify();
        }
    }

    /// The tree notifies for every frame of a row's hover, chevron or accordion animation,
    /// since the rows are drawn inside it. Of all that only a cursor it moved itself, with
    /// the arrow keys or a click, concerns the panel: rows change through `rows_changed`.
    fn tree_notified(&mut self, cx: &mut Context<Self>) {
        let tree = self.tree.clone();
        let tree = tree.read(cx);
        if tree.selected_item().map(|item| &item.id) == self.synced_cursor.as_ref() {
            return;
        }
        if self.sync_selection(tree, cx) {
            cx.notify();
        }
    }

    /// The selected row's path, unless it is a placeholder.
    pub(crate) fn selected(&self, cx: &App) -> Option<PathBuf> {
        if self.selection.count() > 1 {
            return None;
        }
        self.tree
            .read(cx)
            .selected_entry()
            .filter(|e| !e.is_disabled())
            .map(|e| tree::path(e.item().id.as_ref()))
    }

    fn selected_is_folder(&self, cx: &App) -> bool {
        self.tree
            .read(cx)
            .selected_entry()
            .is_some_and(|e| e.is_folder())
    }

    /// Moves keyboard focus to the tree.
    fn focus_tree(&self, window: &mut Window, cx: &mut App) {
        self.tree.update(cx, |tree, cx| tree.focus(window, cx));
    }

    /// The widget state, for callers that focus or scroll it outside a panel lease.
    pub(crate) fn tree(&self) -> &Entity<TreeState> {
        &self.tree
    }
}
impl Render for FilesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files.clone();
        let state = files.read(cx);
        let tree = self.tree.clone();
        let target = state.target().cloned();
        let settings = state.settings.clone();
        let content_mode = state.search_mode() == SearchMode::Content;
        let picker = state.destination_for().is_some();
        let searching = !state.search_query().is_empty();
        let search_loading = state.search_loading();
        let truncated = state.search_truncated();
        let error = state
            .search_error()
            .map(str::to_owned)
            .or_else(|| state.error.clone());
        let available = target.is_some();
        let local = target.as_ref().is_some_and(|target| target.host.is_local());
        let loading = state.loading && (self.manual_refresh || tree.read(cx).entry(0).is_none());
        let busy = state.busy;
        let empty = !state.loading && !search_loading && tree.read(cx).entry(0).is_none();
        let active = state.active.clone();
        let panel = cx.entity();
        let menu_panel = panel.clone();
        let root_drop = panel.clone();
        let root_paste = panel.clone();
        let root_target = target.clone();
        let refresh_hover = Hover::new("files-refresh", window, cx);

        let following = self.files.read(cx).follows_agent();
        let follow = h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(gpui_kit::component::Icon::new(Lucide::Bot).small())
            .child(div().flex_1().child("Follow agent edits"))
            .child(
                gpui_kit::component::switch::Switch::new("files-follow-agent")
                    .accessibility_label("Follow agent edits")
                    .small()
                    .checked(following)
                    .disabled(!available)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files
                            .update(cx, |files, cx| files.toggle_follow_agent(cx));
                    })),
            );
        let mut body = v_flex()
            .key_context("FilesPanel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().sidebar)
            .on_action(cx.listener(|this, _: &ExtendFileSelectionUp, window, cx| {
                this.extend_selection(false, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ExtendFileSelectionDown, window, cx| {
                    this.extend_selection(true, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &OpenSelectedFile, _, cx| {
                if let Some(path) = this.selected(cx) {
                    let folder = this.selected_is_folder(cx);
                    this.files.update(cx, |files, cx| {
                        if folder {
                            files.toggle_directory(path, cx);
                        } else {
                            files.open(path, false, cx);
                        }
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &CopyFiles, _, cx| this.copy_selected(cx)))
            .on_action(cx.listener(|this, _: &RenameSelectedFile, window, cx| {
                this.rename_selected(window, cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteSelectedFile, window, cx| {
                this.delete_selected(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &PasteFiles, window, cx| {
                    this.paste_into_selected(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CancelFileEdit, window, cx| {
                if !this.files.read(cx).busy {
                    this.pending_rename = None;
                    this.edit = None;
                    this.focus_tree(window, cx);
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .pr_2()
                    .gap_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .id("files-root-drop")
                            .p_2()
                            .flex_1()
                            .min_w_0()
                            .self_stretch()
                            .can_drop(move |value, _, _| {
                                pasting::accepts_drop(value, root_target.as_ref(), Path::new(""))
                            })
                            .drag_over::<moving::DraggedFiles>(|style, _, _, cx| {
                                style.bg(cx.theme().drop_target)
                            })
                            .when(local, |area| {
                                area.drag_over::<ExternalPaths>(|style, _, _, cx| {
                                    style.bg(cx.theme().drop_target)
                                })
                            })
                            .on_drop(move |drag: &moving::DraggedFiles, window, cx| {
                                root_drop.update(cx, |p, cx| {
                                    p.drop_file(drag, Path::new(""), window, cx)
                                })
                            })
                            .on_drop(move |paths: &ExternalPaths, window, cx| {
                                root_paste.update(cx, |p, cx| {
                                    p.paste(PathBuf::new(), paths.paths().to_vec(), window, cx)
                                })
                            })
                            .when(!picker, |area| area.child(self.mode_switch(window, cx))),
                    )
                    .child(
                        Button::new("files-refresh")
                            .small()
                            .cursor_pointer()
                            .icon(Lucide::RefreshCw)
                            .loading(loading)
                            .disabled(!available || busy)
                            .tooltip("Refresh files and Git status")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.manual_refresh = true;
                                this.files.update(cx, |files, cx| {
                                    files.refresh_all(cx);
                                    files.rerun_content_search(cx);
                                });
                            }))
                            .smooth_hover(ButtonLook::Ghost, &refresh_hover, cx),
                    )
                    .child(
                        Button::new("files-menu")
                            .small()
                            .cursor_pointer()
                            .icon(Lucide::Ellipsis)
                            .tooltip("Files actions")
                            .dropdown_menu(move |menu, _, cx| {
                                let create = menu_panel.clone();
                                let folder = menu_panel.clone();
                                let paste = menu_panel.clone();
                                let collapse = menu_panel.clone();
                                let reveal = menu_panel.clone();
                                let active = active.clone();
                                let root = menu_panel
                                    .read(cx)
                                    .files
                                    .read(cx)
                                    .target()
                                    .map(|t| t.path.clone());
                                let copy_root = root.clone();
                                menu.item(
                                    PopupMenuItem::new("New File…")
                                        .icon(Lucide::FilePlus)
                                        .disabled(!available || busy)
                                        .on_click(move |_, window, cx| {
                                            create.update(cx, |p, cx| {
                                                p.new_entry(false, None, window, cx)
                                            })
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("New Folder…")
                                        .icon(Lucide::FolderPlus)
                                        .disabled(!available || busy)
                                        .on_click(move |_, window, cx| {
                                            folder.update(cx, |p, cx| {
                                                p.new_entry(true, None, window, cx)
                                            })
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Paste")
                                        .icon(Lucide::ClipboardPaste)
                                        .disabled(
                                            !available
                                                || busy
                                                || menu_panel
                                                    .read(cx)
                                                    .files
                                                    .read(cx)
                                                    .target()
                                                    .is_none_or(|t| {
                                                        pasting::copied_for(&t.host, cx).is_none()
                                                    }),
                                        )
                                        .on_click(move |_, window, cx| {
                                            paste.update(cx, |p, cx| {
                                                p.paste_clipboard_at(
                                                    Path::new(""),
                                                    true,
                                                    window,
                                                    cx,
                                                )
                                            })
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Collapse All")
                                        .icon(Lucide::ChevronsDownUp)
                                        .disabled(!available)
                                        .on_click(move |_, _, cx| {
                                            collapse
                                                .read(cx)
                                                .files
                                                .clone()
                                                .update(cx, |f, cx| f.collapse_all(cx))
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Reveal Active File")
                                        .icon(Lucide::LocateFixed)
                                        .disabled(active.is_none())
                                        .on_click(move |_, _, cx| {
                                            if let Some(path) = active.clone() {
                                                reveal
                                                    .read(cx)
                                                    .files
                                                    .clone()
                                                    .update(cx, |f, cx| f.reveal_in_tree(path, cx));
                                            }
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Copy Worktree Path")
                                        .icon(Lucide::Copy)
                                        .disabled(root.is_none())
                                        .on_click(move |_, _, cx| {
                                            if let Some(root) = &copy_root {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    root.display().to_string(),
                                                ));
                                            }
                                        }),
                                )
                                .when(local, |menu| {
                                    menu.item(
                                        PopupMenuItem::new("Reveal Worktree in Finder")
                                            .icon(Lucide::SquareArrowOutUpRight)
                                            .disabled(root.is_none())
                                            .on_click(move |_, _, cx| {
                                                if let Some(root) = &root {
                                                    cx.reveal_path(root);
                                                }
                                            }),
                                    )
                                })
                                .item(
                                    PopupMenuItem::new("Files Settings…")
                                        .icon(Lucide::Settings)
                                        .on_click(|_, _, cx| crate::ui::settings::open_files(cx)),
                                )
                            }),
                    ),
            )
            .child(self.search_field(available, window, cx));
        let replace_open = crate::ui::disclosure::openness(
            ElementId::from(("files-replace-open", self.files.entity_id())),
            content_mode && target.is_some(),
            window,
            cx,
        );
        if replace_open > 0. && target.is_some() {
            body = body.child(crate::ui::disclosure::reveal(
                ("files-replace-reveal", self.files.entity_id()),
                replace_open,
                self.replace_field(available, window, cx),
            ));
        }
        let mode_entered = crate::ui::entrance::entering(
            ("files-search-mode", self.files.entity_id()),
            content_mode,
            window,
            cx,
        );
        if content_mode && target.is_some() {
            let hover = Hover::new("content-excerpts", window, cx);
            return body
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .when(mode_entered < 1., |el| el.opacity(mode_entered))
                        .child(self.render_content_status(cx))
                        .child(
                            Button::new("content-excerpts")
                                .small()
                                .cursor_pointer()
                                .label("View with context")
                                .disabled(
                                    !available
                                        || self.files.read(cx).content_query().text.is_empty(),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let files = this.files.read(cx);
                                    if let Some(target) = files.target().cloned() {
                                        let query = files.content_query().clone();
                                        crate::ui::excerpts::open(
                                            crate::state::excerpts::Query::Content(
                                                query,
                                                files.content_folder().map(Path::to_owned),
                                            ),
                                            target,
                                            window,
                                            cx,
                                        );
                                    }
                                }))
                                .smooth_hover(ButtonLook::Ghost, &hover, cx),
                        )
                        .child(self.render_results(cx)),
                )
                .child(follow);
        }
        body = body.children(self.status_notices(truncated, window, cx));
        if let Some(edit) = self.edit.as_ref().filter(|edit| edit.renaming().is_none()) {
            body = body.child(edit.render_form(busy, window, cx));
        }
        body = body.children(self.operation_notices(error, window, cx));
        if target.is_none() {
            body = body.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Select a project or worktree to browse its files."),
            );
        }
        let context_panel = panel.clone();
        let root_context_panel = panel.clone();
        let clear_selection_panel = panel.clone();
        let drag_panel = panel.clone();
        let finder_drag_panel = panel.clone();
        let (area_paste_panel, area_target) = (panel.clone(), target.clone());
        let renaming_inline = self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.renaming().is_some());
        body.child(
            v_flex()
                .id("files-tree-area")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .when(mode_entered < 1., |area| area.opacity(mode_entered))
                .when(!renaming_inline, |area| {
                    area.on_action(cx.listener(
                        |this, _: &gpui_kit::component::input::Copy, _, cx| {
                            this.copy_selected(cx);
                        },
                    ))
                    .on_action(cx.listener(
                        |this, _: &gpui_kit::component::input::Paste, window, cx| {
                            this.paste_into_selected(window, cx);
                        },
                    ))
                })
                .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                    if available && !picker {
                        clear_selection_panel.update(cx, |panel, cx| {
                            panel.clear_selection(window, cx);
                        });
                    }
                })
                .on_drag_move(
                    move |event: &DragMoveEvent<moving::DraggedFiles>, window, cx| {
                        drag_panel.update(cx, |p, cx| p.drag_scroll(event, window, cx))
                    },
                )
                .on_drag_move(move |event: &DragMoveEvent<ExternalPaths>, window, cx| {
                    finder_drag_panel.update(cx, |p, cx| p.drag_scroll(event, window, cx))
                })
                // Below the last row the worktree root is the folder under the pointer.
                .can_drop(move |value, _, _| {
                    pasting::accepts_finder_drop(value, area_target.as_ref())
                })
                .on_drop(move |paths: &ExternalPaths, window, cx| {
                    area_paste_panel.update(cx, |p, cx| {
                        p.paste(PathBuf::new(), paths.paths().to_vec(), window, cx)
                    })
                })
                .when(empty && available, |area| {
                    area.child(
                        div()
                            .p_3()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if searching {
                                "No matching files"
                            } else {
                                "No files to show. Create a file from the menu, or check visibility in Files Settings."
                            }),
                    )
                })
                .child(
                    Tree::new(&tree, move |ix, entry, selected, window, cx| {
                        row::render(ix, entry, selected, &panel, &settings, window, cx)
                    })
                    .context_menu(move |_, entry, menu, _, cx| {
                        actions::menu(
                            menu,
                            context_panel.clone(),
                            Some(tree::path(entry.item().id.as_ref())),
                            cx,
                        )
                    })
                    .flex_1()
                    .min_h_0(),
                )
                .map(|area| {
                    if available && !picker {
                        area.context_menu(move |menu, _, cx| {
                            actions::menu(menu, root_context_panel.clone(), None, cx)
                        })
                        .into_any_element()
                    } else {
                        area.into_any_element()
                    }
                }),
        ).child(follow)
    }
}

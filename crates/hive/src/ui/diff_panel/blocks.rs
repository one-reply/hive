//! Every action captures the request and patch of the block that rendered it.
use super::*;
use crate::state::{documents::OpenFile, git_diff::Block};
use crate::ui::{files_panel::icons, git_controls, git_panel};
use gpui_kit::component::diff::DiffFile;
use hive_core::projects::Target;
use std::collections::HashMap;

const HUNK_TINT: f32 = 0.35;

impl DiffPanel {
    pub(super) fn blocks(&self, pan: ScrollHandle, cx: &Context<Self>) -> Diff {
        let review = self.review.read(cx);
        let busy = self.git.read(cx).is_busy_at(&review.request.target);
        let mut actions = HashMap::new();
        for key in &review.order {
            let block = &review.blocks[key];
            let request = &block.entry.request;
            let Some(patch) = block.patch.as_ref().filter(|patch| {
                !request.whole_file_only
                    && patch.can_stage_hunks()
                    && matches!(request.source, DiffSource::WorkingTree | DiffSource::Staged)
            }) else {
                continue;
            };
            actions.insert(key.clone(), (request.clone(), patch.clone()));
        }
        let hunk_pan = pan.clone();
        let model = self.review.clone();
        let headers = model.clone();
        let previews = model.clone();
        let display = self.display.clone();
        let notice_pan = pan.clone();
        let store = self.store.clone();
        let git = self.git.clone();
        let panel = cx.entity().downgrade();

        Diff::new(&self.display)
            .border_0()
            .render_header(move |file, window, cx| {
                let Some(block) = headers.read(cx).blocks.get(file.path()) else {
                    return div().into_any_element();
                };
                let header = header(file, block.clone(), &store, window, cx);
                // The widget reserves a disclosure button and horizontal padding outside the slot.
                in_viewport(header, &pan, window.rem_size() * 2.75).into_any_element()
            })
            .render_notice(move |file, _, cx| {
                let block = previews.read(cx).blocks.get(file.path())?;
                let images = block.images.as_ref()?;
                let has_hunks = block
                    .patch
                    .as_ref()
                    .is_some_and(|patch| !patch.hunks().is_empty());
                let mode = display.read(cx).mode();
                let card = super::image_diff::render(
                    file,
                    &block.entry.request.path,
                    images,
                    has_hunks,
                    mode,
                    cx,
                );
                Some(in_viewport(card, &notice_pan, px(0.)).into_any_element())
            })
            .on_line_click(move |position, event, _, cx| {
                if event.click_count() < 2 || position.side() != DiffSide::Modified {
                    return;
                }
                if let Some(block) = model.read(cx).blocks.get(position.path()) {
                    let request = block.entry.request.clone();
                    if matches!(
                        request.source,
                        DiffSource::WorkingTree | DiffSource::Untracked
                    ) {
                        open(
                            &request,
                            Some(Position::new(
                                u32::try_from(position.line().saturating_sub(1))
                                    .unwrap_or(u32::MAX),
                                0,
                            )),
                            cx,
                        );
                    }
                }
            })
            .on_add_annotation(move |range, window, cx| {
                let agents = AppState::get(cx).agents.clone();
                let _ = panel.update(cx, |this, cx| {
                    this.add_note(range.clone(), agents, window, cx)
                });
            })
            .render_hunk_header(move |file, index, label, window, cx| {
                let (request, patch) = actions.get(file.path()).cloned()?;
                patch.hunks().get(index)?;
                let action_id = ElementId::NamedInteger(file.path().clone(), index as u64);
                let git = git.clone();
                let staged = request.source == DiffSource::Staged;
                let hover = Hover::new(action_id.clone(), window, cx).enabled(!busy);
                let discard = (request.source == DiffSource::WorkingTree).then(|| {
                    let id = ElementId::from((action_id.clone(), "discard"));
                    let hover = Hover::new(id.clone(), window, cx).enabled(!busy);
                    let (git, request, patch) = (git.clone(), request.clone(), patch.clone());
                    Button::new(id)
                        .cursor_pointer()
                        .small()
                        .label("Discard hunk")
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let (request, patch) = (request.clone(), patch.clone());
                            let confirmation = git_controls::Confirmation {
                                title: "Discard Hunk",
                                description: format!(
                                    "This change to {} will be undone in the file. It cannot be recovered.",
                                    request.path
                                ),
                                ok_text: "Discard",
                                risk: git_controls::Risk::Destructive,
                            };
                            let target = request.target.clone();
                            let run = move |git: &Entity<Git>, _: &Target, cx: &mut App| {
                                git.update(cx, |git, cx| {
                                    git.discard_hunk(request.clone(), patch.clone(), index, cx)
                                });
                            };
                            git_controls::confirm_then(
                                git.clone(),
                                target,
                                confirmation,
                                run,
                                window,
                                cx,
                            );
                        })
                        .smooth_hover(ButtonLook::Ghost, &hover, cx)
                });
                let row = h_flex()
                    .w_full()
                    .h_7()
                    .gap_1()
                    .px_3()
                    .bg(cx.theme().muted.opacity(HUNK_TINT))
                    .child(div().min_w_0().flex_1().truncate()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().muted_foreground)
                        .child(label.clone()))
                    .children(discard)
                    .child(
                        Button::new(action_id)
                            .cursor_pointer()
                            .small()
                            .icon(if staged { Lucide::Minus } else { Lucide::Plus })
                            .label(if staged { "Unstage hunk" } else { "Stage hunk" })
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                git.update(cx, |git, cx| {
                                    git.apply_hunk(request.clone(), patch.clone(), index, cx)
                                });
                            })
                            .smooth_hover(ButtonLook::Ghost, &hover, cx)
                            .debug_selector(move || format!("toggle-hunk-{staged}-{index}")),
                    );
                Some(in_viewport(row, &hunk_pan, px(0.)).into_any_element())
            })
    }
}

/// Keep controls in the visible pane while the split code columns pan underneath.
fn in_viewport(row: Div, pan: &ScrollHandle, inset: Pixels) -> Div {
    let width = pan.bounds().size.width;
    row.when(width > inset, |row| {
        row.w(width - inset).ml(-pan.offset().x)
    })
}

fn header(
    file: &DiffFile,
    block: Block,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let request = block.entry.request;
    let source = match request.source {
        DiffSource::Staged => Some("Staged"),
        DiffSource::WorkingTree => Some("Unstaged"),
        DiffSource::Untracked => Some("Untracked"),
        _ => None,
    };
    let revision = block.revision.clone();
    let checked = revision
        .as_ref()
        .is_some_and(|r| store.read(cx).state.reviewed.contains(r));
    let review_id = ElementId::NamedInteger(file.path().clone(), u64::MAX);
    let open_id = ElementId::NamedInteger(file.path().clone(), u64::MAX - 1);
    let review_hover = Hover::new(review_id.clone(), window, cx).enabled(revision.is_some());
    let open_hover = Hover::new(open_id.clone(), window, cx);
    let store = store.clone();
    let stats = block.entry.stats.map(|s| (s.added, s.removed)).or_else(|| {
        block
            .patch
            .as_ref()
            .filter(|_| !file.is_binary())
            .map(|_| (file.additions(), file.deletions()))
    });
    h_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(icons::render(
            std::path::Path::new(&request.path),
            false,
            false,
            store.read(cx).state.settings.files.icons,
            git_panel::FILE_ICON_SIZE,
            cx,
        ))
        .child(git_panel::path_label(&request.path, cx))
        .children(source.map(|s| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(s)
        }))
        .when_some(stats, |row, (added, removed)| {
            row.child(git_panel::line_counts(
                added,
                removed,
                cx.theme().background,
                cx,
            ))
        })
        .child(
            Button::new(review_id)
                .small()
                .cursor_pointer()
                .toggled(checked)
                .icon(if checked {
                    Lucide::Check
                } else {
                    Lucide::Square
                })
                .label(if checked { "Reviewed" } else { "Mark reviewed" })
                .disabled(revision.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(revision) = &revision {
                        store.update(cx, |s, cx| s.set_reviewed(revision.clone(), !checked, cx));
                    }
                })
                .smooth_hover(ButtonLook::Ghost, &review_hover, cx),
        )
        .child(
            Button::new(open_id)
                .small()
                .cursor_pointer()
                .icon(Lucide::ExternalLink)
                .accessibility_label("Open file")
                .tooltip("Open file")
                .on_click(move |_, _, cx| open(&request, None, cx))
                .smooth_hover(ButtonLook::Ghost, &open_hover, cx),
        )
}

fn open(request: &DiffRequest, position: Option<Position>, cx: &mut App) {
    AppState::get(cx)
        .documents
        .clone()
        .update(cx, |documents, cx| {
            documents.request(
                OpenFile {
                    target: request.target.clone(),
                    path: request.path.clone().into(),
                    position: position.map(Into::into),
                    preview: false,
                    placement: Default::default(),
                },
                cx,
            )
        });
}

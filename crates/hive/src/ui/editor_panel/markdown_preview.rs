//! A Markdown file rendered from its editor buffer, so Preview shows unsaved edits.
//!
//! The renderer would hand a clicked link of any scheme to the system and resolve images as
//! URIs only; both go through `files::markdown::destination` instead. A web link opens in the
//! browser, a link to a file of the worktree opens it in Hive, anything else does nothing.
//! Images come from the web or, on a local worktree, from its files; an SSH worktree's files
//! are not fetched for the preview.
use super::*;
use crate::app::AppState;
use crate::state::documents::Documents;
use gpui_kit::component::text::TextView;
use hive_core::files::markdown::{self, Destination};
use hive_core::projects::Target;
use std::path::Path;

const PADDING_X: Pixels = px(24.);
const PADDING_Y: Pixels = px(16.);

pub(super) fn render(document: &Entity<Document>, cx: &App) -> impl IntoElement {
    let doc = document.read(cx);
    let text = SharedString::from(doc.editor.read(cx).text().to_string());
    let (link_target, link_document) = (doc.target.clone(), doc.path.clone());
    let image_root = doc.target.host.is_local().then(|| doc.target.path.clone());
    let image_document = doc.path.clone();
    let view = TextView::markdown(("markdown-preview", document.entity_id()), text)
        .scrollable(true)
        .selectable(true)
        .image_source(move |uri| image(uri, image_root.as_deref(), &image_document))
        .on_link_click(move |link, _, _, cx| follow(link, &link_target, &link_document, cx))
        .size_full()
        // On the view, not around it: its scrollbar overlays the view's padding box, so the
        // track lands in this margin instead of over code blocks and text.
        .px(PADDING_X);
    div()
        .id("markdown-preview")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .py(PADDING_Y)
        .child(view)
}

/// `root` is the worktree on this machine, `None` for one on another host.
fn image(uri: &SharedUri, root: Option<&Path>, document: &Path) -> ImageSource {
    match (markdown::destination(uri, document), root) {
        (Destination::Worktree(relative), Some(root)) => root.join(relative).into(),
        // A web image loads over HTTP; anything else stays a URI GPUI's loader cannot fetch,
        // so it shows as missing rather than reading a file outside the worktree.
        _ => uri.clone().into(),
    }
}

fn follow(link: &SharedString, target: &Target, document: &Path, cx: &mut App) {
    match markdown::destination(link, document) {
        Destination::Web => cx.open_url(link.trim()),
        Destination::Worktree(path) => {
            let request = OpenFile {
                target: target.clone(),
                path,
                position: None,
                preview: false,
                placement: Default::default(),
            };
            let documents: Entity<Documents> = AppState::get(cx).documents.clone();
            documents.update(cx, |documents, cx| documents.request(request, cx));
        }
        Destination::Unsupported => {}
    }
}

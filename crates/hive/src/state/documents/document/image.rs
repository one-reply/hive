use super::*;
use hive_core::files::images::{self, Format};

const SVG_RENDER_DELAY: Duration = Duration::from_millis(80);

/// Whether a file that has a rendered form (an SVG, Markdown) shows it or its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewMode {
    Preview,
    Code,
}

pub(crate) enum Content {
    Text,
    Raster(ImagePreview),
    Svg {
        mode: PreviewMode,
        preview: ImagePreview,
        source_error: Option<String>,
    },
    /// A text document rendered from the editor's buffer, so the preview shows unsaved edits.
    Markdown {
        mode: PreviewMode,
    },
}

impl Content {
    pub fn new(path: &std::path::Path, recovered: bool) -> Self {
        // A recovered draft opens on its source, where the unsaved edits are.
        let mode = if recovered {
            PreviewMode::Code
        } else {
            PreviewMode::Preview
        };
        if files::markdown::is_markdown(path) {
            return Self::Markdown { mode };
        }
        match images::format(path) {
            Some(Format::Svg) => Self::Svg {
                mode,
                preview: ImagePreview::default(),
                source_error: None,
            },
            Some(Format::Raster(_)) if !recovered => Self::Raster(ImagePreview::default()),
            // A recovered text draft must remain editable even after an extension change.
            _ => Self::Text,
        }
    }

    pub fn preview(&self) -> Option<&ImagePreview> {
        match self {
            Self::Text | Self::Markdown { .. } => None,
            Self::Raster(preview) | Self::Svg { preview, .. } => Some(preview),
        }
    }

    fn preview_mut(&mut self) -> Option<&mut ImagePreview> {
        match self {
            Self::Text | Self::Markdown { .. } => None,
            Self::Raster(preview) | Self::Svg { preview, .. } => Some(preview),
        }
    }

    pub fn shows_image(&self) -> bool {
        matches!(
            self,
            Self::Raster(_)
                | Self::Svg {
                    mode: PreviewMode::Preview,
                    ..
                }
        )
    }

    /// A Markdown file showing its rendered form.
    pub fn shows_markdown(&self) -> bool {
        matches!(
            self,
            Self::Markdown {
                mode: PreviewMode::Preview
            }
        )
    }

    /// The editor is hidden behind a rendered image or Markdown.
    pub fn shows_preview(&self) -> bool {
        self.shows_image() || self.shows_markdown()
    }

    /// The Preview / Code switch of a file that has both forms.
    pub fn preview_mode(&self) -> Option<PreviewMode> {
        match self {
            Self::Svg { mode, .. } | Self::Markdown { mode } => Some(*mode),
            Self::Text | Self::Raster(_) => None,
        }
    }

    pub fn is_raster(&self) -> bool {
        matches!(self, Self::Raster(_))
    }
}

pub(crate) enum PreviewState {
    Loading,
    Ready {
        image: Arc<RenderImage>,
        omitted_resources: bool,
    },
    Failed(String),
}

impl PreviewState {
    fn release(self, cx: &mut App) {
        if let Self::Ready { image, .. } = self {
            // The current window is temporarily absent from App while its entities update.
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }
}

pub(crate) struct ImagePreview {
    pub state: PreviewState,
    disk: Option<Arc<[u8]>>,
    input: Option<Arc<[u8]>>,
    generation: u64,
    viewport: (u32, u32),
    task: Option<Task<()>>,
}

impl Default for ImagePreview {
    fn default() -> Self {
        Self {
            state: PreviewState::Loading,
            disk: None,
            input: None,
            generation: 0,
            viewport: (0, 0),
            task: None,
        }
    }
}

impl ImagePreview {
    fn grow_viewport(&mut self, viewport: (u32, u32)) -> bool {
        // Shared documents can appear in differently sized panels; never resize them back and forth.
        let viewport = (
            self.viewport.0.max(viewport.0),
            self.viewport.1.max(viewport.1),
        );
        let changed = self.viewport != viewport;
        self.viewport = viewport;
        changed
    }

    fn invalidate(&mut self) -> PreviewState {
        self.generation += 1;
        self.task = None;
        self.input = None;
        std::mem::replace(&mut self.state, PreviewState::Loading)
    }

    fn complete(
        &mut self,
        generation: u64,
        result: Result<(Arc<RenderImage>, bool), String>,
    ) -> Option<PreviewState> {
        if self.generation != generation {
            return None;
        }
        let state = match result {
            Ok((image, omitted_resources)) => PreviewState::Ready {
                image,
                omitted_resources,
            },
            Err(error) => {
                tracing::warn!(%error, "image preview failed");
                PreviewState::Failed(error)
            }
        };
        Some(std::mem::replace(&mut self.state, state))
    }
}

impl Document {
    pub fn resize_image(&mut self, size: Size<Pixels>, scale: f32, cx: &mut Context<Self>) {
        let Content::Svg {
            mode: PreviewMode::Preview,
            preview,
            ..
        } = &mut self.content
        else {
            return;
        };
        if self.path_busy || !preview.grow_viewport(device_viewport(size, scale)) {
            return;
        }
        if let Some(source) = preview.input.clone() {
            // A larger rendering of the same SVG can replace the visible frame without a loading flash.
            preview.generation += 1;
            preview.render(self.path.clone(), Format::Svg, source, cx);
        } else {
            self.render_image(cx);
        }
    }

    pub fn set_preview_mode(
        &mut self,
        mode: PreviewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let svg = matches!(self.content, Content::Svg { .. });
        let (Content::Svg { mode: current, .. } | Content::Markdown { mode: current }) =
            &mut self.content
        else {
            return;
        };
        if *current == mode || (mode == PreviewMode::Code && self.base.is_none()) {
            return;
        }
        *current = mode;
        if mode == PreviewMode::Code {
            self.editor.read(cx).focus_handle(cx).focus(window, cx);
        } else if svg {
            self.render_image(cx);
        }
        cx.notify();
    }

    pub(super) fn invalidate_image(&mut self, cx: &mut App) {
        if let Some(preview) = self.content.preview_mut() {
            preview.invalidate().release(cx);
        }
    }

    pub(super) fn refresh_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        let (target, path) = (self.target.clone(), self.path.clone());
        let previous = self
            .content
            .preview()
            .and_then(|preview| preview.disk.clone());
        let svg = matches!(self.content, Content::Svg { .. });
        self._read = Some(cx.spawn_in(window, async move |this, cx| {
            let result =
                crate::state::file_io::run(cx.background_executor().clone(), move |cancellation| {
                    let bytes = files::Access::new(&target.host, cancellation).image_snapshot(
                        &target.path,
                        &path,
                        previous,
                    )?;
                    let source = svg.then(|| Snapshot::parse(&path, &bytes));
                    Ok::<_, files::FileError>((bytes, source))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok((bytes, source)) => {
                        this.missing = false;
                        if matches!(this.error, Some(DocumentError::Read(_))) {
                            this.error = None;
                            cx.notify();
                        }
                        if let Some(source) = source {
                            match source {
                                Ok(snapshot) => {
                                    if let Content::Svg { source_error, .. } = &mut this.content
                                        && source_error.take().is_some()
                                    {
                                        cx.notify();
                                    }
                                    this.accept_snapshot(snapshot, window, cx);
                                }
                                Err(error) => {
                                    let message = error.to_string();
                                    if let Content::Svg { source_error, .. } = &mut this.content
                                        && source_error.as_ref() != Some(&message)
                                    {
                                        tracing::warn!(%error, "SVG source is not editable");
                                        *source_error = Some(message);
                                        cx.notify();
                                    }
                                    if !this.dirty {
                                        this.base = None;
                                    }
                                }
                            }
                        }
                        if let Some(preview) = this.content.preview_mut() {
                            preview.disk = Some(bytes);
                        }
                        this.render_image(cx);
                    }
                    Err(error) => {
                        this.read_failed(error, cx);
                        if !this.dirty {
                            this.invalidate_image(cx);
                            if let Some(preview) = this.content.preview_mut() {
                                preview.disk = None;
                                preview.state =
                                    PreviewState::Failed("Image is unavailable on disk".into());
                            }
                            cx.notify();
                        }
                    }
                }
            });
        }));
    }

    pub(super) fn render_image(&mut self, cx: &mut Context<Self>) {
        if !self.content.shows_image() || self.path_busy {
            return;
        }
        let Some(format) = images::format(&self.path) else {
            return;
        };
        let source = if format == Format::Svg && self.base.is_some() {
            Some(Arc::<[u8]>::from(self.text(cx).into_bytes()))
        } else {
            self.content.preview().and_then(|p| p.disk.clone())
        };
        let Some(source) = source else {
            return;
        };
        let Some(preview) = self.content.preview_mut() else {
            return;
        };
        let viewport = preview.viewport;
        if format == Format::Svg && (viewport.0 == 0 || viewport.1 == 0) {
            return;
        }
        if preview.input.as_ref() == Some(&source) {
            return;
        }
        preview.invalidate().release(cx);
        preview.input = Some(source.clone());
        preview.render(self.path.clone(), format, source, cx);
        cx.notify();
    }
}

impl ImagePreview {
    fn render(
        &mut self,
        path: PathBuf,
        format: Format,
        source: Arc<[u8]>,
        cx: &mut Context<Document>,
    ) {
        let viewport = self.viewport;
        let generation = self.generation;
        self.task = Some(cx.spawn(async move |this, cx| {
            if format == Format::Svg {
                cx.background_executor().timer(SVG_RENDER_DELAY).await;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let decoded = images::decode(&path, format, &source, viewport)
                        .map_err(|e| e.to_string())?;
                    let omitted_resources = decoded.omitted_resources();
                    let image = render_image(decoded);
                    Ok::<_, String>((image, omitted_resources))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(preview) = this.content.preview_mut() else {
                    return;
                };
                if let Some(previous) = preview.complete(generation, result) {
                    previous.release(cx);
                    cx.notify();
                }
            });
        }));
    }
}

pub(crate) fn render_image(decoded: images::Decoded) -> Arc<RenderImage> {
    let (width, height) = decoded.dimensions();
    let mut pixels = decoded.into_pixels();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = ::image::RgbaImage::from_raw(width, height, pixels)
        .expect("decoded image guarantees exactly width * height RGBA pixels");
    Arc::new(RenderImage::new(vec![::image::Frame::new(buffer)]))
}

fn device_viewport(size: Size<Pixels>, scale: f32) -> (u32, u32) {
    (
        ((f32::from(size.width) * scale).ceil() as u32).min(images::MAX_IMAGE_SIDE),
        ((f32::from(size.height) * scale).ceil() as u32).min(images::MAX_IMAGE_SIDE),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Content, Document, ImagePreview, OpenFile, PreviewMode, PreviewState, Store, Target,
        device_viewport,
    };
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, EmptyView, RenderImage, TestAppContext, WeakEntity, px, size};
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn svg_viewport_tracks_retina_pixels_and_fractional_bounds() {
        assert_eq!(device_viewport(size(px(100.25), px(40.)), 2.), (201, 80));
        assert_eq!(device_viewport(size(px(0.), px(0.)), 2.), (0, 0));
        assert_eq!(device_viewport(size(px(9000.), px(100.)), 2.), (8192, 200));
    }

    #[test]
    fn shared_svg_panels_do_not_restart_rendering_at_each_others_size() {
        let mut preview = ImagePreview::default();
        assert!(preview.grow_viewport((1000, 500)));
        assert!(preview.grow_viewport((500, 1000)));
        assert_eq!(preview.viewport, (1000, 1000));
        assert!(!preview.grow_viewport((1000, 500)));
        assert!(!preview.grow_viewport((500, 1000)));
        assert!(!preview.grow_viewport((0, 0)));
        assert!(preview.grow_viewport((1200, 1000)));
    }

    #[test]
    fn new_images_preview_but_recovered_svg_stays_in_code() {
        assert!(Content::new(Path::new("a.PNG"), false).shows_image());
        assert!(Content::new(Path::new("a.svg"), false).shows_image());
        assert!(matches!(
            Content::new(Path::new("a.svg"), true),
            Content::Svg {
                mode: PreviewMode::Code,
                ..
            }
        ));
        assert!(matches!(
            Content::new(Path::new("renamed.png"), true),
            Content::Text
        ));
        assert!(matches!(
            Content::new(Path::new("a.rs"), false),
            Content::Text
        ));
    }

    #[test]
    fn markdown_opens_rendered_but_a_recovered_draft_opens_on_its_source() {
        let readme = Content::new(Path::new("README.MD"), false);
        assert!(readme.shows_markdown() && readme.shows_preview() && !readme.shows_image());
        assert_eq!(readme.preview_mode(), Some(PreviewMode::Preview));
        assert!(
            readme.preview().is_none(),
            "rendered from the buffer, not decoded"
        );
        let recovered = Content::new(Path::new("docs/guide.markdown"), true);
        assert_eq!(recovered.preview_mode(), Some(PreviewMode::Code));
        assert!(!recovered.shows_preview());
        assert_eq!(Content::new(Path::new("a.rs"), false).preview_mode(), None);
        assert_eq!(Content::new(Path::new("a.png"), false).preview_mode(), None);
    }

    #[test]
    fn edits_moves_and_deletion_invalidate_old_render_results() {
        let mut preview = ImagePreview::default();
        let original = preview.generation;
        preview.input = Some(Arc::from(&b"original SVG"[..]));
        preview.invalidate();
        assert!(preview.input.is_none());
        assert!(
            preview
                .complete(original, Err("stale failure".into()))
                .is_none()
        );
        assert!(matches!(preview.state, PreviewState::Loading));
        assert!(
            preview
                .complete(preview.generation, Err("current failure".into()))
                .is_some()
        );
        assert!(
            matches!(&preview.state, PreviewState::Failed(error) if error == "current failure")
        );
    }

    #[test]
    fn invalidation_releases_the_previous_rendered_image() {
        let mut preview = ImagePreview::default();
        let image = Arc::new(RenderImage::new(vec![::image::Frame::new(
            ::image::RgbaImage::new(1, 1),
        )]));
        let weak = Arc::downgrade(&image);
        assert!(matches!(
            preview.complete(preview.generation, Ok((image, false))),
            Some(PreviewState::Loading)
        ));
        drop(preview.invalidate());
        assert!(weak.upgrade().is_none());
    }

    fn image_document<'a>(
        root: &Path,
        path: &str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<Document>, &'a mut gpui::VisualTestContext) {
        cx.update(gpui::init);
        let (_, cx) = cx.add_window_view(|_, _| EmptyView);
        let document = cx.update(|window, cx| {
            let store = cx.new(Store::with_held_recovery);
            let request = OpenFile {
                target: Target {
                    host: hive_core::host::Host::Local,
                    project: root.into(),
                    path: root.into(),
                },
                path: path.into(),
                position: None,
                preview: false,
                placement: Default::default(),
            };
            cx.new(|cx| {
                Document::isolated_for_test(request, store, WeakEntity::new_invalid(), window, cx)
            })
        });
        (document, cx)
    }

    #[gpui::test]
    fn zoom_keeps_the_svg_visible_until_the_sharper_frame_arrives(cx: &mut TestAppContext) {
        let (document, cx) = image_document(Path::new("/unused"), "image.svg", cx);
        let viewport = size(px(100.), px(100.));
        cx.update(|window, cx| {
            document.update(cx, |d, cx| {
                let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"/>"#;
                d.install(super::Snapshot::parse(&d.path, svg).unwrap(), window, cx);
                d.resize_image(viewport, 1., cx);
            });
        });
        let settle = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.executor().advance_clock(super::SVG_RENDER_DELAY);
            cx.run_until_parked();
        };
        let frame = |cx: &gpui::VisualTestContext| {
            cx.read(|cx| {
                let preview = document.read(cx).content.preview().unwrap();
                let PreviewState::Ready { image, .. } = &preview.state else {
                    panic!("expected a visible SVG");
                };
                (image.clone(), preview.input.clone().unwrap())
            })
        };
        settle(cx);
        let (original, source) = frame(cx);
        assert_eq!(u32::from(original.size(0).width), 100);
        for scale in [2., 3., 1.] {
            document.update(cx, |d, cx| d.resize_image(viewport, scale, cx));
            let (current, input) = frame(cx);
            assert!(Arc::ptr_eq(&current, &original));
            assert!(Arc::ptr_eq(&input, &source));
        }
        settle(cx);
        assert_eq!(Arc::strong_count(&original), 1);
        assert_eq!(u32::from(frame(cx).0.size(0).width), 300);
    }

    #[gpui::test]
    fn polling_a_raster_shares_unchanged_source_bytes_and_releases_replaced_ones(
        cx: &mut TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!("hive-raster-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("image.bmp");
        ::image::RgbImage::new(1024, 1024).save(&path).unwrap();
        let (document, cx) = image_document(&root, "image.bmp", cx);
        let refresh = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| document.update(cx, |d, cx| d.refresh(window, cx)));
            cx.run_until_parked();
        };
        let source = |cx: &gpui::VisualTestContext| {
            cx.read(|cx| {
                let preview = document.read(cx).content.preview().unwrap();
                assert!(matches!(preview.state, PreviewState::Ready { .. }));
                let disk = preview.disk.as_ref().unwrap();
                let input = preview.input.as_ref().unwrap();
                assert!(
                    Arc::ptr_eq(disk, input),
                    "retained two copies of {} encoded bytes",
                    disk.len()
                );
                Arc::downgrade(disk)
            })
        };
        refresh(cx);
        let first = source(cx);
        refresh(cx);
        assert!(first.ptr_eq(&source(cx)));
        ::image::RgbImage::new(32, 32).save(&path).unwrap();
        refresh(cx);
        let second = source(cx);
        assert!(first.upgrade().is_none());
        std::fs::remove_file(&path).unwrap();
        refresh(cx);
        assert!(second.upgrade().is_none());
        std::fs::remove_dir(root).unwrap();
    }
}

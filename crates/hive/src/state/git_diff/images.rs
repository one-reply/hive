//! Decoded GPUI image frames attached to visible diff blocks, with explicit atlas cleanup.
use crate::state::{documents::render_image, git::DiffRequest};
use gpui_kit::{App, RenderImage};
use hive_core::{
    files::images::Format,
    git::diff::{self, FileDiff, ImageSide},
};
use std::sync::Arc;

/// Target device-pixel bounds for SVG previews inside a diff block.
const SVG_DIFF_VIEWPORT: (u32, u32) = (1280, 560);

pub(crate) struct RenderedImageSide {
    pub image: Arc<RenderImage>,
    pub format: Format,
    pub dimensions: (u32, u32),
    pub byte_len: usize,
    pub omitted_resources: bool,
}

impl RenderedImageSide {
    fn from_core(side: ImageSide) -> Self {
        let format = side.format();
        let dimensions = side.dimensions();
        let byte_len = side.byte_len();
        let omitted_resources = side.omitted_resources();
        Self {
            image: render_image(side.into_decoded()),
            format,
            dimensions,
            byte_len,
            omitted_resources,
        }
    }

    fn pixel_bytes(&self) -> usize {
        (self.dimensions.0 as usize)
            .saturating_mul(self.dimensions.1 as usize)
            .saturating_mul(4)
    }
}

pub(crate) struct RenderedImageDiff {
    pub original: Option<Result<RenderedImageSide, String>>,
    pub modified: Option<Result<RenderedImageSide, String>>,
    pub identical: bool,
}

impl RenderedImageDiff {
    pub(super) fn read(request: &DiffRequest, patch: &FileDiff) -> Option<Arc<Self>> {
        let target = &request.target;
        let images = diff::read_images(
            &target.host,
            &target.path,
            &request.path,
            &request.source,
            request.old_path.as_deref(),
            patch,
            SVG_DIFF_VIEWPORT,
        )?;
        let identical = images.is_identical();
        let (original, modified) = images.into_sides();
        Some(Arc::new(Self {
            original: original.map(|side| side.map(RenderedImageSide::from_core)),
            modified: modified.map(|side| side.map(RenderedImageSide::from_core)),
            identical,
        }))
    }

    pub(super) fn pixel_bytes(&self) -> usize {
        let side_bytes = |side: &Option<Result<RenderedImageSide, String>>| {
            side.as_ref()
                .and_then(|res| res.as_ref().ok())
                .map_or(0, RenderedImageSide::pixel_bytes)
        };
        side_bytes(&self.original).saturating_add(side_bytes(&self.modified))
    }

    pub(super) fn drop_textures(images: Option<Arc<Self>>, cx: &mut App) {
        let Some(images) = images else {
            return;
        };
        let mut textures = Vec::with_capacity(2);
        for side in [&images.original, &images.modified] {
            if let Some(Ok(rendered)) = side {
                textures.push(rendered.image.clone());
            }
        }
        drop(images);
        if !textures.is_empty() {
            // The active window is temporarily absent from App while entities update.
            cx.defer(move |cx| {
                for image in textures {
                    cx.drop_image(image, None);
                }
            });
        }
    }
}

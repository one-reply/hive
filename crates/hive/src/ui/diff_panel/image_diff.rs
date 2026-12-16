//! Visual comparison cards for raster and SVG images inside `Files changed`.
use crate::state::git_diff::{RenderedImageDiff, RenderedImageSide};
use gpui_kit::component::{
    ActiveTheme as _,
    diff::{DiffFile, DiffFileStatus, DiffMode},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::files::images::Format;

const CHECKER_SIZE: f32 = 16.;
const MIN_FRAME_HEIGHT: f32 = 112.;
const MAX_FRAME_HEIGHT: f32 = 280.;
const FRAME_PADDING: f32 = 24.;
const SVG_DEVICE_SCALE: f32 = 2.;
const CARD_BORDER_OPACITY: f32 = 0.35;
const HEADER_BG_OPACITY: f32 = 0.25;

#[derive(Clone, Copy)]
enum Tone {
    Before,
    After,
    Added,
    Deleted,
    Neutral,
}

impl Tone {
    fn accent(self, cx: &App) -> Hsla {
        match self {
            Self::Before | Self::Deleted => cx.theme().red,
            Self::After | Self::Added => cx.theme().green,
            Self::Neutral => cx.theme().muted_foreground,
        }
    }

    fn border(self, cx: &App) -> Hsla {
        match self {
            Self::Before | Self::Deleted => cx.theme().red.opacity(CARD_BORDER_OPACITY),
            Self::After | Self::Added => cx.theme().green.opacity(CARD_BORDER_OPACITY),
            Self::Neutral => cx.theme().border,
        }
    }
}

pub(super) fn render(
    file: &DiffFile,
    display_path: &str,
    images: &RenderedImageDiff,
    has_hunks: bool,
    mode: DiffMode,
    cx: &App,
) -> Div {
    let key = file.path().clone();
    let content = if images.identical {
        let side = images.modified.as_ref().or(images.original.as_ref());
        if let Some(side) = side {
            let label = identical_caption(
                file.status(),
                file.original_path().map(SharedString::as_str),
                file.extended_headers(),
            );
            render_card(
                ElementId::NamedInteger(key, 0),
                display_path,
                label,
                Tone::Neutral,
                side,
                side_height(side),
                cx,
            )
            .into_any_element()
        } else {
            div().into_any_element()
        }
    } else {
        match (&images.original, &images.modified) {
            (Some(original), Some(modified)) => {
                let before_height = side_height(original);
                let after_height = side_height(modified);
                if mode == DiffMode::Split {
                    let shared = before_height.max(after_height);
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .items_start()
                        .child(
                            render_card(
                                ElementId::NamedInteger(key.clone(), 0),
                                display_path,
                                "− Before".into(),
                                Tone::Before,
                                original,
                                shared,
                                cx,
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .child(
                            render_card(
                                ElementId::NamedInteger(key, 1),
                                display_path,
                                "+ After".into(),
                                Tone::After,
                                modified,
                                shared,
                                cx,
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .into_any_element()
                } else {
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .child(render_card(
                            ElementId::NamedInteger(key.clone(), 0),
                            display_path,
                            "− Before".into(),
                            Tone::Before,
                            original,
                            before_height,
                            cx,
                        ))
                        .child(render_card(
                            ElementId::NamedInteger(key, 1),
                            display_path,
                            "+ After".into(),
                            Tone::After,
                            modified,
                            after_height,
                            cx,
                        ))
                        .into_any_element()
                }
            }
            (None, Some(modified)) => render_card(
                ElementId::NamedInteger(key, 1),
                display_path,
                "+ Added".into(),
                Tone::Added,
                modified,
                side_height(modified),
                cx,
            )
            .into_any_element(),
            (Some(original), None) => render_card(
                ElementId::NamedInteger(key, 0),
                display_path,
                "− Deleted".into(),
                Tone::Deleted,
                original,
                side_height(original),
                cx,
            )
            .into_any_element(),
            (None, None) => div().into_any_element(),
        }
    };

    v_flex()
        .w_full()
        .min_w_0()
        .p_3()
        .when(has_hunks, |wrap| {
            wrap.border_b_1().border_color(cx.theme().border)
        })
        .child(content)
}

fn render_card(
    image_id: ElementId,
    display_path: &str,
    title: String,
    tone: Tone,
    side: &Result<RenderedImageSide, String>,
    height: f32,
    cx: &App,
) -> Div {
    let meta = side
        .as_ref()
        .ok()
        .map(|s| side_metadata(s.format, s.dimensions, s.byte_len));
    let header = h_flex()
        .w_full()
        .min_w_0()
        .justify_between()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(HEADER_BG_OPACITY))
        .text_xs()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone.accent(cx))
                .child(title.clone()),
        )
        .when_some(meta, |bar, meta| {
            bar.child(
                div()
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground)
                    .child(meta),
            )
        });

    let card = v_flex()
        .w_full()
        .min_w_0()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(tone.border(cx))
        .overflow_hidden()
        .child(header);

    match side {
        Ok(rendered) => {
            let (width, img_height) = logical_dimensions(rendered.format, rendered.dimensions);
            let label = SharedString::from(format!("{title} image preview for {display_path}"));
            card.child(
                div()
                    .relative()
                    .w_full()
                    .h(px(height))
                    .p_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(checkerboard(cx))
                    .child(
                        img(rendered.image.clone())
                            .id(image_id)
                            .role(Role::Image)
                            .aria_label(label)
                            .w(px(width))
                            .h(px(img_height))
                            .max_w_full()
                            .max_h_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .when(rendered.omitted_resources, |card| {
                card.child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_1()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Some SVG resources were omitted: external references, nested SVGs, or image limits."),
                )
            })
        }
        Err(error) => card.child(
            div()
                .w_full()
                .min_h(px(MIN_FRAME_HEIGHT))
                .p_3()
                .flex()
                .items_center()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(error.clone()),
        ),
    }
}

fn checkerboard(cx: &App) -> impl IntoElement {
    let background = cx.theme().background;
    let checker = cx.theme().muted;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_layer(bounds, |window| {
                window.paint_quad(fill(bounds, background));
                for (x, y) in checker_cells(bounds.size.width.into(), bounds.size.height.into()) {
                    let origin = bounds.origin + point(px(x), px(y));
                    let tile = Bounds::new(origin, size(px(CHECKER_SIZE), px(CHECKER_SIZE)))
                        .intersect(&bounds);
                    window.paint_quad(fill(tile, checker));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn side_height(side: &Result<RenderedImageSide, String>) -> f32 {
    match side {
        Ok(rendered) => frame_height(rendered.format, rendered.dimensions),
        Err(_) => MIN_FRAME_HEIGHT,
    }
}

fn logical_dimensions(format: Format, dimensions: (u32, u32)) -> (f32, f32) {
    match format {
        Format::Svg => (
            (dimensions.0 as f32 / SVG_DEVICE_SCALE).max(1.),
            (dimensions.1 as f32 / SVG_DEVICE_SCALE).max(1.),
        ),
        Format::Raster(_) => (dimensions.0.max(1) as f32, dimensions.1.max(1) as f32),
    }
}

fn frame_height(format: Format, dimensions: (u32, u32)) -> f32 {
    (logical_dimensions(format, dimensions).1 + FRAME_PADDING)
        .clamp(MIN_FRAME_HEIGHT, MAX_FRAME_HEIGHT)
}

fn format_bytes(bytes: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = 1024 * 1024;
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    }
}

fn side_metadata(format: Format, dimensions: (u32, u32), byte_len: usize) -> String {
    let size = format_bytes(byte_len);
    match format {
        Format::Svg => format!("SVG · {size}"),
        Format::Raster(_) => format!("{} × {} · {size}", dimensions.0, dimensions.1),
    }
}

fn identical_caption(
    status: DiffFileStatus,
    original_path: Option<&str>,
    headers: &[SharedString],
) -> String {
    match status {
        DiffFileStatus::Renamed => match original_path {
            Some(old) => format!("Renamed from {old}"),
            None => "Renamed".into(),
        },
        DiffFileStatus::Copied => match original_path {
            Some(old) => format!("Copied from {old}"),
            None => "Copied".into(),
        },
        _ => {
            let old_mode = headers
                .iter()
                .find_map(|line| line.strip_prefix("old mode "));
            let new_mode = headers
                .iter()
                .find_map(|line| line.strip_prefix("new mode "));
            if let Some((old, new)) = old_mode.zip(new_mode) {
                format!("Mode {old} → {new}")
            } else {
                "Image unchanged".into()
            }
        }
    }
}

fn checker_cells(width: f32, height: f32) -> impl Iterator<Item = (f32, f32)> {
    let columns = (width / CHECKER_SIZE).ceil() as usize;
    let rows = (height / CHECKER_SIZE).ceil() as usize;
    (0..rows).flat_map(move |row| {
        (0..columns)
            .filter(move |column| (column + row) % 2 == 0)
            .map(move |column| (column as f32 * CHECKER_SIZE, row as f32 * CHECKER_SIZE))
    })
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_FRAME_HEIGHT, MIN_FRAME_HEIGHT, checker_cells, format_bytes, frame_height,
        identical_caption, side_metadata,
    };
    use gpui_kit::SharedString;
    use gpui_kit::component::diff::DiffFileStatus;
    use hive_core::files::images::Format;

    #[test]
    fn metadata_reports_raster_dimensions_and_omits_synthetic_svg_pixel_sizes() {
        let png = Format::Raster(::image::ImageFormat::Png);
        assert_eq!(side_metadata(png, (512, 256), 920), "512 × 256 · 920 B");
        assert_eq!(
            side_metadata(png, (1920, 1080), 24_883),
            "1920 × 1080 · 24.3 KiB"
        );
        assert_eq!(
            side_metadata(Format::Svg, (1280, 560), 2 * 1024 * 1024),
            "SVG · 2.0 MiB"
        );
        assert_eq!(format_bytes(1024), "1.0 KiB");
    }

    #[test]
    fn frame_heights_keep_small_icons_compact_and_cap_tall_screenshots() {
        let png = Format::Raster(::image::ImageFormat::Png);
        assert_eq!(frame_height(png, (24, 24)), MIN_FRAME_HEIGHT);
        assert_eq!(frame_height(png, (200, 160)), 184.);
        assert_eq!(frame_height(png, (2000, 1600)), MAX_FRAME_HEIGHT);
        // SVG dimensions are 2x device pixels.
        assert_eq!(frame_height(Format::Svg, (400, 400)), 224.);
    }

    #[test]
    fn identical_captions_explain_renames_copies_and_mode_changes() {
        assert_eq!(
            identical_caption(DiffFileStatus::Renamed, Some("old/icon.png"), &[]),
            "Renamed from old/icon.png"
        );
        assert_eq!(
            identical_caption(DiffFileStatus::Copied, Some("base.png"), &[]),
            "Copied from base.png"
        );
        assert_eq!(
            identical_caption(
                DiffFileStatus::Modified,
                Some("icon.png"),
                &[
                    SharedString::from("old mode 100644"),
                    SharedString::from("new mode 100755")
                ]
            ),
            "Mode 100644 → 100755"
        );
    }

    #[test]
    fn checkerboard_alternates_cells_and_handles_empty_bounds() {
        assert_eq!(
            checker_cells(33., 17.).collect::<Vec<_>>(),
            vec![(0., 0.), (32., 0.), (16., 16.)]
        );
        assert_eq!(checker_cells(0., 50.).count(), 0);
    }
}

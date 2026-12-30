use super::*;
use crate::state::documents::PreviewState;

const CHECKER_SIZE: f32 = 16.;
const MIN_SCALE: f32 = 0.1;
const MAX_SCALE: f32 = 8.;
const STEP: f32 = 1.25;
const SCROLL_PIXELS_PER_STEP: f32 = 50.;

pub(super) struct Zoom {
    scale: f32,
    viewport: Bounds<Pixels>,
    fitted: Size<Pixels>,
    offset: Point<Pixels>,
    drag: Option<Point<Pixels>>,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            scale: 1.,
            viewport: Bounds::default(),
            fitted: Size::default(),
            offset: Point::default(),
            drag: None,
        }
    }
}

impl Zoom {
    pub(super) fn scale(&self) -> f32 {
        self.scale
    }

    fn layout(&mut self, viewport: Bounds<Pixels>, image: Size<DevicePixels>) -> Bounds<Pixels> {
        self.viewport = viewport;
        self.fitted = ObjectFit::Contain.get_bounds(viewport, image).size;
        self.set_offset(self.offset);
        Bounds::centered_at(viewport.center() + self.offset, self.scaled_size())
    }

    fn scaled_size(&self) -> Size<Pixels> {
        self.fitted.map(|side| side * self.scale)
    }

    fn set_offset(&mut self, offset: Point<Pixels>) -> bool {
        let overflow = (self.scaled_size() - self.viewport.size).center();
        let limit = overflow.max(&Point::default());
        let next = offset.clamp(&-limit, &limit);
        let changed = next != self.offset;
        self.offset = next;
        changed
    }

    fn zoom_to(&mut self, scale: f32, anchor: Point<Pixels>) -> bool {
        let scale = scale.clamp(MIN_SCALE, MAX_SCALE);
        if scale == self.scale || !scale.is_finite() {
            return false;
        }
        // Keep the image point under the pointer still unless an edge reaches the pane.
        let relative = anchor - self.viewport.center();
        let offset = relative + (self.offset - relative) * (scale / self.scale);
        self.scale = scale;
        self.drag = None;
        self.set_offset(offset);
        true
    }

    fn drag_to(&mut self, position: Point<Pixels>) -> bool {
        let Some(previous) = self.drag else {
            return false;
        };
        self.drag = Some(position);
        self.set_offset(self.offset + (position - previous))
    }
}

pub(super) fn controls(zoom: &Zoom, window: &mut Window, cx: &mut Context<EditorPanel>) -> Div {
    let percent = format!("{:.0}%", zoom.scale * 100.);
    let mut button = |id: &'static str, label: &'static str, icon: Option<Lucide>, scale: f32| {
        let enabled = icon.is_none() || zoom.scale != scale.clamp(MIN_SCALE, MAX_SCALE);
        let hover = Hover::new(id, window, cx).enabled(enabled);
        let button = Button::new(id)
            .small()
            .cursor_pointer()
            .tooltip(label)
            .disabled(!enabled)
            .on_click(cx.listener(move |panel, _, window, cx| {
                panel.image_focus.focus(window, cx);
                let zoom = &mut panel.image_zoom;
                if zoom.zoom_to(scale, zoom.viewport.center()) {
                    cx.notify();
                }
            }));
        match icon {
            Some(icon) => button.icon(icon).accessibility_label(label),
            None => button
                .w_16()
                .label(percent.clone())
                .accessibility_label(format!("Image zoom {percent}. {label}")),
        }
        .smooth_hover(ButtonLook::Ghost, &hover, cx)
        .debug_selector(move || id.into())
    };
    h_flex()
        .flex_none()
        .child(button(
            "image-zoom-out",
            "Zoom out",
            Some(Lucide::Minus),
            zoom.scale / STEP,
        ))
        .child(button("image-fit", "Fit image to pane", None, 1.))
        .child(button(
            "image-zoom-in",
            "Zoom in",
            Some(Lucide::Plus),
            zoom.scale * STEP,
        ))
}

pub(super) fn render(state: &PreviewState, zoom: &Zoom, cx: &Context<EditorPanel>) -> AnyElement {
    match state {
        PreviewState::Loading => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(gpui_kit::component::spinner::Spinner::new())
            .into_any_element(),
        PreviewState::Failed(error) => div()
            .flex_1()
            .p_4()
            .text_color(cx.theme().danger)
            .child(error.clone())
            .into_any_element(),
        PreviewState::Ready {
            image,
            omitted_resources,
        } => {
            let background = cx.theme().background;
            let checker = cx.theme().muted;
            let image = image.clone();
            let dimensions = image.size(0);
            let surface = canvas(
                cx.processor(move |panel, bounds, _, _| {
                    panel.image_zoom.layout(bounds, dimensions)
                }),
                move |bounds, destination, window, _| {
                    window.paint_layer(bounds, |window| {
                        window.paint_quad(fill(bounds, background));
                        for (x, y) in
                            checker_cells(bounds.size.width.into(), bounds.size.height.into())
                        {
                            let origin = bounds.origin + point(px(x), px(y));
                            let tile =
                                Bounds::new(origin, size(px(CHECKER_SIZE), px(CHECKER_SIZE)))
                                    .intersect(&bounds);
                            window.paint_quad(fill(tile, checker));
                        }
                    });
                    // Clip via the parent mask. Cropping the texture would round to whole source pixels.
                    if let Err(error) = window.paint_image(
                        destination,
                        destination,
                        Default::default(),
                        image,
                        0,
                        false,
                    ) {
                        tracing::warn!(%error, "could not paint image preview");
                    }
                },
            );
            v_flex()
                .flex_1().min_h_0().min_w_0()
                .when(*omitted_resources, |view| view.child(div().p_2().text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Some SVG resources were omitted: external references, nested SVGs, or image limits.")))
                .child(viewport(zoom, cx).child(surface.absolute().inset_0()))
                .into_any_element()
        }
    }
}

fn viewport(zoom: &Zoom, cx: &Context<EditorPanel>) -> Stateful<Div> {
    div()
        .id("file-image")
        .role(Role::Image)
        .aria_label("Image preview")
        .debug_selector(|| "file-image".into())
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .on_pinch(cx.listener(|panel, event: &PinchEvent, _, cx| {
            let zoom = &mut panel.image_zoom;
            if zoom.zoom_to(zoom.scale * (1. + event.delta), event.position) {
                cx.notify();
            }
            cx.stop_propagation();
        }))
        .on_scroll(cx.listener(|panel, event: &ScrollEvent, _, cx| {
            let zoom = &mut panel.image_zoom;
            let changed = match event.delta {
                ScrollDelta::Pixels(delta) if !event.modifiers.platform => {
                    zoom.set_offset(zoom.offset + delta)
                }
                delta => {
                    let steps = delta.pixel_delta(px(SCROLL_PIXELS_PER_STEP)).y
                        / px(SCROLL_PIXELS_PER_STEP);
                    zoom.zoom_to(zoom.scale * STEP.powf(steps), event.position)
                }
            };
            if changed {
                cx.notify();
            }
            cx.stop_propagation();
        }))
        .when(zoom.scale > 1., |view| {
            view.cursor_grab()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|panel, event: &MouseDownEvent, _, _| {
                        panel.image_zoom.drag = Some(event.position);
                    }),
                )
                .on_mouse_move(cx.listener(|panel, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() && panel.image_zoom.drag_to(event.position) {
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|panel, _, _, _| panel.image_zoom.drag = None),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|panel, _, _, _| panel.image_zoom.drag = None),
                )
        })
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
    use super::{MAX_SCALE, MIN_SCALE, Zoom, checker_cells};
    use gpui_kit::{Bounds, DevicePixels, Point, point, px, size};

    #[test]
    fn zoom_keeps_the_pointer_on_target_and_limits_panning_to_the_image() {
        let pane = Bounds::new(point(px(50.), px(20.)), size(px(400.), px(300.)));
        let image = size(DevicePixels(800), DevicePixels(400));
        let mut zoom = Zoom::default();
        let fitted = zoom.layout(pane, image);
        assert_eq!(
            fitted,
            Bounds::new(point(px(50.), px(70.)), size(px(400.), px(200.)))
        );

        let anchor = point(px(150.), px(145.));
        assert!(zoom.zoom_to(2., anchor));
        let enlarged = zoom.layout(pane, image);
        assert_eq!(anchor - enlarged.origin, (anchor - fitted.origin) * 2.);
        assert_eq!(enlarged.size, size(px(800.), px(400.)));
        assert!(!zoom.drag_to(anchor));
        zoom.drag = Some(anchor);
        assert!(zoom.drag_to(point(px(-500.), px(900.))));
        let edge = zoom.layout(pane, image);
        assert_eq!((edge.right(), edge.top()), (pane.right(), pane.top()));
        assert!(!zoom.drag_to(point(px(-600.), px(950.))));

        let tall = Bounds::new(pane.origin, size(px(200.), px(400.)));
        let resized = zoom.layout(tall, image);
        assert_eq!(resized.center().y, tall.center().y);
        assert_eq!(resized.right(), tall.right());
        assert!(zoom.zoom_to(1., anchor));
        assert_eq!(zoom.layout(pane, image), fitted);
    }

    #[test]
    fn zoom_is_bounded_and_small_images_stay_centered() {
        let mut zoom = Zoom::default();
        let pane = Bounds::new(Point::default(), size(px(320.), px(180.)));
        let pixel = size(DevicePixels(1), DevicePixels(1));
        zoom.layout(pane, pixel);
        assert!(zoom.zoom_to(100., pane.origin));
        assert_eq!(zoom.scale, MAX_SCALE);
        assert!(!zoom.zoom_to(100., pane.origin));
        assert!(zoom.zoom_to(0., pane.origin));
        assert_eq!(zoom.scale, MIN_SCALE);
        assert!(!zoom.zoom_to(f32::NAN, pane.origin));
        let small = zoom.layout(pane, pixel);
        assert_eq!(small.size, size(px(18.), px(18.)));
        assert_eq!(small.center(), pane.center());
        assert!(!zoom.set_offset(pane.center()));
    }

    #[test]
    fn checkerboard_alternates_and_covers_partial_cells() {
        assert_eq!(
            checker_cells(33., 17.).collect::<Vec<_>>(),
            vec![(0., 0.), (32., 0.), (16., 16.)]
        );
        assert_eq!(checker_cells(0., 100.).count(), 0);
        assert_eq!(checker_cells(100., 0.).count(), 0);
    }
}

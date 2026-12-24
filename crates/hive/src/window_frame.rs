//! Opening the main window where it last was, and noting where it is. The rules for a frame
//! that no longer fits any display live in `hive_core::state::workspace::WindowFrame`.

use gpui_kit::*;
use hive_core::state::workspace::{Rect, Screen, WindowFrame};

use crate::app::AppState;

/// The window's size before it has a saved one.
const DEFAULT_SIZE: Size<Pixels> = size(px(1200.), px(760.));

/// The display and bounds to open the main window with.
pub(crate) fn restored(cx: &App) -> (Option<DisplayId>, WindowBounds) {
    AppState::get(cx)
        .store
        .read(cx)
        .state
        .workspace
        .window
        .as_ref()
        .and_then(|frame| placed(frame, cx))
        .unwrap_or_else(|| (None, WindowBounds::centered(DEFAULT_SIZE, cx)))
}

fn placed(frame: &WindowFrame, cx: &App) -> Option<(Option<DisplayId>, WindowBounds)> {
    let mut displays = cx.displays();
    let primary = cx.primary_display();
    // A sleeping screen leaves the list empty while the primary display still answers, and an
    // app that relaunches then, after an update, has to keep its place.
    if displays.is_empty() {
        displays.extend(primary.clone());
    }
    let primary = primary.map(|display| display.id());
    displays.sort_by_key(|display| Some(display.id()) != primary);
    let ids: Vec<Option<String>> = displays.iter().map(|d| identifier(d.as_ref())).collect();
    let screens: Vec<Screen> = displays
        .iter()
        .zip(&ids)
        .map(|(display, id)| {
            let usable = display.visible_bounds();
            Screen {
                id: id.as_deref(),
                usable: Rect {
                    x: usable.origin.x.as_f32(),
                    y: usable.origin.y.as_f32(),
                    width: usable.size.width.as_f32(),
                    height: usable.size.height.as_f32(),
                },
            }
        })
        .collect();
    let (index, rect) = frame.placement(&screens)?;
    let bounds = Bounds {
        origin: point(px(rect.x), px(rect.y)),
        size: size(px(rect.width), px(rect.height)),
    };
    let bounds = if frame.fullscreen {
        WindowBounds::Fullscreen(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    Some((Some(displays[index].id()), bounds))
}

fn identifier(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|uuid| uuid.to_string())
}

/// Notes where `window` is, for the next launch.
pub(crate) fn remember(window: &Window, cx: &mut App) {
    let (bounds, fullscreen) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) | WindowBounds::Maximized(bounds) => (bounds, false),
        WindowBounds::Fullscreen(bounds) => (bounds, true),
    };
    let frame = WindowFrame {
        x: bounds.origin.x.as_f32(),
        y: bounds.origin.y.as_f32(),
        width: bounds.size.width.as_f32(),
        height: bounds.size.height.as_f32(),
        fullscreen,
        display: window
            .display(cx)
            .and_then(|display| identifier(display.as_ref())),
    };
    AppState::get(cx)
        .store
        .clone()
        .update(cx, |store, _| store.set_window_frame(frame));
}

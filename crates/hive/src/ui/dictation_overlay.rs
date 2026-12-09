//! The bar at the bottom of the screen while dictation anywhere records, transcribes, and says
//! how it ended. It never takes the keyboard or a click, so the app being dictated into keeps
//! both and ⌘V lands there (wiki/gotchas/gpui-popup-window-outside-the-app.md).

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::state::dictation::{Availability, Phase};
use crate::state::global_dictation::{GlobalDictation, Outcome, Stage};

const WIDTH: Pixels = px(360.);
const HEIGHT: Pixels = px(44.);
/// Clear of the Dock and of the screen edge when the Dock hides.
const BOTTOM_MARGIN: Pixels = px(24.);
const RADIUS: Pixels = px(22.);

/// Opens the bar while a dictation is under way or its outcome shows, and closes it after.
pub(crate) fn init(global: &Entity<GlobalDictation>, cx: &mut App) -> Subscription {
    let mut open: Option<WindowHandle<Overlay>> = None;
    cx.observe(global, move |global, cx| {
        let shown = is_shown(global.read(cx));
        match (shown, open) {
            (true, None) => open = show(global, cx),
            (false, Some(window)) => {
                open = None;
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
            _ => {}
        }
    })
}

fn is_shown(global: &GlobalDictation) -> bool {
    global.stage() != Stage::Rest || global.notice().is_some()
}

/// Centered at the bottom of the area of `screen` that the menu bar and the Dock leave.
fn placement(screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let origin = point(
        screen.center().x - WIDTH.half(),
        screen.bottom() - BOTTOM_MARGIN - HEIGHT,
    );
    Bounds::new(origin, size(WIDTH, HEIGHT))
}

fn show(global: Entity<GlobalDictation>, cx: &mut App) -> Option<WindowHandle<Overlay>> {
    let display = cx.primary_display()?;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(placement(display.visible_bounds()))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: Some(display.id()),
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    // Not `gpui_kit::open_window`: its `Root` paints an opaque background over the rounded bar.
    let opened = cx.open_window(options, |window, cx| {
        pass_through(window);
        cx.new(|cx| Overlay::new(global, cx))
    });
    opened
        .inspect_err(|error| tracing::error!(%error, "could not show the dictation bar"))
        .ok()
}

/// Lets clicks reach the app below, and keeps the panel on screen while Hive is not the active
/// app, which is all the time it is used: an `NSPanel` hides on deactivation by default.
fn pass_through(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let view: *mut objc2::runtime::AnyObject = handle.ns_view.as_ptr().cast();
    // SAFETY: GPUI keeps the view and its window alive while the window is open, and this
    // runs on the main thread while the window is being built.
    unsafe {
        let native: *mut objc2::runtime::AnyObject = objc2::msg_send![view, window];
        if native.is_null() {
            return;
        }
        let _: () = objc2::msg_send![native, setIgnoresMouseEvents: true];
        let _: () = objc2::msg_send![native, setHidesOnDeactivate: false];
    }
}

pub(crate) struct Overlay {
    global: Entity<GlobalDictation>,
    _subscription: Subscription,
}

impl Overlay {
    fn new(global: Entity<GlobalDictation>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&global, |_, _, cx| cx.notify());
        Self {
            global,
            _subscription: subscription,
        }
    }
}

/// What the bar says about how a dictation ended.
fn outcome_text(outcome: &Outcome) -> SharedString {
    match outcome {
        Outcome::Pasted => "Pasted".into(),
        Outcome::Copied => "Copied to the clipboard".into(),
        Outcome::NothingHeard => "Nothing heard".into(),
        Outcome::Unavailable(Availability::Unconfigured | Availability::Ready) => {
            "Choose a model in Settings → Dictation".into()
        }
        Outcome::Unavailable(Availability::MissingKey(provider)) => {
            format!("{provider} has no API key").into()
        }
        Outcome::Unavailable(Availability::Unbundled) => {
            "Dictation records only in the Hive app".into()
        }
        Outcome::Blocked => "macOS does not let Hive use the microphone".into(),
        Outcome::Failed(message) => message.clone(),
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, success) = (theme.muted_foreground, theme.danger, theme.success);
        let bar = h_flex()
            .size_full()
            .px_4()
            .gap_3()
            .rounded(RADIUS)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm();
        let text = |text: SharedString| div().flex_1().min_w_0().truncate().child(text);
        let global = self.global.read(cx);
        if let Some(outcome) = global.notice() {
            let (icon, color) = match outcome {
                Outcome::Pasted | Outcome::Copied => (Lucide::Check, success),
                Outcome::NothingHeard => (Lucide::MicOff, muted),
                _ => (Lucide::CircleAlert, danger),
            };
            return bar
                .child(Icon::new(icon).small().text_color(color))
                .child(text(outcome_text(outcome)));
        }
        match global.dictation().read(cx).phase() {
            Phase::Recording {
                levels, elapsed, ..
            } => bar
                .child(Icon::new(Lucide::Mic).small().text_color(danger))
                .child(crate::ui::dictation::waveform(levels, danger))
                .child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(crate::ui::dictation::clock(*elapsed)),
                ),
            Phase::Transcribing => bar
                .child(Spinner::new().small())
                .child(text("Transcribing…".into()).text_color(muted)),
            _ => bar
                .child(Spinner::new().small())
                .child(text("Opening the microphone…".into()).text_color(muted)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BOTTOM_MARGIN, HEIGHT, WIDTH, placement};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_bar_sits_centered_above_the_bottom_of_the_visible_screen() {
        // A 1728 × 1117 screen whose menu bar takes the top 37 points and Dock the bottom 80.
        let visible = Bounds::new(point(px(0.), px(37.)), size(px(1728.), px(1000.)));
        let bar = placement(visible);
        assert_eq!(bar.size, size(WIDTH, HEIGHT));
        assert_eq!(bar.center().x, px(864.));
        assert_eq!(bar.bottom(), px(1037.) - BOTTOM_MARGIN);
    }
}

//! The bar at the bottom of the screen while dictation anywhere records, transcribes, and says
//! how it ended, with buttons to cancel, finish and retry. It never takes the keyboard, so the
//! field being dictated into keeps focus
//! (wiki/gotchas/gpui-popup-window-outside-the-app.md).

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::state::dictation::{Availability, Phase};
use crate::state::global_dictation::{GlobalDictation, Outcome, Stage};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

/// The bar itself; the window is larger by [`SHADOW`] on every side for its shadow.
const WIDTH: Pixels = px(380.);
const HEIGHT: Pixels = px(52.);
const SHADOW: Pixels = px(14.);
/// Clear of the Dock and of the screen edge when the Dock hides.
const BOTTOM_MARGIN: Pixels = px(16.);
const BUTTON_SIZE: Pixels = px(32.);
/// The recording dot and the soft ring around it.
const DOT_SIZE: Pixels = px(8.);
const RING_SIZE: Pixels = px(18.);
const RING_OPACITY: f32 = 0.22;
const BORDER_OPACITY: f32 = 0.6;
/// `NSWindowStyleMaskNonactivatingPanel` alone: borderless, and still never activates Hive.
const NONACTIVATING_PANEL: usize = 1 << 7;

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

/// The window: the bar centered at the bottom of the area of `screen` that the menu bar and
/// the Dock leave, and room for its shadow around it.
fn placement(screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let window = size(WIDTH + SHADOW * 2., HEIGHT + SHADOW * 2.);
    let origin = point(
        screen.center().x - window.width.half(),
        screen.bottom() - BOTTOM_MARGIN - HEIGHT - SHADOW,
    );
    Bounds::new(origin, window)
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
        stay_out_of_the_way(window);
        cx.new(|cx| Overlay::new(global, cx))
    });
    opened
        .inspect_err(|error| tracing::error!(%error, "could not show the dictation bar"))
        .ok()
}

/// Takes clicks without becoming the key window, so the keyboard stays with the app in
/// front, and keeps the panel on screen while Hive is not the active app, which is all the
/// time it is used: an `NSPanel` hides on deactivation by default.
fn stay_out_of_the_way(window: &Window) {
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
        let _: () = objc2::msg_send![native, setBecomesKeyOnlyIfNeeded: true];
        // GPUI makes every window titled, and macOS frames a titled window with its own
        // outline and shadow around the whole transparent area: keep only the bar's.
        let _: () = objc2::msg_send![native, setStyleMask: NONACTIVATING_PANEL];
        let _: () = objc2::msg_send![native, setHasShadow: false];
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

    /// A round button on the bar that runs `act` on dictation anywhere.
    fn button(
        &self,
        id: &'static str,
        icon: Lucide,
        look: ButtonLook,
        act: fn(&mut GlobalDictation, &mut Context<GlobalDictation>),
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let global = self.global.clone();
        let hover = Hover::new(id, window, cx);
        Button::new(id)
            .cursor_pointer()
            .icon(icon)
            .size(BUTTON_SIZE)
            .rounded(BUTTON_SIZE.half())
            .on_click(move |_, _, cx| global.update(cx, act))
            .smooth_hover(look, &hover, cx)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, success, foreground) = (
            theme.muted_foreground,
            theme.danger,
            theme.success,
            theme.foreground,
        );
        let bar = h_flex()
            .size_full()
            .pl_2()
            .pr_2()
            .gap_3()
            .rounded(HEIGHT.half())
            .border_1()
            .border_color(theme.border.opacity(BORDER_OPACITY))
            .bg(theme.popover)
            .shadow_lg()
            .text_color(theme.popover_foreground)
            .text_sm();
        let text = |text: SharedString| div().flex_1().min_w_0().truncate().child(text);
        let cancel = |this: &Self, window: &mut Window, cx: &mut App| {
            this.button(
                "dictation-bar-cancel",
                Lucide::X,
                ButtonLook::Ghost,
                GlobalDictation::cancel,
                window,
                cx,
            )
        };
        let global = self.global.read(cx);
        let can_retry = global.can_retry(cx);
        let content = if let Some(outcome) = global.notice() {
            let (icon, color) = match outcome {
                Outcome::Pasted | Outcome::Copied => (Lucide::Check, success),
                Outcome::NothingHeard => (Lucide::MicOff, muted),
                _ => (Lucide::CircleAlert, danger),
            };
            let outcome = outcome_text(outcome);
            bar.pl_4()
                .child(Icon::new(icon).small().text_color(color))
                .child(text(outcome))
                .when(can_retry, |bar| {
                    bar.child(self.button(
                        "dictation-bar-retry",
                        Lucide::RotateCcw,
                        ButtonLook::Outline,
                        GlobalDictation::retry,
                        window,
                        cx,
                    ))
                })
                .child(cancel(self, window, cx))
        } else {
            match global.dictation().read(cx).phase() {
                Phase::Recording {
                    levels, elapsed, ..
                } => {
                    let wave = crate::ui::dictation::waveform(levels, foreground);
                    let time = crate::ui::dictation::clock(*elapsed);
                    bar.child(cancel(self, window, cx))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(RING_SIZE)
                                .rounded_full()
                                .bg(danger.opacity(RING_OPACITY))
                                .child(div().size(DOT_SIZE).rounded_full().bg(danger)),
                        )
                        .child(wave)
                        .child(div().flex_none().text_xs().text_color(muted).child(time))
                        .child(self.button(
                            "dictation-bar-done",
                            Lucide::Check,
                            ButtonLook::Primary,
                            GlobalDictation::toggle,
                            window,
                            cx,
                        ))
                }
                phase => {
                    let status = if global.stage() == Stage::Delivering {
                        "Inserting…"
                    } else if matches!(phase, Phase::Transcribing) {
                        "Transcribing…"
                    } else {
                        "Starting…"
                    };
                    bar.pl_4()
                        .child(Spinner::new().small())
                        .child(text(status.into()).text_color(muted))
                        .child(cancel(self, window, cx))
                }
            }
        };
        div().size_full().p(SHADOW).child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::{BOTTOM_MARGIN, HEIGHT, SHADOW, WIDTH, placement};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_bar_sits_centered_above_the_bottom_of_the_visible_screen() {
        // A 1728 × 1117 screen whose menu bar takes the top 37 points and Dock the bottom 80.
        let visible = Bounds::new(point(px(0.), px(37.)), size(px(1728.), px(1000.)));
        let window = placement(visible);
        assert_eq!(window.size, size(WIDTH + SHADOW * 2., HEIGHT + SHADOW * 2.));
        assert_eq!(window.center().x, px(864.));
        // The bar, not its shadow, keeps the margin above the Dock.
        assert_eq!(window.bottom() - SHADOW, px(1037.) - BOTTOM_MARGIN);
    }
}

//! Brings back a window whose macOS frame pipeline went silent.
//!
//! GPUI 0.3.11 paces macOS 14+ windows with a `CAMetalDisplayLink`. After a display wakes or
//! the screens change (an external monitor goes away), the link can stay attached and never
//! call back: input and state keep working while the window shows its last frame until Hive
//! restarts (zed-industries/zed#67004). GPUI rebuilds the link on occlusion, screen and key
//! changes and in `displayLayer:`, which draws a frame synchronously and attaches a fresh link.
//! Hive calls it for a starved window, and keeps calling it while the fresh link is silent too
//! (seen on 2026-12-09: six redraws in a row, none of which brought the frames back).

use std::{cell::Cell, ptr::NonNull, rc::Rc, time::Duration};

use async_channel::{Receiver, Sender};
use block2::RcBlock;
use gpui_kit::{App, AsyncWindowContext, BackgroundExecutor, Task, Window};
use objc2::{
    MainThreadMarker, msg_send,
    runtime::{AnyClass, AnyObject},
    sel,
};
use objc2_foundation::NSString;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Displays keep reconfiguring for a moment after they wake. A link attached before they
/// settle can bind to a display that is going away.
const SETTLE: Duration = Duration::from_secs(1);
/// A healthy window answers a frame request within a few display refreshes, even when GPUI
/// throttles it as inactive.
const FRAME_DEADLINE: Duration = Duration::from_secs(2);
/// How often a window with a silent display link is drawn without it. Longer than the 33 ms
/// GPUI spaces the frames of an inactive window by, so a link that works again gets to answer
/// before the next redraw.
const REDRAW_INTERVAL: Duration = Duration::from_millis(50);
/// Frames in a row that must arrive without a redraw before the display link counts as
/// working. One alone can be AppKit's: a window draws one synchronously when it becomes key.
const FRAMES_TO_TRUST_LINK: u32 = 3;

/// Checks every window once the displays settle after a wake or a screen change.
pub(crate) fn init(cx: &mut App) -> Result<Task<()>, &'static str> {
    let _main_thread = MainThreadMarker::new().ok_or("Frame recovery requires the main thread")?;
    let workspace = AnyClass::get(c"NSWorkspace").ok_or("Missing NSWorkspace")?;
    let center = AnyClass::get(c"NSNotificationCenter").ok_or("Missing NSNotificationCenter")?;
    let (changes, receiver) = async_channel::bounded(1);
    // SAFETY: both centers are process-wide singletons, and this runs on the main thread.
    unsafe {
        let workspace: *mut AnyObject = msg_send![workspace, sharedWorkspace];
        let workspace_center: *mut AnyObject = msg_send![workspace, notificationCenter];
        let app_center: *mut AnyObject = msg_send![center, defaultCenter];
        for name in [
            "NSWorkspaceScreensDidWakeNotification",
            "NSWorkspaceDidWakeNotification",
        ] {
            observe(workspace_center, name, changes.clone());
        }
        observe(
            app_center,
            "NSApplicationDidChangeScreenParametersNotification",
            changes,
        );
    }
    Ok(cx.spawn(async move |cx| {
        while settled(&receiver, cx.background_executor()).await {
            cx.update(|cx| {
                for window in cx.windows() {
                    // A window that closed meanwhile has nothing left to draw.
                    window.update(cx, |_, window, cx| check(window, cx)).ok();
                }
            });
        }
    }))
}

/// # Safety
/// `center` is a live `NSNotificationCenter`; call on the main thread.
unsafe fn observe(center: *mut AnyObject, name: &str, changes: Sender<()>) {
    let name = NSString::from_str(name);
    // AppKit can post these while GPUI holds the app, so the block only signals. A full
    // channel already has a check pending; a closed one means Hive is quitting.
    let block = RcBlock::new(move |_: NonNull<AnyObject>| {
        let _ = changes.try_send(());
    });
    let none: *mut AnyObject = std::ptr::null_mut();
    // The center keeps the block and the returned token for the life of the app.
    let _: *mut AnyObject = unsafe {
        msg_send![center, addObserverForName: &*name, object: none, queue: none, usingBlock: &*block]
    };
}

/// Waits for a change, then until none has arrived for `SETTLE`. False once no change can
/// arrive any more.
async fn settled(changes: &Receiver<()>, executor: &BackgroundExecutor) -> bool {
    if changes.recv().await.is_err() {
        return false;
    }
    loop {
        executor.timer(SETTLE).await;
        if changes.try_recv().is_err() {
            return true;
        }
    }
}

/// Asks `window` for a frame. A window that is visible and still has none after
/// `FRAME_DEADLINE` is drawn without its display link until the link delivers frames again.
pub(crate) fn check(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            // `None`: the window closed, and has nothing left to draw.
            let _ = recover(cx, redraw).await;
        })
        .detach();
}

/// `redraw` draws one frame of the window synchronously and attaches a fresh display link.
async fn recover(
    cx: &mut AsyncWindowContext,
    redraw: impl Fn(&mut AsyncWindowContext),
) -> Option<()> {
    let executor = cx.background_executor().clone();
    let mut frame = request_frame(cx)?;
    executor.timer(FRAME_DEADLINE).await;
    if frame.get() || !is_visible(cx)? {
        return Some(());
    }
    tracing::warn!("window stopped receiving frames; redrawing it");
    // The first redraw should show the current state, not the one the window froze on.
    cx.update(|window, _| window.refresh()).ok()?;
    let mut redraws = 0u32;
    let mut frames_from_link = 0;
    loop {
        // GPUI stops the link of a hidden window itself, and nobody sees its frames.
        if !is_visible(cx)? {
            executor.timer(SETTLE).await;
            continue;
        }
        if frame.get() {
            frames_from_link += 1;
            if frames_from_link == FRAMES_TO_TRUST_LINK {
                tracing::info!("window receives frames again");
                return Some(());
            }
        } else {
            frames_from_link = 0;
            redraws += 1;
            if redraws == 2 {
                tracing::warn!("the new display link is silent too; drawing frames without it");
            }
            redraw(cx);
        }
        // A request no frame has served yet stays the only one, so they cannot pile up while
        // GPUI throttles the redraws.
        if frame.get() {
            frame = request_frame(cx)?;
        }
        executor.timer(REDRAW_INTERVAL).await;
    }
}

/// Set once the window runs its next frame. `None` when the window has closed.
fn request_frame(cx: &mut AsyncWindowContext) -> Option<Rc<Cell<bool>>> {
    let delivered = Rc::new(Cell::new(false));
    cx.update(|window, _| {
        window.on_next_frame({
            let delivered = delivered.clone();
            move |_, _| delivered.set(true)
        })
    })
    .ok()?;
    Some(delivered)
}

fn is_visible(cx: &mut AsyncWindowContext) -> Option<bool> {
    cx.update(|window, _| window.is_visible()).ok()
}

/// Has GPUI draw a frame synchronously through the layer's `nextDrawable` and attach a fresh
/// display link, as it does itself when a window becomes key.
fn redraw(cx: &mut AsyncWindowContext) {
    let Ok(Some(view)) = cx.update(|window, _| view(window)) else {
        return;
    };
    // SAFETY: the window was alive in the update above and nothing has run since, so GPUI still
    // keeps its view; this is the main thread. GPUI borrows the app inside `displayLayer:`,
    // which is why the call sits outside the update.
    unsafe {
        let draws: bool = msg_send![view, respondsToSelector: sel!(displayLayer:)];
        if draws {
            let layer: *mut AnyObject = msg_send![view, layer];
            let _: () = msg_send![view, displayLayer: layer];
        }
    }
}

fn view(window: &Window) -> Option<*mut AnyObject> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    Some(handle.ns_view.as_ptr().cast())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        Context, Empty, IntoElement, Render, TestAppContext, VisualTestContext, WindowVisibility,
    };

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    /// A window under `recover`, whose redraw serves the pending frame request the way
    /// `displayLayer:` does.
    struct Watched<'a> {
        cx: &'a mut VisualTestContext,
        redraws: Rc<Cell<u32>>,
        finished: Rc<Cell<bool>>,
    }

    impl<'a> Watched<'a> {
        fn new(cx: &'a mut TestAppContext) -> Self {
            let (_, cx) = cx.add_window_view(|_, _| Blank);
            let redraws = Rc::new(Cell::new(0));
            let finished = Rc::new(Cell::new(false));
            cx.update(|window, cx| {
                let (redraws, finished) = (redraws.clone(), finished.clone());
                window
                    .spawn(cx, async move |cx| {
                        let redraw = |cx: &mut AsyncWindowContext| {
                            redraws.set(redraws.get() + 1);
                            cx.update(|window, cx| window.simulate_next_frame(cx)).ok();
                        };
                        let _ = recover(cx, redraw).await;
                        finished.set(true);
                    })
                    .detach();
            });
            cx.run_until_parked();
            Self {
                cx,
                redraws,
                finished,
            }
        }

        /// A frame the display link delivers.
        fn link_frame(&mut self) {
            self.cx.update(|window, cx| window.simulate_next_frame(cx));
        }

        fn wait(&mut self, duration: Duration) {
            self.cx.executor().advance_clock(duration);
            self.cx.run_until_parked();
        }
    }

    #[gpui::test]
    async fn a_window_that_gets_its_frame_is_left_alone(cx: &mut TestAppContext) {
        let mut window = Watched::new(cx);
        window.link_frame();
        window.wait(FRAME_DEADLINE);
        assert!(window.finished.get());
        assert_eq!(window.redraws.get(), 0);
    }

    #[gpui::test]
    async fn a_starved_window_is_redrawn_until_its_link_delivers_again(cx: &mut TestAppContext) {
        let mut window = Watched::new(cx);
        window.wait(FRAME_DEADLINE);
        assert_eq!(window.redraws.get(), 1);
        window.wait(REDRAW_INTERVAL);
        window.wait(REDRAW_INTERVAL);
        assert_eq!(
            window.redraws.get(),
            3,
            "a silent fresh link keeps the redraws going"
        );

        window.link_frame();
        window.wait(REDRAW_INTERVAL);
        assert_eq!(window.redraws.get(), 3);
        window.wait(REDRAW_INTERVAL);
        assert_eq!(
            window.redraws.get(),
            4,
            "one frame from elsewhere proves nothing"
        );
        assert!(!window.finished.get());

        for _ in 0..FRAMES_TO_TRUST_LINK {
            window.link_frame();
            window.wait(REDRAW_INTERVAL);
        }
        assert!(window.finished.get());
        assert_eq!(window.redraws.get(), 4);
    }

    #[gpui::test]
    async fn a_hidden_window_is_not_redrawn_until_it_shows_again(cx: &mut TestAppContext) {
        let mut window = Watched::new(cx);
        window.wait(FRAME_DEADLINE);
        assert_eq!(window.redraws.get(), 1);

        window
            .cx
            .simulate_visibility_change(WindowVisibility::Hidden);
        window.wait(SETTLE * 3);
        assert_eq!(window.redraws.get(), 1);

        window
            .cx
            .simulate_visibility_change(WindowVisibility::Visible);
        window.wait(SETTLE);
        assert!(window.redraws.get() > 1);
        assert!(!window.finished.get());
    }

    #[gpui::test]
    async fn a_window_hidden_at_the_deadline_is_left_alone(cx: &mut TestAppContext) {
        let mut window = Watched::new(cx);
        window
            .cx
            .simulate_visibility_change(WindowVisibility::Hidden);
        window.wait(FRAME_DEADLINE);
        assert!(window.finished.get());
        assert_eq!(window.redraws.get(), 0);
    }

    #[gpui::test]
    async fn closing_the_window_ends_the_redraws(cx: &mut TestAppContext) {
        let mut window = Watched::new(cx);
        window.wait(FRAME_DEADLINE);
        window.cx.update(|window, _| window.remove_window());
        window.wait(REDRAW_INTERVAL);
        assert!(window.finished.get());
        assert_eq!(window.redraws.get(), 1);
    }

    #[gpui::test]
    async fn a_burst_of_changes_settles_into_one_check(cx: &mut TestAppContext) {
        let (changes, receiver) = async_channel::bounded(1);
        let executor = cx.executor();
        let checks = Rc::new(Cell::new(0));
        cx.foreground_executor()
            .spawn({
                let checks = checks.clone();
                async move {
                    while settled(&receiver, &executor).await {
                        checks.set(checks.get() + 1);
                    }
                    checks.set(-1);
                }
            })
            .detach();

        changes.try_send(()).unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(SETTLE / 2);
        changes.try_send(()).unwrap();
        cx.executor().advance_clock(SETTLE / 2);
        cx.run_until_parked();
        assert_eq!(
            checks.get(),
            0,
            "a change within SETTLE postpones the check"
        );

        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
        assert_eq!(checks.get(), 1);

        drop(changes);
        cx.run_until_parked();
        assert_eq!(checks.get(), -1, "a closed channel ends the loop");
    }
}

//! Brings back a window whose macOS frame pipeline went silent.
//!
//! GPUI 0.3.11 paces macOS 14+ windows with a `CAMetalDisplayLink`. After a display wakes or
//! the screens change (an external monitor goes away), the link can stay attached and never
//! call back: input and state keep working while the window shows its last frame until Hive
//! restarts (zed-industries/zed#67004). GPUI rebuilds the link on occlusion, screen and key
//! changes and in `displayLayer:`. Marking the view as needing display reaches the last one,
//! which draws a frame synchronously and attaches a fresh link.

use std::{cell::Cell, ptr::NonNull, rc::Rc, time::Duration};

use async_channel::{Receiver, Sender};
use block2::RcBlock;
use gpui_kit::{App, BackgroundExecutor, Task, Window};
use objc2::{
    MainThreadMarker, msg_send,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::NSString;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Displays keep reconfiguring for a moment after they wake. A link attached before they
/// settle can bind to a display that is going away.
const SETTLE: Duration = Duration::from_secs(1);
/// A healthy window answers a frame request within a few display refreshes, even when GPUI
/// throttles it as inactive.
const FRAME_DEADLINE: Duration = Duration::from_secs(2);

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
        observe(
            workspace_center,
            "NSWorkspaceScreensDidWakeNotification",
            changes.clone(),
        );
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
/// `FRAME_DEADLINE` gets one drawn synchronously, with a fresh display link.
pub(crate) fn check(window: &mut Window, cx: &mut App) {
    let delivered = Rc::new(Cell::new(false));
    window.on_next_frame({
        let delivered = delivered.clone();
        move |_, _| delivered.set(true)
    });
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(FRAME_DEADLINE).await;
            if delivered.get() {
                return;
            }
            // A window that closed meanwhile has nothing left to draw.
            cx.update(|window, _| {
                if window.is_visible() {
                    tracing::warn!("window stopped receiving frames; redrawing it");
                    redisplay(window);
                }
            })
            .ok();
        })
        .detach();
}

fn redisplay(window: &mut Window) {
    // The synchronous frame should show the current state, not the one the window froze on.
    window.refresh();
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let view: *mut AnyObject = handle.ns_view.as_ptr().cast();
    // SAFETY: GPUI keeps the view alive as long as its window, and this runs on the main
    // thread. AppKit calls `displayLayer:` later, outside this update of the window.
    unsafe {
        let _: () = msg_send![view, setNeedsDisplay: true];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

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

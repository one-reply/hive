//! AppKit's cancellable pre-quit stage, before GPUI's irreversible shutdown callback.
use gpui_kit::{App, Task};
use objc2::{
    MainThreadMarker, ffi, msg_send,
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel,
};
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

static REQUESTS: OnceLock<async_channel::Sender<()>> = OnceLock::new();
static PENDING: AtomicBool = AtomicBool::new(false);
static APPROVED: AtomicBool = AtomicBool::new(false);
static UPDATE: AtomicBool = AtomicBool::new(false);

/// Whether the next request to quit is Sparkle's, for the update it is about to install.
pub(crate) fn expect_update(expected: bool) {
    UPDATE.store(expected, Ordering::SeqCst);
}

/// Whether a request to quit is still being decided.
pub(crate) fn pending() -> bool {
    PENDING.load(Ordering::SeqCst)
}

/// Quits with nothing left to ask.
pub(crate) fn approve(cx: &mut App) {
    APPROVED.store(true, Ordering::SeqCst);
    // GPUI's platform.quit schedules termination after App/Window leases are released.
    cx.quit();
}

pub(crate) fn init(cx: &mut App) -> Result<Task<()>, &'static str> {
    let _main_thread = MainThreadMarker::new().ok_or("Quit guard requires the main thread")?;
    let class = AnyClass::get(c"GPUIApplicationDelegate").ok_or("Missing GPUI app delegate")?;
    if class
        .instance_method(sel!(applicationShouldTerminate:))
        .is_some()
    {
        return Err("GPUI already handles pre-quit; review the native adapter");
    }
    let (sender, receiver) = async_channel::bounded(1);
    REQUESTS
        .set(sender)
        .map_err(|_| "Quit guard already installed")?;
    // GPUI 0.3.11 has only applicationWillTerminate:. Add the earlier AppKit hook;
    // never replace an upstream implementation. NSUInteger is 64-bit on supported arm64 macOS.
    unsafe {
        let implementation = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        if !ffi::class_addMethod(
            class as *const AnyClass as *mut AnyClass,
            sel!(applicationShouldTerminate:),
            implementation,
            c"Q@:@".as_ptr(),
        )
        .as_bool()
        {
            return Err(
                "GPUI already implements applicationShouldTerminate; review the quit adapter",
            );
        }
        let app_class = AnyClass::get(c"NSApplication").ok_or("Missing NSApplication")?;
        let app: *mut AnyObject = msg_send![app_class, sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        // AppKit caches optional delegate selectors when the delegate is installed.
        let _: () = msg_send![app, setDelegate: delegate];
    }
    Ok(cx.spawn(async move |cx| {
        while receiver.recv().await.is_ok() {
            let request = Request::new();
            cx.update(|cx| {
                let open = crate::dialog_window(cx);
                let Some(window) =
                    open.or_else(|| crate::ui::workspace::exit_guard::window_to_ask_in(cx))
                else {
                    return request.reply(true, cx);
                };
                // A window that closed meanwhile drops the request, which cancels this quit.
                if window
                    .update(cx, |_, window, cx| {
                        crate::ui::workspace::exit_guard::quit(request, window, cx)
                    })
                    .is_err()
                {
                    tracing::debug!("quit request cancelled: its window is gone");
                }
            });
        }
    }))
}

extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    if APPROVED.swap(false, Ordering::SeqCst) {
        return 1; // NSTerminateNow
    }
    if PENDING.swap(true, Ordering::SeqCst) {
        // The open question answers this request too; a later quit is not the update's.
        UPDATE.store(false, Ordering::SeqCst);
    } else if !REQUESTS
        .get()
        .is_some_and(|sender| sender.try_send(()).is_ok())
    {
        PENDING.store(false, Ordering::SeqCst);
        return 0; // NSTerminateCancel
    }
    // AppKit's NSTerminateLater stops this GPUI version's foreground executor.
    // Cancel first so dialogs/save tasks run, then retry once after explicit approval.
    0 // NSTerminateCancel
}

/// One pending quit, handed to whoever decides it. Dropping it unanswered cancels the quit
/// and lets the next one through: the save prompt and the save run in tasks tied to a window,
/// and a window closed under them would otherwise leave every later quit refused.
pub(crate) struct Request {
    for_update: bool,
}

impl Request {
    fn new() -> Self {
        Self {
            for_update: UPDATE.swap(false, Ordering::SeqCst),
        }
    }

    /// Whether Sparkle asks, to install an update.
    pub(crate) fn is_for_update(&self) -> bool {
        self.for_update
    }

    pub(crate) fn reply(self, approved: bool, cx: &mut App) {
        if approved {
            approve(cx);
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        PENDING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_quit_waits_coalesces_repeated_requests_and_survives_a_dropped_one() {
        let (sender, receiver) = async_channel::bounded(1);
        REQUESTS.set(sender).unwrap();
        for _ in 0..3 {
            assert_eq!(
                should_terminate(
                    std::ptr::null_mut(),
                    sel!(applicationShouldTerminate:),
                    std::ptr::null_mut()
                ),
                0
            );
        }
        assert_eq!(receiver.len(), 1);
        receiver.try_recv().unwrap();
        assert_eq!(
            should_terminate(
                std::ptr::null_mut(),
                sel!(applicationShouldTerminate:),
                std::ptr::null_mut()
            ),
            0
        );
        assert!(receiver.is_empty());
        // Sparkle asking while a question is already open leaves nothing for a later quit.
        expect_update(true);
        assert_eq!(
            should_terminate(
                std::ptr::null_mut(),
                sel!(applicationShouldTerminate:),
                std::ptr::null_mut()
            ),
            0
        );
        assert!(!Request::new().is_for_update());
        // Only the request that follows Sparkle's notice is the update's.
        expect_update(true);
        assert!(Request::new().is_for_update());
        assert!(!Request::new().is_for_update());
        // An update given up before it asked leaves the next quit an ordinary one.
        expect_update(true);
        expect_update(false);
        assert!(!Request::new().is_for_update());
        // A request dropped without an answer lets the next quit ask again.
        assert!(!pending());
        assert_eq!(
            should_terminate(
                std::ptr::null_mut(),
                sel!(applicationShouldTerminate:),
                std::ptr::null_mut()
            ),
            0
        );
        receiver.try_recv().unwrap();
        APPROVED.store(true, Ordering::SeqCst);
        assert_eq!(
            should_terminate(
                std::ptr::null_mut(),
                sel!(applicationShouldTerminate:),
                std::ptr::null_mut()
            ),
            1
        );
        assert!(!APPROVED.load(Ordering::SeqCst));
        receiver.close();
        PENDING.store(false, Ordering::SeqCst);
        assert_eq!(
            should_terminate(
                std::ptr::null_mut(),
                sel!(applicationShouldTerminate:),
                std::ptr::null_mut()
            ),
            0
        );
    }
}

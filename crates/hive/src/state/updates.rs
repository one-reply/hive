//! Owns the native updater for the lifetime of the application, and the wait for free agents
//! before an update restarts Hive.

use std::time::Duration;

use gpui_kit::*;

use crate::updater::{self, Notice, Updater};

/// How often the wait looks at the agents.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Looks in a row that must find no agent busy before Hive restarts: longer than the pauses
/// between the steps of a turn and between one agent handing work to the next.
const QUIET_LOOKS: u32 = 10;

enum Status {
    Loading,
    Ready(Updater),
    Unavailable(String),
}

/// An update Sparkle holds ready: it installs whenever Hive next quits, and relaunches it.
enum Install {
    /// Hive knows of none.
    None,
    /// The next quit installs it.
    OnQuit,
    /// Hive restarts for it by itself once the agents are free; `busy` is the last count.
    WhenIdle { busy: usize, _wait: Task<()> },
}

pub(crate) struct Updates {
    status: Status,
    reminder: Option<SharedString>,
    install: Install,
    _load: Task<()>,
    _notices: Task<()>,
}

impl Updates {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let (sender, receiver) = async_channel::unbounded();
        let notices = cx.spawn(async move |this, cx| {
            while let Ok(notice) = receiver.recv().await {
                if this
                    .update(cx, |this, cx| match notice {
                        Notice::Reminder(version) => {
                            if this.set_reminder(version) {
                                cx.notify();
                            }
                        }
                        Notice::Aborted => this.aborted(cx),
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let load = cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async { updater::load_framework() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.status = match loaded.and_then(|framework| Updater::new(framework, sender)) {
                    Ok(updater) => Status::Ready(updater),
                    Err(error) => {
                        tracing::warn!(%error, "updater unavailable");
                        Status::Unavailable(error)
                    }
                };
                cx.notify();
            });
        });
        Self {
            status: Status::Loading,
            reminder: None,
            install: Install::None,
            _load: load,
            _notices: notices,
        }
    }

    fn set_reminder(&mut self, version: Option<String>) -> bool {
        let version = version.map(SharedString::from);
        if self.reminder == version {
            return false;
        }
        self.reminder = version;
        true
    }

    pub(crate) fn reminder(&self) -> Option<&SharedString> {
        self.reminder.as_ref()
    }

    /// Whether a downloaded update waits for Hive to quit.
    pub(crate) fn install_pending(&self) -> bool {
        !matches!(self.install, Install::None)
    }

    /// The busy agents the last look found, while Hive waits for them.
    pub(crate) fn waiting_for(&self) -> Option<usize> {
        match self.install {
            Install::WhenIdle { busy, .. } => Some(busy),
            _ => None,
        }
    }

    /// Sparkle asked Hive to quit for an update: from now on any quit installs it.
    pub(crate) fn install_on_quit(&mut self, cx: &mut Context<Self>) {
        if !self.install_pending() {
            self.install = Install::OnQuit;
            cx.notify();
        }
    }

    /// Looks at `busy` every [`LOOK_EVERY`] and calls `restart` once it has found no busy agent
    /// [`QUIET_LOOKS`] times in a row. A `restart` that cannot go ahead yet returns `false`,
    /// and the count starts over.
    pub(crate) fn install_when_idle(
        &mut self,
        busy: impl Fn(&App) -> usize + 'static,
        restart: impl Fn(&mut App) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        let now_busy = busy(cx);
        let wait = cx.spawn(async move |this, cx| {
            let mut quiet = 0;
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let found = cx.update(|cx| busy(cx));
                quiet = if found == 0 { quiet + 1 } else { 0 };
                let noted = this.update(cx, |this, cx| {
                    if let Install::WhenIdle { busy, .. } = &mut this.install
                        && *busy != found
                    {
                        *busy = found;
                        cx.notify();
                    }
                });
                if noted.is_err() {
                    return;
                }
                if quiet >= QUIET_LOOKS {
                    if cx.update(|cx| restart(cx)) {
                        return;
                    }
                    quiet = 0;
                }
            }
        });
        self.install = Install::WhenIdle {
            busy: now_busy,
            _wait: wait,
        };
        cx.notify();
    }

    /// Ends the wait, if there is one; the update still installs on the next quit.
    pub(crate) fn stop_waiting(&mut self, cx: &mut Context<Self>) {
        if matches!(self.install, Install::WhenIdle { .. }) {
            self.install = Install::OnQuit;
            cx.notify();
        }
    }

    /// Sparkle gave the session up: no quit would install anything, so Hive must not restart.
    fn aborted(&mut self, cx: &mut Context<Self>) {
        self.reminder = None;
        self.install = Install::None;
        cx.notify();
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self.status, Status::Loading)
    }

    pub(crate) fn is_available(&self) -> bool {
        matches!(self.status, Status::Ready(_))
    }

    pub(crate) fn error(&self) -> Option<&str> {
        match &self.status {
            Status::Unavailable(error) => Some(error),
            _ => None,
        }
    }

    pub(crate) fn check(&self) -> Result<(), &str> {
        match &self.status {
            Status::Ready(updater) => {
                updater.check();
                Ok(())
            }
            Status::Loading => Err("The updater is starting. Please try again in a moment."),
            Status::Unavailable(error) => Err(error),
        }
    }

    pub(crate) fn open_releases(cx: &mut App) {
        cx.open_url(updater::RELEASES_URL);
    }

    pub(crate) fn open_current_release(cx: &mut App) {
        cx.open_url(hive_core::release_notes::URL);
    }
}

#[cfg(test)]
mod tests {
    use super::{Install, LOOK_EVERY, QUIET_LOOKS, Status, Updates};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, Task, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    fn loading() -> Updates {
        Updates {
            status: Status::Loading,
            reminder: None,
            install: Install::None,
            _load: Task::ready(()),
            _notices: Task::ready(()),
        }
    }

    /// An update waiting for agents the test counts, and the restarts it asked for.
    struct Wait {
        updates: Entity<Updates>,
        busy: Rc<Cell<usize>>,
        restarts: Rc<Cell<u32>>,
        /// Whether a restart can go ahead.
        allowed: Rc<Cell<bool>>,
    }

    impl Wait {
        fn start(busy_now: usize, cx: &mut TestAppContext) -> Self {
            let updates = cx.new(|_| loading());
            let busy = Rc::new(Cell::new(busy_now));
            let restarts = Rc::new(Cell::new(0));
            let allowed = Rc::new(Cell::new(true));
            let (count, asked, may) = (busy.clone(), restarts.clone(), allowed.clone());
            updates.update(cx, |updates, cx| {
                updates.install_when_idle(
                    move |_| count.get(),
                    move |_| {
                        asked.set(asked.get() + 1);
                        may.get()
                    },
                    cx,
                );
            });
            cx.run_until_parked();
            Self {
                updates,
                busy,
                restarts,
                allowed,
            }
        }

        /// Lets `looks` looks happen with `busy` agents; returns the restarts asked for so far.
        fn pass(&self, busy: usize, looks: u32, cx: &mut TestAppContext) -> u32 {
            self.busy.set(busy);
            for _ in 0..looks {
                cx.executor().advance_clock(LOOK_EVERY);
                cx.run_until_parked();
            }
            self.restarts.get()
        }

        fn waiting_for(&self, cx: &mut TestAppContext) -> Option<usize> {
            self.updates
                .read_with(cx, |updates, _| updates.waiting_for())
        }
    }

    #[gpui::test]
    fn the_update_installs_once_the_agents_stay_free(cx: &mut TestAppContext) {
        let wait = Wait::start(2, cx);
        assert_eq!(wait.waiting_for(cx), Some(2));
        assert_eq!(wait.pass(2, 60, cx), 0);
        assert_eq!(wait.pass(1, 1, cx), 0);
        assert_eq!(wait.waiting_for(cx), Some(1));
        assert_eq!(wait.pass(0, QUIET_LOOKS - 1, cx), 0);
        assert_eq!(wait.pass(0, 1, cx), 1);
        // A restart that went ahead is asked for once.
        assert_eq!(wait.pass(0, QUIET_LOOKS * 2, cx), 1);
    }

    #[gpui::test]
    fn a_momentary_idle_between_steps_does_not_install(cx: &mut TestAppContext) {
        let wait = Wait::start(1, cx);
        for _ in 0..3 {
            assert_eq!(wait.pass(0, QUIET_LOOKS - 1, cx), 0);
            assert_eq!(wait.pass(1, 1, cx), 0);
        }
        assert_eq!(wait.pass(0, QUIET_LOOKS, cx), 1);
    }

    #[gpui::test]
    fn a_cancelled_wait_leaves_the_update_for_the_next_quit(cx: &mut TestAppContext) {
        let wait = Wait::start(1, cx);
        wait.updates
            .update(cx, |updates, cx| updates.stop_waiting(cx));
        assert_eq!(wait.pass(0, QUIET_LOOKS * 3, cx), 0);
        assert_eq!(wait.waiting_for(cx), None);
        assert!(
            wait.updates
                .read_with(cx, |updates, _| updates.install_pending())
        );
    }

    #[gpui::test]
    fn a_restart_held_back_is_tried_again_after_another_quiet_spell(cx: &mut TestAppContext) {
        let wait = Wait::start(0, cx);
        wait.allowed.set(false);
        assert_eq!(wait.pass(0, QUIET_LOOKS, cx), 1);
        assert_eq!(wait.waiting_for(cx), Some(0));
        wait.allowed.set(true);
        assert_eq!(wait.pass(0, QUIET_LOOKS - 1, cx), 1);
        assert_eq!(wait.pass(0, 1, cx), 2);
    }

    #[gpui::test]
    fn an_update_sparkle_gave_up_on_never_restarts_hive(cx: &mut TestAppContext) {
        let wait = Wait::start(1, cx);
        wait.updates.update(cx, |updates, cx| updates.aborted(cx));
        assert_eq!(wait.pass(0, QUIET_LOOKS * 3, cx), 0);
        assert!(
            !wait
                .updates
                .read_with(cx, |updates, _| updates.install_pending())
        );
    }

    #[gpui::test]
    fn a_quit_request_does_not_end_a_wait_already_running(cx: &mut TestAppContext) {
        let wait = Wait::start(1, cx);
        wait.updates
            .update(cx, |updates, cx| updates.install_on_quit(cx));
        assert_eq!(wait.waiting_for(cx), Some(1));
    }

    #[test]
    fn manual_checks_report_loading_and_unavailable_updater() {
        let mut updates = loading();
        assert_eq!(
            updates.check(),
            Err("The updater is starting. Please try again in a moment.")
        );
        updates.status =
            Status::Unavailable("Install the packaged Hive.app to enable updates.".into());
        assert_eq!(
            updates.check(),
            Err("Install the packaged Hive.app to enable updates.")
        );
    }

    #[test]
    fn reminders_follow_verified_availability_and_clear_on_attention_or_failure() {
        let mut updates = loading();
        assert!(updates.reminder().is_none());
        for (version, changed) in [
            (Some("0.1.5"), true),
            (Some("0.1.5"), false),
            (Some("0.1.6"), true),
            (None, true),
            (None, false),
        ] {
            assert_eq!(updates.set_reminder(version.map(str::to_owned)), changed);
            assert_eq!(updates.reminder().map(|v| v.as_ref()), version);
        }
    }
}

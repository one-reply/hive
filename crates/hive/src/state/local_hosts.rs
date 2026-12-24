//! The PTY owners of this Mac's panes: whether new panes get one, which jobs run with no pane
//! to show them, and ending every job on a quit that asks for it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use gpui_kit::*;
use hive_core::local_pty::{Hosts, Id};
use hive_core::state::{Access, LoadedState, State, StateError};

use crate::app::AppState;
use crate::state::store::Store;

/// What this run decided about PTY owners before anything started.
pub(crate) struct Startup {
    pub(crate) hosts: Hosts,
    /// New shells and CLIs get an owner.
    pub(crate) keep_new: bool,
}

impl Startup {
    /// Blocking. `None` leaves Hive as it is without owners: the setting is off and no job has
    /// one, or another Hive holds the data folder and with it the jobs.
    pub(crate) fn read(
        hosts: Hosts,
        access: &Access,
        loaded: &Result<LoadedState, StateError>,
    ) -> Option<Self> {
        let state = loaded.as_ref().ok().map(|loaded| &loaded.state);
        access.can_write().then(|| Self::of(hosts, state)).flatten()
    }

    fn of(hosts: Hosts, state: Option<&State>) -> Option<Self> {
        let keep_new = state.is_some_and(|state| state.settings.keep_terminals_running);
        let saved = state.is_some_and(|state| !state.workspace.local_ptys().is_empty());
        // A job left running is shown even with the setting off again.
        (keep_new || saved || !hosts.list().is_empty()).then_some(Self { hosts, keep_new })
    }
}

/// A job that runs with no pane in the saved layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Orphan {
    pub(crate) id: Id,
    /// Where its job works now, if the system tells.
    pub(crate) directory: Option<PathBuf>,
}

pub(crate) enum LocalHostsEvent {
    /// Show this job in a pane.
    Open(Orphan),
    /// This many jobs were found running without a pane at launch.
    Found(usize),
}

pub(crate) struct LocalHosts {
    hosts: Hosts,
    keep_new: bool,
    store: Entity<Store>,
    orphans: Vec<Orphan>,
    /// The quit under way ends every job instead of leaving it.
    stop_on_quit: bool,
    listing: Option<Task<()>>,
}

impl EventEmitter<LocalHostsEvent> for LocalHosts {}

impl LocalHosts {
    pub(crate) fn new(startup: Startup, store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            hosts: startup.hosts,
            keep_new: startup.keep_new,
            store,
            orphans: Vec::new(),
            stop_on_quit: false,
            listing: None,
        };
        this.list(true, cx);
        this
    }

    pub(crate) fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    pub(crate) fn keeps_new(&self) -> bool {
        self.keep_new
    }

    pub(crate) fn orphans(&self) -> &[Orphan] {
        &self.orphans
    }

    /// Looks again for jobs without a pane.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.list(false, cx);
    }

    fn list(&mut self, announce: bool, cx: &mut Context<Self>) {
        let hosts = self.hosts.clone();
        let saved = self.store.read(cx).state.workspace.local_ptys();
        let listing = cx
            .background_executor()
            .spawn(async move { orphans(&hosts, &saved) });
        self.listing = Some(cx.spawn(async move |this, cx| {
            let orphans = listing.await;
            let _ = this.update(cx, |this, cx| {
                if announce && !orphans.is_empty() {
                    cx.emit(LocalHostsEvent::Found(orphans.len()));
                }
                this.orphans = orphans;
                cx.notify();
            });
        }));
    }

    /// Hands the job `id` to whoever shows panes.
    pub(crate) fn open_orphan(&mut self, id: &Id, cx: &mut Context<Self>) {
        if let Some(ix) = self.orphans.iter().position(|orphan| &orphan.id == id) {
            cx.emit(LocalHostsEvent::Open(self.orphans.remove(ix)));
            cx.notify();
        }
    }

    pub(crate) fn stop_orphan(&mut self, id: Id, cx: &mut Context<Self>) {
        let hosts = self.hosts.clone();
        let stopped = cx
            .background_executor()
            .spawn(async move { hosts.stop(&id) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = stopped.await {
                tracing::warn!(%error, "could not stop a background terminal");
            }
            // Listed again either way: a job that did not stop stays in the list.
            let _ = this.update(cx, |this, cx| this.refresh(cx));
        })
        .detach();
    }

    /// How many jobs a quit would leave running.
    pub(crate) fn running(&self, cx: &App) -> Task<usize> {
        let hosts = self.hosts.clone();
        cx.background_executor()
            .spawn(async move { hosts.list().len() })
    }

    /// Whether the quit under way ends every job; each quit asks anew.
    pub(crate) fn set_stop_on_quit(&mut self, stop: bool) {
        self.stop_on_quit = stop;
    }

    /// Blocking, for the shutdown barrier: ends every job if the quit asked for it. `false`
    /// when one did not end before `deadline`.
    pub(crate) fn finish_quit(&self, deadline: Instant) -> bool {
        !self.stop_on_quit || stop_all(&self.hosts, deadline)
    }
}

/// Blocking: ends every running job, all at once since each may take a moment to leave.
/// `false` when one did not end before `deadline`.
fn stop_all(hosts: &Hosts, deadline: Instant) -> bool {
    let (done, stopped) = mpsc::channel();
    let ids = hosts.list();
    for id in &ids {
        let (hosts, id, done) = (hosts.clone(), id.clone(), done.clone());
        std::thread::spawn(move || {
            if let Err(error) = hosts.stop(&id) {
                tracing::warn!(%error, "could not stop a terminal on quit");
            }
            let _ = done.send(());
        });
    }
    ids.iter().all(|_| {
        stopped
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok()
    })
}

/// Ends the jobs `ids` in the background: their panes are gone.
pub(crate) fn stop(ids: HashSet<Id>, cx: &App) {
    let Some(hosts) = cx
        .try_global::<AppState>()
        .and_then(|app| app.local_hosts.as_ref())
    else {
        return;
    };
    let hosts = hosts.read(cx).hosts.clone();
    for id in ids {
        let hosts = hosts.clone();
        cx.background_executor()
            .spawn(async move { hosts.stop(&id) })
            .detach_and_log_err(cx);
    }
}

/// Blocking: the running jobs no pane of `saved` shows.
fn orphans(hosts: &Hosts, saved: &HashSet<Id>) -> Vec<Orphan> {
    hosts
        .list()
        .into_iter()
        .filter(|id| !saved.contains(id))
        .map(|id| {
            let directory = hosts
                .job(&id)
                .ok()
                .flatten()
                .and_then(|job| hive_core::terminal::working_directory(job.pid).ok());
            Orphan { id, directory }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    // Not a glob import: it would bring in GPUI's `test` attribute in place of std's.
    use super::{Hosts, Id, Orphan, Startup, State, orphans, stop_all};
    use std::collections::HashSet;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// The sockets of a data folder of this test's own, with one owner answering for a job.
    struct Fixture {
        hosts: Hosts,
        data: PathBuf,
        job: Id,
    }

    impl Fixture {
        fn new() -> Self {
            let job = Id::fresh();
            let data = std::env::temp_dir().join(format!("hl-{}", &job.to_string()[..8]));
            let hosts = Hosts::of(&data);
            let sockets = hosts.run_directory().join("pty/v1");
            std::fs::create_dir_all(&sockets).unwrap();
            let socket = sockets.join(job.to_string());
            let listener = UnixListener::bind(&socket).unwrap();
            std::thread::spawn(move || {
                for client in listener.incoming() {
                    let Ok(mut client) = client else { break };
                    let mut op = [0];
                    match client.read_exact(&mut op).map(|()| op[0]) {
                        // Asked for its job: process 1, whose directory nobody may read, on
                        // a 24 by 80 screen.
                        Ok(b'P') => {
                            let _ = client.write_all(&[0, 0, 0, 1, 0, 24, 0, 80]);
                        }
                        // Told to stop: it agrees and leaves.
                        Ok(b'K') => {
                            let _ = client.write_all(b"+");
                            let _ = std::fs::remove_file(&socket);
                            break;
                        }
                        _ => {}
                    }
                }
            });
            Self { hosts, data, job }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.hosts.run_directory());
            let _ = std::fs::remove_dir_all(&self.data);
        }
    }

    #[test]
    fn a_job_is_an_orphan_only_while_no_saved_pane_shows_it() {
        let fixture = Fixture::new();
        let orphan = Orphan {
            id: fixture.job.clone(),
            directory: None,
        };
        assert_eq!(orphans(&fixture.hosts, &HashSet::new()), [orphan]);
        let saved = HashSet::from([fixture.job.clone()]);
        assert_eq!(orphans(&fixture.hosts, &saved), []);
    }

    #[test]
    fn stopping_all_leaves_no_job_behind() {
        let fixture = Fixture::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        assert!(stop_all(&fixture.hosts, deadline));
        assert_eq!(fixture.hosts.list(), []);
    }

    #[test]
    fn owners_are_used_when_asked_for_or_when_a_job_already_has_one() {
        let nothing = std::env::temp_dir().join(format!("hn-{}", &Id::fresh().to_string()[..8]));
        let empty = || Hosts::of(&nothing);
        let mut state = State::default();
        assert!(Startup::of(empty(), Some(&state)).is_none());
        assert!(Startup::of(empty(), None).is_none());

        let fixture = Fixture::new();
        let left = Startup::of(fixture.hosts.clone(), Some(&state)).unwrap();
        assert!(
            !left.keep_new,
            "the running job is shown, no new one starts"
        );

        state.settings.keep_terminals_running = true;
        assert!(Startup::of(empty(), Some(&state)).unwrap().keep_new);
    }
}
